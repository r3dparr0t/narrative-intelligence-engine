use std::net::TcpListener;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use std::collections::HashMap;

use nie_app::{
    IngestReport, JobOutcome, JobState, JobStatus, Language, Phase, ScanPreview, SearchMode,
    SearchOutcome, SemanticModelError, SemanticStatus, Settings, WorkspaceError, MIN_PORT,
};
use nie_ollama::{candidate_addresses, discover, is_loopback, Discovery, OllamaError, OllamaModel};
use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::folders::list_folders;
use crate::guard::guard;
use crate::state::AppState;

const INDEX: &str = include_str!("index.html");

fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Scanning => "scanning",
        Phase::Matching => "matching",
        Phase::Parsing => "parsing",
        Phase::Saving => "saving",
    }
}

/// The whole API and the page, behind the guard.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/state", get(get_state))
        .route("/api/settings/language", put(put_language))
        .route("/api/settings/port", put(put_port))
        .route("/api/settings/ollama-address", put(put_ollama_address))
        .route("/api/settings/ollama-model", put(put_ollama_model))
        .route(
            "/api/settings/ollama-embedding-model",
            put(put_ollama_embedding_model),
        )
        .route("/api/vault", put(put_vault))
        .route("/api/vault/moved", post(post_vault_moved))
        .route("/api/ollama", get(get_ollama))
        .route("/api/folders", get(get_folders))
        .route("/api/job/start", post(job_start))
        .route("/api/job/pause", post(job_pause))
        .route("/api/job/resume", post(job_resume))
        .route("/api/job/stop", post(job_stop))
        .route("/api/scan/preview", post(post_scan_preview))
        .route("/api/search", get(get_search))
        .route("/api/search/filters", get(get_search_filters))
        .route(
            "/api/search/index",
            get(get_semantic_index).post(post_semantic_index),
        )
        .route("/api/stories", get(get_stories).post(post_story))
        .route("/api/stories/:id", get(get_story_detail))
        .route("/api/stories/:id/memberships", post(post_membership))
        .route(
            "/api/stories/:id/memberships/:membership_id/remove",
            post(post_membership_remove),
        )
        .route(
            "/api/stories/:id/memberships/:membership_id/role",
            post(post_membership_role),
        )
        .route("/api/stories/:id/merge", post(post_story_merge))
        .route("/api/stories/:id/unmerge", post(post_story_unmerge))
        .route("/api/stories/:id/split", post(post_story_split))
        .route("/api/documents", get(get_documents))
        .route("/api/documents/:id/blocks", get(get_document_blocks))
        .route("/api/hypotheses", get(get_hypotheses))
        .route("/api/hypotheses/:id/accept", post(post_hypothesis_accept))
        .route("/api/hypotheses/:id/reject", post(post_hypothesis_reject))
        .route("/api/membership-candidates", get(get_membership_candidates))
        .route(
            "/api/membership-candidates/:id/accept",
            post(post_membership_candidate_accept),
        )
        .route(
            "/api/membership-candidates/:id/reject",
            post(post_membership_candidate_reject),
        )
        .route("/api/entity-candidates", get(get_entity_candidates))
        .route(
            "/api/entity-candidates/:id/accept",
            post(post_entity_candidate_accept),
        )
        .route(
            "/api/entity-candidates/:id/reject",
            post(post_entity_candidate_reject),
        )
        .route("/api/relation-candidates", get(get_relation_candidates))
        .route(
            "/api/relation-candidates/:id/accept",
            post(post_relation_candidate_accept),
        )
        .route(
            "/api/relation-candidates/:id/reject",
            post(post_relation_candidate_reject),
        )
        .route("/api/entities", get(get_entities))
        .route("/api/entities/extract", post(post_extract_entities))
        .route("/api/entities/:id", get(get_entity_detail))
        .route("/api/entities/:id/merge", post(post_entity_merge))
        .route("/api/entities/:id/unmerge", post(post_entity_unmerge))
        .route("/api/entities/:id/split", post(post_entity_split))
        .route("/api/relations", get(get_relations))
        .route("/api/relations/:id", get(get_relation_detail))
        .route("/api/relations/:id/merge", post(post_relation_merge))
        .route("/api/relations/:id/unmerge", post(post_relation_unmerge))
        .route("/api/relations/:id/split", post(post_relation_split))
        .route("/api/motif-candidates", get(get_motif_candidates))
        .route(
            "/api/motif-candidates/:id/accept",
            post(post_motif_candidate_accept),
        )
        .route(
            "/api/motif-candidates/:id/reject",
            post(post_motif_candidate_reject),
        )
        .route("/api/motifs", get(get_motifs))
        .route("/api/motifs/:id", get(get_motif_detail))
        .route("/api/motifs/:id/merge", post(post_motif_merge))
        .route("/api/motifs/:id/unmerge", post(post_motif_unmerge))
        .route("/api/motifs/:id/split", post(post_motif_split))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(INDEX)
}

async fn not_found() -> Response {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "there is nothing at this address").into_response()
}

async fn method_not_allowed() -> Response {
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "this address does not take that method")
        .into_response()
}

// ---- JSON views ------------------------------------------------------------------------

fn settings_json(settings: &Settings) -> Value {
    json!({
        "language": settings.language.map(Language::code),
        "port": settings.port,
        "ollama": {
            "address": settings.ollama.address,
            "model": settings.ollama.model,
            "embedding_model": settings.ollama.embedding_model,
        },
        "active_vault": settings.active_vault.map(|id| id.as_uuid().to_string()),
    })
}

fn report_json(report: &IngestReport) -> Value {
    json!({
        "scan_id": report.scan_id,
        "files_seen": report.files_seen,
        "created": report.created,
        "new_revisions": report.new_revisions,
        "reactivated_revisions": report.reactivated_revisions,
        "renames": report.renames,
        "tombstones": report.tombstones,
        "hypotheses": report.hypotheses,
        "membership_candidates": report.membership_candidates,
        "unparsed_revisions": report.unparsed_revisions,
        "oversized_revisions": report.oversized_revisions,
        "unobserved_scopes": report.unobserved_scopes,
        "issues": report.issues,
    })
}

fn job_json(status: &JobStatus) -> Value {
    let state = match status.state {
        JobState::Idle => "idle",
        JobState::Running => "running",
        JobState::Pausing => "pausing",
        JobState::Paused => "paused",
        JobState::Stopping => "stopping",
    };
    let last_outcome = match &status.last_outcome {
        None => Value::Null,
        Some(JobOutcome::Finished { report, stop_arrived_too_late }) => json!({
            "kind": "finished",
            "report": report_json(report),
            "stop_arrived_too_late": stop_arrived_too_late,
        }),
        Some(JobOutcome::Stopped) => json!({ "kind": "stopped" }),
        Some(JobOutcome::Failed(message)) => json!({ "kind": "failed", "message": message }),
    };
    json!({
        "state": state,
        "vault": status.vault.map(|id| id.as_uuid().to_string()),
        "phase": status.phase.map(phase_name),
        "done": status.done,
        "total": status.total,
        "stop_arrived_too_late": status.stop_arrived_too_late,
        "job_number": status.job_number,
        "last_outcome": last_outcome,
    })
}

fn state_json(app: &AppState) -> Result<Value, ApiError> {
    let workspace = app.workspace();
    let settings = workspace.settings();
    let vaults = workspace.vaults()?;
    let active = settings
        .active_vault
        .and_then(|id| vaults.iter().find(|v| v.source_root_id == id));
    let status = workspace.status();
    Ok(json!({
        "settings": settings_json(&settings),
        "vault": active.map(|v| json!({ "id": v.source_root_id.as_uuid().to_string(), "path": v.display_path })),
        "vaults": vaults.iter()
            .map(|v| json!({ "id": v.source_root_id.as_uuid().to_string(), "path": v.display_path }))
            .collect::<Vec<_>>(),
        "warning": workspace.warning(),
        "runtime": { "port": app.runtime_port(), "port_differs": app.runtime_port() != settings.port },
        "locked": workspace.jobs().is_busy(),
        "job": job_json(&status),
    }))
}

fn changed(app: &AppState, settings: Settings) -> Json<Value> {
    let _ = app;
    Json(json!({ "settings": settings_json(&settings) }))
}

// ---- request bodies --------------------------------------------------------------------

/// The JSON object of a request body, or the error to answer with.
fn object(body: Result<Json<Value>, JsonRejection>) -> Result<Map<String, Value>, ApiError> {
    match body {
        Ok(Json(Value::Object(map))) => Ok(map),
        Ok(Json(_)) => Err(ApiError::bad_request("the body must be a JSON object")),
        Err(JsonRejection::MissingJsonContentType(_)) => Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "the body must be JSON (Content-Type: application/json)",
        )),
        Err(other) => Err(ApiError::bad_request(format!("the body is not valid JSON: {other}"))),
    }
}

/// A field that must be present and be text or null.
fn text_or_null(map: &Map<String, Value>, key: &str) -> Result<Option<String>, ApiError> {
    match map.get(key) {
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Null) => Ok(None),
        Some(_) => Err(ApiError::bad_request(format!("`{key}` must be text or null"))),
        None => Err(ApiError::bad_request(format!("`{key}` is missing"))),
    }
}

// ---- handlers: state and settings ------------------------------------------------------

async fn get_state(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(state_json(&app)?))
}

async fn put_language(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let language = match text_or_null(&map, "language")? {
        None => None,
        Some(code) => Some(Language::from_code(&code).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{code}` is not `en` or `fa`"),
            field: Some("language"),
        })?),
    };
    Ok(changed(&app, app.workspace().change_language(language)?))
}

async fn put_port(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let port = match map.get("port") {
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| ApiError::bad_request("`port` must be a whole number"))?,
        Some(_) => return Err(ApiError::bad_request("`port` must be a number")),
        None => return Err(ApiError::bad_request("`port` is missing")),
    };
    let workspace = app.workspace();
    // The lock comes first, so a locked server says so rather than complaining about the port.
    if workspace.jobs().is_busy() {
        return Err(WorkspaceError::Locked { what: "port" }.into());
    }
    let port = u16::try_from(port).ok().filter(|p| *p >= MIN_PORT).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("{port} is not a usable port; choose one from {MIN_PORT} to 65535"),
        field: Some("port"),
    })?;
    let restart = port != app.runtime_port();
    if restart {
        if let Err(error) = TcpListener::bind(("127.0.0.1", port)) {
            return Err(if error.kind() == std::io::ErrorKind::AddrInUse {
                ApiError::new(StatusCode::CONFLICT, "port_in_use", format!("port {port} is already in use"))
            } else {
                ApiError::new(StatusCode::BAD_REQUEST, "port_unavailable", format!("port {port} cannot be used: {error}"))
            });
        }
    }
    let settings = workspace.change_port(port)?;
    if restart {
        app.port_changed().notify_one();
    }
    Ok(Json(json!({ "settings": settings_json(&settings), "restart": restart, "new_port": port })))
}

async fn put_ollama_address(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let address = text_or_null(&map, "address")?;
    Ok(changed(&app, app.workspace().change_ollama_address(address)?))
}

async fn put_ollama_model(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let model = text_or_null(&map, "model")?;
    Ok(changed(&app, app.workspace().change_ollama_model(model)?))
}

/// The embedding model for semantic retrieval (DEC-025), chosen
/// separately from the generation model.
async fn put_ollama_embedding_model(
    State(app): State<AppState>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let model = text_or_null(&map, "model")?;
    Ok(changed(
        &app,
        app.workspace().change_ollama_embedding_model(model)?,
    ))
}

// ---- handlers: vault -------------------------------------------------------------------

fn path_field(map: &Map<String, Value>) -> Result<std::path::PathBuf, ApiError> {
    match map.get("path") {
        Some(Value::String(path)) if !path.trim().is_empty() => Ok(std::path::PathBuf::from(path)),
        Some(Value::String(_)) => Err(ApiError::bad_request("`path` is empty")),
        Some(_) => Err(ApiError::bad_request("`path` must be text")),
        None => Err(ApiError::bad_request("`path` is missing")),
    }
}

async fn put_vault(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let path = path_field(&map)?;
    Ok(changed(&app, app.workspace().switch_vault(&path)?))
}

async fn post_vault_moved(State(app): State<AppState>, body: Result<Json<Value>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let path = path_field(&map)?;
    app.workspace().vault_moved(&path)?;
    Ok(Json(json!({ "settings": settings_json(&app.workspace().settings()) })))
}

// ---- handlers: Ollama and folders ------------------------------------------------------

fn ollama_error_json(error: &OllamaError) -> Value {
    let (kind, detail) = match error {
        OllamaError::Refused => ("refused", String::new()),
        OllamaError::TimedOut => ("timed_out", String::new()),
        OllamaError::Http { status } => ("http", status.to_string()),
        OllamaError::Malformed(reason) => ("malformed", reason.clone()),
        OllamaError::Network(reason) => ("network", reason.clone()),
    };
    json!({ "kind": kind, "detail": detail })
}

fn model_json(model: &OllamaModel) -> Value {
    json!({
        "name": model.name,
        "size_bytes": model.size_bytes,
        "parameter_size": model.parameter_size,
        "quantization": model.quantization,
        "family": model.family,
        "modified_at": model.modified_at,
    })
}

async fn get_ollama(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let settings = app.workspace().settings();
    let probe = app.ollama();
    let mut candidates = candidate_addresses(settings.ollama.address.as_deref(), probe.env_host.as_deref());
    for extra in &probe.fallback_addresses {
        if let Ok(address) = nie_ollama::normalize_address(extra) {
            if !candidates.contains(&address) {
                candidates.push(address);
            }
        }
    }
    let timeouts = probe.timeouts;
    let discovery = tokio::task::spawn_blocking(move || discover(&candidates, &timeouts))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "the search for Ollama failed"))?;
    let attempts = |list: &[nie_ollama::Attempt]| -> Vec<Value> {
        list.iter()
            .map(|a| json!({ "address": a.address, "error": ollama_error_json(&a.error) }))
            .collect()
    };
    Ok(Json(match discovery {
        Discovery::Found { address, models, failed_before } => {
            let loopback = is_loopback(&address);
            let active = settings.ollama.model.clone();
            let installed = active.as_ref().map(|name| models.iter().any(|m| &m.name == name));
            let embedding = settings.ollama.embedding_model.clone();
            let embedding_installed = embedding
                .as_ref()
                .map(|name| models.iter().any(|m| &m.name == name));
            json!({
                "found": true,
                "address": address,
                "loopback": loopback,
                "privacy_warning": !loopback,
                "models": models.iter().map(model_json).collect::<Vec<_>>(),
                "active_model": active,
                "active_model_installed": installed,
                "embedding_model": embedding,
                "embedding_model_installed": embedding_installed,
                "attempts": attempts(&failed_before),
            })
        }
        Discovery::NotFound { attempts: tried } => json!({
            "found": false,
            "models": [],
            "active_model": settings.ollama.model,
            "active_model_installed": Value::Null,
            "embedding_model": settings.ollama.embedding_model,
            "embedding_model_installed": Value::Null,
            "attempts": attempts(&tried),
        }),
    }))
}

async fn get_folders(Query(query): Query<HashMap<String, String>>) -> Result<Json<Value>, ApiError> {
    let path = query.get("path").cloned();
    let listing = tokio::task::spawn_blocking(move || list_folders(path.as_deref()))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "listing the folder failed"))??;
    Ok(Json(listing))
}

// ---- handlers: the job -----------------------------------------------------------------

fn job_response(app: &AppState) -> Json<Value> {
    Json(json!({ "job": job_json(&app.workspace().status()) }))
}

async fn job_start(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    app.workspace().start_job()?;
    Ok(job_response(&app))
}

async fn job_pause(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    app.workspace().pause()?;
    Ok(job_response(&app))
}

async fn job_resume(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    app.workspace().resume()?;
    Ok(job_response(&app))
}

async fn job_stop(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    app.workspace().stop()?;
    Ok(job_response(&app))
}

fn preview_json(preview: &ScanPreview) -> Value {
    json!({
        "files_seen": preview.files_seen,
        "created": preview.created,
        "changed": preview.changed,
        "reactivated": preview.reactivated,
        "moved": preview.moved,
        "unchanged": preview.unchanged,
        "absent": preview.absent,
        "unreadable": preview.unreadable,
        "hypotheses": preview.hypotheses,
        "items": preview.items.iter().map(|item| json!({
            "kind": item.kind.as_str(),
            "path": item.path,
            "old_path": item.old_path,
            "size_bytes": item.size_bytes,
            "previous_size_bytes": item.previous_size_bytes,
        })).collect::<Vec<_>>(),
        "truncated": preview.truncated,
        "issues": preview.issues,
    })
}

/// `POST /api/scan/preview` — what an ingest would do, without doing
/// it (DEC-026): the same scan and identity matching, classified per
/// path, writing nothing. Refused while a job runs (`locked`), with
/// no vault chosen (`no_vault`), and when the vault folder has
/// disappeared (`vault_missing`, so the page can ask the
/// moved-vault question). Runs on a blocking thread: scanning a
/// large vault reads every file.
async fn post_scan_preview(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let workspace = app.workspace().clone();
    let preview = tokio::task::spawn_blocking(move || workspace.preview_scan())
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the scan preview failed",
            )
        })??;
    Ok(Json(json!({ "preview": preview_json(&preview) })))
}

// ---- handlers: search ------------------------------------------------------------------

fn model_error_json(error: &Option<SemanticModelError>) -> Value {
    match error {
        None => Value::Null,
        Some(error) => json!({ "code": error.code, "message": error.message }),
    }
}

fn semantic_status_json(status: &SemanticStatus) -> Value {
    json!({
        "model": status.model,
        "dimension": status.dimension,
        "indexed_chunks": status.indexed_chunks,
        "stale_chunks": status.stale_chunks,
        "missing_chunks": status.missing_chunks,
        "documents": status.documents,
        "truncated_documents": status.truncated_documents,
    })
}

fn search_json(outcome: &SearchOutcome) -> Value {
    let results = &outcome.results;
    json!({
        "mode": outcome.mode.as_str(),
        "query_terms": results.query_terms,
        "documents_searched": results.documents_searched,
        "semantic_status": outcome.semantic_status.as_ref().map(semantic_status_json),
        "model_error": model_error_json(&outcome.model_error),
        "hits": results.hits.iter().map(|hit| json!({
            "document_id": hit.document_id.as_uuid().to_string(),
            "revision_id": hit.revision_id.as_uuid().to_string(),
            "path": hit.path,
            "title": hit.title,
            "score": hit.score,
            "lexical_score": hit.lexical_score,
            "heading_boost": hit.heading_boost,
            "semantic_score": hit.semantic_score,
            "match_count": hit.match_count,
            "matches": hit.matches.iter().map(|m| json!({
                "term": m.term,
                "fragment": m.fragment,
                "context": m.context,
                "fragment_start": m.fragment_start,
                "fragment_end": m.fragment_end,
                "decoded_ranges": m.decoded_ranges.iter()
                    .map(|range| json!({ "start": range.start, "end": range.end }))
                    .collect::<Vec<_>>(),
                "raw_ranges": m.raw_ranges.iter()
                    .map(|range| json!({ "start": range.start, "end": range.end }))
                    .collect::<Vec<_>>(),
                "fidelity": match m.fidelity {
                    nie_app::SearchFidelity::Exact => "exact",
                    nie_app::SearchFidelity::Collapsed => "collapsed",
                    nie_app::SearchFidelity::Synthetic => "synthetic",
                },
                "in_heading": m.in_heading,
                "in_member_block": m.in_member_block,
            })).collect::<Vec<_>>(),
            "stories": hit.stories.iter().map(|story| json!({
                "story_id": story.story_id.as_uuid().to_string(),
                "label": story.label,
                "role": story.role.as_str(),
                "via_block": story.via_block,
            })).collect::<Vec<_>>(),
            "entities": hit.entities.iter().map(|entity| json!({
                "entity_id": entity.entity_id.as_uuid().to_string(),
                "label": entity.label,
                "kind": entity.kind.as_str(),
                "mention_count": entity.mention_count,
            })).collect::<Vec<_>>(),
            "motifs": hit.motifs.iter().map(|motif| json!({
                "motif_id": motif.motif_id.as_uuid().to_string(),
                "label": motif.label,
                "occurrence_count": motif.occurrence_count,
            })).collect::<Vec<_>>(),
            "relations": hit.relations.iter().map(|relation| json!({
                "relation_id": relation.relation_id.as_uuid().to_string(),
                "subject": relation.subject,
                "predicate": relation.predicate,
                "object": relation.object,
                "evidence_count": relation.evidence_count,
            })).collect::<Vec<_>>(),
            "pending_review": hit.pending_review,
        })).collect::<Vec<_>>(),
    })
}

/// `GET /api/search?q=...` — read-only, so it answers while a job runs too (DEC-017):
/// it sees the store as of the last finished ingest. A missing `q` is a bad request;
/// an empty one is an empty answer. `story=<id>` restricts to that story's current
/// members (merge partners included) and `role=<registered role>` to that role
/// (DEC-021); an unknown story is 404 `unknown_story`, a malformed id or an
/// unregistered role is 400 `invalid` with the field named.
/// `entity=<id>` and `motif=<id>` restrict to documents where that
/// accepted entity is mentioned / that accepted motif occurs in the
/// active revision (DEC-027); unknown ids are 404 `unknown_entity` /
/// `unknown_motif`. `source=<folder>` restricts to a top-level folder
/// of the vault (`.` is its root), `relation=<predicate>` to
/// documents where an accepted relation with that exact predicate is
/// evidenced in the active revision, `modified_from`/`modified_to`
/// (Unix ms instants) to the source file's last-modified time, and
/// `review=pending|none` to documents a judgement is still owed on
/// or not (DEC-031); an unknown source or relation type is 404
/// `unknown_source` / `unknown_relation_type`, a malformed instant,
/// an inverted range or an unregistered review value is 400
/// `invalid` with the field named. All filters combine (AND) and
/// apply before the cap in every mode; hits are annotated with the
/// accepted entities, motifs and relations present and whether
/// review is owed, filtered or not.
/// `mode=lexical|semantic|hybrid` picks the ranking (DEC-025; lexical
/// is the default, an unregistered mode is 400 `invalid`). Semantic
/// and hybrid answers carry the index status; a hybrid answer whose
/// embedding model failed is lexical with `model_error` saying why,
/// and a semantic search in that state is refused with the stable
/// code (409 `no_model`, otherwise 502). An empty semantic index is
/// an empty answer with its status, never fake results.
async fn get_search(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let Some(text) = query.get("q").cloned() else {
        return Err(ApiError::bad_request("`q` is missing"));
    };
    let story = match query.get("story") {
        None => None,
        Some(raw) => Some(nie_app::StoryId::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not a story id"),
            field: Some("story"),
        })?),
    };
    let role = match query.get("role") {
        None => None,
        Some(raw) => Some(nie_app::MembershipRole::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not a registered membership role"),
            field: Some("role"),
        })?),
    };
    let entity = match query.get("entity") {
        None => None,
        Some(raw) => Some(nie_app::EntityId::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not an entity id"),
            field: Some("entity"),
        })?),
    };
    let motif = match query.get("motif") {
        None => None,
        Some(raw) => Some(nie_app::MotifId::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not a motif id"),
            field: Some("motif"),
        })?),
    };
    let instant = |field: &'static str| -> Result<Option<i64>, ApiError> {
        match query.get(field) {
            None => Ok(None),
            Some(raw) => raw.parse::<i64>().map(Some).map_err(|_| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{raw}` is not a Unix-ms instant"),
                field: Some(field),
            }),
        }
    };
    let modified_from_ms = instant("modified_from")?;
    let modified_to_ms = instant("modified_to")?;
    if let (Some(from), Some(to)) = (modified_from_ms, modified_to_ms) {
        if from > to {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: "the modified-from instant is after the modified-to instant".to_string(),
                field: Some("modified_from"),
            });
        }
    }
    let review = match query.get("review") {
        None => None,
        Some(raw) => Some(nie_app::ReviewFilter::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not a review state"),
            field: Some("review"),
        })?),
    };
    let mode = match query.get("mode") {
        None => SearchMode::Lexical,
        Some(raw) => SearchMode::parse(raw).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{raw}` is not a search mode"),
            field: Some("mode"),
        })?,
    };
    let filters = nie_app::SearchFilters {
        story,
        role,
        entity,
        motif,
        source: query.get("source").cloned(),
        relation_type: query.get("relation").cloned(),
        modified_from_ms,
        modified_to_ms,
        review,
    };
    let workspace = app.workspace().clone();
    let outcome = tokio::task::spawn_blocking(move || {
        workspace.search_mode_filtered(&text, mode, &filters)
    })
            .await
            .map_err(|_| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "the search failed",
                )
            })??;
    Ok(Json(search_json(&outcome)))
}

/// `GET /api/search/filters` — the source and relation-type values
/// the search dropdowns offer (DEC-031): top-level folders present
/// among the active vault's live documents (`.` for its root) and
/// predicates of accepted relations. No vault is 409 `no_vault`.
async fn get_search_filters(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let values = app.workspace().search_filter_values()?;
    Ok(Json(json!({
        "sources": values.sources,
        "relation_types": values.relation_types,
        "relation_type_groups": values.relation_type_groups.iter().map(|group| json!({
            "predicate": group.predicate,
            "merged_with": group.merged_with,
        })).collect::<Vec<_>>(),
    })))
}

/// `GET /api/search/index` — the semantic index status for the chosen
/// embedding model (DEC-025): indexed, stale and missing chunk
/// counts, so the page can say plainly whether semantic search is
/// set up. Read-only.
async fn get_semantic_index(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let workspace = app.workspace().clone();
    let status = tokio::task::spawn_blocking(move || workspace.semantic_status())
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the semantic index status failed",
            )
        })??;
    Ok(Json(
        json!({ "semantic_index": semantic_status_json(&status) }),
    ))
}

/// `POST /api/search/index` — build or refresh the embedding index
/// (DEC-025), explicitly and only when asked. Runs on a blocking
/// thread; a model failure is part of the answer (`model_error`),
/// not an HTTP error, with the counts of what was stored either way.
async fn post_semantic_index(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let workspace = app.workspace().clone();
    let report = tokio::task::spawn_blocking(move || workspace.index_embeddings())
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the semantic indexing failed",
            )
        })??;
    Ok(Json(json!({
        "semantic_indexing": {
            "documents_scanned": report.documents_scanned,
            "truncated_documents": report.truncated_documents,
            "chunks_considered": report.chunks_considered,
            "chunks_indexed": report.chunks_indexed,
            "chunks_skipped": report.chunks_skipped,
            "chunks_truncated": report.chunks_truncated,
            "model": report.model,
            "dimension": report.dimension,
            "model_error": model_error_json(&report.model_error),
        },
    })))
}

// ---- handlers: stories (DEC-018) -------------------------------------------------------
//
// Creating a story or a membership is a human judgement. The API records who
// decided: `decided_by` when the caller names them, otherwise "author" — this
// is a single-user local program, and the page is the author's own hand. An
// explicitly empty `decided_by` is invalid, never silently replaced.

fn judgement_from(map: &Map<String, Value>) -> Result<nie_app::HumanJudgement, ApiError> {
    let decided_by = match map.get("decided_by") {
        None | Some(Value::Null) => "author".to_string(),
        Some(Value::String(name)) => name.clone(),
        Some(_) => return Err(ApiError::bad_request("`decided_by` must be text")),
    };
    let reason = match map.get("reason") {
        None => None,
        Some(_) => text_or_null(map, "reason")?,
    };
    nie_app::HumanJudgement::new(decided_by, reason).map_err(|error| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: error.to_string(),
        field: Some("decided_by"),
    })
}

fn membership_json(membership: &nie_app::StoryMembership) -> Value {
    let (document_id, block_id) = match membership.target() {
        nie_app::MembershipTarget::Document(document) => {
            (json!(document.as_uuid().to_string()), Value::Null)
        }
        nie_app::MembershipTarget::Block(block) => (Value::Null, json!(block.as_stored())),
    };
    json!({
        "id": membership.id().as_uuid().to_string(),
        "story_id": membership.story_id().as_uuid().to_string(),
        "document_id": document_id,
        "block_id": block_id,
        "role": membership.role().as_str(),
        "superseded": membership.is_superseded(),
    })
}

fn story_json(view: &nie_app::StoryView) -> Value {
    json!({
        "id": view.story.id().as_uuid().to_string(),
        "label": view.story.label(),
        "description": view.story.description(),
        "memberships": view.memberships.iter().map(membership_json).collect::<Vec<_>>(),
        "merged_with": view.merged_with.iter()
            .map(|id| id.as_uuid().to_string())
            .collect::<Vec<_>>(),
    })
}

async fn get_stories(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let stories = app.workspace().stories()?;
    Ok(Json(json!({
        "stories": stories.iter().map(story_json).collect::<Vec<_>>(),
    })))
}

async fn post_story(
    State(app): State<AppState>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let map = object(body)?;
    let label = match map.get("label") {
        Some(Value::String(label)) => label.clone(),
        Some(_) => return Err(ApiError::bad_request("`label` must be text")),
        None => return Err(ApiError::bad_request("`label` is missing")),
    };
    let description = match map.get("description") {
        None => None,
        Some(_) => text_or_null(&map, "description")?,
    };
    let judgement = judgement_from(&map)?;
    let story = app
        .workspace()
        .create_story(&label, description, &judgement)
        .map_err(|error| match error {
            // An empty label is the caller's invalid value, with its field named.
            WorkspaceError::App(nie_app::AppError::Story(_)) => ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: error.to_string(),
                field: Some("label"),
            },
            other => other.into(),
        })?;
    Ok(Json(json!({
        "story": {
            "id": story.id().as_uuid().to_string(),
            "label": story.label(),
            "description": story.description(),
            "memberships": [],
            "merged_with": [],
        },
    })))
}

async fn post_membership(
    State(app): State<AppState>,
    axum::extract::Path(story_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let story = nie_app::StoryId::parse(&story_id).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{story_id}` is not a story id"),
        field: Some("story_id"),
    })?;
    let map = object(body)?;
    let role = match map.get("role") {
        Some(Value::String(role)) => {
            nie_app::MembershipRole::parse(role).ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{role}` is not a registered membership role"),
                field: Some("role"),
            })?
        }
        Some(_) => return Err(ApiError::bad_request("`role` must be text")),
        None => return Err(ApiError::bad_request("`role` is missing")),
    };
    let target = match (map.get("document_id"), map.get("block_id")) {
        (Some(Value::String(document)), None | Some(Value::Null)) => {
            nie_app::MembershipTarget::Document(
                nie_app::DocumentId::parse(document).ok_or_else(|| ApiError {
                    status: StatusCode::BAD_REQUEST,
                    code: "invalid",
                    message: format!("`{document}` is not a document id"),
                    field: Some("document_id"),
                })?,
            )
        }
        (None | Some(Value::Null), Some(Value::Number(block))) => {
            let number = block
                .as_i64()
                .ok_or_else(|| ApiError::bad_request("`block_id` must be a whole number"))?;
            nie_app::MembershipTarget::Block(nie_app::BlockId::from_stored(number).ok_or_else(
                || ApiError {
                    status: StatusCode::BAD_REQUEST,
                    code: "invalid",
                    message: format!("{number} is not a block id"),
                    field: Some("block_id"),
                },
            )?)
        }
        _ => {
            return Err(ApiError::bad_request(
                "exactly one of `document_id` and `block_id` is required",
            ))
        }
    };
    let judgement = judgement_from(&map)?;
    let membership = app
        .workspace()
        .add_membership(story, target, role, &judgement)?;
    Ok(Json(json!({ "membership": membership_json(&membership) })))
}

// ---- handlers: story detail, merge/split, membership edits (DEC-028) ------------------
//
// The page's story workflow. Every write is a recorded judgement through
// the workspace lock (refused while a job or model run is busy); reads
// answer any time. Nothing is deleted: removal, role change, unmerge and
// split all supersede, and the detail view shows the history.

fn story_id_from(text: &str) -> Result<nie_app::StoryId, ApiError> {
    nie_app::StoryId::parse(text).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{text}` is not a story id"),
        field: Some("story_id"),
    })
}

fn membership_id_from(text: &str) -> Result<nie_app::MembershipId, ApiError> {
    nie_app::MembershipId::parse(text).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{text}` is not a membership id"),
        field: Some("membership_id"),
    })
}

fn role_from(map: &Map<String, Value>) -> Result<nie_app::MembershipRole, ApiError> {
    match map.get("role") {
        Some(Value::String(role)) => nie_app::MembershipRole::parse(role).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{role}` is not a registered membership role"),
            field: Some("role"),
        }),
        Some(_) => Err(ApiError::bad_request("`role` must be text")),
        None => Err(ApiError::bad_request("`role` is missing")),
    }
}

fn link_json(link: &nie_app::StoryLink) -> Value {
    json!({
        "id": link.id().as_uuid().to_string(),
        "story_a": link.story_a().as_uuid().to_string(),
        "story_b": link.story_b().as_uuid().to_string(),
        "kind": link.kind().as_str(),
        "superseded": link.is_superseded(),
    })
}

async fn get_story_detail(
    State(app): State<AppState>,
    axum::extract::Path(story_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let story = story_id_from(&story_id)?;
    let detail = app
        .workspace()
        .story_detail(story)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_story", "unknown story"))?;
    Ok(Json(json!({
        "story": {
            "id": detail.story.id().as_uuid().to_string(),
            "label": detail.story.label(),
            "description": detail.story.description(),
            "memberships": detail.memberships.iter().map(|found| {
                let mut value = membership_json(&found.membership);
                value["document_path"] = json!(found.document_path);
                value["document_state"] = json!(found.document_state.map(|state| match state {
                    nie_app::DocumentLifecycle::Live => "live",
                    nie_app::DocumentLifecycle::Tombstoned => "tombstoned",
                }));
                value
            }).collect::<Vec<_>>(),
            "links": detail.links.iter().map(|found| {
                let mut value = link_json(&found.link);
                value["other_story_id"] = json!(found.other_story_id.as_uuid().to_string());
                value["other_label"] = json!(found.other_label);
                value
            }).collect::<Vec<_>>(),
            "judgements": detail.judgements.iter().map(|judgement| json!({
                "id": judgement.id().as_uuid().to_string(),
                "kind": judgement.kind().as_str(),
                "decided_by": judgement.decided_by(),
                "reason": judgement.reason(),
                "created_at_ms": judgement.created_at_ms(),
            })).collect::<Vec<_>>(),
        },
    })))
}

async fn get_documents(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let (documents, truncated) = app.workspace().document_choices(500)?;
    Ok(Json(json!({
        "documents": documents.iter().map(|document| json!({
            "document_id": document.document_id.as_uuid().to_string(),
            "path": document.path,
        })).collect::<Vec<_>>(),
        "truncated": truncated,
    })))
}

/// A document's top-level blocks for the block picker (DEC-030):
/// read-only, capped at 500 with truncation reported, each preview
/// the block's exact source text (capped, and the cap reported).
async fn get_document_blocks(
    State(app): State<AppState>,
    axum::extract::Path(document_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let document = nie_app::DocumentId::parse(&document_id).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{document_id}` is not a document id"),
        field: Some("document_id"),
    })?;
    let (blocks, truncated) = app
        .workspace()
        .document_block_choices(document, 500)?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "unknown_document",
                "unknown document",
            )
        })?;
    Ok(Json(json!({
        "blocks": blocks.iter().map(|block| json!({
            "block_id": block.block_id.as_stored(),
            "kind": block.kind,
            "heading": block.heading,
            "preview": block.preview,
            "preview_truncated": block.preview_truncated,
            "raw_start": block.raw_start,
            "raw_end": block.raw_end,
        })).collect::<Vec<_>>(),
        "truncated": truncated,
    })))
}

async fn post_story_merge(
    State(app): State<AppState>,
    axum::extract::Path(story_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let story = story_id_from(&story_id)?;
    let map = object(body)?;
    let other = match map.get("other_story_id") {
        Some(Value::String(text)) => nie_app::StoryId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a story id"),
            field: Some("other_story_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`other_story_id` must be text")),
        None => return Err(ApiError::bad_request("`other_story_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let link = app.workspace().merge_stories(story, other, &judgement)?;
    Ok(Json(json!({ "link": link_json(&link) })))
}

async fn post_story_unmerge(
    State(app): State<AppState>,
    axum::extract::Path(story_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _story = story_id_from(&story_id)?;
    let map = object(body)?;
    let link = match map.get("link_id") {
        Some(Value::String(text)) => nie_app::StoryLinkId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a story link id"),
            field: Some("link_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`link_id` must be text")),
        None => return Err(ApiError::bad_request("`link_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    app.workspace().unmerge(link, &judgement)?;
    Ok(Json(json!({ "unmerged": link.as_uuid().to_string() })))
}

async fn post_story_split(
    State(app): State<AppState>,
    axum::extract::Path(story_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let story = story_id_from(&story_id)?;
    let map = object(body)?;
    let label = match map.get("label") {
        Some(Value::String(label)) => label.clone(),
        Some(_) => return Err(ApiError::bad_request("`label` must be text")),
        None => return Err(ApiError::bad_request("`label` is missing")),
    };
    let moved = match map.get("membership_ids") {
        Some(Value::Array(items)) => {
            let mut moved = Vec::new();
            for item in items {
                let Some(text) = item.as_str() else {
                    return Err(ApiError::bad_request("`membership_ids` must be text ids"));
                };
                moved.push(membership_id_from(text)?);
            }
            moved
        }
        Some(_) => return Err(ApiError::bad_request("`membership_ids` must be a list")),
        None => return Err(ApiError::bad_request("`membership_ids` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let (branch, link) = app
        .workspace()
        .split_story(story, &label, &moved, &judgement)
        .map_err(|error| match error {
            WorkspaceError::App(nie_app::AppError::Story(_)) => ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: error.to_string(),
                field: Some("label"),
            },
            other => other.into(),
        })?;
    Ok(Json(json!({
        "story": {
            "id": branch.id().as_uuid().to_string(),
            "label": branch.label(),
            "description": branch.description(),
        },
        "link": link_json(&link),
    })))
}

async fn post_membership_remove(
    State(app): State<AppState>,
    axum::extract::Path((story_id, membership_id)): axum::extract::Path<(String, String)>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _story = story_id_from(&story_id)?;
    let membership = membership_id_from(&membership_id)?;
    let map = object(body)?;
    let judgement = judgement_from(&map)?;
    app.workspace().remove_membership(membership, &judgement)?;
    Ok(Json(json!({ "removed": membership.as_uuid().to_string() })))
}

async fn post_membership_role(
    State(app): State<AppState>,
    axum::extract::Path((story_id, membership_id)): axum::extract::Path<(String, String)>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _story = story_id_from(&story_id)?;
    let membership = membership_id_from(&membership_id)?;
    let map = object(body)?;
    let role = role_from(&map)?;
    let judgement = judgement_from(&map)?;
    let changed = app
        .workspace()
        .change_membership_role(membership, role, &judgement)?;
    Ok(Json(json!({ "membership": membership_json(&changed) })))
}

// ---- handlers: continuity hypotheses (DEC-019) -----------------------------------------
//
// Identity matching proposes; only a recorded human judgement decides.
// Accepting links the two document ids without merging them, rejecting is
// remembered so the hypothesis does not resurface (I8, I10). The judgement
// convention is the story one: `decided_by` when named, otherwise "author";
// an explicitly empty name is invalid. Writes are locked while a job runs;
// listing answers any time.

fn hypothesis_document_json(document: &nie_app::HypothesisDocument) -> Value {
    json!({
        "document_id": document.document_id.as_uuid().to_string(),
        "path": document.path.as_str(),
        "state": match document.lifecycle {
            nie_app::DocumentLifecycle::Live => "live",
            nie_app::DocumentLifecycle::Tombstoned => "tombstoned",
        },
    })
}

fn hypothesis_json(record: &nie_app::HypothesisRecord) -> Value {
    let basis: Vec<Value> = record
        .hypothesis
        .basis()
        .iter()
        .map(|basis| match basis {
            nie_app::ContinuityBasis::PathMatch => json!({ "kind": "path" }),
            nie_app::ContinuityBasis::HashMatchRevision(revision) => {
                json!({ "kind": "hash", "revision_id": revision.as_uuid().to_string() })
            }
            nie_app::ContinuityBasis::PartialContentSimilarity(score) => {
                json!({ "kind": "similarity", "score_permille": score })
            }
        })
        .collect();
    json!({
        "id": record.id.as_stored(),
        "kind": record.hypothesis.kind().as_str(),
        "rank": record.hypothesis.rank().as_str(),
        "rule": record.hypothesis.rule(),
        "review_state": record.hypothesis.review_state().as_str(),
        "basis": basis,
        "from": hypothesis_document_json(&record.from),
        "to": hypothesis_document_json(&record.to),
        "created_at_ms": record.created_at_ms,
        "judgements": record.judgements.iter().map(|judgement| json!({
            "id": judgement.id().as_uuid().to_string(),
            "decision": judgement.decision().as_str(),
            "decided_by": judgement.decided_by(),
            "reason": judgement.reason(),
            "supersedes": judgement.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": judgement.created_at_ms(),
        })).collect::<Vec<_>>(),
    })
}

async fn get_hypotheses(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    // Pending by default: the review queue. `state=all` lists every state.
    let state = match query.get("state").map(String::as_str) {
        None | Some("unreviewed") => Some(nie_app::ReviewState::Unreviewed),
        Some("all") => None,
        Some(text) => Some(nie_app::ReviewState::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a review state"),
            field: Some("state"),
        })?),
    };
    let hypotheses = app.workspace().hypotheses(state)?;
    Ok(Json(json!({
        "hypotheses": hypotheses.iter().map(hypothesis_json).collect::<Vec<_>>(),
    })))
}

fn hypothesis_id_from(text: &str) -> Result<nie_app::HypothesisId, ApiError> {
    text.parse::<i64>()
        .ok()
        .and_then(nie_app::HypothesisId::from_stored)
        .ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a hypothesis id"),
            field: Some("hypothesis_id"),
        })
}

async fn judge_hypothesis(
    app: AppState,
    hypothesis_id: String,
    body: Result<Json<Value>, JsonRejection>,
    accept: bool,
) -> Result<Json<Value>, ApiError> {
    let hypothesis = hypothesis_id_from(&hypothesis_id)?;
    // An empty body is a judgement by "author" with no reason, like stories.
    let map = match body {
        Ok(Json(Value::Object(map))) => map,
        Ok(Json(Value::Null)) => Map::new(),
        other => object(other)?,
    };
    let judgement = judgement_from(&map)?;
    let workspace = app.workspace();
    let record = if accept {
        workspace.accept_hypothesis(hypothesis, &judgement)?
    } else {
        workspace.reject_hypothesis(hypothesis, &judgement)?
    };
    Ok(Json(json!({
        "judgement": {
            "id": record.id().as_uuid().to_string(),
            "hypothesis_id": record.hypothesis_id().as_stored(),
            "decision": record.decision().as_str(),
            "decided_by": record.decided_by(),
            "reason": record.reason(),
            "supersedes": record.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": record.created_at_ms(),
        },
    })))
}

async fn post_hypothesis_accept(
    State(app): State<AppState>,
    axum::extract::Path(hypothesis_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    judge_hypothesis(app, hypothesis_id, body, true).await
}

async fn post_hypothesis_reject(
    State(app): State<AppState>,
    axum::extract::Path(hypothesis_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    judge_hypothesis(app, hypothesis_id, body, false).await
}

// ---- handlers: story-membership candidates (DEC-022) -----------------------------------
//
// Deterministic signals propose; only a recorded human judgement accepts,
// with the role the author chooses, through the story judgement gate.
// Rejecting is remembered: the (story, document) pair does not resurface.
// Writes are locked while a job runs; listing answers any time.

fn membership_candidate_json(record: &nie_app::MembershipCandidateRecord) -> Value {
    let signals: Vec<Value> = record
        .signals
        .iter()
        .map(|signal| match signal {
            nie_app::MembershipCandidateSignal::MemberSimilarity {
                score_permille,
                member,
            } => json!({
                "kind": signal.as_str(),
                "score_permille": score_permille,
                "member_document_id": member.as_uuid().to_string(),
            }),
            other => json!({ "kind": other.as_str() }),
        })
        .collect();
    json!({
        "id": record.id.as_stored(),
        "story_id": record.story_id.as_uuid().to_string(),
        "story_label": record.story_label,
        "document_id": record.document_id.as_uuid().to_string(),
        "document_path": record.document_path.as_str(),
        "document_state": match record.document_lifecycle {
            nie_app::DocumentLifecycle::Live => "live",
            nie_app::DocumentLifecycle::Tombstoned => "tombstoned",
        },
        "signals": signals,
        "rule": record.rule,
        "review_state": record.review_state.as_str(),
        "created_at_ms": record.created_at_ms,
        "judgements": record.judgements.iter().map(|judgement| json!({
            "id": judgement.id().as_uuid().to_string(),
            "decision": judgement.decision().as_str(),
            "role": judgement.role().map(|role| role.as_str()),
            "membership_id": judgement.membership_id().map(|id| id.as_uuid().to_string()),
            "decided_by": judgement.decided_by(),
            "reason": judgement.reason(),
            "supersedes": judgement.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": judgement.created_at_ms(),
        })).collect::<Vec<_>>(),
    })
}

async fn get_membership_candidates(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    // Pending by default: the review queue. `state=all` lists every state.
    let state = match query.get("state").map(String::as_str) {
        None | Some("unreviewed") => Some(nie_app::ReviewState::Unreviewed),
        Some("all") => None,
        Some(text) => Some(nie_app::ReviewState::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a review state"),
            field: Some("state"),
        })?),
    };
    let candidates = app.workspace().membership_candidates(state)?;
    Ok(Json(json!({
        "candidates": candidates.iter().map(membership_candidate_json).collect::<Vec<_>>(),
    })))
}

fn membership_candidate_id_from(text: &str) -> Result<nie_app::MembershipCandidateId, ApiError> {
    text.parse::<i64>()
        .ok()
        .and_then(nie_app::MembershipCandidateId::from_stored)
        .ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a membership candidate id"),
            field: Some("candidate_id"),
        })
}

async fn post_membership_candidate_accept(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = membership_candidate_id_from(&candidate_id)?;
    let map = match body {
        Ok(Json(Value::Object(map))) => map,
        Ok(Json(Value::Null)) => Map::new(),
        other => object(other)?,
    };
    // The role is the author's choice at accept time; primary when the
    // caller does not choose, never an unregistered role.
    let role = match map.get("role") {
        None | Some(Value::Null) => nie_app::MembershipRole::Primary,
        Some(Value::String(role)) => {
            nie_app::MembershipRole::parse(role).ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{role}` is not a registered membership role"),
                field: Some("role"),
            })?
        }
        Some(_) => return Err(ApiError::bad_request("`role` must be text")),
    };
    let judgement = judgement_from(&map)?;
    let membership = app
        .workspace()
        .accept_membership_candidate(candidate, role, &judgement)?;
    Ok(Json(json!({ "membership": membership_json(&membership) })))
}

async fn post_membership_candidate_reject(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = membership_candidate_id_from(&candidate_id)?;
    let map = match body {
        Ok(Json(Value::Object(map))) => map,
        Ok(Json(Value::Null)) => Map::new(),
        other => object(other)?,
    };
    let judgement = judgement_from(&map)?;
    app.workspace()
        .reject_membership_candidate(candidate, &judgement)?;
    Ok(Json(json!({ "rejected": candidate.as_stored() })))
}

// ---- handlers: entity and relation candidates (DEC-023) --------------------------------
//
// Deterministic signals and the chosen model propose; only a recorded
// human judgement accepts. Extraction is explicit (never part of
// ingest), locked while a job runs, and reports a model failure in its
// answer with the deterministic candidates stored either way. Listing
// answers any time. The judgement convention is the story one.

fn mention_json(mention: &nie_app::MentionRecord) -> Value {
    json!({
        "id": mention.id,
        "document_id": mention.document_id.as_uuid().to_string(),
        "document_path": mention.document_path.as_str(),
        "revision_id": mention.revision_id.as_uuid().to_string(),
        "block_id": mention.block_id.map(|block| block.as_stored()),
        "raw_start": mention.raw_start,
        "raw_end": mention.raw_end,
        "surface_form": mention.surface_form,
        "evidence_text": mention.evidence_text,
        "source": mention.source.as_str(),
        "created_at_ms": mention.created_at_ms,
    })
}

fn entity_candidate_json(record: &nie_app::EntityCandidateRecord) -> Value {
    json!({
        "id": record.id.as_stored(),
        "name": record.name,
        "kind": record.kind.as_str(),
        "source": record.source.as_str(),
        "model_name": record.model_name,
        "review_state": record.review_state.as_str(),
        "entity_id": record.entity_id.map(|id| id.as_uuid().to_string()),
        "created_at_ms": record.created_at_ms,
        "mention_count": record.mentions.len(),
        "mentions": record.mentions.iter().map(mention_json).collect::<Vec<_>>(),
        "judgements": record.judgements.iter().map(|judgement| json!({
            "id": judgement.id().as_uuid().to_string(),
            "decision": judgement.decision().as_str(),
            "kind": judgement.kind().map(|kind| kind.as_str()),
            "entity_id": judgement.entity_id().map(|id| id.as_uuid().to_string()),
            "decided_by": judgement.decided_by(),
            "reason": judgement.reason(),
            "supersedes": judgement.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": judgement.created_at_ms(),
        })).collect::<Vec<_>>(),
    })
}

fn relation_candidate_json(record: &nie_app::RelationCandidateRecord) -> Value {
    json!({
        "id": record.id.as_stored(),
        "subject": record.subject_name,
        "predicate": record.predicate,
        "object": record.object_name,
        "source": record.source.as_str(),
        "model_name": record.model_name,
        "review_state": record.review_state.as_str(),
        "relation_id": record.relation_id.map(|id| id.as_uuid().to_string()),
        "created_at_ms": record.created_at_ms,
        "evidence_count": record.evidence.len(),
        "evidence": record.evidence.iter().map(mention_json).collect::<Vec<_>>(),
        "judgements": record.judgements.iter().map(|judgement| json!({
            "id": judgement.id().as_uuid().to_string(),
            "decision": judgement.decision().as_str(),
            "predicate": judgement.predicate(),
            "relation_id": judgement.relation_id().map(|id| id.as_uuid().to_string()),
            "decided_by": judgement.decided_by(),
            "reason": judgement.reason(),
            "supersedes": judgement.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": judgement.created_at_ms(),
        })).collect::<Vec<_>>(),
    })
}

fn review_state_from(
    query: &HashMap<String, String>,
) -> Result<Option<nie_app::ReviewState>, ApiError> {
    // Pending by default: the review queue. `state=all` lists every state.
    match query.get("state").map(String::as_str) {
        None | Some("unreviewed") => Ok(Some(nie_app::ReviewState::Unreviewed)),
        Some("all") => Ok(None),
        Some(text) => nie_app::ReviewState::parse(text)
            .map(Some)
            .ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{text}` is not a review state"),
                field: Some("state"),
            }),
    }
}

async fn get_entity_candidates(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let candidates = app
        .workspace()
        .entity_candidates(review_state_from(&query)?)?;
    Ok(Json(json!({
        "candidates": candidates.iter().map(entity_candidate_json).collect::<Vec<_>>(),
    })))
}

async fn get_relation_candidates(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let candidates = app
        .workspace()
        .relation_candidates(review_state_from(&query)?)?;
    Ok(Json(json!({
        "candidates": candidates.iter().map(relation_candidate_json).collect::<Vec<_>>(),
    })))
}

async fn get_entities(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let entities = app.workspace().entities()?;
    let links = app.workspace().entity_links(false)?;
    Ok(Json(json!({
        "entities": entities.iter().map(|record| json!({
            "id": record.entity.id().as_uuid().to_string(),
            "label": record.entity.label(),
            "kind": record.entity.kind().as_str(),
            "mention_count": record.mention_count,
            "merged_with": links.iter()
                .filter(|link| link.kind() == nie_app::EntityLinkKind::Merge)
                .filter_map(|link| {
                    if link.entity_a() == record.entity.id() {
                        Some(link.entity_b().as_uuid().to_string())
                    } else if link.entity_b() == record.entity.id() {
                        Some(link.entity_a().as_uuid().to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>(),
            "created_at_ms": record.created_at_ms,
        })).collect::<Vec<_>>(),
    })))
}

async fn get_relations(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let relations = app.workspace().relations()?;
    let links = app.workspace().relation_links(false)?;
    Ok(Json(json!({
        "relations": relations.iter().map(|record| json!({
            "id": record.relation.id().as_uuid().to_string(),
            "subject": record.relation.subject(),
            "predicate": record.relation.predicate(),
            "object": record.relation.object(),
            "evidence_count": record.evidence_count,
            "merged_with": links.iter()
                .filter(|link| link.kind() == nie_app::RelationLinkKind::Merge)
                .filter_map(|link| {
                    if link.relation_a() == record.relation.id() {
                        Some(link.relation_b().as_uuid().to_string())
                    } else if link.relation_b() == record.relation.id() {
                        Some(link.relation_a().as_uuid().to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>(),
            "created_at_ms": record.created_at_ms,
        })).collect::<Vec<_>>(),
    })))
}

/// `POST /api/entities/extract` — the author-triggered extraction
/// (DEC-023). Runs on a blocking thread; a model failure is part of the
/// answer (`model_error`), not an HTTP error, because the deterministic
/// candidates were stored either way.
async fn post_extract_entities(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let workspace = app.workspace().clone();
    let report = tokio::task::spawn_blocking(move || workspace.extract_entities())
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the extraction failed",
            )
        })??;
    Ok(Json(json!({
        "extraction": {
            "documents_scanned": report.documents_scanned,
            "truncated_documents": report.truncated_documents,
            "deterministic_proposals": report.deterministic_proposals,
            "model_proposals": report.model_proposals,
            "model_chunks": report.model_chunks,
            "discarded": report.discarded,
            "malformed_chunks": report.malformed_chunks,
            "entity_candidates_new": report.entity_candidates_new,
            "relation_candidates_new": report.relation_candidates_new,
            "motif_candidates_new": report.motif_candidates_new,
            "motif_occurrences_added": report.motif_occurrences_added,
            "motif_candidates_truncated": report.motif_candidates_truncated,
            "mentions_added": report.mentions_added,
            "suppressed": report.suppressed,
            "model": report.model,
            "model_error": report.model_error.map(|error| json!({
                "code": error.code,
                "message": error.message,
            })),
        },
    })))
}

fn entity_candidate_id_from(text: &str) -> Result<nie_app::EntityCandidateId, ApiError> {
    text.parse::<i64>()
        .ok()
        .and_then(nie_app::EntityCandidateId::from_stored)
        .ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not an entity candidate id"),
            field: Some("candidate_id"),
        })
}

fn relation_candidate_id_from(text: &str) -> Result<nie_app::RelationCandidateId, ApiError> {
    text.parse::<i64>()
        .ok()
        .and_then(nie_app::RelationCandidateId::from_stored)
        .ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a relation candidate id"),
            field: Some("candidate_id"),
        })
}

fn judgement_map(body: Result<Json<Value>, JsonRejection>) -> Result<Map<String, Value>, ApiError> {
    match body {
        Ok(Json(Value::Object(map))) => Ok(map),
        Ok(Json(Value::Null)) => Ok(Map::new()),
        other => object(other),
    }
}

async fn post_entity_candidate_accept(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = entity_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    // The kind is the author's choice at accept time; the proposed kind
    // when the caller does not choose, never an unregistered kind.
    let kind = match map.get("kind") {
        None | Some(Value::Null) => None,
        Some(Value::String(kind)) => {
            Some(nie_app::EntityKind::parse(kind).ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{kind}` is not a registered entity kind"),
                field: Some("kind"),
            })?)
        }
        Some(_) => return Err(ApiError::bad_request("`kind` must be text")),
    };
    let judgement = judgement_from(&map)?;
    let entity = app
        .workspace()
        .accept_entity_candidate(candidate, kind, &judgement)?;
    Ok(Json(json!({
        "entity": {
            "id": entity.id().as_uuid().to_string(),
            "label": entity.label(),
            "kind": entity.kind().as_str(),
        },
    })))
}

async fn post_entity_candidate_reject(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = entity_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    let judgement = judgement_from(&map)?;
    app.workspace()
        .reject_entity_candidate(candidate, &judgement)?;
    Ok(Json(json!({ "rejected": candidate.as_stored() })))
}

async fn post_relation_candidate_accept(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = relation_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    // The predicate label may be edited at accept time; the proposed
    // label when the caller does not edit, never an empty one.
    let predicate = match map.get("predicate") {
        None | Some(Value::Null) => None,
        Some(Value::String(predicate)) if !predicate.trim().is_empty() => Some(predicate.clone()),
        Some(Value::String(_)) => {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: "the predicate must not be empty".to_string(),
                field: Some("predicate"),
            })
        }
        Some(_) => return Err(ApiError::bad_request("`predicate` must be text")),
    };
    let judgement = judgement_from(&map)?;
    let relation = app
        .workspace()
        .accept_relation_candidate(candidate, predicate, &judgement)?;
    Ok(Json(json!({
        "relation": {
            "id": relation.id().as_uuid().to_string(),
            "subject": relation.subject(),
            "predicate": relation.predicate(),
            "object": relation.object(),
        },
    })))
}

async fn post_relation_candidate_reject(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = relation_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    let judgement = judgement_from(&map)?;
    app.workspace()
        .reject_relation_candidate(candidate, &judgement)?;
    Ok(Json(json!({ "rejected": candidate.as_stored() })))
}

// ---- handlers: motif candidates (DEC-024) -------------------------------------------
//
// Recurrence, frontmatter motif keys and the chosen model propose in
// the same extraction run; only a recorded human judgement accepts.
// Listing answers any time; the judgement convention is the story one.

fn motif_candidate_json(record: &nie_app::MotifCandidateRecord) -> Value {
    json!({
        "id": record.id.as_stored(),
        "label": record.label,
        "basis": {
            "recurrence": record.basis.recurrence.map(|basis| json!({
                "document_count": basis.document_count,
                "occurrence_total": basis.occurrence_total,
                "score_milli": basis.score_milli,
            })),
            "model_name": record.basis.model_name,
            "frontmatter": record.basis.frontmatter,
        },
        "document_count": record.document_count,
        "occurrence_total": record.occurrence_total,
        "review_state": record.review_state.as_str(),
        "motif_id": record.motif_id.map(|id| id.as_uuid().to_string()),
        "created_at_ms": record.created_at_ms,
        "occurrence_count": record.occurrences.len(),
        "occurrences": record.occurrences.iter().map(mention_json).collect::<Vec<_>>(),
        "judgements": record.judgements.iter().map(|judgement| json!({
            "id": judgement.id().as_uuid().to_string(),
            "decision": judgement.decision().as_str(),
            "label": judgement.label(),
            "motif_id": judgement.motif_id().map(|id| id.as_uuid().to_string()),
            "decided_by": judgement.decided_by(),
            "reason": judgement.reason(),
            "supersedes": judgement.supersedes().map(|id| id.as_uuid().to_string()),
            "created_at_ms": judgement.created_at_ms(),
        })).collect::<Vec<_>>(),
    })
}

async fn get_motif_candidates(
    State(app): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let candidates = app
        .workspace()
        .motif_candidates(review_state_from(&query)?)?;
    Ok(Json(json!({
        "candidates": candidates.iter().map(motif_candidate_json).collect::<Vec<_>>(),
    })))
}

async fn get_motifs(State(app): State<AppState>) -> Result<Json<Value>, ApiError> {
    let motifs = app.workspace().motifs()?;
    let links = app.workspace().motif_links(false)?;
    Ok(Json(json!({
        "motifs": motifs.iter().map(|record| json!({
            "id": record.motif.id().as_uuid().to_string(),
            "label": record.motif.label(),
            "occurrence_count": record.occurrence_count,
            "occurrence_total": record.occurrence_total,
            "document_count": record.document_count,
            "merged_with": links.iter()
                .filter(|link| link.kind() == nie_app::MotifLinkKind::Merge)
                .filter_map(|link| {
                    if link.motif_a() == record.motif.id() {
                        Some(link.motif_b().as_uuid().to_string())
                    } else if link.motif_b() == record.motif.id() {
                        Some(link.motif_a().as_uuid().to_string())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>(),
            "created_at_ms": record.created_at_ms,
        })).collect::<Vec<_>>(),
    })))
}

fn motif_candidate_id_from(text: &str) -> Result<nie_app::MotifCandidateId, ApiError> {
    text.parse::<i64>()
        .ok()
        .and_then(nie_app::MotifCandidateId::from_stored)
        .ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a motif candidate id"),
            field: Some("candidate_id"),
        })
}

async fn post_motif_candidate_accept(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = motif_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    // The label may be edited at accept time; the proposed label when
    // the caller does not edit, never an empty one.
    let label = match map.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(label)) if !label.trim().is_empty() => Some(label.clone()),
        Some(Value::String(_)) => {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: "the label must not be empty".to_string(),
                field: Some("label"),
            })
        }
        Some(_) => return Err(ApiError::bad_request("`label` must be text")),
    };
    let judgement = judgement_from(&map)?;
    let motif = app
        .workspace()
        .accept_motif_candidate(candidate, label, &judgement)?;
    Ok(Json(json!({
        "motif": {
            "id": motif.id().as_uuid().to_string(),
            "label": motif.label(),
        },
    })))
}

async fn post_motif_candidate_reject(
    State(app): State<AppState>,
    axum::extract::Path(candidate_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let candidate = motif_candidate_id_from(&candidate_id)?;
    let map = judgement_map(body)?;
    let judgement = judgement_from(&map)?;
    app.workspace()
        .reject_motif_candidate(candidate, &judgement)?;
    Ok(Json(json!({ "rejected": candidate.as_stored() })))
}

// ---- handlers: entity and motif merge/split (DEC-029) ----------------------------------
//
// Accepted records merge by a recorded judgement and search reads
// through the group; split moves selected mentions/occurrences onto
// a fresh accepted record. Nothing is deleted. The judgement
// convention is the story one; writes are locked while a job or
// model run is busy, reads answer any time.

fn entity_id_from(text: &str) -> Result<nie_app::EntityId, ApiError> {
    nie_app::EntityId::parse(text).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{text}` is not an entity id"),
        field: Some("entity_id"),
    })
}

fn motif_id_from(text: &str) -> Result<nie_app::MotifId, ApiError> {
    nie_app::MotifId::parse(text).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{text}` is not a motif id"),
        field: Some("motif_id"),
    })
}

fn entity_link_json(link: &nie_app::EntityLink) -> Value {
    json!({
        "id": link.id().as_uuid().to_string(),
        "entity_a": link.entity_a().as_uuid().to_string(),
        "entity_b": link.entity_b().as_uuid().to_string(),
        "kind": link.kind().as_str(),
        "superseded": link.is_superseded(),
    })
}

fn motif_link_json(link: &nie_app::MotifLink) -> Value {
    json!({
        "id": link.id().as_uuid().to_string(),
        "motif_a": link.motif_a().as_uuid().to_string(),
        "motif_b": link.motif_b().as_uuid().to_string(),
        "kind": link.kind().as_str(),
        "superseded": link.is_superseded(),
    })
}

async fn get_entity_detail(
    State(app): State<AppState>,
    axum::extract::Path(entity_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let entity = entity_id_from(&entity_id)?;
    let detail = app
        .workspace()
        .entity_detail(entity)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_entity", "unknown entity"))?;
    Ok(Json(json!({
        "entity": {
            "id": detail.entity.id().as_uuid().to_string(),
            "label": detail.entity.label(),
            "kind": detail.entity.kind().as_str(),
            "mention_count": detail.mention_count,
            "mentions": detail.mentions.iter().map(mention_json).collect::<Vec<_>>(),
            "links": detail.links.iter().map(|found| {
                let mut value = entity_link_json(&found.link);
                value["other_entity_id"] = json!(found.other_entity_id.as_uuid().to_string());
                value["other_label"] = json!(found.other_label);
                value["other_kind"] = json!(found.other_kind.as_str());
                value
            }).collect::<Vec<_>>(),
            "judgements": detail.judgements.iter().map(|judgement| json!({
                "id": judgement.id().as_uuid().to_string(),
                "kind": judgement.kind().as_str(),
                "decided_by": judgement.decided_by(),
                "reason": judgement.reason(),
                "created_at_ms": judgement.created_at_ms(),
            })).collect::<Vec<_>>(),
        },
    })))
}

async fn post_entity_merge(
    State(app): State<AppState>,
    axum::extract::Path(entity_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let entity = entity_id_from(&entity_id)?;
    let map = object(body)?;
    let other = match map.get("other_entity_id") {
        Some(Value::String(text)) => nie_app::EntityId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not an entity id"),
            field: Some("other_entity_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`other_entity_id` must be text")),
        None => return Err(ApiError::bad_request("`other_entity_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let link = app.workspace().merge_entities(entity, other, &judgement)?;
    Ok(Json(json!({ "link": entity_link_json(&link) })))
}

async fn post_entity_unmerge(
    State(app): State<AppState>,
    axum::extract::Path(entity_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _entity = entity_id_from(&entity_id)?;
    let map = object(body)?;
    let link = match map.get("link_id") {
        Some(Value::String(text)) => {
            nie_app::EntityLinkId::parse(text).ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{text}` is not an entity link id"),
                field: Some("link_id"),
            })?
        }
        Some(_) => return Err(ApiError::bad_request("`link_id` must be text")),
        None => return Err(ApiError::bad_request("`link_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    app.workspace().unmerge_entity(link, &judgement)?;
    Ok(Json(json!({ "unmerged": link.as_uuid().to_string() })))
}

async fn post_entity_split(
    State(app): State<AppState>,
    axum::extract::Path(entity_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let entity = entity_id_from(&entity_id)?;
    let map = object(body)?;
    let label = match map.get("label") {
        Some(Value::String(label)) if !label.trim().is_empty() => label.clone(),
        Some(Value::String(_)) => {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: "the label must not be empty".to_string(),
                field: Some("label"),
            })
        }
        Some(_) => return Err(ApiError::bad_request("`label` must be text")),
        None => return Err(ApiError::bad_request("`label` is missing")),
    };
    let kind = match map.get("kind") {
        Some(Value::String(kind)) => nie_app::EntityKind::parse(kind).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{kind}` is not a registered entity kind"),
            field: Some("kind"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`kind` must be text")),
        None => return Err(ApiError::bad_request("`kind` is missing")),
    };
    let moved = match map.get("mention_ids") {
        Some(Value::Array(items)) => {
            let mut moved = Vec::new();
            for item in items {
                let Some(id) = item.as_i64().and_then(nie_app::MentionId::from_stored) else {
                    return Err(ApiError {
                        status: StatusCode::BAD_REQUEST,
                        code: "invalid",
                        message: "`mention_ids` must be mention numbers".to_string(),
                        field: Some("mention_ids"),
                    });
                };
                moved.push(id);
            }
            moved
        }
        Some(_) => return Err(ApiError::bad_request("`mention_ids` must be a list")),
        None => return Err(ApiError::bad_request("`mention_ids` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let (branch, link) = app
        .workspace()
        .split_entity(entity, &label, kind, &moved, &judgement)?;
    Ok(Json(json!({
        "entity": {
            "id": branch.id().as_uuid().to_string(),
            "label": branch.label(),
            "kind": branch.kind().as_str(),
        },
        "link": entity_link_json(&link),
    })))
}

async fn get_motif_detail(
    State(app): State<AppState>,
    axum::extract::Path(motif_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let motif = motif_id_from(&motif_id)?;
    let detail = app
        .workspace()
        .motif_detail(motif)?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_motif", "unknown motif"))?;
    Ok(Json(json!({
        "motif": {
            "id": detail.motif.id().as_uuid().to_string(),
            "label": detail.motif.label(),
            "occurrence_count": detail.occurrence_count,
            "occurrence_total": detail.occurrence_total,
            "document_count": detail.document_count,
            "occurrences": detail.occurrences.iter().map(mention_json).collect::<Vec<_>>(),
            "links": detail.links.iter().map(|found| {
                let mut value = motif_link_json(&found.link);
                value["other_motif_id"] = json!(found.other_motif_id.as_uuid().to_string());
                value["other_label"] = json!(found.other_label);
                value
            }).collect::<Vec<_>>(),
            "judgements": detail.judgements.iter().map(|judgement| json!({
                "id": judgement.id().as_uuid().to_string(),
                "kind": judgement.kind().as_str(),
                "decided_by": judgement.decided_by(),
                "reason": judgement.reason(),
                "created_at_ms": judgement.created_at_ms(),
            })).collect::<Vec<_>>(),
        },
    })))
}

async fn post_motif_merge(
    State(app): State<AppState>,
    axum::extract::Path(motif_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let motif = motif_id_from(&motif_id)?;
    let map = object(body)?;
    let other = match map.get("other_motif_id") {
        Some(Value::String(text)) => nie_app::MotifId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a motif id"),
            field: Some("other_motif_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`other_motif_id` must be text")),
        None => return Err(ApiError::bad_request("`other_motif_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let link = app.workspace().merge_motifs(motif, other, &judgement)?;
    Ok(Json(json!({ "link": motif_link_json(&link) })))
}

async fn post_motif_unmerge(
    State(app): State<AppState>,
    axum::extract::Path(motif_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _motif = motif_id_from(&motif_id)?;
    let map = object(body)?;
    let link = match map.get("link_id") {
        Some(Value::String(text)) => nie_app::MotifLinkId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a motif link id"),
            field: Some("link_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`link_id` must be text")),
        None => return Err(ApiError::bad_request("`link_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    app.workspace().unmerge_motif(link, &judgement)?;
    Ok(Json(json!({ "unmerged": link.as_uuid().to_string() })))
}

async fn post_motif_split(
    State(app): State<AppState>,
    axum::extract::Path(motif_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let motif = motif_id_from(&motif_id)?;
    let map = object(body)?;
    let label = match map.get("label") {
        Some(Value::String(label)) if !label.trim().is_empty() => label.clone(),
        Some(Value::String(_)) => {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: "the label must not be empty".to_string(),
                field: Some("label"),
            })
        }
        Some(_) => return Err(ApiError::bad_request("`label` must be text")),
        None => return Err(ApiError::bad_request("`label` is missing")),
    };
    let moved = match map.get("occurrence_ids") {
        Some(Value::Array(items)) => {
            let mut moved = Vec::new();
            for item in items {
                let Some(id) = item.as_i64().and_then(nie_app::OccurrenceId::from_stored) else {
                    return Err(ApiError {
                        status: StatusCode::BAD_REQUEST,
                        code: "invalid",
                        message: "`occurrence_ids` must be occurrence numbers".to_string(),
                        field: Some("occurrence_ids"),
                    });
                };
                moved.push(id);
            }
            moved
        }
        Some(_) => return Err(ApiError::bad_request("`occurrence_ids` must be a list")),
        None => return Err(ApiError::bad_request("`occurrence_ids` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let (branch, link) = app
        .workspace()
        .split_motif(motif, &label, &moved, &judgement)?;
    Ok(Json(json!({
        "motif": {
            "id": branch.id().as_uuid().to_string(),
            "label": branch.label(),
        },
        "link": motif_link_json(&link),
    })))
}

// ---- handlers: relation merge/split (DEC-032) ------------------------------------------
//
// Accepted relations merge by a recorded judgement and the
// relation-type filter reads through the group; split moves
// selected evidence onto a fresh accepted relation. Nothing is
// deleted. The judgement convention is the story one; writes are
// locked while a job or model run is busy, reads answer any time.

fn relation_id_from(text: &str) -> Result<nie_app::RelationId, ApiError> {
    nie_app::RelationId::parse(text).ok_or_else(|| ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid",
        message: format!("`{text}` is not a relation id"),
        field: Some("relation_id"),
    })
}

fn relation_link_json(link: &nie_app::RelationLink) -> Value {
    json!({
        "id": link.id().as_uuid().to_string(),
        "relation_a": link.relation_a().as_uuid().to_string(),
        "relation_b": link.relation_b().as_uuid().to_string(),
        "kind": link.kind().as_str(),
        "superseded": link.is_superseded(),
    })
}

async fn get_relation_detail(
    State(app): State<AppState>,
    axum::extract::Path(relation_id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let relation = relation_id_from(&relation_id)?;
    let detail = app.workspace().relation_detail(relation)?.ok_or_else(|| {
        ApiError::new(StatusCode::NOT_FOUND, "unknown_relation", "unknown relation")
    })?;
    Ok(Json(json!({
        "relation": {
            "id": detail.relation.id().as_uuid().to_string(),
            "subject": detail.relation.subject(),
            "predicate": detail.relation.predicate(),
            "object": detail.relation.object(),
            "evidence_count": detail.evidence_count,
            "evidence": detail.evidence.iter().map(mention_json).collect::<Vec<_>>(),
            "subject_merged_with": detail.subject_merged_with,
            "object_merged_with": detail.object_merged_with,
            "links": detail.links.iter().map(|found| {
                let mut value = relation_link_json(&found.link);
                value["other_relation_id"] =
                    json!(found.other_relation_id.as_uuid().to_string());
                value["other_subject"] = json!(found.other_subject);
                value["other_predicate"] = json!(found.other_predicate);
                value["other_object"] = json!(found.other_object);
                value
            }).collect::<Vec<_>>(),
            "judgements": detail.judgements.iter().map(|judgement| json!({
                "id": judgement.id().as_uuid().to_string(),
                "kind": judgement.kind().as_str(),
                "decided_by": judgement.decided_by(),
                "reason": judgement.reason(),
                "created_at_ms": judgement.created_at_ms(),
            })).collect::<Vec<_>>(),
        },
    })))
}

async fn post_relation_merge(
    State(app): State<AppState>,
    axum::extract::Path(relation_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let relation = relation_id_from(&relation_id)?;
    let map = object(body)?;
    let other = match map.get("other_relation_id") {
        Some(Value::String(text)) => nie_app::RelationId::parse(text).ok_or_else(|| ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "invalid",
            message: format!("`{text}` is not a relation id"),
            field: Some("other_relation_id"),
        })?,
        Some(_) => return Err(ApiError::bad_request("`other_relation_id` must be text")),
        None => return Err(ApiError::bad_request("`other_relation_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let link = app.workspace().merge_relations(relation, other, &judgement)?;
    Ok(Json(json!({ "link": relation_link_json(&link) })))
}

async fn post_relation_unmerge(
    State(app): State<AppState>,
    axum::extract::Path(relation_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let _relation = relation_id_from(&relation_id)?;
    let map = object(body)?;
    let link = match map.get("link_id") {
        Some(Value::String(text)) => {
            nie_app::RelationLinkId::parse(text).ok_or_else(|| ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("`{text}` is not a relation link id"),
                field: Some("link_id"),
            })?
        }
        Some(_) => return Err(ApiError::bad_request("`link_id` must be text")),
        None => return Err(ApiError::bad_request("`link_id` is missing")),
    };
    let judgement = judgement_from(&map)?;
    app.workspace().unmerge_relation(link, &judgement)?;
    Ok(Json(json!({ "unmerged": link.as_uuid().to_string() })))
}

async fn post_relation_split(
    State(app): State<AppState>,
    axum::extract::Path(relation_id): axum::extract::Path<String>,
    body: Result<Json<Value>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let relation = relation_id_from(&relation_id)?;
    let map = object(body)?;
    let text_field = |field: &'static str| -> Result<String, ApiError> {
        match map.get(field) {
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
            Some(Value::String(_)) => Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "invalid",
                message: format!("the {field} must not be empty"),
                field: Some(field),
            }),
            Some(_) => Err(ApiError::bad_request(format!("`{field}` must be text"))),
            None => Err(ApiError::bad_request(format!("`{field}` is missing"))),
        }
    };
    let subject = text_field("subject")?;
    let predicate = text_field("predicate")?;
    let object_name = text_field("object")?;
    let moved = match map.get("evidence_ids") {
        Some(Value::Array(items)) => {
            let mut moved = Vec::new();
            for item in items {
                let Some(id) = item.as_i64().and_then(nie_app::RelationEvidenceId::from_stored)
                else {
                    return Err(ApiError {
                        status: StatusCode::BAD_REQUEST,
                        code: "invalid",
                        message: "`evidence_ids` must be evidence numbers".to_string(),
                        field: Some("evidence_ids"),
                    });
                };
                moved.push(id);
            }
            moved
        }
        Some(_) => return Err(ApiError::bad_request("`evidence_ids` must be a list")),
        None => return Err(ApiError::bad_request("`evidence_ids` is missing")),
    };
    let judgement = judgement_from(&map)?;
    let (branch, link) = app.workspace().split_relation(
        relation,
        &subject,
        &predicate,
        &object_name,
        &moved,
        &judgement,
    )?;
    Ok(Json(json!({
        "relation": {
            "id": branch.id().as_uuid().to_string(),
            "subject": branch.subject(),
            "predicate": branch.predicate(),
            "object": branch.object(),
        },
        "link": relation_link_json(&link),
    })))
}

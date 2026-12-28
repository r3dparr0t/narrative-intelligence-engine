//! Semantic retrieval end to end (DEC-025): author-triggered embedding
//! indexing of text-block chunks, cosine search with exact fragments,
//! story filtering, hybrid reciprocal-rank fusion, and clear status
//! when there is no model or no index. A fake Ollama answers `/api/embed`
//! with deterministic keyword vectors.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use nie_app::{AppConfig, HumanJudgement, SearchMode, Workspace, WorkspaceError};
use nie_domain::MembershipRole;
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    vault: PathBuf,
    ws: Workspace,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let vault = base.join("vault");
        fs::create_dir_all(&vault).unwrap();
        let ws = Workspace::open(AppConfig::new(base.join("data"))).unwrap();
        Self {
            _dir: dir,
            vault,
            ws,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.vault.join(rel), text).unwrap();
    }

    fn ingest(&self) {
        self.ws.switch_vault(&self.vault).unwrap();
        self.ws.start_job().unwrap();
        assert!(self.ws.jobs().wait_idle(Duration::from_secs(30)));
    }

    fn three_notes(&self) {
        self.write(
            "سایه.md",
            "# سایه\nسایهٔ خط‌خطی روی دیوار افتاد و اتاق تاریک شد.\n",
        );
        self.write("کتاب.md", "# کتاب\nاو کتاب را خواند و بست.\n");
        self.write("دریا.md", "دریا آرام بود و موج نمی‌زد.\n");
        self.ingest();
    }

    fn use_fake(&self, address: &str) {
        self.ws
            .change_ollama_address(Some(address.to_string()))
            .unwrap();
        self.ws
            .change_ollama_embedding_model(Some("fake-embed".to_string()))
            .unwrap();
    }
}

/// A fake Ollama: `/api/tags` lists the embedding model, `/api/embed`
/// answers deterministic keyword vectors. Returns the address and a
/// counter of embedded inputs, so a test can prove unchanged chunks
/// are not embedded again.
fn fake_ollama() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let embedded = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&embedded);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 8192];
            let mut body_len = None;
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buffer[..n]);
                        if body_len.is_none() {
                            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                                body_len = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                                    .map(|len| end + 4 + len);
                            }
                        }
                        if body_len.is_some_and(|total| request.len() >= total) {
                            break;
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let body = if text.starts_with("POST /api/embed") {
                let json_start = text.find("\r\n\r\n").map(|at| at + 4).unwrap_or(text.len());
                let value: serde_json::Value =
                    serde_json::from_str(&text[json_start..]).unwrap_or_default();
                let inputs = value["input"].as_array().cloned().unwrap_or_default();
                counter.fetch_add(inputs.len(), Ordering::SeqCst);
                let embeddings: Vec<Vec<f64>> = inputs
                    .iter()
                    .map(|input| {
                        let input = input.as_str().unwrap_or("");
                        if input.contains("سایه") {
                            vec![1.0, 0.0, 0.0]
                        } else if input.contains("کتاب") {
                            vec![0.0, 1.0, 0.0]
                        } else if input.contains("دریا") {
                            vec![0.0, 0.0, 1.0]
                        } else {
                            vec![0.2, 0.2, 0.2]
                        }
                    })
                    .collect();
                serde_json::json!({ "embeddings": embeddings }).to_string()
            } else {
                serde_json::json!({
                    "models": [{ "name": "fake-embed", "size": 1000 }]
                })
                .to_string()
            };
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.flush();
        }
    });
    (address, embedded)
}

fn dead_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    address
}

#[test]
fn indexing_then_semantic_search_finds_the_nearest_chunk_with_exact_fragment() {
    let fx = Fx::new();
    fx.three_notes();
    let (address, embedded) = fake_ollama();
    fx.use_fake(&address);

    let status = fx.ws.semantic_status().unwrap();
    assert_eq!(status.model.as_deref(), Some("fake-embed"));
    assert_eq!(status.indexed_chunks, 0);
    assert!(status.missing_chunks > 0, "{status:?}");

    let report = fx.ws.index_embeddings().unwrap();
    assert!(report.model_error.is_none(), "{report:?}");
    assert_eq!(report.dimension, Some(3));
    assert!(report.chunks_indexed > 0);
    assert_eq!(report.chunks_skipped, 0);
    assert_eq!(embedded.load(Ordering::SeqCst), report.chunks_indexed);

    let status = fx.ws.semantic_status().unwrap();
    assert_eq!(status.indexed_chunks, report.chunks_indexed);
    assert_eq!(status.missing_chunks, 0);
    assert_eq!(status.stale_chunks, 0);
    assert_eq!(status.dimension, Some(3));

    // A query about shadow/darkness finds the shadow note first, with
    // the exact source fragment and its cosine score.
    let outcome = fx
        .ws
        .search_mode("سایه‌ای در تاریکی", SearchMode::Semantic, None, None)
        .unwrap();
    assert_eq!(outcome.mode, SearchMode::Semantic);
    let hits = &outcome.results.hits;
    assert_eq!(hits[0].path, "سایه.md");
    assert!((hits[0].score - 1.0).abs() < 1e-9);
    assert_eq!(hits[0].semantic_score, Some(hits[0].score));
    assert!(hits[0]
        .matches
        .iter()
        .any(|m| m.fragment == "سایهٔ خط‌خطی روی دیوار افتاد و اتاق تاریک شد."));

    // Re-indexing unchanged chunks embeds nothing again.
    let before = embedded.load(Ordering::SeqCst);
    let report = fx.ws.index_embeddings().unwrap();
    assert_eq!(report.chunks_indexed, 0);
    assert_eq!(report.chunks_skipped, report.chunks_considered);
    assert_eq!(embedded.load(Ordering::SeqCst), before);
}

#[test]
fn a_changed_revision_stales_its_old_vectors_until_reindexed() {
    let fx = Fx::new();
    fx.three_notes();
    let (address, _) = fake_ollama();
    fx.use_fake(&address);
    fx.ws.index_embeddings().unwrap();

    // The shadow note is rewritten about the sea and re-ingested. Its
    // old vectors name the old revision, so they are ignored, counted
    // stale, and the new chunks are missing — nothing is deleted.
    fx.write("سایه.md", "# دریا\nدریا روی دیوار افتاد.\n");
    fx.ws.start_job().unwrap();
    assert!(fx.ws.jobs().wait_idle(Duration::from_secs(30)));
    let status = fx.ws.semantic_status().unwrap();
    assert!(status.missing_chunks > 0, "{status:?}");
    assert!(status.stale_chunks > 0, "{status:?}");
    let outcome = fx
        .ws
        .search_mode("سایه", SearchMode::Semantic, None, None)
        .unwrap();
    assert!(
        outcome.results.hits.iter().all(|hit| hit.path != "سایه.md"),
        "the stale shadow vector must not answer: {:?}",
        outcome.results.hits
    );

    fx.ws.index_embeddings().unwrap();
    let outcome = fx
        .ws
        .search_mode("دریا", SearchMode::Semantic, None, None)
        .unwrap();
    let hit = outcome
        .results
        .hits
        .iter()
        .find(|hit| hit.path == "سایه.md")
        .expect("the rewritten note is indexed under its new text");
    assert!(hit
        .matches
        .iter()
        .any(|m| m.fragment == "دریا روی دیوار افتاد."));
}

#[test]
fn changing_the_embedding_model_ignores_the_old_vectors() {
    let fx = Fx::new();
    fx.three_notes();
    let (address, _) = fake_ollama();
    fx.use_fake(&address);
    fx.ws.index_embeddings().unwrap();

    fx.ws
        .change_ollama_embedding_model(Some("other-embed".to_string()))
        .unwrap();
    let status = fx.ws.semantic_status().unwrap();
    assert_eq!(status.model.as_deref(), Some("other-embed"));
    assert_eq!(status.indexed_chunks, 0);
    assert!(status.missing_chunks > 0);
    assert!(status.stale_chunks > 0, "old-model rows are kept, ignored");
    let outcome = fx
        .ws
        .search_mode("سایه", SearchMode::Semantic, None, None)
        .unwrap();
    assert!(outcome.results.hits.is_empty());
    assert_eq!(
        outcome.semantic_status.map(|status| status.indexed_chunks),
        Some(0)
    );
}

#[test]
fn story_filter_and_annotation_apply_to_semantic_and_hybrid_hits() {
    let fx = Fx::new();
    fx.three_notes();
    let (address, _) = fake_ollama();
    fx.use_fake(&address);
    fx.ws.index_embeddings().unwrap();

    let judgement = HumanJudgement::new("منوچهر", None).unwrap();
    let story = fx.ws.create_story("کاتب", None, &judgement).unwrap();
    let lexical = fx.ws.search("کتاب").unwrap();
    let book = lexical.hits[0].document_id;
    fx.ws
        .add_membership(
            story.id(),
            nie_app::MembershipTarget::Document(book),
            MembershipRole::Primary,
            &judgement,
        )
        .unwrap();

    // Filtered to the story, the shadow note is not eligible even
    // though it is the nearest chunk.
    let outcome = fx
        .ws
        .search_mode("سایه", SearchMode::Semantic, Some(story.id()), None)
        .unwrap();
    assert!(
        outcome.results.hits.is_empty(),
        "{:?}",
        outcome.results.hits
    );

    // Unfiltered, the book hit is annotated with its membership.
    let outcome = fx
        .ws
        .search_mode("کتاب", SearchMode::Hybrid, None, None)
        .unwrap();
    assert_eq!(outcome.results.hits[0].path, "کتاب.md");
    assert!(outcome.results.hits[0].lexical_score > 0.0);
    assert!(outcome.results.hits[0].semantic_score.is_some());
    assert_eq!(outcome.results.hits[0].stories.len(), 1);
    assert_eq!(outcome.results.hits[0].stories[0].label, "کاتب");
}

#[test]
fn no_model_and_empty_index_are_clear_and_lexical_still_works() {
    let fx = Fx::new();
    fx.three_notes();

    // No embedding model chosen: indexing reports it, semantic search
    // answers empty with the status, hybrid falls back to lexical and
    // says why.
    let report = fx.ws.index_embeddings().unwrap();
    assert_eq!(report.model_error.map(|error| error.code), Some("no_model"));
    assert_eq!(report.chunks_indexed, 0);
    let outcome = fx
        .ws
        .search_mode("سایه", SearchMode::Semantic, None, None)
        .unwrap();
    assert!(outcome.results.hits.is_empty());
    assert_eq!(
        outcome.semantic_status.map(|status| status.indexed_chunks),
        Some(0)
    );
    let outcome = fx
        .ws
        .search_mode("کتاب", SearchMode::Hybrid, None, None)
        .unwrap();
    assert_eq!(outcome.results.hits[0].path, "کتاب.md");
    assert_eq!(
        outcome.model_error.map(|error| error.code),
        Some("no_model")
    );

    // A chosen model at a dead address: indexing reports unreachable.
    fx.ws.change_ollama_address(Some(dead_address())).unwrap();
    fx.ws
        .change_ollama_embedding_model(Some("fake-embed".to_string()))
        .unwrap();
    let report = fx.ws.index_embeddings().unwrap();
    assert_eq!(
        report.model_error.map(|error| error.code),
        Some("model_unreachable")
    );

    // Indexed, then the model goes away: semantic search refuses with
    // the stable code; lexical search is unaffected.
    let (address, _) = fake_ollama();
    fx.ws.change_ollama_address(Some(address)).unwrap();
    fx.ws.index_embeddings().unwrap();
    fx.ws.change_ollama_address(Some(dead_address())).unwrap();
    let refused = fx.ws.search_mode("سایه", SearchMode::Semantic, None, None);
    assert!(
        matches!(
            refused,
            Err(WorkspaceError::ModelUnavailable {
                code: "model_unreachable",
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(fx.ws.search("کتاب").unwrap().hits[0].path, "کتاب.md");
}

#[test]
fn long_blocks_are_split_into_bounded_exact_chunks() {
    let fx = Fx::new();
    let sentence = "سایه روی دیوار می‌افتاد و اتاق آرام می‌شد. ";
    fx.write("بلند.md", &sentence.repeat(80));
    fx.ingest();
    let (address, _) = fake_ollama();
    fx.use_fake(&address);
    let report = fx.ws.index_embeddings().unwrap();
    assert!(report.chunks_considered >= 3, "{report:?}");
    let outcome = fx
        .ws
        .search_mode("سایه", SearchMode::Semantic, None, None)
        .unwrap();
    let hit = &outcome.results.hits[0];
    assert!(hit
        .matches
        .iter()
        .all(|m| m.fragment.chars().count() <= 1200));
    assert!(hit
        .matches
        .iter()
        .all(|m| sentence.repeat(80).contains(m.fragment.trim())));
}

#[test]
fn entity_filter_restricts_semantic_and_hybrid_search() {
    // DEC-027: the entity filter applies in every mode, before the cap.
    let fx = Fx::new();
    fx.write(
        "a.md",
        "---\ncharacter: ایرج\n---\nسایهٔ خط‌خطی روی دیوار افتاد.\n",
    );
    fx.write("b.md", "سایهٔ دیگری روی دیوار افتاد.\n");
    fx.write("c.md", "دریا آرام بود.\n");
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let candidate = fx
        .ws
        .entity_candidates(Some(nie_app::ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == "ایرج")
        .expect("ایرج proposed");
    let entity = fx
        .ws
        .accept_entity_candidate(
            candidate.id,
            None,
            &HumanJudgement::new("منوچهر", None).unwrap(),
        )
        .unwrap();
    let (address, _embedded) = fake_ollama();
    fx.use_fake(&address);
    fx.ws.index_embeddings().unwrap();

    let filters = nie_app::SearchFilters {
        entity: Some(entity.id()),
        ..nie_app::SearchFilters::default()
    };
    for mode in [SearchMode::Semantic, SearchMode::Hybrid] {
        let outcome = fx.ws.search_mode_filtered("سایه", mode, &filters).unwrap();
        let paths: Vec<&str> = outcome
            .results
            .hits
            .iter()
            .map(|hit| hit.path.as_str())
            .collect();
        assert_eq!(paths, vec!["a.md"], "{mode:?}");
        assert_eq!(outcome.results.hits[0].entities.len(), 1);
        assert_eq!(outcome.results.hits[0].entities[0].label, "ایرج");
    }
    // DEC-031: the source filter restricts semantic and hybrid hits
    // through the same scope; an unknown source is refused there too.
    let root_source = nie_app::SearchFilters {
        entity: Some(entity.id()),
        source: Some(".".to_string()),
        ..nie_app::SearchFilters::default()
    };
    for mode in [SearchMode::Semantic, SearchMode::Hybrid] {
        let outcome = fx
            .ws
            .search_mode_filtered("سایه", mode, &root_source)
            .unwrap();
        let paths: Vec<&str> = outcome
            .results
            .hits
            .iter()
            .map(|hit| hit.path.as_str())
            .collect();
        assert_eq!(paths, vec!["a.md"], "{mode:?}");
    }
    assert!(fx
        .ws
        .search_mode_filtered(
            "سایه",
            SearchMode::Semantic,
            &nie_app::SearchFilters {
                source: Some("Nowhere".to_string()),
                ..nie_app::SearchFilters::default()
            },
        )
        .is_err());
}

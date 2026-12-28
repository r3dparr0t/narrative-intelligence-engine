use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use nie_domain::SourceRootId;
use nie_search::{InvertedIndex, SearchResults};
use nie_storage::StoredRoot;

use crate::app::{App, AppConfig, AppError, ScanPreview};
use crate::jobs::{JobController, JobError, JobStatus};
use crate::search::{
    annotate, build_index, current_key, live_documents, relation_type_groups, run, search_scope,
    source_of, IndexKey, SearchFilterValues, SearchFilters, SearchScope,
};
use crate::semantic::{
    SearchMode, SearchOutcome, SemanticIndexReport, SemanticModelError, SemanticStatus,
};
use crate::settings::{load_or_default, save_settings, Language, Settings, SettingsError};
use crate::story::{BlockChoice, DocumentChoice, HumanJudgement, StoryDetail, StoryView};
use nie_domain::{
    ContinuityJudgement, Entity, EntityCandidateId, EntityId, EntityKind, EntityLink, EntityLinkId,
    HypothesisId, MembershipCandidateId, MembershipId, MembershipRole, MembershipTarget, MentionId,
    Motif, MotifCandidateId, MotifId, MotifLink, MotifLinkId, OccurrenceId, Relation,
    RelationCandidateId, RelationEvidenceId, RelationId, RelationLink, RelationLinkId, ReviewState,
    Story, StoryId, StoryLinkId, StoryMembership,
};
use nie_storage::{
    EntityCandidateRecord, EntityRecord, HypothesisRecord, MembershipCandidateRecord,
    MotifCandidateRecord, MotifRecord, RelationCandidateRecord, RelationRecord,
};

use crate::entities::{EntityDetail, ExtractionReport, RelationDetail};
use crate::motifs::MotifDetail;

/// Why a workspace request was refused.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    /// A job is active, so this setting is locked (PRODUCT_REQUIREMENTS UI-10, UI-14).
    #[error("the {what} cannot be changed while a job is running; stop it first")]
    Locked {
        /// The setting that was refused.
        what: &'static str,
    },
    /// The new value is not allowed or could not be saved.
    #[error("{0}")]
    Settings(#[from] SettingsError),
    /// The vault operation failed.
    #[error("{0}")]
    App(#[from] AppError),
    /// The job request was refused.
    #[error("{0}")]
    Job(#[from] JobError),
    /// No vault has been chosen yet.
    #[error("no vault is chosen yet")]
    NoActiveVault,
    /// Semantic search cannot run: no embedding model is chosen, or
    /// Ollama did not answer for it (DEC-025). The code is the stable
    /// one the page localizes, as extraction reports.
    #[error("{message}")]
    ModelUnavailable {
        /// Stable code (`no_model`, `model_unreachable`, ...).
        code: &'static str,
        /// Detail for the author.
        message: String,
    },
    /// "Moved" was claimed, but the vault's current folder still exists. Choosing another
    /// folder is switching vaults, not moving one.
    #[error("the vault's folder {0} still exists; choose the folder as a different vault instead")]
    FolderStillExists(PathBuf),
}

struct State {
    settings: Settings,
    warning: Option<String>,
    app: App,
}

/// Everything the page works on: the settings, the vaults, and the job. It is what the web server
/// calls, and the one place that enforces the lock (UI-14): while a job is running, the model,
/// the Ollama address, the vault folder, the language and the port cannot change.
///
/// Locking is checked while holding the same mutex that starts jobs, so a setting can never
/// change between "no job is running" and "a job started". The server is authoritative; the
/// page only shows its controls disabled.
pub struct Workspace {
    config: AppConfig,
    state: Mutex<State>,
    jobs: JobController,
    /// The derived search index and what it was built from (DEC-017). Rebuilt whenever
    /// the key changes; never authoritative.
    search_cache: Mutex<Option<(IndexKey, Arc<InvertedIndex>)>>,
    /// Author-triggered model work is running: entity/relation
    /// extraction (DEC-023) or semantic indexing (DEC-025). It runs on
    /// its own store connection so the page stays responsive while a
    /// model thinks; judgement writes and job starts refuse meanwhile,
    /// and the work itself refuses while a job runs.
    model_busy: AtomicBool,
}

impl Workspace {
    /// Open the workspace in the data directory of `config`: the store, the settings file, and a
    /// controller with no job. A bad settings file gives defaults and a warning and is left
    /// untouched; an active vault the store does not know is dropped with a warning.
    pub fn open(config: AppConfig) -> Result<Self, WorkspaceError> {
        let app = App::open(config.clone())?;
        let (mut settings, mut warning) = load_or_default(&config.data_dir);
        if let Some(id) = settings.active_vault {
            if !app.vaults()?.iter().any(|root| root.source_root_id == id) {
                settings.active_vault = None;
                let note = "the vault that was last used is not known any more".to_string();
                warning = Some(match warning {
                    Some(existing) => format!("{existing}; {note}"),
                    None => note,
                });
            }
        }
        Ok(Self {
            config,
            state: Mutex::new(State {
                settings,
                warning,
                app,
            }),
            jobs: JobController::new(),
            search_cache: Mutex::new(None),
            model_busy: AtomicBool::new(false),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The current settings.
    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    /// A problem found with the settings when the workspace was opened.
    pub fn warning(&self) -> Option<String> {
        self.lock().warning.clone()
    }

    /// The job controller, for status and for the control buttons.
    pub fn jobs(&self) -> &JobController {
        &self.jobs
    }

    /// Every registered vault.
    pub fn vaults(&self) -> Result<Vec<StoredRoot>, WorkspaceError> {
        Ok(self.lock().app.vaults()?)
    }

    /// How many documents (live or tombstoned) are stored for a vault.
    pub fn document_count(&self, vault: SourceRootId) -> Result<usize, WorkspaceError> {
        Ok(self
            .lock()
            .app
            .store()
            .documents(vault)
            .map_err(AppError::from)?
            .len())
    }

    /// Check the lock, apply a change, validate and save. Nothing changes unless all succeed.
    fn change(
        &self,
        what: &'static str,
        apply: impl FnOnce(&mut App, &mut Settings) -> Result<(), WorkspaceError>,
    ) -> Result<Settings, WorkspaceError> {
        let mut state = self.lock();
        if self.jobs.is_busy() {
            return Err(WorkspaceError::Locked { what });
        }
        let mut next = state.settings.clone();
        apply(&mut state.app, &mut next)?;
        let stored = save_settings(&self.config.data_dir, &next)?;
        state.settings = stored.clone();
        Ok(stored)
    }

    /// Choose the interface language; `None` follows the browser.
    pub fn change_language(&self, language: Option<Language>) -> Result<Settings, WorkspaceError> {
        self.change("language", |_, next| {
            next.language = language;
            Ok(())
        })
    }

    /// Choose the port the local server uses (applied when the server restarts its listener).
    pub fn change_port(&self, port: u16) -> Result<Settings, WorkspaceError> {
        self.change("port", |_, next| {
            next.port = port;
            Ok(())
        })
    }

    /// Set the Ollama address, or `None` to find it automatically.
    pub fn change_ollama_address(
        &self,
        address: Option<String>,
    ) -> Result<Settings, WorkspaceError> {
        self.change("Ollama address", |_, next| {
            next.ollama.address = address;
            Ok(())
        })
    }

    /// Choose the Ollama model, or `None` for none.
    pub fn change_ollama_model(&self, model: Option<String>) -> Result<Settings, WorkspaceError> {
        self.change("Ollama model", |_, next| {
            next.ollama.model = model;
            Ok(())
        })
    }

    /// Choose the Ollama embedding model for semantic retrieval
    /// (DEC-025), separate from the generation model, or `None` for
    /// none. Changing it does not delete the old model's vectors;
    /// they become stale and the status says re-indexing is needed.
    pub fn change_ollama_embedding_model(
        &self,
        model: Option<String>,
    ) -> Result<Settings, WorkspaceError> {
        self.change("Ollama embedding model", |_, next| {
            next.ollama.embedding_model = model;
            Ok(())
        })
    }

    /// Work on the vault at `path` from now on. The canonical path identifies a vault: a known
    /// folder switches to that vault with its history, a new folder starts a new one
    /// (PRODUCT_REQUIREMENTS UI-9).
    pub fn switch_vault(&self, path: &Path) -> Result<Settings, WorkspaceError> {
        self.change("vault folder", |app, next| {
            let (id, _) = app.open_vault(path)?;
            next.active_vault = Some(id);
            Ok(())
        })
    }

    /// The active vault's folder moved on disk: the same vault, history kept. Only allowed when
    /// its current folder has disappeared; otherwise it is a different vault, and
    /// [`Workspace::switch_vault`] is the right call.
    pub fn vault_moved(&self, new_path: &Path) -> Result<(), WorkspaceError> {
        let mut state = self.lock();
        if self.jobs.is_busy() {
            return Err(WorkspaceError::Locked {
                what: "vault folder",
            });
        }
        let id = state
            .settings
            .active_vault
            .ok_or(WorkspaceError::NoActiveVault)?;
        let current = state
            .app
            .vaults()?
            .into_iter()
            .find(|root| root.source_root_id == id)
            .map(|root| PathBuf::from(root.display_path));
        if let Some(current) = current {
            if current.exists() {
                return Err(WorkspaceError::FolderStillExists(current));
            }
        }
        state.app.relocate_vault(id, new_path)?;
        Ok(())
    }

    /// Start the analysis job on the active vault. Returns the job's number.
    pub fn start_job(&self) -> Result<u64, WorkspaceError> {
        if self.model_busy.load(Ordering::SeqCst) {
            return Err(WorkspaceError::Locked {
                what: "analysis job",
            });
        }
        let state = self.lock();
        let vault = state
            .settings
            .active_vault
            .ok_or(WorkspaceError::NoActiveVault)?;
        let config = self.config.clone();
        self.jobs.start(vault, move || App::open(config))?;
        Ok(self.jobs.status().job_number)
    }

    /// Pause the running job at its next checkpoint.
    pub fn pause(&self) -> Result<(), WorkspaceError> {
        Ok(self.jobs.pause()?)
    }

    /// Let a paused job go on.
    pub fn resume(&self) -> Result<(), WorkspaceError> {
        Ok(self.jobs.resume()?)
    }

    /// Stop the running job; nothing is saved (unless saving had already begun).
    pub fn stop(&self) -> Result<(), WorkspaceError> {
        Ok(self.jobs.stop()?)
    }

    /// The job's state, progress and last outcome.
    pub fn status(&self) -> JobStatus {
        self.jobs.status()
    }

    /// What an ingest of the active vault would do, without doing it
    /// (DEC-026): the same scan and identity matching, classified
    /// per path, writing nothing. Refused while a job runs — the
    /// classification would describe a state the job is replacing,
    /// and the author would judge a stale picture. It works on its
    /// own store connection, so state polling stays responsive
    /// while a large vault is scanned; it blocks no reads.
    pub fn preview_scan(&self) -> Result<ScanPreview, WorkspaceError> {
        let vault = {
            let state = self.lock();
            if self.jobs.is_busy() {
                return Err(WorkspaceError::Locked {
                    what: "scan preview",
                });
            }
            state
                .settings
                .active_vault
                .ok_or(WorkspaceError::NoActiveVault)?
        };
        let mut app = App::open(self.config.clone())?;
        Ok(app.preview_scan(vault)?)
    }

    /// Search the active vault's ingested documents (DEC-017).
    ///
    /// Read-only, so it is **not** locked while a job runs: the lock (UI-14) protects
    /// settings a running job depends on, and searching changes nothing. It reads the
    /// committed store through its own connection, so during a job it sees the state
    /// as of the last finished ingest. The index is derived and cached; the cache key
    /// covers every live document's identity, active revision and path, so the first
    /// search after an ingest rebuilds it.
    pub fn search(&self, query: &str) -> Result<SearchResults, WorkspaceError> {
        self.search_filtered(query, None, None)
    }

    /// Search, optionally restricted to one story and/or one registered
    /// membership role (DEC-021). Only current members are eligible — via a
    /// document membership or a block membership of that document — and a
    /// merged story's filter covers its merge partners. Memberships are
    /// read fresh on every search, so the cached index never serves stale
    /// membership; hits are annotated with their current memberships
    /// whether or not a filter was given. An unknown story is refused.
    pub fn search_filtered(
        &self,
        query: &str,
        story: Option<StoryId>,
        role: Option<MembershipRole>,
    ) -> Result<SearchResults, WorkspaceError> {
        self.search_filtered_by(
            query,
            &SearchFilters {
                story,
                role,
                ..SearchFilters::default()
            },
        )
    }

    /// Search restricted by any combination of story, role, accepted
    /// entity and accepted motif (DEC-021, DEC-027); every present
    /// filter must hold (AND) and applies before the hit cap in every
    /// mode. Only accepted entities and motifs are filterable, and
    /// only evidence in a document's active revision counts — stale
    /// mentions or occurrences neither include nor annotate. Filters
    /// and annotation are read fresh on every search; an unknown
    /// story, entity or motif is refused.
    pub fn search_filtered_by(
        &self,
        query: &str,
        filters: &SearchFilters,
    ) -> Result<SearchResults, WorkspaceError> {
        let vault = self
            .lock()
            .settings
            .active_vault
            .ok_or(WorkspaceError::NoActiveVault)?;
        let app = App::open(self.config.clone())?;
        let scope = search_scope(&app, vault, filters)?;
        self.lexical(&app, vault, query, &scope)
    }

    /// The source and relation-type values the search dropdowns
    /// offer (DEC-031): top-level folders present among the active
    /// vault's live documents (`.` for its root) and predicates of
    /// accepted relations, each sorted without duplicates. Read-only.
    pub fn search_filter_values(&self) -> Result<SearchFilterValues, WorkspaceError> {
        let vault = self
            .lock()
            .settings
            .active_vault
            .ok_or(WorkspaceError::NoActiveVault)?;
        let app = App::open(self.config.clone())?;
        let mut sources: Vec<String> = live_documents(&app, vault)?
            .iter()
            .map(|document| source_of(document.path.as_str()).to_string())
            .collect();
        sources.sort();
        sources.dedup();
        let mut relation_types: Vec<String> = app
            .store()
            .relations()
            .map_err(AppError::from)?
            .iter()
            .map(|record| record.relation.predicate().to_string())
            .collect();
        relation_types.sort();
        relation_types.dedup();
        let relation_type_groups = relation_type_groups(&app)?;
        Ok(SearchFilterValues {
            sources,
            relation_types,
            relation_type_groups,
        })
    }

    /// The lexical search over the cached derived index (DEC-017).
    fn lexical(
        &self,
        app: &App,
        vault: SourceRootId,
        query: &str,
        scope: &SearchScope,
    ) -> Result<SearchResults, WorkspaceError> {
        let key = current_key(app, vault)?;
        let index = {
            let mut cache = self
                .search_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match &*cache {
                Some((cached_key, index)) if *cached_key == key => Arc::clone(index),
                _ => {
                    let (built_key, index) = build_index(app, vault)?;
                    *cache = Some((built_key, Arc::clone(&index)));
                    index
                }
            }
        };
        Ok(run(&index, query, scope))
    }

    /// Search in one of the three modes (DEC-025): lexical as before,
    /// semantic cosine over the embedding index, or hybrid
    /// reciprocal-rank fusion of both. The story/role filter and
    /// membership annotation apply identically in every mode
    /// (DEC-021). Read-only and unlocked while a job runs, like
    /// lexical search; the semantic part reads the committed store
    /// and asks the chosen embedding model to embed the query — note
    /// text (the query) goes to that Ollama, under the same privacy
    /// warning as generation.
    ///
    /// An empty semantic index answers empty with its status, never
    /// fake results, and does not call the model. A semantic search
    /// whose model then fails is refused with the stable code; a
    /// hybrid search in that state answers lexically and reports the
    /// failure in the outcome.
    pub fn search_mode(
        &self,
        query: &str,
        mode: SearchMode,
        story: Option<StoryId>,
        role: Option<MembershipRole>,
    ) -> Result<SearchOutcome, WorkspaceError> {
        self.search_mode_filtered(
            query,
            mode,
            &SearchFilters {
                story,
                role,
                ..SearchFilters::default()
            },
        )
    }

    /// [`Workspace::search_mode`] with the full filter set (DEC-027):
    /// entity and motif filters restrict semantic and hybrid search
    /// exactly as they restrict lexical, before the hit cap.
    pub fn search_mode_filtered(
        &self,
        query: &str,
        mode: SearchMode,
        filters: &SearchFilters,
    ) -> Result<SearchOutcome, WorkspaceError> {
        let (vault, settings) = {
            let state = self.lock();
            let vault = state
                .settings
                .active_vault
                .ok_or(WorkspaceError::NoActiveVault)?;
            (vault, state.settings.clone())
        };
        if mode == SearchMode::Lexical {
            return Ok(SearchOutcome {
                mode,
                results: self.search_filtered_by(query, filters)?,
                semantic_status: None,
                model_error: None,
            });
        }
        let app = App::open(self.config.clone())?;
        let scope = search_scope(&app, vault, filters)?;
        let embedding_model = settings.ollama.embedding_model.clone();
        let status = app.semantic_status(vault, embedding_model.as_deref())?;
        let mut model_error: Option<SemanticModelError> = None;
        let semantic = if status.indexed_chunks == 0 {
            if embedding_model.is_none() {
                model_error = Some(SemanticModelError {
                    code: "no_model",
                    message: "no embedding model is chosen; semantic retrieval is not set up"
                        .to_string(),
                });
            }
            None
        } else {
            let model = embedding_model.clone().unwrap_or_default();
            let (address, model) = resolve_ollama(&settings, &model);
            match app.semantic_search(vault, query, &address, &model, scope.eligible()) {
                Ok(found) => Some(found),
                Err(error) if mode == SearchMode::Semantic => {
                    return Err(WorkspaceError::ModelUnavailable {
                        code: error.code,
                        message: error.message,
                    });
                }
                Err(error) => {
                    model_error = Some(error);
                    None
                }
            }
        };
        let results = match (mode, semantic) {
            (SearchMode::Semantic, Some((hits, documents))) => {
                let mut results = SearchResults {
                    query_terms: Vec::new(),
                    hits,
                    documents_searched: documents,
                };
                annotate(&mut results, &scope);
                results
            }
            (SearchMode::Semantic, None) => SearchResults {
                query_terms: Vec::new(),
                hits: Vec::new(),
                documents_searched: status.documents,
            },
            (_, Some((hits, _))) => {
                let lexical = self.lexical(&app, vault, query, &scope)?;
                // The lexical hits are already annotated; annotate the
                // fused list again so semantic-only hits carry their
                // memberships too (annotation replaces, never stacks).
                let mut fused = nie_search::fuse_hybrid(lexical, hits);
                annotate(&mut fused, &scope);
                fused
            }
            (_, None) => self.lexical(&app, vault, query, &scope)?,
        };
        Ok(SearchOutcome {
            mode,
            results,
            semantic_status: Some(status),
            model_error,
        })
    }

    /// The semantic index status for the active vault and the chosen
    /// embedding model (DEC-025). Read-only, like search.
    pub fn semantic_status(&self) -> Result<SemanticStatus, WorkspaceError> {
        let (vault, model) = {
            let state = self.lock();
            let vault = state
                .settings
                .active_vault
                .ok_or(WorkspaceError::NoActiveVault)?;
            (vault, state.settings.ollama.embedding_model.clone())
        };
        let app = App::open(self.config.clone())?;
        Ok(app.semantic_status(vault, model.as_deref())?)
    }

    /// Build or refresh the embedding index of the active vault
    /// (DEC-025): explicit and author-triggered, never part of
    /// ingest. Locked while a job runs, and judgement writes and job
    /// starts are locked while it runs; it works on its own store
    /// connection so state polling stays responsive. With no
    /// embedding model chosen, or Ollama unreachable, the report
    /// carries the stable model error and nothing is indexed.
    pub fn index_embeddings(&self) -> Result<SemanticIndexReport, WorkspaceError> {
        let (vault, settings) = {
            let state = self.lock();
            if self.jobs.is_busy() {
                return Err(WorkspaceError::Locked {
                    what: "semantic indexing",
                });
            }
            let vault = state
                .settings
                .active_vault
                .ok_or(WorkspaceError::NoActiveVault)?;
            (vault, state.settings.clone())
        };
        if self
            .model_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(WorkspaceError::Locked {
                what: "semantic indexing",
            });
        }
        struct ModelBusyGuard<'a>(&'a AtomicBool);
        impl Drop for ModelBusyGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ModelBusyGuard(&self.model_busy);
        let ollama = settings
            .ollama
            .embedding_model
            .as_deref()
            .map(|model| resolve_ollama(&settings, model));
        let mut app = App::open(self.config.clone())?;
        Ok(app.index_embeddings(
            vault,
            ollama
                .as_ref()
                .map(|(address, model)| (address.as_str(), model.as_str())),
        )?)
    }

    /// Every story with its current memberships (DEC-018). Read-only, so it
    /// answers while a job runs, like search.
    pub fn stories(&self) -> Result<Vec<StoryView>, WorkspaceError> {
        Ok(self.lock().app.stories()?)
    }

    /// Judgement writes are locked while a job runs: story membership
    /// targets and continuity hypotheses name documents and blocks an
    /// ingest may be replacing or re-proposing, and the lock keeps the
    /// judgement about the state the human actually saw.
    fn judgement_write<T>(
        &self,
        apply: impl FnOnce(&mut App) -> Result<T, AppError>,
    ) -> Result<T, WorkspaceError> {
        let mut state = self.lock();
        if self.jobs.is_busy() || self.model_busy.load(Ordering::SeqCst) {
            return Err(WorkspaceError::Locked { what: "judgements" });
        }
        Ok(apply(&mut state.app)?)
    }

    /// Create a story by a recorded judgement.
    pub fn create_story(
        &self,
        label: &str,
        description: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Story, WorkspaceError> {
        self.judgement_write(|app| app.create_story(label, description, judgement))
    }

    /// Rename a story; the identity does not move (ST1).
    pub fn rename_story(
        &self,
        story: StoryId,
        label: &str,
        judgement: &HumanJudgement,
    ) -> Result<Story, WorkspaceError> {
        self.judgement_write(|app| app.rename_story(story, label, judgement))
    }

    /// Add a membership by a recorded judgement.
    pub fn add_membership(
        &self,
        story: StoryId,
        target: MembershipTarget,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, WorkspaceError> {
        self.judgement_write(|app| app.add_membership(story, target, role, judgement))
    }

    /// One story in full (DEC-028). Read-only, answers while a job runs.
    pub fn story_detail(&self, story: StoryId) -> Result<Option<StoryDetail>, WorkspaceError> {
        Ok(self.lock().app.story_detail(story)?)
    }

    /// Live documents for the add-member picker (DEC-028). Read-only.
    pub fn document_choices(
        &self,
        cap: usize,
    ) -> Result<(Vec<DocumentChoice>, bool), WorkspaceError> {
        Ok(self.lock().app.document_choices(cap)?)
    }

    /// Top-level blocks of a document for the block picker (DEC-030).
    /// Read-only, answers while a job runs; `None` for an unknown
    /// document.
    pub fn document_block_choices(
        &self,
        document: nie_domain::DocumentId,
        cap: usize,
    ) -> Result<Option<(Vec<BlockChoice>, bool)>, WorkspaceError> {
        Ok(self.lock().app.document_block_choices(document, cap)?)
    }

    /// Unmerge by a recorded judgement: the link is superseded (DEC-028).
    pub fn unmerge(
        &self,
        link: StoryLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.unmerge(link, judgement))
    }

    /// Remove a membership by a recorded judgement (DEC-028).
    pub fn remove_membership(
        &self,
        membership: MembershipId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.remove_membership(membership, judgement))
    }

    /// Change a membership's role by a recorded judgement (DEC-028).
    pub fn change_membership_role(
        &self,
        membership: MembershipId,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, WorkspaceError> {
        self.judgement_write(|app| app.change_membership_role(membership, role, judgement))
    }

    /// Continuity hypotheses of the active vault with judging context
    /// (DEC-019). Read-only, so it answers while a job runs, like search;
    /// during a job it shows the state as of the last finished ingest.
    pub fn hypotheses(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<HypothesisRecord>, WorkspaceError> {
        let state_guard = self.lock();
        let vault = state_guard
            .settings
            .active_vault
            .ok_or(WorkspaceError::NoActiveVault)?;
        Ok(state_guard.app.hypotheses(vault, state)?)
    }

    /// Accept a continuity hypothesis by a recorded judgement: the ids are
    /// linked, never merged (I8, I10). Locked while a job runs, like story
    /// writes — the judgement is about the state the human actually saw, and
    /// an ingest may be proposing new hypotheses meanwhile.
    pub fn accept_hypothesis(
        &self,
        hypothesis: HypothesisId,
        judgement: &HumanJudgement,
    ) -> Result<ContinuityJudgement, WorkspaceError> {
        self.judgement_write(|app| app.accept_hypothesis(hypothesis, judgement))
    }

    /// Reject a continuity hypothesis by a recorded judgement: it does not
    /// resurface on later scans. Locked while a job runs, like accepting.
    pub fn reject_hypothesis(
        &self,
        hypothesis: HypothesisId,
        judgement: &HumanJudgement,
    ) -> Result<ContinuityJudgement, WorkspaceError> {
        self.judgement_write(|app| app.reject_hypothesis(hypothesis, judgement))
    }

    /// Story-membership candidates with judging context (DEC-022).
    /// Read-only, so it answers while a job runs, like hypotheses.
    pub fn membership_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MembershipCandidateRecord>, WorkspaceError> {
        Ok(self.lock().app.membership_candidates(state)?)
    }

    /// Accept a membership candidate with a recorded judgement and the
    /// chosen role (DEC-022). Locked while a job runs, like other
    /// judgement writes.
    pub fn accept_membership_candidate(
        &self,
        candidate: MembershipCandidateId,
        role: MembershipRole,
        judgement: &HumanJudgement,
    ) -> Result<StoryMembership, WorkspaceError> {
        self.judgement_write(|app| app.accept_membership_candidate(candidate, role, judgement))
    }

    /// Reject a membership candidate with a recorded judgement: the pair
    /// does not resurface. Locked while a job runs.
    pub fn reject_membership_candidate(
        &self,
        candidate: MembershipCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.reject_membership_candidate(candidate, judgement))
    }

    /// Merge two stories by a recorded judgement (ST6).
    pub fn merge_stories(
        &self,
        a: StoryId,
        b: StoryId,
        judgement: &HumanJudgement,
    ) -> Result<nie_domain::StoryLink, WorkspaceError> {
        self.judgement_write(|app| app.merge_stories(a, b, judgement))
    }

    /// Split a story by a recorded judgement (ST8, ST9).
    pub fn split_story(
        &self,
        story: StoryId,
        new_label: &str,
        moved: &[nie_domain::MembershipId],
        judgement: &HumanJudgement,
    ) -> Result<(Story, nie_domain::StoryLink), WorkspaceError> {
        self.judgement_write(|app| app.split_story(story, new_label, moved, judgement))
    }

    /// The parsed blocks of a document's active revision, for block-level
    /// membership targets. Read-only, like listing stories.
    pub fn document_blocks(
        &self,
        document: nie_domain::DocumentId,
    ) -> Result<Vec<nie_storage::StoredBlock>, WorkspaceError> {
        Ok(self.lock().app.document_blocks(document)?)
    }

    /// A story's memberships; superseded ones only when asked.
    pub fn memberships_of(
        &self,
        story: StoryId,
        include_superseded: bool,
    ) -> Result<Vec<StoryMembership>, WorkspaceError> {
        Ok(self.lock().app.memberships_of(story, include_superseded)?)
    }

    /// Entity candidates with judging context (DEC-023). Read-only, so it
    /// answers while a job runs, like hypotheses.
    pub fn entity_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<EntityCandidateRecord>, WorkspaceError> {
        Ok(self.lock().app.entity_candidates(state)?)
    }

    /// Relation candidates with judging context (DEC-023). Read-only.
    pub fn relation_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<RelationCandidateRecord>, WorkspaceError> {
        Ok(self.lock().app.relation_candidates(state)?)
    }

    /// Accepted entities with mention counts (DEC-023). Read-only.
    pub fn entities(&self) -> Result<Vec<EntityRecord>, WorkspaceError> {
        Ok(self.lock().app.entities()?)
    }

    /// Accepted relations with evidence counts (DEC-023). Read-only.
    pub fn relations(&self) -> Result<Vec<RelationRecord>, WorkspaceError> {
        Ok(self.lock().app.relations()?)
    }

    /// Run entity/relation extraction on the active vault (DEC-023):
    /// deterministic proposals always, model proposals when a model is
    /// chosen and Ollama answers. Explicit and author-triggered, never
    /// part of ingest. Locked while a job runs, and judgement writes
    /// and job starts are locked while it runs; it works on its own
    /// store connection so state polling stays responsive while a model
    /// thinks. A model failure is reported in the report, with the
    /// deterministic candidates stored either way.
    pub fn extract_entities(&self) -> Result<ExtractionReport, WorkspaceError> {
        let (vault, settings) = {
            let state = self.lock();
            if self.jobs.is_busy() {
                return Err(WorkspaceError::Locked {
                    what: "entity extraction",
                });
            }
            let vault = state
                .settings
                .active_vault
                .ok_or(WorkspaceError::NoActiveVault)?;
            (vault, state.settings.clone())
        };
        if self
            .model_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(WorkspaceError::Locked {
                what: "entity extraction",
            });
        }
        struct ModelBusyGuard<'a>(&'a AtomicBool);
        impl Drop for ModelBusyGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ModelBusyGuard(&self.model_busy);

        // Resolve where Ollama is only when a model is chosen.
        let ollama = settings
            .ollama
            .model
            .as_deref()
            .map(|model| resolve_ollama(&settings, model));
        let mut app = App::open(self.config.clone())?;
        Ok(app.extract_entity_candidates(
            vault,
            ollama
                .as_ref()
                .map(|(address, model)| (address.as_str(), model.as_str())),
        )?)
    }

    /// Accept an entity candidate with a recorded judgement (DEC-023).
    /// Locked while a job runs, like other judgement writes.
    pub fn accept_entity_candidate(
        &self,
        candidate: EntityCandidateId,
        kind: Option<EntityKind>,
        judgement: &HumanJudgement,
    ) -> Result<Entity, WorkspaceError> {
        self.judgement_write(|app| app.accept_entity_candidate(candidate, kind, judgement))
    }

    /// Reject an entity candidate: the name does not resurface.
    pub fn reject_entity_candidate(
        &self,
        candidate: EntityCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.reject_entity_candidate(candidate, judgement))
    }

    /// Accept a relation candidate, optionally editing its predicate.
    pub fn accept_relation_candidate(
        &self,
        candidate: RelationCandidateId,
        predicate: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Relation, WorkspaceError> {
        self.judgement_write(|app| app.accept_relation_candidate(candidate, predicate, judgement))
    }

    /// Reject a relation candidate: the triple does not resurface.
    pub fn reject_relation_candidate(
        &self,
        candidate: RelationCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.reject_relation_candidate(candidate, judgement))
    }

    /// Motif candidates with judging context (DEC-024). Read-only.
    pub fn motif_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<MotifCandidateRecord>, WorkspaceError> {
        Ok(self.lock().app.motif_candidates(state)?)
    }

    /// Accepted motifs with occurrence counts (DEC-024). Read-only.
    pub fn motifs(&self) -> Result<Vec<MotifRecord>, WorkspaceError> {
        Ok(self.lock().app.motifs()?)
    }

    /// Accept a motif candidate, optionally editing its label.
    pub fn accept_motif_candidate(
        &self,
        candidate: MotifCandidateId,
        label: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Motif, WorkspaceError> {
        self.judgement_write(|app| app.accept_motif_candidate(candidate, label, judgement))
    }

    /// Reject a motif candidate: the label does not resurface as a motif.
    pub fn reject_motif_candidate(
        &self,
        candidate: MotifCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.reject_motif_candidate(candidate, judgement))
    }
    /// One accepted entity in full (DEC-029). Read-only.
    pub fn entity_detail(&self, entity: EntityId) -> Result<Option<EntityDetail>, WorkspaceError> {
        Ok(self.lock().app.entity_detail(entity)?)
    }

    /// Entity merge/split links; superseded only when asked. Read-only.
    pub fn entity_links(
        &self,
        include_superseded: bool,
    ) -> Result<Vec<EntityLink>, WorkspaceError> {
        Ok(self.lock().app.entity_links(include_superseded)?)
    }

    /// Merge two accepted entities by a recorded judgement (DEC-029).
    /// Locked while a job or model run is busy, like other judgement
    /// writes.
    pub fn merge_entities(
        &self,
        a: EntityId,
        b: EntityId,
        judgement: &HumanJudgement,
    ) -> Result<EntityLink, WorkspaceError> {
        self.judgement_write(|app| app.merge_entities(a, b, judgement))
    }

    /// Unmerge an entity link by a recorded judgement (DEC-029).
    pub fn unmerge_entity(
        &self,
        link: EntityLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.unmerge_entity(link, judgement))
    }

    /// Split selected mentions onto a fresh accepted entity by a
    /// recorded judgement (DEC-029).
    pub fn split_entity(
        &self,
        entity: EntityId,
        label: &str,
        kind: EntityKind,
        moved: &[MentionId],
        judgement: &HumanJudgement,
    ) -> Result<(Entity, EntityLink), WorkspaceError> {
        self.judgement_write(|app| app.split_entity(entity, label, kind, moved, judgement))
    }

    /// One accepted motif in full (DEC-029). Read-only.
    pub fn motif_detail(&self, motif: MotifId) -> Result<Option<MotifDetail>, WorkspaceError> {
        Ok(self.lock().app.motif_detail(motif)?)
    }

    /// Motif merge/split links; superseded only when asked. Read-only.
    pub fn motif_links(&self, include_superseded: bool) -> Result<Vec<MotifLink>, WorkspaceError> {
        Ok(self.lock().app.motif_links(include_superseded)?)
    }

    /// Merge two accepted motifs by a recorded judgement (DEC-029).
    pub fn merge_motifs(
        &self,
        a: MotifId,
        b: MotifId,
        judgement: &HumanJudgement,
    ) -> Result<MotifLink, WorkspaceError> {
        self.judgement_write(|app| app.merge_motifs(a, b, judgement))
    }

    /// Unmerge a motif link by a recorded judgement (DEC-029).
    pub fn unmerge_motif(
        &self,
        link: MotifLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.unmerge_motif(link, judgement))
    }

    /// Split selected occurrences onto a fresh accepted motif by a
    /// recorded judgement (DEC-029).
    pub fn split_motif(
        &self,
        motif: MotifId,
        label: &str,
        moved: &[OccurrenceId],
        judgement: &HumanJudgement,
    ) -> Result<(Motif, MotifLink), WorkspaceError> {
        self.judgement_write(|app| app.split_motif(motif, label, moved, judgement))
    }

    /// One accepted relation in full (DEC-032). Read-only.
    pub fn relation_detail(
        &self,
        relation: RelationId,
    ) -> Result<Option<RelationDetail>, WorkspaceError> {
        Ok(self.lock().app.relation_detail(relation)?)
    }

    /// Relation merge/split links; superseded only when asked.
    /// Read-only.
    pub fn relation_links(
        &self,
        include_superseded: bool,
    ) -> Result<Vec<RelationLink>, WorkspaceError> {
        Ok(self.lock().app.relation_links(include_superseded)?)
    }

    /// Merge two accepted relations by a recorded judgement
    /// (DEC-032). Locked while a job or model run is busy, like
    /// other judgement writes.
    pub fn merge_relations(
        &self,
        a: RelationId,
        b: RelationId,
        judgement: &HumanJudgement,
    ) -> Result<RelationLink, WorkspaceError> {
        self.judgement_write(|app| app.merge_relations(a, b, judgement))
    }

    /// Unmerge a relation link by a recorded judgement (DEC-032).
    pub fn unmerge_relation(
        &self,
        link: RelationLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), WorkspaceError> {
        self.judgement_write(|app| app.unmerge_relation(link, judgement))
    }

    /// Split selected evidence onto a fresh accepted relation by a
    /// recorded judgement (DEC-032).
    #[allow(clippy::too_many_arguments)]
    pub fn split_relation(
        &self,
        relation: RelationId,
        subject: &str,
        predicate: &str,
        object: &str,
        moved: &[RelationEvidenceId],
        judgement: &HumanJudgement,
    ) -> Result<(Relation, RelationLink), WorkspaceError> {
        self.judgement_write(|app| {
            app.split_relation(relation, subject, predicate, object, moved, judgement)
        })
    }
}

/// Where to ask Ollama for `model`: the configured address, else
/// discovery like the settings probe. When nothing answers, the
/// first candidate is handed back so the caller's report or refusal
/// carries the unreachable-model error with its counts, instead of a
/// bare "not found" here.
fn resolve_ollama(settings: &Settings, model: &str) -> (String, String) {
    let env_host = std::env::var("OLLAMA_HOST").ok();
    let candidates =
        nie_ollama::candidate_addresses(settings.ollama.address.as_deref(), env_host.as_deref());
    let timeouts = nie_ollama::Timeouts {
        connect: Duration::from_secs(2),
        read: Duration::from_secs(5),
    };
    match nie_ollama::discover(&candidates, &timeouts) {
        nie_ollama::Discovery::Found { address, .. } => (address, model.to_string()),
        nie_ollama::Discovery::NotFound { .. } => (
            candidates
                .into_iter()
                .next()
                .unwrap_or_else(|| nie_ollama::DEFAULT_ADDRESS.to_string()),
            model.to_string(),
        ),
    }
}

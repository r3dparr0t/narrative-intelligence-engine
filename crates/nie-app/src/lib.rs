//! # nie-app
//!
//! The composition root of the Narrative Intelligence Engine (SOURCE_CONTRACT §10): it wires the
//! scanner, identity matching, the parser and the store into one operation, [`App::ingest`].
//! It contains no domain logic of its own; every rule lives in the crate that owns it.
//!
//! This crate is the base the browser UI will sit on (PRODUCT_REQUIREMENTS UI-1 to UI-4).

#![forbid(unsafe_code)]

mod app;
mod candidates;
mod clock;
mod continuity;
mod entities;
mod ids;
mod jobs;
mod membership_candidates;
mod motifs;
mod search;
mod semantic;
mod settings;
mod story;
mod workspace;

pub use app::{
    App, AppConfig, AppError, IngestReport, PreviewItem, PreviewKind, ScanPreview, ScanSettings,
    PREVIEW_ITEM_CAP,
};
pub use clock::{Clock, SystemClock};
pub use entities::{
    EntityDetail, EntityLinkDetail, ExtractionModelError, ExtractionReport, RelationDetail,
    RelationLinkDetail,
};
pub use ids::{AppIds, RandomIds};
pub use jobs::{ControlHandle, JobController, JobError, JobOutcome, JobState, JobStatus};
pub use motifs::{MotifDetail, MotifLinkDetail};
pub use search::{
    RelationTypeGroup, ReviewFilter, SearchFilterValues, SearchFilters, MAX_HIT_ANNOTATIONS,
};
pub use semantic::{
    SearchMode, SearchOutcome, SemanticIndexReport, SemanticModelError, SemanticStatus,
};
pub use settings::{
    load_or_default, load_settings, save_settings, Language, OllamaSettings, Settings,
    SettingsError, DEFAULT_PORT, MIN_PORT, SETTINGS_FILE,
};
pub use story::{
    BlockChoice, DocumentChoice, HumanJudgement, MembershipDetail, StoryCandidate, StoryDetail,
    StoryLinkDetail, StoryView,
};
pub use workspace::{Workspace, WorkspaceError};

// Re-exported so the web layer can name story and continuity records without
// depending on the domain crate.
pub use nie_domain::{
    BlockId, CandidateDecision, ContinuityBasis, ContinuityDecision, ContinuityJudgement,
    ContinuityKind, ContinuityRank, DocumentId, DocumentLifecycle, Entity, EntityCandidateId,
    EntityCandidateJudgement, EntityId, EntityJudgement, EntityJudgementKind, EntityKind,
    EntityLink, EntityLinkId, EntityLinkKind, HypothesisId, JudgementId,
    MembershipCandidateDecision, MembershipCandidateId, MembershipCandidateJudgement,
    MembershipCandidateSignal, MembershipId, MembershipRole, MembershipTarget, MentionId, Motif,
    MotifCandidateId, MotifCandidateJudgement, MotifId, MotifJudgement, MotifJudgementKind,
    MotifLink, MotifLinkId, MotifLinkKind, OccurrenceId, ProposalSource, Relation,
    RelationCandidateId, RelationCandidateJudgement, RelationEvidenceId, RelationId,
    RelationJudgement, RelationJudgementKind, RelationLink, RelationLinkId, RelationLinkKind,
    ReviewState, Story, StoryId, StoryLink, StoryLinkId, StoryLinkKind, StoryMembership,
};
pub use nie_storage::{
    EntityCandidateRecord, EntityRecord, HypothesisDocument, HypothesisRecord,
    MembershipCandidateRecord, MentionRecord, MotifBasis, MotifCandidateRecord, MotifRecord,
    RecurrenceBasis, RelationCandidateRecord, RelationRecord, StoreError, StoredBlock,
};

// Re-exported so the web layer can name the job's phases without depending on the ingest crate.
pub use nie_ingest::Phase;

// Re-exported so the web layer can show search results without depending on the search crate.
pub use nie_search::{
    Fidelity as SearchFidelity, HitEntity, HitMotif, HitRelation, HitStory, SearchHit, SearchMatch,
    SearchResults,
};

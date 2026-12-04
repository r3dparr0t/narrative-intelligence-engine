use std::time::SystemTime;

use nie_domain::{
    ContentHash, ContinuityHypothesis, DocumentId, RevisionId, SourceRootId, VaultPath,
};

use crate::config::IdentityConfig;
use crate::scan::{FileContent, ScanIssue, ScanResult};

/// Source of fresh ids. Ingest never owns randomness: tests pass a deterministic one and
/// the CLI passes a random one.
pub trait IdGenerator {
    /// A new `DocumentId`.
    fn document_id(&mut self) -> DocumentId;
    /// A new `RevisionId`.
    fn revision_id(&mut self) -> RevisionId;
}

/// Match a scan against the previous state (SOURCE_CONTRACT §5.3, DEC-001, DEC-002).
///
/// Consumes the scan so file contents move into the outcome without copying.
///
/// "No entry for a known path" is never read as absence by itself: the step must ask
/// `scan.coverage.can_conclude_absent(path)` first (DEC-008). A path that cannot be concluded
/// absent keeps its document's state: no tombstone, no rename candidate, no observation.
pub fn match_identity(
    _previous: &PreviousState,
    _scan: ScanResult,
    _config: &IdentityConfig,
    _ids: &mut dyn IdGenerator,
) -> ScanOutcome {
    todo!("Milestone 0, step B: identity rules 1-5 of SOURCE_CONTRACT §5.3")
}

/// Snapshot of what storage knows about one source root. Built by the CLI/storage layer,
/// never by ingest (C2).
#[derive(Debug, Clone)]
pub struct PreviousState {
    /// The root this snapshot belongs to.
    pub source_root_id: SourceRootId,
    /// Every document ever seen under the root, live and tombstoned.
    pub documents: Vec<KnownDocument>,
}

/// One document as storage knows it.
#[derive(Debug, Clone)]
pub struct KnownDocument {
    /// Its identity.
    pub document_id: DocumentId,
    /// Its last known path (for a tombstone: the path it had when it disappeared).
    pub path: VaultPath,
    /// Live or tombstoned.
    pub state: DocumentLifecycle,
    /// The revision currently active.
    pub active_revision: RevisionId,
    /// Every revision ever observed. Needed to detect a revert (I4) and to build
    /// `HashMatchRevision` bases for tombstones (DEC-001).
    pub revisions: Vec<KnownRevision>,
}

/// A known revision.
#[derive(Debug, Clone)]
pub struct KnownRevision {
    /// Its id.
    pub revision_id: RevisionId,
    /// Hash over the raw bytes.
    pub content_hash: ContentHash,
}

/// Whether a document is currently observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentLifecycle {
    /// Observed at the previous scan.
    Live,
    /// Observed absent. Terminal for automatic processing (DEC-001).
    Tombstoned,
}

/// What one scan changes. Plain values for the CLI to hand to storage (C2).
#[derive(Debug, Clone, Default)]
pub struct ScanOutcome {
    /// Documents seen for the first time, with their first revision.
    pub created: Vec<NewDocument>,
    /// Known documents whose bytes are new.
    pub new_revisions: Vec<NewRevision>,
    /// Known documents whose bytes returned to an earlier revision (I4): no new revision.
    pub reactivated_revisions: Vec<ReactivatedRevision>,
    /// Unique-hash renames detected within this scan.
    pub renames: Vec<Rename>,
    /// Documents observed absent.
    pub tombstones: Vec<Tombstone>,
    /// One per file seen (I5).
    pub observations: Vec<RevisionObservation>,
    /// Candidate links; they never change identity (DEC-001).
    pub continuity_hypotheses: Vec<ContinuityHypothesis>,
    /// Scan issues, passed through.
    pub issues: Vec<ScanIssue>,
}

/// A document seen for the first time.
#[derive(Debug, Clone)]
pub struct NewDocument {
    /// Its new identity.
    pub document_id: DocumentId,
    /// Its first revision.
    pub revision_id: RevisionId,
    /// Where it lives.
    pub path: VaultPath,
    /// The content (or its hash if oversized).
    pub content: FileContent,
}

/// New bytes for a known document.
#[derive(Debug, Clone)]
pub struct NewRevision {
    /// The document.
    pub document_id: DocumentId,
    /// The new revision.
    pub revision_id: RevisionId,
    /// The content (or its hash if oversized).
    pub content: FileContent,
}

/// A document whose bytes equal an earlier revision of itself.
#[derive(Debug, Clone)]
pub struct ReactivatedRevision {
    /// The document.
    pub document_id: DocumentId,
    /// The existing revision that becomes active again.
    pub revision_id: RevisionId,
}

/// A rename: same document, new path.
#[derive(Debug, Clone)]
pub struct Rename {
    /// The document.
    pub document_id: DocumentId,
    /// Where it was.
    pub old_path: VaultPath,
    /// Where it is now.
    pub new_path: VaultPath,
}

/// A document observed absent.
#[derive(Debug, Clone)]
pub struct Tombstone {
    /// The document.
    pub document_id: DocumentId,
    /// The path it had when it disappeared.
    pub last_path: VaultPath,
}

/// One per file seen (SOURCE_CONTRACT I5).
#[derive(Debug, Clone)]
pub struct RevisionObservation {
    /// The document.
    pub document_id: DocumentId,
    /// The revision observed.
    pub revision_id: RevisionId,
    /// The path it was observed at.
    pub observed_path: VaultPath,
    /// Source modification time, when known.
    pub source_modified_at: Option<SystemTime>,
}

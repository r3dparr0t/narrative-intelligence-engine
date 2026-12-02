use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::SystemTime;

use nie_domain::{ContentHash, DocumentId, RevisionId};

use crate::config::IdentityConfig;
use crate::scan::ScanResult;

/// Match a scan against the previous state (SOURCE_CONTRACT §5.3, DEC-001, DEC-002).
pub fn match_identity(
    _previous: &PreviousState,
    _scan: &ScanResult,
    _config: &IdentityConfig,
) -> ScanOutcome {
    todo!("Milestone 0, step B: identity rules 1-5 of SOURCE_CONTRACT §5.3")
}

/// Snapshot of what storage knows. Constructed by the CLI/storage layer, not by ingest (C2).
#[derive(Debug, Clone, Default)]
pub struct PreviousState {
    pub documents: Vec<DocumentState>,
    pub known_hashes: BTreeMap<ContentHash, Vec<DocumentId>>,
}

#[derive(Debug, Clone)]
pub struct DocumentState {
    pub document_id: DocumentId,
    /// `None` for tombstoned documents.
    pub current_path: Option<PathBuf>,
    pub active_revision: Option<RevisionId>,
    pub active_hash: Option<ContentHash>,
    pub state: DocumentLifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentLifecycle {
    Live,
    Tombstoned,
}

#[derive(Debug, Clone, Default)]
pub struct ScanOutcome {
    pub new_documents: Vec<NewDocument>,
    pub new_revisions: Vec<NewRevision>,
    pub renames: Vec<Rename>,
    pub tombstones: Vec<Tombstone>,
    pub observations: Vec<RevisionObservation>,
    pub continuity_hypotheses: Vec<ContinuityHypothesis>,
}

#[derive(Debug, Clone)]
pub struct NewDocument {
    pub path: PathBuf,
    pub content_hash: ContentHash,
    pub revision_id: RevisionId,
}

#[derive(Debug, Clone)]
pub struct NewRevision {
    pub document_id: DocumentId,
    pub content_hash: ContentHash,
    pub revision_id: RevisionId,
}

#[derive(Debug, Clone)]
pub struct Rename {
    pub document_id: DocumentId,
    pub old_path: PathBuf,
    pub new_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Tombstone {
    pub document_id: DocumentId,
    pub last_known_path: PathBuf,
}

/// One per file seen (SOURCE_CONTRACT I5).
#[derive(Debug, Clone)]
pub struct RevisionObservation {
    pub document_id: DocumentId,
    pub revision_id: RevisionId,
    pub observed_path: PathBuf,
    pub source_modified_at: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub struct ContinuityHypothesis {
    pub from_document_id: DocumentId,
    pub to_document_id: DocumentId,
    pub kind: ContinuityKind,
    /// DEC-001: a *set* of basis signals, not a single one.
    pub basis: Vec<ContinuityBasis>,
    pub rank: ContinuityRank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuityKind {
    Revival,
    PathReuse,
    MoveAndEdit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuityRank {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuityBasis {
    PathMatch,
    HashMatchRevision(RevisionId),
    PartialContentSimilarity,
}

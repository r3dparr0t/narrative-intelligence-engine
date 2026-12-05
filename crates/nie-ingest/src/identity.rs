use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use nie_domain::{
    ContentHash, ContinuityBasis, ContinuityHypothesis, ContinuityKind, ContinuityRank,
    DocumentId, RevisionId, SourceRootId, VaultPath,
};

use crate::config::IdentityConfig;
use crate::scan::{FileContent, FileEntry, ScanIssue, ScanResult};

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
    previous: &PreviousState,
    scan: ScanResult,
    _config: &IdentityConfig,
    ids: &mut dyn IdGenerator,
) -> Result<ScanOutcome, IdentityError> {
    if previous.source_root_id != scan.source_root_id {
        return Err(IdentityError::RootMismatch {
            previous: previous.source_root_id,
            scan: scan.source_root_id,
        });
    }

    // Index the previous state, validating it as we go.
    let mut live_by_path: HashMap<&VaultPath, &KnownDocument> = HashMap::new();
    let mut tombstones: Vec<&KnownDocument> = Vec::new();
    for document in &previous.documents {
        if !document
            .revisions
            .iter()
            .any(|r| r.revision_id == document.active_revision)
        {
            return Err(IdentityError::UnknownActiveRevision(document.document_id));
        }
        match document.state {
            DocumentLifecycle::Live => {
                if live_by_path.insert(&document.path, document).is_some() {
                    return Err(IdentityError::DuplicateLivePath(document.path.clone()));
                }
            }
            DocumentLifecycle::Tombstoned => tombstones.push(document),
        }
    }
    // Deterministic order for everything derived from tombstones.
    tombstones.sort_by(|a, b| {
        (&a.path, a.document_id.as_uuid()).cmp(&(&b.path, b.document_id.as_uuid()))
    });

    let ScanResult {
        mut entries,
        issues,
        coverage,
        ..
    } = scan;
    entries.sort_by(|a, b| a.path.cmp(&b.path));

    let mut outcome = ScanOutcome {
        issues,
        ..ScanOutcome::default()
    };

    // Rule 1: a path held by a live document continues that document (SOURCE_CONTRACT §5.3).
    // Continuity here rests on uninterrupted presence: the document was observed live at the
    // previous scan and a file is at its path now.
    let mut present_live: HashSet<DocumentId> = HashSet::new();
    let mut new_path_entries: Vec<FileEntry> = Vec::new();
    for entry in entries {
        let Some(document) = live_by_path.get(&entry.path) else {
            new_path_entries.push(entry);
            continue;
        };
        present_live.insert(document.document_id);
        let hash = *entry.content.content_hash();
        let active_hash = document
            .revisions
            .iter()
            .find(|r| r.revision_id == document.active_revision)
            .map(|r| r.content_hash);
        let observed_revision = if active_hash == Some(hash) {
            document.active_revision
        } else if let Some(known) = document.revisions.iter().find(|r| r.content_hash == hash) {
            // The bytes returned to an earlier revision: reuse it (I4).
            outcome.reactivated_revisions.push(ReactivatedRevision {
                document_id: document.document_id,
                revision_id: known.revision_id,
            });
            known.revision_id
        } else {
            let revision_id = ids.revision_id();
            outcome.new_revisions.push(NewRevision {
                document_id: document.document_id,
                revision_id,
                content: entry.content,
            });
            revision_id
        };
        outcome.observations.push(RevisionObservation {
            document_id: document.document_id,
            revision_id: observed_revision,
            observed_path: entry.path,
            source_modified_at: entry.modified_at,
        });
    }

    // Live documents with no file at their path. Only those whose path the scan could actually
    // look at are observed absent; the rest are unobserved and left completely alone (DEC-008).
    let mut disappeared: Vec<&KnownDocument> = live_by_path
        .values()
        .copied()
        .filter(|d| !present_live.contains(&d.document_id) && coverage.can_conclude_absent(&d.path))
        .collect();
    disappeared.sort_by(|a, b| a.path.cmp(&b.path));

    // Rule 2: a unique-hash rename within this one scan (DEC-001). The hash is compared with
    // the document's active revision; both sides must be unique, otherwise it is ambiguous.
    let active_hash_of = |d: &KnownDocument| -> Option<ContentHash> {
        d.revisions
            .iter()
            .find(|r| r.revision_id == d.active_revision)
            .map(|r| r.content_hash)
    };
    let mut disappeared_by_hash: HashMap<ContentHash, Vec<&KnownDocument>> = HashMap::new();
    for document in &disappeared {
        if let Some(hash) = active_hash_of(document) {
            disappeared_by_hash.entry(hash).or_default().push(document);
        }
    }
    let mut new_by_hash: HashMap<ContentHash, usize> = HashMap::new();
    for entry in &new_path_entries {
        *new_by_hash.entry(*entry.content.content_hash()).or_default() += 1;
    }

    let mut renamed: HashSet<DocumentId> = HashSet::new();
    for entry in new_path_entries {
        let hash = *entry.content.content_hash();
        let rename_target = match (disappeared_by_hash.get(&hash), new_by_hash.get(&hash)) {
            (Some(candidates), Some(1)) if candidates.len() == 1 => Some(candidates[0]),
            _ => None,
        };

        if let Some(document) = rename_target {
            renamed.insert(document.document_id);
            outcome.renames.push(Rename {
                document_id: document.document_id,
                old_path: document.path.clone(),
                new_path: entry.path.clone(),
            });
            outcome.observations.push(RevisionObservation {
                document_id: document.document_id,
                revision_id: document.active_revision,
                observed_path: entry.path,
                source_modified_at: entry.modified_at,
            });
            continue;
        }

        // Every other new path is a new document, however familiar it looks (DEC-001, DEC-002).
        let document_id = ids.document_id();
        let revision_id = ids.revision_id();
        let hashed_tombstones = tombstones
            .iter()
            .filter(|t| t.revisions.iter().any(|r| r.content_hash == hash))
            .count();
        for tombstone in &tombstones {
            let path_match = tombstone.path == entry.path;
            let hash_match = tombstone
                .revisions
                .iter()
                .find(|r| r.content_hash == hash)
                .map(|r| r.revision_id);
            let proposal = match (path_match, hash_match) {
                (true, Some(revision)) => Some((
                    ContinuityKind::Revival,
                    vec![
                        ContinuityBasis::PathMatch,
                        ContinuityBasis::HashMatchRevision(revision),
                    ],
                    ContinuityRank::High,
                    "revival-path-and-hash",
                )),
                (true, None) => Some((
                    ContinuityKind::PathReuse,
                    vec![ContinuityBasis::PathMatch],
                    ContinuityRank::Low,
                    "path-reuse",
                )),
                (false, Some(revision)) if hashed_tombstones == 1 => Some((
                    ContinuityKind::Revival,
                    vec![ContinuityBasis::HashMatchRevision(revision)],
                    ContinuityRank::Medium,
                    "revival-hash-only",
                )),
                _ => None,
            };
            if let Some((kind, basis, rank, rule)) = proposal {
                outcome.continuity_hypotheses.push(ContinuityHypothesis::new(
                    tombstone.document_id,
                    document_id,
                    kind,
                    basis,
                    rank,
                    rule,
                )?);
            }
        }
        outcome.observations.push(RevisionObservation {
            document_id,
            revision_id,
            observed_path: entry.path.clone(),
            source_modified_at: entry.modified_at,
        });
        outcome.created.push(NewDocument {
            document_id,
            revision_id,
            path: entry.path,
            content: entry.content,
        });
    }

    // Observed absent and not renamed: tombstone (terminal for automatic processing, DEC-001).
    for document in disappeared {
        if !renamed.contains(&document.document_id) {
            outcome.tombstones.push(Tombstone {
                document_id: document.document_id,
                last_path: document.path.clone(),
            });
        }
    }

    Ok(outcome)
}

/// The previous state or the scan is not usable as given. These are caller bugs or a corrupt
/// store, never a reason to guess.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// The scan belongs to a different source root than the previous state.
    #[error("scan is for source root {scan} but the previous state is for {previous}")]
    RootMismatch {
        /// Root of the previous state.
        previous: SourceRootId,
        /// Root of the scan.
        scan: SourceRootId,
    },
    /// Two live documents claim the same path.
    #[error("two live documents share the path {0}")]
    DuplicateLivePath(VaultPath),
    /// A document's active revision is not among its revisions.
    #[error("document {0} names an active revision it does not have")]
    UnknownActiveRevision(DocumentId),
    /// A hypothesis could not be built (a bug in the matching rules).
    #[error("invalid continuity hypothesis: {0}")]
    InvalidHypothesis(#[from] nie_domain::ContinuityError),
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

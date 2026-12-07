use nie_domain::{
    ContentHash, ContinuityHypothesis, DocumentId, ParsedDocument, RawSource, RevisionId,
    RevisionStatus, SourceRootId, VaultPath,
};

/// Everything one scan decided, ready to be written in a single transaction (contract P3).
///
/// The composition root builds this from a scan outcome and the parses of the new revisions.
/// Storage checks its internal consistency and applies it atomically; it does not decide
/// anything about identity.
#[derive(Debug, Clone)]
pub struct ScanCommit {
    /// The registered source root the scan belongs to.
    pub source_root_id: SourceRootId,
    /// When the scan started, in Unix milliseconds.
    pub started_at_ms: i64,
    /// When the scan finished, in Unix milliseconds. Also stamps the rows it creates.
    pub finished_at_ms: i64,
    /// Documents seen for the first time, each with its first revision.
    pub created: Vec<NewDocumentRecord>,
    /// New revisions of known documents.
    pub new_revisions: Vec<RevisionRecord>,
    /// Known documents whose bytes returned to an earlier revision (I4).
    pub reactivated: Vec<Reactivation>,
    /// Unique-hash renames.
    pub renames: Vec<RenameRecord>,
    /// Documents observed absent.
    pub tombstones: Vec<TombstoneRecord>,
    /// One per file seen (I5).
    pub observations: Vec<ObservationRecord>,
    /// Candidate continuity links; they never change identity (DEC-001).
    pub hypotheses: Vec<ContinuityHypothesis>,
    /// The parse of every newly decoded revision in this commit.
    pub parses: Vec<ParseRecord>,
    /// Scan issues, kept as text (too-large files, unreadable paths, skipped symlinks, ...).
    pub issues: Vec<String>,
}

impl ScanCommit {
    /// An empty commit for a scan of `source_root_id`.
    pub fn empty(source_root_id: SourceRootId, started_at_ms: i64, finished_at_ms: i64) -> Self {
        Self {
            source_root_id,
            started_at_ms,
            finished_at_ms,
            created: Vec::new(),
            new_revisions: Vec::new(),
            reactivated: Vec::new(),
            renames: Vec::new(),
            tombstones: Vec::new(),
            observations: Vec::new(),
            hypotheses: Vec::new(),
            parses: Vec::new(),
            issues: Vec::new(),
        }
    }
}

/// A new document with its first revision.
#[derive(Debug, Clone)]
pub struct NewDocumentRecord {
    /// Its identity.
    pub document_id: DocumentId,
    /// Where it lives, relative to the root.
    pub path: VaultPath,
    /// Its first revision (the revision's `document_id` must be this document).
    pub revision: RevisionRecord,
}

/// One revision to store.
#[derive(Debug, Clone)]
pub struct RevisionRecord {
    /// The revision's identity.
    pub revision_id: RevisionId,
    /// The document it belongs to.
    pub document_id: DocumentId,
    /// Its bytes, or for an oversized file only the hash and length.
    pub payload: RevisionPayload,
}

/// The content of a revision as storage keeps it.
#[derive(Debug, Clone)]
pub enum RevisionPayload {
    /// Valid UTF-8. `bom_len` is 0 or 3 and must match the bytes.
    Decoded {
        /// The exact bytes.
        raw: RawSource,
        /// Length of the leading BOM.
        bom_len: u64,
    },
    /// Not decodable (D1, D5). Bytes kept, never parsed.
    Undecodable {
        /// The exact bytes.
        raw: RawSource,
    },
    /// Contains NUL bytes (D6). Bytes kept, never parsed.
    BinarySuspect {
        /// The exact bytes.
        raw: RawSource,
    },
    /// Above the size cap (D7, DEC-005): only the hash and length exist.
    TooLarge {
        /// Hash over the raw bytes.
        content_hash: ContentHash,
        /// Raw length in bytes.
        byte_length: u64,
    },
}

impl RevisionPayload {
    /// The status this payload implies.
    pub fn status(&self) -> RevisionStatus {
        match self {
            RevisionPayload::Decoded { .. } => RevisionStatus::Decoded,
            RevisionPayload::Undecodable { .. } => RevisionStatus::Undecodable,
            RevisionPayload::BinarySuspect { .. } => RevisionStatus::BinarySuspect,
            RevisionPayload::TooLarge { .. } => RevisionStatus::TooLarge,
        }
    }

    /// Hash over the raw bytes.
    pub fn content_hash(&self) -> ContentHash {
        match self {
            RevisionPayload::Decoded { raw, .. }
            | RevisionPayload::Undecodable { raw }
            | RevisionPayload::BinarySuspect { raw } => *raw.content_hash(),
            RevisionPayload::TooLarge { content_hash, .. } => *content_hash,
        }
    }

    /// Raw length in bytes.
    pub fn byte_length(&self) -> u64 {
        match self {
            RevisionPayload::Decoded { raw, .. }
            | RevisionPayload::Undecodable { raw }
            | RevisionPayload::BinarySuspect { raw } => raw.len(),
            RevisionPayload::TooLarge { byte_length, .. } => *byte_length,
        }
    }

    /// The bytes, when storage keeps them.
    pub fn raw(&self) -> Option<&RawSource> {
        match self {
            RevisionPayload::Decoded { raw, .. }
            | RevisionPayload::Undecodable { raw }
            | RevisionPayload::BinarySuspect { raw } => Some(raw),
            RevisionPayload::TooLarge { .. } => None,
        }
    }
}

/// A known document whose active revision becomes an existing earlier one.
#[derive(Debug, Clone)]
pub struct Reactivation {
    /// The document.
    pub document_id: DocumentId,
    /// The existing revision that becomes active again.
    pub revision_id: RevisionId,
}

/// A rename: same document, new path.
#[derive(Debug, Clone)]
pub struct RenameRecord {
    /// The document.
    pub document_id: DocumentId,
    /// Its new path.
    pub new_path: VaultPath,
}

/// A document observed absent.
#[derive(Debug, Clone)]
pub struct TombstoneRecord {
    /// The document.
    pub document_id: DocumentId,
}

/// One file seen by the scan (I5).
#[derive(Debug, Clone)]
pub struct ObservationRecord {
    /// The document.
    pub document_id: DocumentId,
    /// The revision observed.
    pub revision_id: RevisionId,
    /// The path it was observed at.
    pub observed_path: VaultPath,
    /// Source modification time in Unix milliseconds, when known.
    pub source_modified_at_ms: Option<i64>,
}

/// The parse of one revision.
#[derive(Debug, Clone)]
pub struct ParseRecord {
    /// The revision that was parsed.
    pub revision_id: RevisionId,
    /// The validated result.
    pub parsed: ParsedDocument,
}

/// What a successful commit returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanReceipt {
    /// Id of the stored scan run.
    pub scan_id: i64,
}

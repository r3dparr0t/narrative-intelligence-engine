use std::path::PathBuf;

use nie_domain::{
    BlockId, BlockTreeError, DocumentId, EntityCandidateId, EntityId, EntityLinkId, HypothesisId,
    MembershipCandidateId, MembershipId, MentionId, MotifCandidateId, MotifId, MotifLinkId,
    OccurrenceId, RelationCandidateId, RelationEvidenceId, RelationId, RelationLinkId, RevisionId,
    SourceRootId, StoryId, StoryLinkId,
};

use crate::blob::BlobError;

/// Why a store operation failed. Nothing is partially applied when an error is returned from
/// a commit (SOURCE_CONTRACT P3).
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite reported an error (constraint violations included).
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The blob store failed.
    #[error("blob store error: {0}")]
    Blob(#[from] BlobError),
    /// A filesystem error outside the blob store.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Where it happened.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The data directory and a vault root contain one another (contract R2).
    #[error("the data directory {data_dir} and the vault {vault} overlap; NIE's data must live outside every vault")]
    VaultOverlap {
        /// The data directory (canonical).
        data_dir: PathBuf,
        /// The vault root (canonical).
        vault: PathBuf,
    },
    /// The database was written by a newer NIE.
    #[error("the database has schema version {found} but this build supports up to {supported}")]
    SchemaTooNew {
        /// Version found in the database.
        found: i64,
        /// Highest version this build knows.
        supported: i64,
    },
    /// The source root is not registered.
    #[error("source root {0} is not registered")]
    UnknownRoot(SourceRootId),
    /// A document is not in the store.
    #[error("document {0} is not in the store")]
    UnknownDocument(DocumentId),
    /// The document is tombstoned. A tombstone is terminal for automatic processing (DEC-001),
    /// so it cannot be renamed, revised, reactivated or tombstoned again.
    #[error("document {0} is tombstoned and cannot be changed automatically")]
    NotLive(DocumentId),
    /// A revision is not in the store, or does not belong to the document it was named with.
    #[error("revision {0} is not in the store (or belongs to another document)")]
    UnknownRevision(RevisionId),
    /// A decoded revision was committed without its parse (contract P3).
    #[error("decoded revision {0} has no parse in this commit")]
    MissingParse(RevisionId),
    /// A parse was supplied for a revision that is not a freshly decoded one in this commit,
    /// or for a revision whose status does not allow parsing.
    #[error("revision {0} cannot take a parse here")]
    UnexpectedParse(RevisionId),
    /// A revision payload is internally inconsistent (for example a wrong BOM length).
    #[error("invalid revision payload for {revision}: {reason}")]
    InvalidPayload {
        /// The revision.
        revision: RevisionId,
        /// What is wrong.
        reason: String,
    },
    /// The revision has no stored bytes (an oversized file keeps only its hash).
    #[error("revision {0} has no stored bytes")]
    NoBytes(RevisionId),
    /// A story is not in the store.
    #[error("story {0} is not in the store")]
    UnknownStory(StoryId),
    /// A story membership is not in the store.
    #[error("story membership {0} is not in the store")]
    UnknownMembership(MembershipId),
    /// A story link is not in the store.
    #[error("story link {0} is not in the store")]
    UnknownStoryLink(StoryLinkId),
    /// A parsed block is not in the store.
    #[error("parsed block {0} is not in the store")]
    UnknownBlock(BlockId),
    /// The story operation does not fit the current records (already merged,
    /// already superseded, a split that moves nothing or everything, ...).
    #[error("story operation refused: {0}")]
    InvalidStoryOperation(String),
    /// A continuity hypothesis is not in the store.
    #[error("continuity hypothesis {0} is not in the store")]
    UnknownHypothesis(HypothesisId),
    /// The continuity judgement does not fit the current records (the same
    /// decision recorded twice, ...).
    #[error("continuity judgement refused: {0}")]
    InvalidContinuityOperation(String),
    /// A story-membership candidate is not in the store.
    #[error("story-membership candidate {0} is not in the store")]
    UnknownMembershipCandidate(MembershipCandidateId),
    /// An entity candidate is not in the store.
    #[error("entity candidate {0} is not in the store")]
    UnknownEntityCandidate(EntityCandidateId),
    /// A relation candidate is not in the store.
    #[error("relation candidate {0} is not in the store")]
    UnknownRelationCandidate(RelationCandidateId),
    /// The entity or relation judgement does not fit the current records
    /// (already accepted, the same decision recorded twice, ...).
    #[error("entity judgement refused: {0}")]
    InvalidEntityOperation(String),
    /// An accepted entity is not in the store (DEC-027: only accepted
    /// entities are filterable, so a candidate id is unknown here).
    #[error("entity {0} is not in the store")]
    UnknownEntity(EntityId),
    /// An accepted motif is not in the store.
    #[error("motif {0} is not in the store")]
    UnknownMotif(MotifId),
    /// An entity merge/split link is not in the store (DEC-029).
    #[error("entity link {0} is not in the store")]
    UnknownEntityLink(EntityLinkId),
    /// An entity mention is not in the store (DEC-029).
    #[error("entity mention {0} is not in the store")]
    UnknownMention(MentionId),
    /// A motif merge/split link is not in the store (DEC-029).
    #[error("motif link {0} is not in the store")]
    UnknownMotifLink(MotifLinkId),
    /// A motif occurrence is not in the store (DEC-029).
    #[error("motif occurrence {0} is not in the store")]
    UnknownOccurrence(OccurrenceId),
    /// A motif candidate is not in the store.
    #[error("motif candidate {0} is not in the store")]
    UnknownMotifCandidate(MotifCandidateId),
    /// An accepted relation is not in the store (DEC-032: only
    /// accepted relations merge, so a candidate id is unknown here).
    #[error("relation {0} is not in the store")]
    UnknownRelation(RelationId),
    /// A relation merge/split link is not in the store (DEC-032).
    #[error("relation link {0} is not in the store")]
    UnknownRelationLink(RelationLinkId),
    /// A relation evidence row is not in the store (DEC-032).
    #[error("relation evidence {0} is not in the store")]
    UnknownRelationEvidence(RelationEvidenceId),
    /// The relation judgement does not fit the current records
    /// (already merged, a split that moves nothing or everything,
    /// onto a rejected or accepted triple, ...).
    #[error("relation judgement refused: {0}")]
    InvalidRelationOperation(String),
    /// No live document of the active vault sits under this source
    /// (DEC-031: a source is a top-level folder, or `.` for the root).
    #[error("source {0} has no live documents in this vault")]
    UnknownSource(String),
    /// No accepted relation carries this predicate (DEC-031: only
    /// accepted relations are filterable by type).
    #[error("no accepted relation has the type {0}")]
    UnknownRelationType(String),
    /// A search filter does not fit together (DEC-031: an inverted
    /// modified-date range).
    #[error("search filter refused: {0}")]
    InvalidSearchFilter(String),
    /// The motif judgement does not fit the current records (already
    /// accepted, the same decision recorded twice, ...).
    #[error("motif judgement refused: {0}")]
    InvalidMotifOperation(String),
    /// A stored row could not be read back (corruption or a bug).
    #[error("corrupt row: {0}")]
    CorruptRow(String),
    /// A reloaded block tree does not match the stored bytes.
    #[error("stored block tree is invalid: {0}")]
    BlockTree(#[from] BlockTreeError),
}

/// A problem found by [`Store::verify`](crate::Store::verify).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntegrityProblem {
    /// A document's active revision is missing or belongs to another document.
    ActiveRevisionInvalid(DocumentId),
    /// A revision that should have its bytes has no blob.
    BlobMissing(RevisionId),
    /// A blob's bytes do not hash to its name.
    BlobCorrupt(RevisionId),
    /// A decoded revision has no parse at all.
    DecodedRevisionWithoutParse(RevisionId),
}

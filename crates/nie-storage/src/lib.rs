//! # nie-storage
//!
//! Persistence for the Narrative Intelligence Engine (SOURCE_CONTRACT §8, §9, §10).
//!
//! * a content-addressed **blob store** holding the exact raw bytes of every revision, so
//!   reconstruction never depends on the vault (R3);
//! * a **SQLite** database with explicit migrations;
//! * **atomic scan commits**: a revision, its parse and everything else a scan decided are
//!   written in one transaction or not at all (P3);
//! * the guarantee that NIE's data never lives inside a vault (R2).
//!
//! This crate depends on `nie-domain` only. It does not know about scanning or parsing: the
//! composition root turns a scan's outcome into a [`ScanCommit`].

#![forbid(unsafe_code)]

mod blob;
mod codec;
mod commit;
mod continuity;
mod embeddings;
mod entities;
mod error;
mod membership_candidates;
mod motifs;
mod schema;
mod store;
mod story;

pub use blob::{BlobError, BlobStore};
pub use commit::{
    NewDocumentRecord, ObservationRecord, ParseRecord, Reactivation, RenameRecord, RevisionPayload,
    RevisionRecord, ScanCommit, ScanReceipt, TombstoneRecord,
};
pub use continuity::{HypothesisDocument, HypothesisRecord};
pub use embeddings::{NewEmbeddingChunk, StoredEmbeddingChunk};
pub use entities::{
    EntityCandidateRecord, EntityPresenceRecord, EntityRecord, MentionRecord, NewEntityCandidate,
    NewMention, NewRelationCandidate, ProposalCounts, RelationCandidateRecord,
    RelationPresenceRecord, RelationRecord,
};
pub use error::{IntegrityProblem, StoreError};
pub use membership_candidates::{MembershipCandidateRecord, NewMembershipCandidate};
pub use motifs::{
    MotifBasis, MotifCandidateRecord, MotifPresenceRecord, MotifRecord, NewMotifCandidate,
    RecurrenceBasis, MAX_STORED_OCCURRENCES,
};
pub use schema::SCHEMA_VERSION;
pub use store::{
    Store, StoredDocument, StoredHypothesis, StoredObservation, StoredRevision, StoredRoot,
    BLOB_DIR, DATABASE_FILE,
};
pub use story::{BlockDocument, StoredBlock};

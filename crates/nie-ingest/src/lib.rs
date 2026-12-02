//! # nie-ingest
//!
//! Vault scanning, identity matching, and parsing interfaces (SOURCE_CONTRACT §10).
//!
//! This crate reads the filesystem but must not depend on `nie-storage`, SQLite,
//! or an async runtime (SOURCE_CONTRACT C2). Dependency edges are enforced by
//! `tests/dependency_edges.rs`.

#![forbid(unsafe_code)]

mod config;
mod identity;
mod parser;
mod scan;

pub use config::{IdentityConfig, ScanConfig};
pub use identity::{
    match_identity, ContinuityBasis, ContinuityHypothesis, ContinuityKind, ContinuityRank,
    DocumentLifecycle, DocumentState, NewDocument, NewRevision, PreviousState, Rename,
    RevisionObservation, ScanOutcome, Tombstone,
};
pub use parser::{
    parse, BlockKind, DiagnosticKind, ParseDiagnostic, ParsedBlock, ParsedDocument, ParserConfig,
};
pub use scan::{scan, FileEntry, ScanError, ScanIssue, ScanResult};

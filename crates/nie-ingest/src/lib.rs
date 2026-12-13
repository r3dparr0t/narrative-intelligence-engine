//! # nie-ingest
//!
//! Vault scanning, identity matching, and parsing interfaces (SOURCE_CONTRACT §10).
//!
//! This crate reads the filesystem but must not depend on `nie-storage`, SQLite,
//! or an async runtime (SOURCE_CONTRACT C2). Dependency edges are enforced by
//! `tests/dependency_edges.rs`. The shared vocabulary (blocks, spans, continuity
//! hypotheses, paths) lives in `nie-domain` so storage can persist it without depending
//! on this crate.

#![forbid(unsafe_code)]

mod config;
mod control;
mod identity;
mod parser;
mod scan;

pub use config::{IdentityConfig, ScanConfig};
pub use control::{Control, Flow, NoControl, Phase};
pub use identity::{
    match_identity, IdGenerator, IdentityError, KnownDocument, KnownRevision, NewDocument,
    NewRevision, PreviousState, ReactivatedRevision, Rename, RevisionObservation, ScanOutcome,
    Tombstone,
};
pub use parser::{parse, ParseError, ParserConfig};
pub use scan::{
    scan, scan_with, FileContent, FileEntry, ScanCoverage, ScanError, ScanIssue, ScanResult, UnobservedReason,
    UnobservedScope,
};

// The lifecycle of a document is a domain concept; it stays reachable from here.
pub use nie_domain::DocumentLifecycle;

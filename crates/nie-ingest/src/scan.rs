use std::path::PathBuf;
use std::time::SystemTime;

use nie_domain::ContentHash;

use crate::config::ScanConfig;

/// Scan a vault. Read-only: never writes to `config.root` (SOURCE_CONTRACT R1).
///
/// M0 implementation will be sequential and recursive.
pub fn scan(_config: &ScanConfig) -> Result<ScanResult, ScanError> {
    todo!("Milestone 0, step B: recursive read-only scan")
}

#[derive(Debug, Clone)]
pub struct ScanResult {
    pub entries: Vec<FileEntry>,
    pub issues: Vec<ScanIssue>,
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    /// Absolute, canonicalized once at scan time (SOURCE_CONTRACT R4).
    pub path: PathBuf,
    /// Over raw bytes (SOURCE_CONTRACT I1).
    pub content_hash: ContentHash,
    pub raw_len: u64,
    pub modified_at: Option<SystemTime>,
    /// Carried; the parser reads from here, not from disk.
    pub raw_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanIssue {
    /// DEC-005: reported, never silently skipped.
    TooLarge { path: PathBuf, size: u64, limit: u64 },
    Unreadable { path: PathBuf, message: String },
    SymlinkSkipped { path: PathBuf, target: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error("scan root does not exist: {0}")]
    RootMissing(PathBuf),
    #[error("scan root is not a directory: {0}")]
    RootNotDirectory(PathBuf),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

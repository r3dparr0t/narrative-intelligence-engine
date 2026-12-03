use std::path::PathBuf;
use std::time::SystemTime;

use nie_domain::{ContentHash, RawSource, SourceRootId, VaultPath};

use crate::config::ScanConfig;

/// Scan a vault. Read-only: never writes to `config.root` (SOURCE_CONTRACT R1).
///
/// M0 implementation will be sequential and recursive. Entries are sorted by path so that
/// two scans of the same state are identical (P2).
pub fn scan(_config: &ScanConfig) -> Result<ScanResult, ScanError> {
    todo!("Milestone 0, step B: recursive read-only scan")
}

/// Everything one scan produced. Plain values; nothing here touches storage (C2).
#[derive(Debug, Clone)]
pub struct ScanResult {
    /// The canonical absolute root, resolved once (R4). For display and diagnostics only:
    /// identity never uses it.
    pub root: PathBuf,
    /// Identity of the scanned root.
    pub source_root_id: SourceRootId,
    /// One entry per file read, sorted by path.
    pub entries: Vec<FileEntry>,
    /// Problems that did not stop the scan.
    pub issues: Vec<ScanIssue>,
}

/// One file seen by the scan.
#[derive(Debug, Clone)]
pub struct FileEntry {
    /// Path relative to the root, UTF-8, `/`-separated. This is the identity key.
    pub path: VaultPath,
    /// Source modification time, when the platform provides it.
    pub modified_at: Option<SystemTime>,
    /// The content, or its hash if the file is above the size cap.
    pub content: FileContent,
}

/// What the scan kept of a file.
#[derive(Debug, Clone)]
pub enum FileContent {
    /// The exact bytes (hash included, I1). The parser reads from here, not from disk.
    Read(RawSource),
    /// Above the size cap (DEC-005): hashed by streaming, not kept. It still counts as
    /// observed present, so its document keeps its identity.
    Oversized {
        /// Hash over the raw bytes.
        content_hash: ContentHash,
        /// Raw length in bytes.
        raw_len: u64,
    },
}

impl FileContent {
    /// Hash over the raw bytes, whichever form the content has.
    pub fn content_hash(&self) -> &ContentHash {
        match self {
            FileContent::Read(raw) => raw.content_hash(),
            FileContent::Oversized { content_hash, .. } => content_hash,
        }
    }

    /// Raw length in bytes.
    pub fn raw_len(&self) -> u64 {
        match self {
            FileContent::Read(raw) => raw.len(),
            FileContent::Oversized { raw_len, .. } => *raw_len,
        }
    }
}

/// A problem found during a scan. Reported, never silently dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanIssue {
    /// DEC-005: the file exceeds the cap; an `Oversized` entry accompanies this issue.
    TooLarge {
        /// Where the file is.
        path: VaultPath,
        /// Its size in bytes.
        size: u64,
        /// The configured cap.
        limit: u64,
    },
    /// The file could not be read; its document, if any, stays live (observed present).
    Unreadable {
        /// Where the file is.
        path: VaultPath,
        /// The OS error text.
        message: String,
    },
    /// A symlink was skipped (M0 never follows symlinks).
    SymlinkSkipped {
        /// Where the link is.
        path: VaultPath,
        /// What it points to.
        target: PathBuf,
    },
    /// A name that is not valid UTF-8 cannot be a `VaultPath`.
    NonUtf8Name {
        /// Lossy rendering, for display only.
        lossy: String,
    },
}

/// A failure that stops the whole scan.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// The configured root does not exist.
    #[error("scan root does not exist: {0}")]
    RootMissing(PathBuf),
    /// The configured root is not a directory.
    #[error("scan root is not a directory: {0}")]
    RootNotDirectory(PathBuf),
    /// An I/O error that cannot be recovered per file.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Where it happened.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

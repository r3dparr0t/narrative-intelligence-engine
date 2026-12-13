use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nie_domain::{ContentHash, ContentHasher, RawSource, SourceRootId, VaultPath};

use crate::config::ScanConfig;
use crate::control::{Control, Flow, NoControl, Phase};

/// Chunk size for hashing the remainder of an oversized file.
const STREAM_CHUNK: usize = 64 * 1024;

/// Scan a vault. Read-only: files are only ever opened for reading (SOURCE_CONTRACT R1).
///
/// The walk is sequential and recursive. Directory entries are visited in name order and the
/// final entries are sorted by [`VaultPath`], so two scans of the same state are identical (P2).
///
/// A file or directory that cannot be read becomes a [`ScanIssue::Unreadable`] and the scan
/// continues. That is **not** absence: whatever lived there was not observed, so the identity
/// step must not tombstone it.
pub fn scan(config: &ScanConfig) -> Result<ScanResult, ScanError> {
    scan_with(config, &NoControl)
}

/// [`scan`] that cooperates with a [`Control`]: it checks in between entries and between chunks of
/// a large file, reports how many files it has found, and ends with [`ScanError::Stopped`] — no
/// partial result — when asked to stop.
pub fn scan_with(config: &ScanConfig, control: &dyn Control) -> Result<ScanResult, ScanError> {
    if config.follow_symlinks {
        return Err(ScanError::FollowSymlinksUnsupported);
    }
    let root = match fs::canonicalize(&config.root) {
        Ok(root) => root,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ScanError::RootMissing(config.root.clone()));
        }
        Err(source) => {
            return Err(ScanError::Io {
                path: config.root.clone(),
                source,
            });
        }
    };
    let metadata = fs::metadata(&root).map_err(|source| ScanError::Io {
        path: root.clone(),
        source,
    })?;
    if !metadata.is_dir() {
        return Err(ScanError::RootNotDirectory(root));
    }

    let mut walker = Walker {
        control,
        config,
        extensions: config
            .include_extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_lowercase())
            .collect(),
        entries: Vec::new(),
        issues: Vec::new(),
        unobserved: Vec::new(),
    };
    walker.walk_dir(&root, &[])?;

    let Walker {
        mut entries,
        issues,
        unobserved,
        extensions,
        ..
    } = walker;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ScanResult {
        root,
        source_root_id: config.source_root_id,
        entries,
        issues,
        coverage: ScanCoverage::new(config.ignore.clone(), extensions, unobserved),
    })
}

struct Walker<'a> {
    control: &'a dyn Control,
    config: &'a ScanConfig,
    extensions: Vec<String>,
    entries: Vec<FileEntry>,
    issues: Vec<ScanIssue>,
    unobserved: Vec<UnobservedScope>,
}

impl Walker<'_> {
    /// `rel` holds the path segments below the root. Empty for the root itself.
    fn walk_dir(&mut self, dir: &Path, rel: &[String]) -> Result<(), ScanError> {
        let read = match fs::read_dir(dir) {
            Ok(read) => read,
            Err(source) => return self.directory_failed(dir, rel, source),
        };
        let mut children = Vec::new();
        for entry in read {
            match entry {
                Ok(entry) => children.push(entry),
                Err(source) => return self.directory_failed(dir, rel, source),
            }
        }
        children.sort_by_key(|entry| entry.file_name());

        for entry in children {
            if self.control.checkpoint() == Flow::Stop {
                return Err(ScanError::Stopped);
            }
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                self.issues.push(ScanIssue::NonUtf8Name {
                    lossy: join_lossy(rel, &file_name.to_string_lossy()),
                });
                continue;
            };
            let mut child_rel = rel.to_vec();
            child_rel.push(name.to_string());
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(e) => {
                    self.unreadable(&child_rel, e.to_string());
                    continue;
                }
            };

            if file_type.is_symlink() {
                if let Some(path) = self.vault_path(&child_rel) {
                    let target = fs::read_link(entry.path()).unwrap_or_default();
                    self.unobserved.push(UnobservedScope {
                        path: path.clone(),
                        reason: UnobservedReason::Symlink,
                    });
                    self.issues.push(ScanIssue::SymlinkSkipped { path, target });
                }
            } else if file_type.is_dir() {
                if self.config.ignore.iter().any(|ignored| ignored == name) {
                    continue;
                }
                self.walk_dir(&entry.path(), &child_rel)?;
            } else if file_type.is_file() && self.extension_included(name) {
                self.read_file(&entry.path(), &child_rel)?;
                self.control
                    .progress(Phase::Scanning, self.entries.len() as u64, None);
            }
        }
        Ok(())
    }

    fn directory_failed(
        &mut self,
        dir: &Path,
        rel: &[String],
        source: std::io::Error,
    ) -> Result<(), ScanError> {
        if rel.is_empty() {
            return Err(ScanError::Io {
                path: dir.to_path_buf(),
                source,
            });
        }
        self.unreadable(rel, source.to_string());
        Ok(())
    }

    fn unreadable(&mut self, rel: &[String], message: String) {
        if let Some(path) = self.vault_path(rel) {
            self.mark_unreadable(path, message);
        }
    }

    fn mark_unreadable(&mut self, path: VaultPath, message: String) {
        self.unobserved.push(UnobservedScope {
            path: path.clone(),
            reason: UnobservedReason::Unreadable,
        });
        self.issues.push(ScanIssue::Unreadable { path, message });
    }

    /// Build the identity path, reporting (not hiding) a name that cannot form one.
    fn vault_path(&mut self, rel: &[String]) -> Option<VaultPath> {
        match VaultPath::new(rel.join("/")) {
            Ok(path) => Some(path),
            Err(e) => {
                self.issues.push(ScanIssue::InvalidName {
                    lossy: rel.join("/"),
                    reason: e.to_string(),
                });
                None
            }
        }
    }

    fn extension_included(&self, name: &str) -> bool {
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| self.extensions.contains(&e.to_lowercase()))
    }

    /// Read one file. Memory is bounded by the cap: at most `cap + 1` bytes are held, and
    /// anything beyond is hashed in chunks and dropped (DEC-005).
    fn read_file(&mut self, path: &Path, rel: &[String]) -> Result<(), ScanError> {
        let Some(vault_path) = self.vault_path(rel) else {
            return Ok(());
        };
        let limit = self.config.max_file_size;
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(e) => {
                self.mark_unreadable(vault_path, e.to_string());
                return Ok(());
            }
        };
        let modified_at = file.metadata().ok().and_then(|m| m.modified().ok());

        let mut buffer = Vec::new();
        if let Err(e) = (&mut file).take(limit.saturating_add(1)).read_to_end(&mut buffer) {
            self.mark_unreadable(vault_path, e.to_string());
            return Ok(());
        }

        if buffer.len() as u64 <= limit {
            self.entries.push(FileEntry {
                path: vault_path,
                modified_at,
                content: FileContent::Read(RawSource::new(buffer)),
            });
            return Ok(());
        }

        // Above the cap: hash what we hold, stream the rest, keep no bytes.
        let mut hasher = ContentHasher::new();
        hasher.update(&buffer);
        let mut total = buffer.len() as u64;
        drop(buffer);
        let mut chunk = vec![0u8; STREAM_CHUNK];
        loop {
            if self.control.checkpoint() == Flow::Stop {
                return Err(ScanError::Stopped);
            }
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&chunk[..n]);
                    total += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.mark_unreadable(vault_path, e.to_string());
                    return Ok(());
                }
            }
        }
        self.issues.push(ScanIssue::TooLarge {
            path: vault_path.clone(),
            size: total,
            limit,
        });
        self.entries.push(FileEntry {
            path: vault_path,
            modified_at,
            content: FileContent::Oversized {
                content_hash: hasher.finalize(),
                raw_len: total,
            },
        });
        Ok(())
    }
}
fn join_lossy(rel: &[String], last: &str) -> String {
    let mut parts: Vec<&str> = rel.iter().map(String::as_str).collect();
    parts.push(last);
    parts.join("/")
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
    /// What this scan can and cannot conclude about absence (DEC-008). The identity step must
    /// ask this, never infer absence from a missing entry.
    pub coverage: ScanCoverage,
}

/// Why a path could not be observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnobservedReason {
    /// The file or directory could not be read.
    Unreadable,
    /// A symlink stands at this path and was not followed.
    Symlink,
}

/// A path whose state is unknown to this scan: the path itself and everything beneath it.
/// For a file there is nothing beneath it, so the rule is the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnobservedScope {
    /// The unobserved path.
    pub path: VaultPath,
    /// Why it could not be observed.
    pub reason: UnobservedReason,
}

/// What one scan observed with confidence, and what it could not (DEC-008).
///
/// A known path is in exactly one of three states after a scan: present (it has an entry),
/// **observed absent**, or unknown. Only the middle one may lead to a tombstone.
/// [`ScanCoverage::can_conclude_absent`] answers whether "no entry" means absent.
///
/// Names that are not valid UTF-8 (or otherwise invalid) cannot equal any recorded path, so
/// they hide nothing that was ever recorded; they are reported as issues but create no scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanCoverage {
    ignored_dir_names: Vec<String>,
    extensions: Vec<String>,
    unobserved: Vec<UnobservedScope>,
}

impl ScanCoverage {
    /// Build a coverage description. The scanner does this itself; the constructor is public
    /// so identity tests can state coverage directly, without depending on filesystem
    /// permissions.
    pub fn new(
        ignored_dir_names: Vec<String>,
        extensions: Vec<String>,
        mut unobserved: Vec<UnobservedScope>,
    ) -> Self {
        unobserved.sort_by(|a, b| a.path.cmp(&b.path));
        unobserved.dedup();
        Self {
            ignored_dir_names,
            extensions: extensions
                .into_iter()
                .map(|e| e.trim_start_matches('.').to_lowercase())
                .collect(),
            unobserved,
        }
    }

    /// Scopes the scan could not observe, sorted by path.
    pub fn unobserved(&self) -> &[UnobservedScope] {
        &self.unobserved
    }

    /// True when the path lies under a directory the configuration excludes, or has an
    /// extension the configuration does not include. Such a path is not scanned, so its
    /// absence from the entries says nothing about the file.
    pub fn is_excluded_by_configuration(&self, path: &VaultPath) -> bool {
        let segments: Vec<&str> = path.as_str().split('/').collect();
        let (name, dirs) = match segments.split_last() {
            Some(parts) => parts,
            None => return false,
        };
        if dirs.iter().any(|d| self.ignored_dir_names.iter().any(|i| i == d)) {
            return true;
        }
        let included = std::path::Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| self.extensions.contains(&e.to_lowercase()));
        !included
    }

    /// True when the path (or one of its ancestors) was seen but could not be observed.
    pub fn is_unobserved(&self, path: &VaultPath) -> bool {
        self.unobserved.iter().any(|scope| {
            let scope = scope.path.as_str();
            let path = path.as_str();
            path == scope
                || path
                    .strip_prefix(scope)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Whether "this path has no entry" may be read as "this path is absent" (DEC-008).
    /// False for configuration-excluded paths and for anything unobserved.
    pub fn can_conclude_absent(&self, path: &VaultPath) -> bool {
        !self.is_excluded_by_configuration(path) && !self.is_unobserved(path)
    }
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
    /// The file or directory could not be read. This is **not** absence: a document at this
    /// path, or beneath this directory, was not observed, so it must not be tombstoned.
    /// The same path appears as an [`UnobservedScope`] in the scan's coverage.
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
    /// A UTF-8 name that still cannot form a valid `VaultPath`.
    InvalidName {
        /// The name as seen.
        lossy: String,
        /// Why it was rejected.
        reason: String,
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
    /// The scan was stopped on request. No partial result exists.
    #[error("the scan was stopped")]
    Stopped,
    /// `follow_symlinks = true` is not implemented in Milestone 0 (contract §13 item 16).
    #[error("following symlinks is not supported in Milestone 0")]
    FollowSymlinksUnsupported,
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

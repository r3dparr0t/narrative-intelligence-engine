use std::path::PathBuf;

use nie_domain::SourceRootId;

/// Filesystem scan configuration.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    /// Folder to scan. Canonicalized once, at scan time (SOURCE_CONTRACT R4).
    pub root: PathBuf,
    /// Identity of this root. Document paths are stored relative to it, so moving the
    /// folder on disk does not change any document's identity.
    pub source_root_id: SourceRootId,
    /// M0: `["md"]`. `.txt` pending SOURCE_CONTRACT §13 item 15.
    pub include_extensions: Vec<String>,
    /// M0: 16 MiB (DEC-005). A larger file is hashed by streaming and recorded as an
    /// oversized entry plus a `TooLarge` issue; it is never read whole or silently skipped.
    pub max_file_size: u64,
    /// Directory names to skip. Default: `.git`, `.obsidian`, `.trash`.
    pub ignore: Vec<String>,
    /// M0: `false` (SOURCE_CONTRACT §13 item 16 still open). `true` is not implemented yet.
    pub follow_symlinks: bool,
}

impl ScanConfig {
    /// Defaults for Milestone 0.
    pub fn new(root: PathBuf, source_root_id: SourceRootId) -> Self {
        Self {
            root,
            source_root_id,
            include_extensions: vec!["md".to_string()],
            max_file_size: 16 * 1024 * 1024,
            ignore: vec![".git".into(), ".obsidian".into(), ".trash".into()],
            follow_symlinks: false,
        }
    }
}

/// Identity matching configuration.
///
/// M0 is empty. `move_and_edit` requires a similarity measure (DEC-002), which is not configured.
#[derive(Debug, Clone, Default)]
pub struct IdentityConfig {}

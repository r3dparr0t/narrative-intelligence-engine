use std::path::PathBuf;

/// Filesystem scan configuration.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub root: PathBuf,
    /// M0: `["md"]`. `.txt` pending SOURCE_CONTRACT §13 item 15.
    pub include_extensions: Vec<String>,
    /// M0: 16 MiB (DEC-005). Files above this produce a `TooLarge` issue, never a silent skip.
    pub max_file_size: u64,
    /// Default: `.git`, `.obsidian`, `.trash`.
    pub ignore: Vec<String>,
    /// M0: `false` (SOURCE_CONTRACT §13 item 16 still open).
    pub follow_symlinks: bool,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            root: PathBuf::new(),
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

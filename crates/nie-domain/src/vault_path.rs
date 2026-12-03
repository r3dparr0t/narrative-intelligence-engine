use std::fmt;

/// A path **relative to its source root**, UTF-8, with `/` separators.
///
/// This is the persisted form of a document's location and the key identity matching
/// compares across scans (contract §5.3). It is deliberately not absolute: moving the vault
/// folder on disk (a different Termux or sync path) must not turn every document into
/// "disappeared plus new".
///
/// No Unicode normalization is applied: two spellings of the same Persian name are two
/// different paths, exactly as the filesystem reports them.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultPath(String);

/// Why a string is not a valid [`VaultPath`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultPathError {
    /// The path is empty.
    #[error("vault path is empty")]
    Empty,
    /// The path is absolute.
    #[error("vault path must be relative to its root: {0:?}")]
    Absolute(String),
    /// A segment is empty (a leading, trailing, or doubled `/`).
    #[error("vault path has an empty segment: {0:?}")]
    EmptySegment(String),
    /// A segment is `.` or `..`.
    #[error("vault path has a relative segment: {0:?}")]
    DotSegment(String),
    /// The path contains a NUL character.
    #[error("vault path contains a NUL character")]
    Nul,
}

impl VaultPath {
    /// Validate and wrap a relative path.
    pub fn new(path: impl Into<String>) -> Result<Self, VaultPathError> {
        let path = path.into();
        if path.is_empty() {
            return Err(VaultPathError::Empty);
        }
        if path.contains('\0') {
            return Err(VaultPathError::Nul);
        }
        if path.starts_with('/') {
            return Err(VaultPathError::Absolute(path));
        }
        for segment in path.split('/') {
            if segment.is_empty() {
                return Err(VaultPathError::EmptySegment(path));
            }
            if segment == "." || segment == ".." {
                return Err(VaultPathError::DotSegment(path));
            }
        }
        Ok(Self(path))
    }

    /// The path text, `/`-separated.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The last segment.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }
}

impl fmt::Debug for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VaultPath({:?})", self.0)
    }
}

impl fmt::Display for VaultPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

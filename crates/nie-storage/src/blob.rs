use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nie_domain::{ContentHash, RawSource};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A content-addressed store of exact raw bytes (SOURCE_CONTRACT R3).
///
/// A blob is named by the hash of its bytes, so storing the same bytes twice is one file and
/// reading verifies what comes back. Layout: `<root>/<first two hex digits>/<full hex hash>`.
#[derive(Debug, Clone)]
pub struct BlobStore {
    root: PathBuf,
}

/// Why a blob operation failed.
#[derive(Debug, thiserror::Error)]
pub enum BlobError {
    /// A filesystem error.
    #[error("blob I/O error at {path}: {source}")]
    Io {
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// No blob has this hash.
    #[error("no blob for {0}")]
    Missing(ContentHash),
    /// The stored bytes do not hash to the name of the blob.
    #[error("blob {expected} is corrupt: its bytes hash to {actual}")]
    Corrupt {
        /// The hash the blob is named by.
        expected: ContentHash,
        /// The hash of the bytes actually found.
        actual: ContentHash,
    },
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> BlobError + '_ {
    move |source| BlobError::Io {
        path: path.to_path_buf(),
        source,
    }
}

impl BlobStore {
    /// Open (creating it if needed) a blob store rooted at `root`.
    pub fn open(root: PathBuf) -> Result<Self, BlobError> {
        fs::create_dir_all(&root).map_err(io_error(&root))?;
        Ok(Self { root })
    }

    /// Store the exact bytes. Idempotent; the file appears atomically: the bytes are written
    /// and synced to a temporary file in the same directory, then renamed into place.
    pub fn put(&self, raw: &RawSource) -> Result<(), BlobError> {
        let path = self.path_of(raw.content_hash());
        if path.is_file() {
            return Ok(());
        }
        let directory = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.clone());
        fs::create_dir_all(&directory).map_err(io_error(&directory))?;

        let temporary = directory.join(format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            raw.content_hash().to_hex()
        ));
        let written = (|| -> std::io::Result<()> {
            let mut file = File::create(&temporary)?;
            file.write_all(raw.bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(source) = written {
            let _ = fs::remove_file(&temporary);
            return Err(BlobError::Io {
                path: temporary,
                source,
            });
        }
        if let Err(source) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(BlobError::Io { path, source });
        }
        // Make the rename itself durable where the platform allows it.
        if let Ok(dir) = File::open(&directory) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    /// Read a blob back, verifying that its bytes hash to its name.
    pub fn get(&self, hash: &ContentHash) -> Result<RawSource, BlobError> {
        let path = self.path_of(hash);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(BlobError::Missing(*hash));
            }
            Err(source) => return Err(BlobError::Io { path, source }),
        };
        let raw = RawSource::new(bytes);
        if raw.content_hash() != hash {
            return Err(BlobError::Corrupt {
                expected: *hash,
                actual: *raw.content_hash(),
            });
        }
        Ok(raw)
    }

    /// Whether a blob with this hash exists.
    pub fn contains(&self, hash: &ContentHash) -> bool {
        self.path_of(hash).is_file()
    }

    /// Where the blob with this hash lives (it may not exist).
    pub fn path_of(&self, hash: &ContentHash) -> PathBuf {
        let hex = hash.to_hex();
        self.root.join(&hex[..2]).join(hex)
    }

    /// The directory the store is rooted at.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

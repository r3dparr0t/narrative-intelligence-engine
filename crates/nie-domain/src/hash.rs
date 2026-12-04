use std::fmt;

/// Identifier of the hash algorithm, stored beside every digest (contract I1)
/// so the algorithm can change later without ambiguity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HashAlgo {
    /// BLAKE3 with a 256-bit output.
    Blake3_256,
}

impl HashAlgo {
    /// Stable textual identifier for persistence.
    pub fn id(self) -> &'static str {
        match self {
            HashAlgo::Blake3_256 => "blake3-256",
        }
    }
}

/// A content hash over **raw file bytes** (contract I1, I2).
///
/// The only constructor that hashes data is [`ContentHash::of_raw_bytes`]; there is
/// deliberately no way to hash decoded or normalized text.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentHash {
    algo: HashAlgo,
    digest: [u8; 32],
}

impl ContentHash {
    /// Hash exactly the given raw bytes.
    pub fn of_raw_bytes(bytes: &[u8]) -> Self {
        Self {
            algo: HashAlgo::Blake3_256,
            digest: *blake3::hash(bytes).as_bytes(),
        }
    }

    /// Rebuild a hash read back from storage.
    pub fn from_parts(algo: HashAlgo, digest: [u8; 32]) -> Self {
        Self { algo, digest }
    }

    /// The algorithm that produced the digest.
    pub fn algo(&self) -> HashAlgo {
        self.algo
    }

    /// The raw digest bytes.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Lowercase hexadecimal digest.
    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(64);
        for b in self.digest {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 0x0f) as usize] as char);
        }
        s
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.algo.id(), self.to_hex())
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Incremental form of [`ContentHash::of_raw_bytes`], for files too large to hold in memory
/// (DEC-005). Feeding the same bytes in any chunking yields the same hash as hashing them at
/// once. It performs no I/O: the caller reads, this only hashes.
#[derive(Clone, Default)]
pub struct ContentHasher {
    inner: blake3::Hasher,
}

impl ContentHasher {
    /// Start an empty hash.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed the next chunk of raw bytes.
    pub fn update(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    /// Finish and return the hash over everything fed so far.
    pub fn finalize(self) -> ContentHash {
        ContentHash {
            algo: HashAlgo::Blake3_256,
            digest: *self.inner.finalize().as_bytes(),
        }
    }
}

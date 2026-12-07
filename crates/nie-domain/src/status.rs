/// What became of a revision's bytes (SOURCE_CONTRACT §3, D1, D6, D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RevisionStatus {
    /// Valid UTF-8; decoded and parsed.
    Decoded,
    /// Not valid UTF-8, or a UTF-16 file (D1, D5). Stored, never parsed.
    Undecodable,
    /// Contains NUL bytes (D6). Stored, never parsed.
    BinarySuspect,
    /// Above the size cap (D7, DEC-005): hash and length only, no bytes, no parse.
    TooLarge,
}

impl RevisionStatus {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            RevisionStatus::Decoded => "decoded",
            RevisionStatus::Undecodable => "undecodable",
            RevisionStatus::BinarySuspect => "binary_suspect",
            RevisionStatus::TooLarge => "too_large",
        }
    }

    /// Inverse of [`RevisionStatus::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "decoded" => RevisionStatus::Decoded,
            "undecodable" => RevisionStatus::Undecodable,
            "binary_suspect" => RevisionStatus::BinarySuspect,
            "too_large" => RevisionStatus::TooLarge,
            _ => return None,
        })
    }

    /// The status a decode failure leads to.
    pub fn from_decode_error(error: &crate::DecodeError) -> Self {
        match error {
            crate::DecodeError::BinarySuspect { .. } => RevisionStatus::BinarySuspect,
            crate::DecodeError::Utf16Bom | crate::DecodeError::InvalidUtf8 { .. } => {
                RevisionStatus::Undecodable
            }
        }
    }

    /// Whether the exact bytes are kept in NIE's blob store (contract R3).
    pub fn keeps_bytes(self) -> bool {
        !matches!(self, RevisionStatus::TooLarge)
    }
}

/// Whether a document is currently observed (SOURCE_CONTRACT §5.3, DEC-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentLifecycle {
    /// Observed at the previous scan.
    Live,
    /// Observed absent. Terminal for automatic processing.
    Tombstoned,
}

impl DocumentLifecycle {
    /// Stable text for persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            DocumentLifecycle::Live => "live",
            DocumentLifecycle::Tombstoned => "tombstoned",
        }
    }

    /// Inverse of [`DocumentLifecycle::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "live" => Some(DocumentLifecycle::Live),
            "tombstoned" => Some(DocumentLifecycle::Tombstoned),
            _ => None,
        }
    }
}

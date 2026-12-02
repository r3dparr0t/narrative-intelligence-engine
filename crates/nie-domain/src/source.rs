use std::fmt;

use crate::{ContentHash, DecodedSpan, RawSpan, SpanError};

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// The exact bytes of a file plus their content hash. Immutable (contract §1).
#[derive(Clone, PartialEq, Eq)]
pub struct RawSource {
    bytes: Vec<u8>,
    hash: ContentHash,
}

impl RawSource {
    /// Take ownership of file bytes and hash them (contract I1).
    pub fn new(bytes: Vec<u8>) -> Self {
        let hash = ContentHash::of_raw_bytes(&bytes);
        Self { bytes, hash }
    }

    /// The exact bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Length in bytes.
    pub fn len(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// True for a zero-byte file.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Hash of the raw bytes.
    pub fn content_hash(&self) -> &ContentHash {
        &self.hash
    }
}

impl fmt::Debug for RawSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawSource({} bytes, {})", self.bytes.len(), self.hash)
    }
}

/// Why a file is not decodable in Milestone 0 (contract §3). Never repaired, never lossy.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// A UTF-16 byte-order mark was found (contract D5).
    #[error("UTF-16 byte-order mark found; only UTF-8 is supported")]
    Utf16Bom,
    /// A NUL byte was found (contract D6).
    #[error("NUL byte at raw offset {raw_offset}; file is binary-suspect")]
    BinarySuspect {
        /// Raw offset of the first NUL.
        raw_offset: u64,
    },
    /// Bytes are not valid UTF-8 (contract D1).
    #[error("invalid UTF-8 at raw offset {raw_offset}")]
    InvalidUtf8 {
        /// Raw offset where the valid prefix ends.
        raw_offset: u64,
    },
}

/// A failed decode. Returns ownership of the raw bytes so the caller can still store
/// an `undecodable` revision.
#[derive(Debug)]
pub struct DecodeFailure {
    /// Why decoding failed.
    pub error: DecodeError,
    /// The untouched raw source.
    pub raw: RawSource,
}

/// Raw source interpreted as UTF-8 with the BOM (if any) excluded.
///
/// Decoded text performs **no** normalization and **no** line-ending conversion
/// (contract D4), so `decoded_offset = raw_offset - bom_len` (contract D3).
/// This type owns the Raw ↔ Decoded conversion and is the only way to mint
/// [`RawSpan`]s and [`DecodedSpan`]s.
#[derive(Debug, Clone)]
pub struct DecodedSource {
    raw: RawSource,
    bom_len: u64,
    text: String,
}

impl DecodedSource {
    /// Decode raw bytes, applying contract D1, D2, D5, D6 in that order of precedence:
    /// UTF-16 BOM, then NUL bytes, then UTF-8 validity.
    pub fn decode(raw: RawSource) -> Result<Self, DecodeFailure> {
        let bytes = raw.bytes();
        let error = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
            Some(DecodeError::Utf16Bom)
        } else if let Some(pos) = bytes.iter().position(|&b| b == 0) {
            Some(DecodeError::BinarySuspect {
                raw_offset: pos as u64,
            })
        } else {
            match std::str::from_utf8(bytes) {
                Ok(_) => None,
                Err(e) => Some(DecodeError::InvalidUtf8 {
                    raw_offset: e.valid_up_to() as u64,
                }),
            }
        };
        if let Some(error) = error {
            return Err(DecodeFailure { error, raw });
        }

        let bom_len = if bytes.starts_with(&UTF8_BOM) {
            UTF8_BOM.len()
        } else {
            0
        };
        // Already validated above; the typed fallback keeps this path panic-free and
        // never falls back to a lossy conversion.
        let text = match String::from_utf8(bytes[bom_len..].to_vec()) {
            Ok(text) => text,
            Err(e) => {
                let raw_offset = (bom_len + e.utf8_error().valid_up_to()) as u64;
                return Err(DecodeFailure {
                    error: DecodeError::InvalidUtf8 { raw_offset },
                    raw,
                });
            }
        };
        Ok(Self {
            raw,
            bom_len: bom_len as u64,
            text,
        })
    }

    /// The untouched raw source.
    pub fn raw(&self) -> &RawSource {
        &self.raw
    }

    /// Decoded text: raw minus BOM, byte for byte otherwise.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Length of the leading BOM in bytes (0 or 3).
    pub fn bom_len(&self) -> u64 {
        self.bom_len
    }

    /// Raw length in bytes.
    pub fn raw_len(&self) -> u64 {
        self.raw.len()
    }

    /// Decoded length in bytes.
    pub fn decoded_len(&self) -> u64 {
        self.text.len() as u64
    }

    /// Whether a raw offset lies on a boundary usable by evidence (contract S4):
    /// 0, the end of the BOM, or a UTF-8 character boundary after it.
    pub fn is_raw_boundary(&self, offset: u64) -> bool {
        if offset > self.raw_len() {
            return false;
        }
        if offset == 0 {
            return true;
        }
        if offset < self.bom_len {
            return false;
        }
        self.text.is_char_boundary((offset - self.bom_len) as usize)
    }

    /// The whole file as a raw span (including the BOM, if any).
    pub fn whole_raw_span(&self) -> Result<RawSpan, SpanError> {
        self.raw_span(0, self.raw_len())
    }

    /// The whole decoded text as a decoded span.
    pub fn whole_decoded_span(&self) -> Result<DecodedSpan, SpanError> {
        self.decoded_span(0, self.decoded_len())
    }

    /// Mint a raw span, validating S1 and S4.
    pub fn raw_span(&self, start: u64, end: u64) -> Result<RawSpan, SpanError> {
        let span = RawSpan::new(start, end)?;
        for offset in [start, end] {
            if offset > self.raw_len() {
                return Err(SpanError::OutOfBounds {
                    offset,
                    len: self.raw_len(),
                });
            }
            if !self.is_raw_boundary(offset) {
                return Err(SpanError::NotOnBoundary { offset });
            }
        }
        Ok(span)
    }

    /// Mint a decoded span, validating S1 and character boundaries.
    pub fn decoded_span(&self, start: u64, end: u64) -> Result<DecodedSpan, SpanError> {
        let span = DecodedSpan::new(start, end)?;
        self.check_decoded(&span)?;
        Ok(span)
    }

    fn check_decoded(&self, span: &DecodedSpan) -> Result<(), SpanError> {
        for offset in [span.start(), span.end()] {
            if offset > self.decoded_len() {
                return Err(SpanError::OutOfBounds {
                    offset,
                    len: self.decoded_len(),
                });
            }
            if !self.text.is_char_boundary(offset as usize) {
                return Err(SpanError::NotOnBoundary { offset });
            }
        }
        Ok(())
    }

    /// Raw → Decoded. Fails for spans that start inside the preamble (contract D3).
    pub fn raw_to_decoded(&self, span: RawSpan) -> Result<DecodedSpan, SpanError> {
        // Re-validate: the span may have been minted by a different source.
        self.raw_span(span.start(), span.end())?;
        if span.start() < self.bom_len {
            return Err(SpanError::TouchesPreamble {
                start: span.start(),
                end: span.end(),
            });
        }
        DecodedSpan::new(span.start() - self.bom_len, span.end() - self.bom_len)
    }

    /// Decoded → Raw. Exact and invertible (contract D3).
    pub fn decoded_to_raw(&self, span: DecodedSpan) -> Result<RawSpan, SpanError> {
        self.check_decoded(&span)?;
        RawSpan::new(span.start() + self.bom_len, span.end() + self.bom_len)
    }

    /// The decoded text covered by a decoded span.
    pub fn text_of_decoded(&self, span: DecodedSpan) -> Result<&str, SpanError> {
        self.check_decoded(&span)?;
        Ok(&self.text[span.start() as usize..span.end() as usize])
    }

    /// The decoded text covered by a raw span (contract E2: evidence excerpt).
    pub fn text_of_raw(&self, span: RawSpan) -> Result<&str, SpanError> {
        let decoded = self.raw_to_decoded(span)?;
        self.text_of_decoded(decoded)
    }

    /// The raw bytes covered by a raw span.
    pub fn bytes_of_raw(&self, span: RawSpan) -> Result<&[u8], SpanError> {
        self.raw_span(span.start(), span.end())?;
        Ok(&self.raw.bytes()[span.start() as usize..span.end() as usize])
    }

    /// Rebuild the exact raw bytes from BOM + decoded text (contract D4, reconstruction).
    pub fn reconstruct_raw(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.raw.bytes().len());
        out.extend_from_slice(&self.raw.bytes()[..self.bom_len as usize]);
        out.extend_from_slice(self.text.as_bytes());
        out
    }
}

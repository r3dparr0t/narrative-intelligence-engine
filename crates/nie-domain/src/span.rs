use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

mod sealed {
    pub trait Sealed {}
}

/// A coordinate space. Sealed: the set of spaces is part of the contract (SOURCE_CONTRACT §2).
pub trait Space: sealed::Sealed {
    /// Short name used in `Debug` output.
    const NAME: &'static str;
}

macro_rules! space {
    ($(#[$m:meta])* $name:ident, $label:literal) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {}
        impl sealed::Sealed for $name {}
        impl Space for $name {
            const NAME: &'static str = $label;
        }
    };
}

space!(
    /// Bytes of the file exactly as stored. The only authoritative space.
    Raw, "raw"
);
space!(
    /// UTF-8 bytes of the decoded text (raw minus BOM). Derivable from raw.
    Decoded, "decoded"
);
space!(
    /// UTF-8 bytes of a derived view (normalized, stripped, ...). Needs an [`OffsetMap`](crate::OffsetMap).
    Derived, "derived"
);

/// A half-open byte range `[start, end)` in coordinate space `S` (contract S1).
///
/// Spans of different spaces are different types and never convert implicitly (S3):
///
/// ```compile_fail,E0308
/// use nie_domain::{DecodedSpan, RawSpan};
/// fn wants_decoded(_: DecodedSpan) {}
/// fn demo(raw: RawSpan) {
///     wants_decoded(raw);
/// }
/// ```
///
/// Spans cannot be built directly. They come from the object that owns the coordinate
/// space ([`DecodedSource`](crate::DecodedSource), [`OffsetMap`](crate::OffsetMap)), which
/// validates them (C3):
///
/// ```compile_fail
/// use nie_domain::RawSpan;
/// let _ = RawSpan::new(1, 2);
/// ```
pub struct Span<S: Space> {
    start: u64,
    end: u64,
    /// Identity of the object that minted the span. Always 0 for raw and decoded spans;
    /// for derived spans it is the id of the [`OffsetMap`](crate::OffsetMap) that minted
    /// them, so a span from one view cannot be applied to another (contract M7).
    origin: u64,
    _space: PhantomData<fn() -> S>,
}

/// A span in the raw (file byte) space.
pub type RawSpan = Span<Raw>;
/// A span in the decoded-text space.
pub type DecodedSpan = Span<Decoded>;
/// A span in a derived view's space.
pub type DerivedSpan = Span<Derived>;

impl<S: Space> Span<S> {
    /// Crate-private: only owners of a coordinate space may mint spans.
    pub(crate) fn new(start: u64, end: u64) -> Result<Self, SpanError> {
        Self::with_origin(start, end, 0)
    }

    /// Crate-private: mint a span that remembers which object created it.
    pub(crate) fn with_origin(start: u64, end: u64, origin: u64) -> Result<Self, SpanError> {
        if start > end {
            return Err(SpanError::Reversed { start, end });
        }
        Ok(Self {
            start,
            end,
            origin,
            _space: PhantomData,
        })
    }

    /// Crate-private: identity of the minting object (see the `origin` field).
    pub(crate) fn origin(&self) -> u64 {
        self.origin
    }

    /// Inclusive start offset.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Exclusive end offset.
    pub fn end(&self) -> u64 {
        self.end
    }

    /// Length in bytes.
    pub fn len(&self) -> u64 {
        self.end - self.start
    }

    /// An empty span denotes a position, not a range.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

impl<S: Space> Clone for Span<S> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S: Space> Copy for Span<S> {}
impl<S: Space> PartialEq for Span<S> {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end && self.origin == other.origin
    }
}
impl<S: Space> Eq for Span<S> {}
impl<S: Space> Hash for Span<S> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.start.hash(state);
        self.end.hash(state);
        self.origin.hash(state);
    }
}
impl<S: Space> fmt::Debug for Span<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}[{}..{})", S::NAME, self.start, self.end)
    }
}

/// Why a span could not be built or converted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpanError {
    /// `start > end` (contract S1).
    #[error("reversed span: start {start} > end {end}")]
    Reversed {
        /// Offending start.
        start: u64,
        /// Offending end.
        end: u64,
    },
    /// An offset lies beyond the end of the source.
    #[error("offset {offset} is beyond the end of the source (length {len})")]
    OutOfBounds {
        /// Offending offset.
        offset: u64,
        /// Length of the space.
        len: u64,
    },
    /// An offset cuts through a multi-byte UTF-8 sequence or the BOM (contract S4).
    #[error("offset {offset} is not on a UTF-8 character boundary")]
    NotOnBoundary {
        /// Offending offset.
        offset: u64,
    },
    /// A raw span starts inside the preamble (BOM) and has no decoded counterpart.
    #[error("raw span {start}..{end} starts inside the preamble (BOM) and has no decoded form")]
    TouchesPreamble {
        /// Span start.
        start: u64,
        /// Span end.
        end: u64,
    },
}

//! # nie-domain
//!
//! The domain core of the Narrative Intelligence Engine.
//!
//! This crate owns the *source integrity* vocabulary defined in `SOURCE_CONTRACT.md`:
//!
//! * [`RawSource`] / [`DecodedSource`]: exact file bytes and their UTF-8 interpretation;
//! * [`Span`] in three coordinate spaces ([`RawSpan`], [`DecodedSpan`], [`DerivedSpan`]),
//!   which never convert implicitly;
//! * [`OffsetMap`]: the explicit, fallible mapping from a derived view back to the source,
//!   bound to the source it was built against;
//! * [`EvidenceFragments`]: the exact raw fragments that support a claim, plus a display hull;
//! * [`ContentHash`], [`DocumentId`], [`RevisionId`].
//!
//! It performs no I/O and depends on no other NIE crate (contract C1, C3).
//! Every constructor that can violate an invariant validates it; invalid values cannot be built.

#![forbid(unsafe_code)]

mod evidence;
mod hash;
mod ids;
mod offset_map;
mod source;
mod span;

pub use evidence::{EvidenceError, EvidenceFragments};
pub use hash::{ContentHash, HashAlgo};
pub use ids::{DocumentId, RevisionId};
pub use offset_map::{Fidelity, MappedSource, OffsetMap, OffsetMapError, SegmentSpec};
pub use source::{DecodeError, DecodeFailure, DecodedSource, RawSource};
pub use span::{Decoded, DecodedSpan, Derived, DerivedSpan, Raw, RawSpan, Space, Span, SpanError};

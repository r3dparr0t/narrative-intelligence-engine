use std::ops::Range;

use crate::{DecodedSource, DecodedSpan, DerivedSpan, RawSpan, SpanError};

/// How faithfully a derived segment reproduces its source (contract §4).
///
/// The derived order is meaningful: `Synthetic < Collapsed < Exact`. The "weakest"
/// fidelity of a mapping is the minimum over the segments it touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Fidelity {
    /// Derived text with no source counterpart (e.g. an inserted separator). Never evidence.
    Synthetic,
    /// Several decoded code points became fewer derived ones (Yeh/Kaf unification,
    /// digit mapping, NFC, whitespace collapsing). The mapped range covers all sources.
    Collapsed,
    /// Derived text is byte-identical to the mapped decoded text.
    Exact,
}

/// Input description of one segment. Validated by [`OffsetMap::build`].
#[derive(Debug, Clone)]
pub struct SegmentSpec {
    /// Range in the derived text.
    pub derived: Range<u64>,
    /// One or more ranges in decoded source (a single empty position for `Synthetic`).
    pub decoded: Vec<Range<u64>>,
    /// Fidelity of this segment.
    pub fidelity: Fidelity,
}

#[derive(Debug, Clone)]
struct Segment {
    derived: Range<u64>,
    decoded: Vec<DecodedSpan>,
    fidelity: Fidelity,
}

/// Mapping from a derived view back to decoded source (contract §4, M1–M6).
///
/// Built only through [`OffsetMap::build`], which enforces M1: segments are sorted,
/// non-overlapping, and cover the whole derived text.
#[derive(Debug, Clone)]
pub struct OffsetMap {
    derived_len: u64,
    segments: Vec<Segment>,
}

/// Result of mapping a derived span back to decoded source (contract M2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedSource {
    ranges: Vec<DecodedSpan>,
    fidelity: Fidelity,
}

impl MappedSource {
    /// Minimal covering set of decoded ranges: sorted, disjoint, merged where touching.
    pub fn ranges(&self) -> &[DecodedSpan] {
        &self.ranges
    }

    /// Weakest fidelity among the segments the derived span touched.
    pub fn fidelity(&self) -> Fidelity {
        self.fidelity
    }

    /// Hull of all ranges, as a raw span suitable for storing as evidence (contract M6).
    pub fn evidence_raw_span(&self, source: &DecodedSource) -> Result<RawSpan, SpanError> {
        let first = self.ranges.first().expect("a mapping always has a range");
        let last = self.ranges.last().expect("a mapping always has a range");
        let hull = DecodedSpan::new(first.start(), last.end())?;
        source.decoded_to_raw(hull)
    }
}

/// Why an offset map could not be built or used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OffsetMapError {
    /// A segment has an empty derived range.
    #[error("segment {index}: empty derived range")]
    EmptyDerivedRange {
        /// Segment index.
        index: usize,
    },
    /// Gap or overlap between consecutive segments (contract M1).
    #[error("segment {index} starts at {found} but {expected} was expected (gap or overlap)")]
    NotContiguous {
        /// Segment index.
        index: usize,
        /// Expected start.
        expected: u64,
        /// Actual start.
        found: u64,
    },
    /// Segments do not reach the end of the derived text (contract M1).
    #[error("segments end at {end} but the derived text has length {derived_len}")]
    DoesNotCoverView {
        /// End of the last segment.
        end: u64,
        /// Length of the derived text.
        derived_len: u64,
    },
    /// An exact segment whose decoded and derived lengths differ.
    #[error("segment {index}: exact segment maps {decoded_len} decoded bytes onto {derived_len} derived bytes")]
    ExactLengthMismatch {
        /// Segment index.
        index: usize,
        /// Total decoded length.
        decoded_len: u64,
        /// Derived length.
        derived_len: u64,
    },
    /// A synthetic segment must map to exactly one empty position.
    #[error("segment {index}: synthetic segment must map to exactly one empty position")]
    SyntheticMustBeEmptyPosition {
        /// Segment index.
        index: usize,
    },
    /// An exact or collapsed segment without any source bytes.
    #[error("segment {index}: {fidelity:?} segment needs at least one non-empty decoded range")]
    MissingSource {
        /// Segment index.
        index: usize,
        /// Declared fidelity.
        fidelity: Fidelity,
    },
    /// Decoded ranges inside one segment overlap or are unsorted.
    #[error("segment {index}: decoded ranges must be sorted and disjoint")]
    DecodedRangesNotDisjoint {
        /// Segment index.
        index: usize,
    },
    /// A decoded range is invalid for the given source.
    #[error("segment {index}: invalid decoded range: {cause}")]
    InvalidDecodedRange {
        /// Segment index.
        index: usize,
        /// Underlying span error.
        #[source]
        cause: SpanError,
    },
    /// The derived span touches only synthetic text (contract M3, E4).
    #[error("derived span has no source mapping (synthetic text only)")]
    NoSourceMapping,
    /// Empty derived spans denote positions and cannot be evidence.
    #[error("an empty derived span cannot be mapped")]
    EmptySpan,
    /// The derived span lies beyond this view.
    #[error("derived span ends at {end} beyond the derived text length {derived_len}")]
    SpanOutOfRange {
        /// Span end.
        end: u64,
        /// Derived length.
        derived_len: u64,
    },
    /// The mapped range is not valid in the source (for example it cuts a character).
    #[error("mapped range is invalid in the source: {cause}")]
    MappedRangeInvalid {
        /// Underlying span error.
        #[source]
        cause: SpanError,
    },
}

impl OffsetMap {
    /// Validate and build a map for a derived text of `derived_len` bytes.
    pub fn build(
        derived_len: u64,
        specs: Vec<SegmentSpec>,
        source: &DecodedSource,
    ) -> Result<Self, OffsetMapError> {
        let mut expected = 0u64;
        let mut segments = Vec::with_capacity(specs.len());

        for (index, spec) in specs.into_iter().enumerate() {
            if spec.derived.start >= spec.derived.end {
                return Err(OffsetMapError::EmptyDerivedRange { index });
            }
            if spec.derived.start != expected {
                return Err(OffsetMapError::NotContiguous {
                    index,
                    expected,
                    found: spec.derived.start,
                });
            }
            expected = spec.derived.end;

            let mut decoded = Vec::with_capacity(spec.decoded.len());
            let mut previous_end: Option<u64> = None;
            for range in &spec.decoded {
                let span = source
                    .decoded_span(range.start, range.end)
                    .map_err(|cause| OffsetMapError::InvalidDecodedRange { index, cause })?;
                if previous_end.is_some_and(|end| range.start < end) {
                    return Err(OffsetMapError::DecodedRangesNotDisjoint { index });
                }
                previous_end = Some(range.end);
                decoded.push(span);
            }

            let source_bytes: u64 = decoded.iter().map(|d| d.len()).sum();
            let derived_segment_len = spec.derived.end - spec.derived.start;
            match spec.fidelity {
                Fidelity::Synthetic => {
                    if !(decoded.len() == 1 && decoded[0].is_empty()) {
                        return Err(OffsetMapError::SyntheticMustBeEmptyPosition { index });
                    }
                }
                Fidelity::Collapsed => {
                    if source_bytes == 0 {
                        return Err(OffsetMapError::MissingSource {
                            index,
                            fidelity: spec.fidelity,
                        });
                    }
                }
                Fidelity::Exact => {
                    if source_bytes == 0 {
                        return Err(OffsetMapError::MissingSource {
                            index,
                            fidelity: spec.fidelity,
                        });
                    }
                    if source_bytes != derived_segment_len {
                        return Err(OffsetMapError::ExactLengthMismatch {
                            index,
                            decoded_len: source_bytes,
                            derived_len: derived_segment_len,
                        });
                    }
                }
            }

            segments.push(Segment {
                derived: spec.derived,
                decoded,
                fidelity: spec.fidelity,
            });
        }

        if expected != derived_len {
            return Err(OffsetMapError::DoesNotCoverView {
                end: expected,
                derived_len,
            });
        }
        Ok(Self {
            derived_len,
            segments,
        })
    }

    /// Length of the derived text this map covers.
    pub fn derived_len(&self) -> u64 {
        self.derived_len
    }

    /// Number of segments.
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    /// Mint a derived span, validating S1 and the view's length.
    pub fn derived_span(&self, start: u64, end: u64) -> Result<DerivedSpan, SpanError> {
        let span = DerivedSpan::new(start, end)?;
        if end > self.derived_len {
            return Err(SpanError::OutOfBounds {
                offset: end,
                len: self.derived_len,
            });
        }
        Ok(span)
    }

    /// Map a derived span to its minimal covering decoded ranges (contract M2).
    ///
    /// * Synthetic segments contribute nothing; a span touching only synthetic text
    ///   fails with [`OffsetMapError::NoSourceMapping`] (M3, E4).
    /// * An exact segment with a single decoded range is narrowed precisely.
    /// * Every other segment contributes its whole decoded ranges, so the result is never
    ///   narrower than the source that produced the text.
    pub fn map_to_decoded(
        &self,
        span: DerivedSpan,
        source: &DecodedSource,
    ) -> Result<MappedSource, OffsetMapError> {
        if span.is_empty() {
            return Err(OffsetMapError::EmptySpan);
        }
        if span.end() > self.derived_len {
            return Err(OffsetMapError::SpanOutOfRange {
                end: span.end(),
                derived_len: self.derived_len,
            });
        }

        let mut ranges: Vec<(u64, u64)> = Vec::new();
        let mut weakest: Option<Fidelity> = None;

        for segment in &self.segments {
            if segment.derived.end <= span.start() {
                continue;
            }
            if segment.derived.start >= span.end() {
                break;
            }
            weakest = Some(match weakest {
                Some(current) => current.min(segment.fidelity),
                None => segment.fidelity,
            });
            match segment.fidelity {
                Fidelity::Synthetic => {}
                Fidelity::Exact if segment.decoded.len() == 1 => {
                    let decoded = &segment.decoded[0];
                    let lo = span.start().max(segment.derived.start) - segment.derived.start;
                    let hi = span.end().min(segment.derived.end) - segment.derived.start;
                    ranges.push((decoded.start() + lo, decoded.start() + hi));
                }
                _ => {
                    for decoded in &segment.decoded {
                        if !decoded.is_empty() {
                            ranges.push((decoded.start(), decoded.end()));
                        }
                    }
                }
            }
        }

        if ranges.is_empty() {
            return Err(OffsetMapError::NoSourceMapping);
        }
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
        for (start, end) in ranges {
            match merged.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => merged.push((start, end)),
            }
        }

        let ranges = merged
            .into_iter()
            .map(|(start, end)| {
                source
                    .decoded_span(start, end)
                    .map_err(|cause| OffsetMapError::MappedRangeInvalid { cause })
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(MappedSource {
            ranges,
            fidelity: weakest.expect("at least one segment was touched"),
        })
    }
}

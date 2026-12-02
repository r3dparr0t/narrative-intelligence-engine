use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    DecodedSource, DecodedSpan, DerivedSpan, EvidenceError, EvidenceFragments, SpanError,
};

static NEXT_MAP_ID: AtomicU64 = AtomicU64::new(1);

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
    /// Derived text is byte-identical to **one contiguous** range of decoded text.
    /// Construction verifies this against the real strings (contract M2, DEC-004).
    Exact,
}

/// Input description of one segment. Validated by [`OffsetMap::build`].
#[derive(Debug, Clone)]
pub struct SegmentSpec {
    /// Range in the derived text.
    pub derived: Range<u64>,
    /// Decoded ranges: exactly one for `Exact`; one or more for `Collapsed`;
    /// exactly one empty position for `Synthetic`.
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

/// Mapping from a derived view back to decoded source (contract §4, M1–M7).
///
/// The map is **bound to the [`DecodedSource`] it was built against** (it borrows it) and
/// to its own identity: derived spans minted by a different map are rejected (M7).
/// It is built only through [`OffsetMap::build`], which enforces M1 (sorted,
/// non-overlapping, total coverage) and verifies `Exact` segments against the real text.
///
/// A map cannot outlive its source:
///
/// ```compile_fail,E0597
/// use nie_domain::{DecodedSource, OffsetMap, RawSource};
/// let map = {
///     let source = DecodedSource::decode(RawSource::new(Vec::new())).unwrap();
///     OffsetMap::build(&source, "", Vec::new()).unwrap()
/// };
/// let _ = map.derived_len();
/// ```
#[derive(Debug, Clone)]
pub struct OffsetMap<'a> {
    id: u64,
    source: &'a DecodedSource,
    derived_len: u64,
    segments: Vec<Segment>,
}

/// Result of mapping a derived span back to decoded source (contract M2).
/// Bound to the source of the map that produced it.
#[derive(Debug, Clone)]
pub struct MappedSource<'a> {
    source: &'a DecodedSource,
    ranges: Vec<DecodedSpan>,
    fidelity: Fidelity,
}

impl MappedSource<'_> {
    /// Minimal covering set of decoded ranges: sorted, disjoint, merged where touching.
    pub fn ranges(&self) -> &[DecodedSpan] {
        &self.ranges
    }

    /// Weakest fidelity among the segments the derived span touched.
    pub fn fidelity(&self) -> Fidelity {
        self.fidelity
    }

    /// Exact raw fragments for storing as evidence (contract M6, DEC-003). The hull is
    /// available from the result as a display range.
    pub fn to_evidence_fragments(&self) -> Result<EvidenceFragments, EvidenceError> {
        let mut fragments = Vec::with_capacity(self.ranges.len());
        for (index, range) in self.ranges.iter().enumerate() {
            let raw = self
                .source
                .decoded_to_raw(*range)
                .map_err(|cause| EvidenceError::InvalidFragment { index, cause })?;
            fragments.push(raw);
        }
        EvidenceFragments::new(self.source, fragments, self.fidelity)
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
    /// A segment's derived range is not a valid slice of the derived text
    /// (out of bounds or not on UTF-8 character boundaries).
    #[error("segment {index}: derived range is not a valid slice of the derived text")]
    DerivedRangeInvalid {
        /// Segment index.
        index: usize,
    },
    /// An exact segment must map to exactly one contiguous decoded range (DEC-004).
    #[error("segment {index}: exact segment needs exactly one decoded range, found {found}")]
    ExactNeedsSingleRange {
        /// Segment index.
        index: usize,
        /// Number of decoded ranges supplied.
        found: usize,
    },
    /// An exact segment whose decoded and derived lengths differ.
    #[error("segment {index}: exact segment maps {decoded_len} decoded bytes onto {derived_len} derived bytes")]
    ExactLengthMismatch {
        /// Segment index.
        index: usize,
        /// Decoded length.
        decoded_len: u64,
        /// Derived length.
        derived_len: u64,
    },
    /// An exact segment whose derived text differs from the decoded text it claims to copy.
    #[error("segment {index}: exact segment's derived text differs from its source text")]
    ExactContentMismatch {
        /// Segment index.
        index: usize,
    },
    /// A synthetic segment was given no position at all.
    #[error("segment {index}: synthetic segment needs exactly one empty position, found none")]
    SyntheticMissingPosition {
        /// Segment index.
        index: usize,
    },
    /// A synthetic segment must map to exactly one empty position.
    #[error("segment {index}: synthetic segment must map to exactly one empty position")]
    SyntheticMustBeEmptyPosition {
        /// Segment index.
        index: usize,
    },
    /// A collapsed segment without any source bytes.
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
    /// A decoded range is invalid for the source.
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
    /// The derived span was minted by a different offset map (contract M7).
    #[error("derived span belongs to a different offset map")]
    ForeignDerivedSpan,
    /// The mapped range is not valid in the source (for example it cuts a character).
    #[error("mapped range is invalid in the source: {cause}")]
    MappedRangeInvalid {
        /// Underlying span error.
        #[source]
        cause: SpanError,
    },
}

impl<'a> OffsetMap<'a> {
    /// Validate and build a map for `derived_text` against `source`.
    ///
    /// `derived_text` is the complete derived view. It is needed to verify `Exact`
    /// segments byte for byte and to reject derived ranges that cut a character.
    pub fn build(
        source: &'a DecodedSource,
        derived_text: &str,
        specs: Vec<SegmentSpec>,
    ) -> Result<Self, OffsetMapError> {
        let derived_len = derived_text.len() as u64;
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

            let derived_slice = usize::try_from(spec.derived.start)
                .ok()
                .zip(usize::try_from(spec.derived.end).ok())
                .and_then(|(start, end)| derived_text.get(start..end))
                .ok_or(OffsetMapError::DerivedRangeInvalid { index })?;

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
                Fidelity::Synthetic => match decoded.as_slice() {
                    [] => return Err(OffsetMapError::SyntheticMissingPosition { index }),
                    [position] if position.is_empty() => {}
                    _ => return Err(OffsetMapError::SyntheticMustBeEmptyPosition { index }),
                },
                Fidelity::Collapsed => {
                    if source_bytes == 0 {
                        return Err(OffsetMapError::MissingSource {
                            index,
                            fidelity: spec.fidelity,
                        });
                    }
                }
                Fidelity::Exact => {
                    let only = match decoded.as_slice() {
                        [only] if !only.is_empty() => *only,
                        [] => {
                            return Err(OffsetMapError::MissingSource {
                                index,
                                fidelity: spec.fidelity,
                            })
                        }
                        other => {
                            return Err(OffsetMapError::ExactNeedsSingleRange {
                                index,
                                found: other.len(),
                            })
                        }
                    };
                    if only.len() != derived_segment_len {
                        return Err(OffsetMapError::ExactLengthMismatch {
                            index,
                            decoded_len: only.len(),
                            derived_len: derived_segment_len,
                        });
                    }
                    let source_text = source
                        .text_of_decoded(only)
                        .map_err(|cause| OffsetMapError::InvalidDecodedRange { index, cause })?;
                    if source_text != derived_slice {
                        return Err(OffsetMapError::ExactContentMismatch { index });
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
            id: NEXT_MAP_ID.fetch_add(1, Ordering::Relaxed),
            source,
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

    /// Mint a derived span for this view, validating S1 and the view's length.
    /// The span remembers this map and is rejected by any other (contract M7).
    pub fn derived_span(&self, start: u64, end: u64) -> Result<DerivedSpan, SpanError> {
        let span = DerivedSpan::with_origin(start, end, self.id)?;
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
    /// * An exact segment is narrowed precisely to the touched part.
    /// * A collapsed segment contributes its whole decoded ranges, so the result is never
    ///   narrower than the source that produced the text.
    pub fn map_to_decoded(&self, span: DerivedSpan) -> Result<MappedSource<'a>, OffsetMapError> {
        if span.origin() != self.id {
            return Err(OffsetMapError::ForeignDerivedSpan);
        }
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
                Fidelity::Exact => {
                    if let Some(decoded) = segment.decoded.first() {
                        let lo = span.start().max(segment.derived.start) - segment.derived.start;
                        let hi = span.end().min(segment.derived.end) - segment.derived.start;
                        ranges.push((decoded.start() + lo, decoded.start() + hi));
                    }
                }
                Fidelity::Collapsed => {
                    for decoded in &segment.decoded {
                        if !decoded.is_empty() {
                            ranges.push((decoded.start(), decoded.end()));
                        }
                    }
                }
            }
        }

        let fidelity = match (weakest, ranges.is_empty()) {
            (Some(fidelity), false) => fidelity,
            _ => return Err(OffsetMapError::NoSourceMapping),
        };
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
                self.source
                    .decoded_span(start, end)
                    .map_err(|cause| OffsetMapError::MappedRangeInvalid { cause })
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(MappedSource {
            source: self.source,
            ranges,
            fidelity,
        })
    }
}

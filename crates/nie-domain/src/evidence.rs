use crate::{DecodedSource, Fidelity, RawSpan, SpanError};

/// The exact source bytes that support a claim, as an ordered set of raw fragments
/// (contract E1, M6, DEC-003).
///
/// Each fragment is exact: it is a range of the file that really contributed to the
/// evidence. The [`hull`](EvidenceFragments::hull) is a *display and context* range that
/// may include bytes between fragments; it is never evidence by itself.
///
/// Invariants (enforced by [`EvidenceFragments::new`]):
/// * at least one fragment, none empty;
/// * fragments are sorted, disjoint, and **not touching** (touching fragments are merged
///   before construction, so the representation is canonical);
/// * every fragment is a valid raw span of the given source (UTF-8 boundaries, in bounds)
///   and lies after the preamble (BOM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceFragments {
    fragments: Vec<RawSpan>,
    hull: RawSpan,
    fidelity: Fidelity,
}

/// Why evidence fragments could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvidenceError {
    /// No fragments were given.
    #[error("evidence needs at least one fragment")]
    Empty,
    /// A fragment is an empty span (a position, not a range).
    #[error("fragment {index} is empty")]
    EmptyFragment {
        /// Fragment index.
        index: usize,
    },
    /// Fragments are not sorted or overlap.
    #[error("fragment {index} is out of order or overlaps its predecessor")]
    NotSortedDisjoint {
        /// Fragment index.
        index: usize,
    },
    /// Two consecutive fragments touch and must be merged into one.
    #[error("fragment {index} touches its predecessor; merge them")]
    Touching {
        /// Fragment index.
        index: usize,
    },
    /// A fragment is not valid for the given source.
    #[error("fragment {index} is invalid for this source: {cause}")]
    InvalidFragment {
        /// Fragment index.
        index: usize,
        /// Underlying span error.
        #[source]
        cause: SpanError,
    },
    /// Excerpt retrieval failed.
    #[error("excerpt unavailable: {0}")]
    Excerpt(#[source] SpanError),
}

impl EvidenceFragments {
    /// Validate and build evidence from raw fragments.
    pub fn new(
        source: &DecodedSource,
        fragments: Vec<RawSpan>,
        fidelity: Fidelity,
    ) -> Result<Self, EvidenceError> {
        let (first, last) = match (fragments.first(), fragments.last()) {
            (Some(first), Some(last)) => (*first, *last),
            _ => return Err(EvidenceError::Empty),
        };
        let mut previous_end: Option<u64> = None;
        for (index, fragment) in fragments.iter().enumerate() {
            if fragment.is_empty() {
                return Err(EvidenceError::EmptyFragment { index });
            }
            source
                .raw_span(fragment.start(), fragment.end())
                .and_then(|span| source.raw_to_decoded(span))
                .map_err(|cause| EvidenceError::InvalidFragment { index, cause })?;
            if let Some(end) = previous_end {
                if fragment.start() < end {
                    return Err(EvidenceError::NotSortedDisjoint { index });
                }
                if fragment.start() == end {
                    return Err(EvidenceError::Touching { index });
                }
            }
            previous_end = Some(fragment.end());
        }
        let hull = source
            .raw_span(first.start(), last.end())
            .map_err(|cause| EvidenceError::InvalidFragment { index: 0, cause })?;
        Ok(Self {
            fragments,
            hull,
            fidelity,
        })
    }

    /// Evidence that is a single exact range of the file (for example a parser span).
    pub fn from_raw_span(source: &DecodedSource, span: RawSpan) -> Result<Self, EvidenceError> {
        Self::new(source, vec![span], Fidelity::Exact)
    }

    /// The exact contributing fragments, in file order.
    pub fn fragments(&self) -> &[RawSpan] {
        &self.fragments
    }

    /// Display and context range from the first fragment's start to the last one's end.
    /// It may contain bytes that did not contribute to the evidence.
    pub fn hull(&self) -> RawSpan {
        self.hull
    }

    /// True when the evidence is one contiguous fragment, so hull and evidence coincide.
    pub fn is_contiguous(&self) -> bool {
        self.fragments.len() == 1
    }

    /// Weakest fidelity of the mapping that produced this evidence.
    pub fn fidelity(&self) -> Fidelity {
        self.fidelity
    }

    /// The decoded text of every fragment (contract E2). Call this with the source of the
    /// revision the evidence belongs to and compare with any cached excerpt.
    pub fn excerpts<'a>(&self, source: &'a DecodedSource) -> Result<Vec<&'a str>, EvidenceError> {
        self.fragments
            .iter()
            .map(|fragment| source.text_of_raw(*fragment).map_err(EvidenceError::Excerpt))
            .collect()
    }

    /// The decoded text of the hull, for display only.
    pub fn hull_text<'a>(&self, source: &'a DecodedSource) -> Result<&'a str, EvidenceError> {
        source.text_of_raw(self.hull).map_err(EvidenceError::Excerpt)
    }
}

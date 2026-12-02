//! Contract tests: M1, M2 (incl. Exact semantics, DEC-004), M3/E4, M7.

#![allow(clippy::single_range_in_vec_init)] // one-segment test vectors are intentional

mod fixtures;

use std::ops::Range;

use fixtures::*;
use nie_domain::{Fidelity, OffsetMap, OffsetMapError, SegmentSpec, SpanError};
use proptest::prelude::*;

fn spec(derived: Range<u64>, decoded: Vec<Range<u64>>, fidelity: Fidelity) -> SegmentSpec {
    SegmentSpec { derived, decoded, fidelity }
}

fn range_of(mapped: &nie_domain::MappedSource<'_>, i: usize) -> (u64, u64) {
    (mapped.ranges()[i].start(), mapped.ranges()[i].end())
}

// ---- M1 -------------------------------------------------------------------------------

#[test]
fn offsetmap_rejects_gaps_overlaps_and_short_coverage() {
    let source = decode(b"abcdef");

    let gap = OffsetMap::build(
        &source,
        "abcdef",
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(3..6, vec![3..6], Fidelity::Exact),
        ],
    );
    assert_eq!(
        gap.unwrap_err(),
        OffsetMapError::NotContiguous { index: 1, expected: 2, found: 3 }
    );

    let overlap = OffsetMap::build(
        &source,
        "abcdef",
        vec![
            spec(0..4, vec![0..4], Fidelity::Exact),
            spec(2..6, vec![2..6], Fidelity::Exact),
        ],
    );
    assert!(matches!(overlap.unwrap_err(), OffsetMapError::NotContiguous { index: 1, .. }));

    let short = OffsetMap::build(&source, "abcdef", vec![spec(0..4, vec![0..4], Fidelity::Exact)]);
    assert_eq!(
        short.unwrap_err(),
        OffsetMapError::DoesNotCoverView { end: 4, derived_len: 6 }
    );

    let empty_segment =
        OffsetMap::build(&source, "abcdef", vec![spec(0..0, vec![0..0], Fidelity::Exact)]);
    assert_eq!(empty_segment.unwrap_err(), OffsetMapError::EmptyDerivedRange { index: 0 });
}

#[test]
fn offsetmap_validates_segment_semantics() {
    let source = decode(b"abcdef");

    let exact_length = OffsetMap::build(&source, "ab", vec![spec(0..2, vec![0..3], Fidelity::Exact)]);
    assert_eq!(
        exact_length.unwrap_err(),
        OffsetMapError::ExactLengthMismatch { index: 0, decoded_len: 3, derived_len: 2 }
    );

    let synthetic_with_source =
        OffsetMap::build(&source, "x", vec![spec(0..1, vec![0..1], Fidelity::Synthetic)]);
    assert_eq!(
        synthetic_with_source.unwrap_err(),
        OffsetMapError::SyntheticMustBeEmptyPosition { index: 0 }
    );

    let synthetic_none = OffsetMap::build(&source, "x", vec![spec(0..1, vec![], Fidelity::Synthetic)]);
    assert_eq!(synthetic_none.unwrap_err(), OffsetMapError::SyntheticMissingPosition { index: 0 });

    let collapsed_empty =
        OffsetMap::build(&source, "x", vec![spec(0..1, vec![2..2], Fidelity::Collapsed)]);
    assert_eq!(
        collapsed_empty.unwrap_err(),
        OffsetMapError::MissingSource { index: 0, fidelity: Fidelity::Collapsed }
    );

    let unordered =
        OffsetMap::build(&source, "wxyz", vec![spec(0..4, vec![3..5, 0..2], Fidelity::Collapsed)]);
    assert_eq!(unordered.unwrap_err(), OffsetMapError::DecodedRangesNotDisjoint { index: 0 });

    // A decoded range that cuts a character is refused at build time.
    let persian = decode("علی".as_bytes());
    let mid_char = OffsetMap::build(&persian, "x", vec![spec(0..1, vec![0..1], Fidelity::Collapsed)]);
    assert!(matches!(mid_char.unwrap_err(), OffsetMapError::InvalidDecodedRange { index: 0, .. }));
}

// ---- M2 / Exact (DEC-004) -------------------------------------------------------------

#[test]
fn exact_mapping_rejects_content_mismatch_and_multiple_ranges() {
    // Equal length, different text: previously accepted as Exact.
    let ascii = decode(b"abc");
    assert_eq!(
        OffsetMap::build(&ascii, "xyz", vec![spec(0..3, vec![0..3], Fidelity::Exact)]).unwrap_err(),
        OffsetMapError::ExactContentMismatch { index: 0 }
    );

    // Persian: same byte length, one letter differs (ل vs م).
    let persian = decode("علی".as_bytes());
    assert_eq!(
        OffsetMap::build(&persian, "عمی", vec![spec(0..6, vec![0..6], Fidelity::Exact)]).unwrap_err(),
        OffsetMapError::ExactContentMismatch { index: 0 }
    );
    assert!(OffsetMap::build(&persian, "علی", vec![spec(0..6, vec![0..6], Fidelity::Exact)]).is_ok());

    // Exact assembled from discontiguous source ranges is not byte-identical text.
    let gapped = decode(b"abXXcd");
    assert_eq!(
        OffsetMap::build(&gapped, "abcd", vec![spec(0..4, vec![0..2, 4..6], Fidelity::Exact)])
            .unwrap_err(),
        OffsetMapError::ExactNeedsSingleRange { index: 0, found: 2 }
    );
    // The same text is legitimately two Exact segments.
    assert!(OffsetMap::build(
        &gapped,
        "abcd",
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(2..4, vec![4..6], Fidelity::Exact),
        ],
    )
    .is_ok());

    // Zero source ranges for Exact.
    assert_eq!(
        OffsetMap::build(&ascii, "abc", vec![spec(0..3, vec![], Fidelity::Exact)]).unwrap_err(),
        OffsetMapError::MissingSource { index: 0, fidelity: Fidelity::Exact }
    );
}

#[test]
fn derived_ranges_must_be_valid_slices_of_the_derived_text() {
    let source = decode(b"abcdef");
    // Segment boundary inside a Persian letter of the derived text.
    assert_eq!(
        OffsetMap::build(&source, "علی", vec![spec(0..1, vec![0..1], Fidelity::Collapsed)])
            .unwrap_err(),
        OffsetMapError::DerivedRangeInvalid { index: 0 }
    );
    // Segment longer than the derived text.
    assert_eq!(
        OffsetMap::build(&source, "ab", vec![spec(0..3, vec![0..3], Fidelity::Collapsed)])
            .unwrap_err(),
        OffsetMapError::DerivedRangeInvalid { index: 0 }
    );
}

proptest! {
    /// Any partition of a derived text into exact identity segments builds, covers the whole
    /// view, and maps every derived span back onto itself.
    #[test]
    fn offsetmap_is_total_and_sorted(
        len in 1u64..120,
        cuts in proptest::collection::btree_set(1u64..120, 0..20),
        a in 0u64..120,
        b in 0u64..120,
    ) {
        let text = "a".repeat(len as usize);
        let source = decode("a".repeat(200).as_bytes());
        let mut bounds = vec![0u64];
        bounds.extend(cuts.into_iter().filter(|c| *c < len));
        bounds.push(len);
        let specs: Vec<_> = bounds
            .windows(2)
            .map(|w| spec(w[0]..w[1], vec![w[0]..w[1]], Fidelity::Exact))
            .collect();
        let count = specs.len();
        let map = OffsetMap::build(&source, &text, specs).unwrap();
        prop_assert_eq!(map.derived_len(), len);
        prop_assert_eq!(map.segment_count(), count);

        let whole = map.derived_span(0, len).unwrap();
        let mapped = map.map_to_decoded(whole).unwrap();
        prop_assert_eq!(mapped.ranges().len(), 1);
        prop_assert_eq!(range_of(&mapped, 0), (0, len));

        let (s, e) = (a.min(b), a.max(b));
        prop_assume!(s < e && e <= len);
        let span = map.derived_span(s, e).unwrap();
        let mapped = map.map_to_decoded(span).unwrap();
        prop_assert_eq!(mapped.fidelity(), Fidelity::Exact);
        prop_assert_eq!(mapped.ranges().len(), 1);
        prop_assert_eq!(range_of(&mapped, 0), (s, e));
    }
}

#[test]
fn collapsed_mapping_covers_all_sources() {
    // Arabic-Indic digits ١٢٣ (2 bytes each) become ASCII 123 (1 byte each).
    let source = decode("١٢٣".as_bytes());
    let map = OffsetMap::build(
        &source,
        "123",
        vec![
            spec(0..1, vec![0..2], Fidelity::Collapsed),
            spec(1..2, vec![2..4], Fidelity::Collapsed),
            spec(2..3, vec![4..6], Fidelity::Collapsed),
        ],
    )
    .unwrap();

    let mapped = map.map_to_decoded(map.derived_span(0, 2).unwrap()).unwrap();
    assert_eq!(mapped.fidelity(), Fidelity::Collapsed);
    assert_eq!(mapped.ranges().len(), 1, "touching ranges are merged");
    assert_eq!(range_of(&mapped, 0), (0, 4));
    assert_eq!(source.text_of_decoded(mapped.ranges()[0]).unwrap(), "١٢");

    // A single derived byte still maps to the whole contributing source, never narrower.
    let mapped = map.map_to_decoded(map.derived_span(1, 2).unwrap()).unwrap();
    assert_eq!(range_of(&mapped, 0), (2, 4));

    // Composed form: "e" + combining acute (3 bytes) normalizes to "é" (2 bytes).
    let source = decode("e\u{0301}".as_bytes());
    let map = OffsetMap::build(&source, "é", vec![spec(0..2, vec![0..3], Fidelity::Collapsed)]).unwrap();
    // Even a derived span covering only part of the composed character maps to the whole
    // contributing source: a collapsed segment is never narrowed.
    let part = map.map_to_decoded(map.derived_span(0, 1).unwrap()).unwrap();
    assert_eq!(range_of(&part, 0), (0, 3));
    let whole = map.map_to_decoded(map.derived_span(0, 2).unwrap()).unwrap();
    assert_eq!(range_of(&whole, 0), (0, 3));
}

#[test]
fn mapping_reports_the_weakest_fidelity_touched() {
    // Kaf/Yeh unified (collapsed) followed by exact ASCII.
    let source = decode("كتاب x".as_bytes());
    let map = OffsetMap::build(
        &source,
        "کتاب x",
        vec![
            spec(0..8, vec![0..8], Fidelity::Collapsed),
            spec(8..10, vec![8..10], Fidelity::Exact),
        ],
    )
    .unwrap();

    let exact_only = map.map_to_decoded(map.derived_span(9, 10).unwrap()).unwrap();
    assert_eq!(exact_only.fidelity(), Fidelity::Exact);
    assert_eq!(range_of(&exact_only, 0), (9, 10));

    let both = map.map_to_decoded(map.derived_span(6, 10).unwrap()).unwrap();
    assert_eq!(both.fidelity(), Fidelity::Collapsed);
    assert_eq!(range_of(&both, 0), (0, 10));
}

#[test]
fn exact_narrowing_never_cuts_a_character() {
    let source = decode("علی".as_bytes());
    let map = OffsetMap::build(&source, "علی", vec![spec(0..6, vec![0..6], Fidelity::Exact)]).unwrap();
    let mid = map.derived_span(0, 3).unwrap();
    assert!(matches!(
        map.map_to_decoded(mid).unwrap_err(),
        OffsetMapError::MappedRangeInvalid { .. }
    ));
}

// ---- M3 / E4 --------------------------------------------------------------------------

fn separator_source() -> nie_domain::DecodedSource {
    decode(b"abcd")
}

fn separator_map(source: &nie_domain::DecodedSource) -> OffsetMap<'_> {
    // Derived text "ab\ncd": the newline is an inserted separator between blocks.
    OffsetMap::build(
        source,
        "ab\ncd",
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(2..3, vec![2..2], Fidelity::Synthetic),
            spec(3..5, vec![2..4], Fidelity::Exact),
        ],
    )
    .unwrap()
}

#[test]
fn synthetic_span_cannot_be_evidence() {
    let source = separator_source();
    let map = separator_map(&source);
    assert_eq!(
        map.map_to_decoded(map.derived_span(2, 3).unwrap()).unwrap_err(),
        OffsetMapError::NoSourceMapping
    );
    assert_eq!(
        map.map_to_decoded(map.derived_span(2, 2).unwrap()).unwrap_err(),
        OffsetMapError::EmptySpan
    );
}

#[test]
fn synthetic_text_contributes_no_source_and_lowers_fidelity() {
    let source = separator_source();
    let map = separator_map(&source);
    let mapped = map.map_to_decoded(map.derived_span(1, 4).unwrap()).unwrap();
    assert_eq!(mapped.fidelity(), Fidelity::Synthetic);
    // "b" (decoded 1..2) and "c" (decoded 2..3) touch and merge; the separator adds nothing.
    assert_eq!(mapped.ranges().len(), 1);
    assert_eq!(range_of(&mapped, 0), (1, 3));
}

// ---- M7 -------------------------------------------------------------------------------

#[test]
fn derived_span_from_another_map_is_rejected() {
    let source = decode(b"abcdef");
    let build = || {
        OffsetMap::build(&source, "abcdef", vec![spec(0..6, vec![0..6], Fidelity::Exact)]).unwrap()
    };
    let (first, second) = (build(), build());
    let own = first.derived_span(0, 6).unwrap();
    let foreign = second.derived_span(0, 6).unwrap();
    assert!(first.map_to_decoded(own).is_ok());
    assert_eq!(first.map_to_decoded(foreign).unwrap_err(), OffsetMapError::ForeignDerivedSpan);
    // The identity is part of equality, so the two spans are not interchangeable values.
    assert_ne!(own, foreign);
}

#[test]
fn derived_span_is_checked_against_the_view_length() {
    let source = separator_source();
    let map = separator_map(&source);
    assert!(map.derived_span(0, 5).is_ok());
    assert_eq!(map.derived_span(0, 6), Err(SpanError::OutOfBounds { offset: 6, len: 5 }));
    assert_eq!(map.derived_span(4, 3), Err(SpanError::Reversed { start: 4, end: 3 }));
}

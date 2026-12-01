//! Contract tests: M1, M2, M3/E4, M6.

mod fixtures;

use fixtures::*;
use nie_domain::{Fidelity, OffsetMap, OffsetMapError, SegmentSpec};
use proptest::prelude::*;

fn spec(derived: std::ops::Range<u64>, decoded: Vec<std::ops::Range<u64>>, fidelity: Fidelity) -> SegmentSpec {
    SegmentSpec { derived, decoded, fidelity }
}

// ---- M1 -------------------------------------------------------------------------------

#[test]
fn offsetmap_rejects_gaps_overlaps_and_short_coverage() {
    let source = decode(b"abcdef");

    let gap = OffsetMap::build(
        6,
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(3..6, vec![3..6], Fidelity::Exact),
        ],
        &source,
    );
    assert_eq!(
        gap.unwrap_err(),
        OffsetMapError::NotContiguous { index: 1, expected: 2, found: 3 }
    );

    let overlap = OffsetMap::build(
        6,
        vec![
            spec(0..4, vec![0..4], Fidelity::Exact),
            spec(2..6, vec![2..6], Fidelity::Exact),
        ],
        &source,
    );
    assert!(matches!(overlap.unwrap_err(), OffsetMapError::NotContiguous { index: 1, .. }));

    let short = OffsetMap::build(6, vec![spec(0..4, vec![0..4], Fidelity::Exact)], &source);
    assert_eq!(
        short.unwrap_err(),
        OffsetMapError::DoesNotCoverView { end: 4, derived_len: 6 }
    );

    let empty_segment = OffsetMap::build(6, vec![spec(0..0, vec![0..0], Fidelity::Exact)], &source);
    assert_eq!(empty_segment.unwrap_err(), OffsetMapError::EmptyDerivedRange { index: 0 });
}

#[test]
fn offsetmap_validates_segment_semantics() {
    let source = decode(b"abcdef");

    let exact_mismatch = OffsetMap::build(2, vec![spec(0..2, vec![0..3], Fidelity::Exact)], &source);
    assert_eq!(
        exact_mismatch.unwrap_err(),
        OffsetMapError::ExactLengthMismatch { index: 0, decoded_len: 3, derived_len: 2 }
    );

    let synthetic_with_source =
        OffsetMap::build(1, vec![spec(0..1, vec![0..1], Fidelity::Synthetic)], &source);
    assert_eq!(
        synthetic_with_source.unwrap_err(),
        OffsetMapError::SyntheticMustBeEmptyPosition { index: 0 }
    );

    let collapsed_empty =
        OffsetMap::build(1, vec![spec(0..1, vec![2..2], Fidelity::Collapsed)], &source);
    assert_eq!(
        collapsed_empty.unwrap_err(),
        OffsetMapError::MissingSource { index: 0, fidelity: Fidelity::Collapsed }
    );

    let unordered = OffsetMap::build(
        4,
        vec![spec(0..4, vec![3..5, 0..2], Fidelity::Collapsed)],
        &source,
    );
    assert_eq!(unordered.unwrap_err(), OffsetMapError::DecodedRangesNotDisjoint { index: 0 });

    // A decoded range that cuts a character is refused at build time.
    let persian = decode("علی".as_bytes());
    let mid_char = OffsetMap::build(1, vec![spec(0..1, vec![0..1], Fidelity::Collapsed)], &persian);
    assert!(matches!(mid_char.unwrap_err(), OffsetMapError::InvalidDecodedRange { index: 0, .. }));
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
        let source = decode(&vec![b'a'; 200]);
        let mut bounds = vec![0u64];
        bounds.extend(cuts.into_iter().filter(|c| *c < len));
        bounds.push(len);
        let specs: Vec<_> = bounds
            .windows(2)
            .map(|w| spec(w[0]..w[1], vec![w[0]..w[1]], Fidelity::Exact))
            .collect();
        let count = specs.len();
        let map = OffsetMap::build(len, specs, &source).unwrap();
        prop_assert_eq!(map.derived_len(), len);
        prop_assert_eq!(map.segment_count(), count);

        let whole = map.derived_span(0, len).unwrap();
        let mapped = map.map_to_decoded(whole, &source).unwrap();
        prop_assert_eq!(mapped.ranges().len(), 1);
        prop_assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (0, len));

        let (s, e) = (a.min(b), a.max(b));
        prop_assume!(s < e && e <= len);
        let span = map.derived_span(s, e).unwrap();
        let mapped = map.map_to_decoded(span, &source).unwrap();
        prop_assert_eq!(mapped.fidelity(), Fidelity::Exact);
        prop_assert_eq!(mapped.ranges().len(), 1);
        prop_assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (s, e));
    }
}

// ---- M2 -------------------------------------------------------------------------------

#[test]
fn collapsed_mapping_covers_all_sources() {
    // Arabic-Indic digits ١٢٣ (2 bytes each) become ASCII 123 (1 byte each).
    let source = decode("١٢٣".as_bytes());
    let map = OffsetMap::build(
        3,
        vec![
            spec(0..1, vec![0..2], Fidelity::Collapsed),
            spec(1..2, vec![2..4], Fidelity::Collapsed),
            spec(2..3, vec![4..6], Fidelity::Collapsed),
        ],
        &source,
    )
    .unwrap();

    let span = map.derived_span(0, 2).unwrap();
    let mapped = map.map_to_decoded(span, &source).unwrap();
    assert_eq!(mapped.fidelity(), Fidelity::Collapsed);
    assert_eq!(mapped.ranges().len(), 1, "touching ranges are merged");
    assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (0, 4));
    assert_eq!(source.text_of_decoded(mapped.ranges()[0]).unwrap(), "١٢");

    // A single derived byte still maps to the whole contributing source, never narrower.
    let one = map.derived_span(1, 2).unwrap();
    let mapped = map.map_to_decoded(one, &source).unwrap();
    assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (2, 4));

    // Composed form: "e" + combining acute (3 bytes) normalizes to "é" (2 bytes).
    let source = decode("e\u{0301}".as_bytes());
    let map = OffsetMap::build(2, vec![spec(0..2, vec![0..3], Fidelity::Collapsed)], &source).unwrap();
    let mapped = map.map_to_decoded(map.derived_span(0, 1).unwrap(), &source).unwrap();
    assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (0, 3));
}

#[test]
fn mapping_reports_the_weakest_fidelity_touched() {
    // "كتاب x": Yeh/Kaf-style collapsed text followed by exact ASCII.
    let source = decode("كتاب x".as_bytes());
    let len = source.decoded_len();
    let map = OffsetMap::build(
        len,
        vec![
            spec(0..8, vec![0..8], Fidelity::Collapsed),
            spec(8..10, vec![8..10], Fidelity::Exact),
        ],
        &source,
    )
    .unwrap();

    let exact_only = map.map_to_decoded(map.derived_span(9, 10).unwrap(), &source).unwrap();
    assert_eq!(exact_only.fidelity(), Fidelity::Exact);
    assert_eq!((exact_only.ranges()[0].start(), exact_only.ranges()[0].end()), (9, 10));

    let both = map.map_to_decoded(map.derived_span(6, 10).unwrap(), &source).unwrap();
    assert_eq!(both.fidelity(), Fidelity::Collapsed);
    assert_eq!((both.ranges()[0].start(), both.ranges()[0].end()), (0, 10));
}

#[test]
fn exact_narrowing_never_cuts_a_character() {
    let source = decode("علی".as_bytes());
    let map = OffsetMap::build(6, vec![spec(0..6, vec![0..6], Fidelity::Exact)], &source).unwrap();
    let mid = map.derived_span(0, 3).unwrap();
    assert!(matches!(
        map.map_to_decoded(mid, &source).unwrap_err(),
        OffsetMapError::MappedRangeInvalid { .. }
    ));
}

// ---- M3 / E4 / M6 ---------------------------------------------------------------------

fn separator_map() -> (nie_domain::DecodedSource, OffsetMap) {
    // Derived text "ab\ncd": the newline is an inserted separator between blocks.
    let source = decode(b"abcd");
    let map = OffsetMap::build(
        5,
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(2..3, vec![2..2], Fidelity::Synthetic),
            spec(3..5, vec![2..4], Fidelity::Exact),
        ],
        &source,
    )
    .unwrap();
    (source, map)
}

#[test]
fn synthetic_span_cannot_be_evidence() {
    let (source, map) = separator_map();
    let only_separator = map.derived_span(2, 3).unwrap();
    assert_eq!(
        map.map_to_decoded(only_separator, &source).unwrap_err(),
        OffsetMapError::NoSourceMapping
    );
    let position = map.derived_span(2, 2).unwrap();
    assert_eq!(
        map.map_to_decoded(position, &source).unwrap_err(),
        OffsetMapError::EmptySpan
    );
}

#[test]
fn synthetic_text_contributes_no_source_and_lowers_fidelity() {
    let (source, map) = separator_map();
    let across = map.derived_span(1, 4).unwrap();
    let mapped = map.map_to_decoded(across, &source).unwrap();
    assert_eq!(mapped.fidelity(), Fidelity::Synthetic);
    // "b" (decoded 1..2) and "c" (decoded 2..3) touch and merge; the separator adds nothing.
    assert_eq!(mapped.ranges().len(), 1);
    assert_eq!((mapped.ranges()[0].start(), mapped.ranges()[0].end()), (1, 3));
}

#[test]
fn derived_evidence_is_stored_as_a_raw_span() {
    // M6: evidence from a derived view is the hull of the mapped ranges, in raw space.
    let bytes = with_bom("ab\u{FEFF}cd");
    let source = decode(&bytes);
    assert_eq!(source.bom_len(), 3);
    let map = OffsetMap::build(
        4,
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(2..4, vec![5..7], Fidelity::Exact),
        ],
        &source,
    )
    .unwrap();
    let mapped = map.map_to_decoded(map.derived_span(0, 4).unwrap(), &source).unwrap();
    let raw = mapped.evidence_raw_span(&source).unwrap();
    // decoded 0..7 -> raw 3..10 (the BOM shifts everything by 3).
    assert_eq!((raw.start(), raw.end()), (3, 10));
}

#[test]
fn derived_span_is_checked_against_the_view_length() {
    let (_, map) = separator_map();
    assert!(map.derived_span(0, 5).is_ok());
    assert_eq!(
        map.derived_span(0, 6),
        Err(nie_domain::SpanError::OutOfBounds { offset: 6, len: 5 })
    );
}

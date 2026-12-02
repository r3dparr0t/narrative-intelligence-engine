//! Contract tests: E1, E2, E4, M6 (DEC-003: exact fragments plus a display hull).

#![allow(clippy::single_range_in_vec_init)] // one-segment test vectors are intentional

mod fixtures;

use std::ops::Range;

use fixtures::*;
use nie_domain::{
    EvidenceError, EvidenceFragments, Fidelity, OffsetMap, SegmentSpec, SpanError,
};

fn spec(derived: Range<u64>, decoded: Vec<Range<u64>>, fidelity: Fidelity) -> SegmentSpec {
    SegmentSpec { derived, decoded, fidelity }
}

/// Source with a BOM and a zero-width no-break space between the two words:
/// raw  = EF BB BF | a b | EF BB BF (U+FEFF) | c d
/// decoded offsets: ab = 0..2, U+FEFF = 2..5, cd = 5..7
fn gapped_source() -> nie_domain::DecodedSource {
    decode(&with_bom("ab\u{FEFF}cd"))
}

#[test]
fn fragments_are_exact_and_the_hull_is_display_only() {
    let source = gapped_source();
    let map = OffsetMap::build(
        &source,
        "abcd",
        vec![
            spec(0..2, vec![0..2], Fidelity::Exact),
            spec(2..4, vec![5..7], Fidelity::Exact),
        ],
    )
    .unwrap();
    let mapped = map.map_to_decoded(map.derived_span(0, 4).unwrap()).unwrap();
    let evidence = mapped.to_evidence_fragments().unwrap();

    // Raw = decoded + 3 (BOM).
    let raw: Vec<_> = evidence.fragments().iter().map(|f| (f.start(), f.end())).collect();
    assert_eq!(raw, vec![(3, 5), (8, 10)]);
    assert_eq!((evidence.hull().start(), evidence.hull().end()), (3, 10));
    assert!(!evidence.is_contiguous());
    assert_eq!(evidence.fidelity(), Fidelity::Exact);

    // E2: excerpts are exactly the contributing text; the hull text includes the gap.
    assert_eq!(evidence.excerpts(&source).unwrap(), vec!["ab", "cd"]);
    assert_eq!(evidence.hull_text(&source).unwrap(), "ab\u{FEFF}cd");
}

#[test]
fn adjacent_source_ranges_merge_into_one_fragment() {
    let source = decode(b"abcdef");
    let map = OffsetMap::build(
        &source,
        "abcdef",
        vec![
            spec(0..3, vec![0..3], Fidelity::Exact),
            spec(3..6, vec![3..6], Fidelity::Exact),
        ],
    )
    .unwrap();
    let mapped = map.map_to_decoded(map.derived_span(1, 5).unwrap()).unwrap();
    let evidence = mapped.to_evidence_fragments().unwrap();
    assert!(evidence.is_contiguous());
    assert_eq!(evidence.fragments().len(), 1);
    assert_eq!(evidence.hull(), evidence.fragments()[0]);
    assert_eq!(evidence.excerpts(&source).unwrap(), vec!["bcde"]);
}

#[test]
fn collapsed_fidelity_propagates_to_evidence() {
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
    let mapped = map.map_to_decoded(map.derived_span(1, 3).unwrap()).unwrap();
    let evidence = mapped.to_evidence_fragments().unwrap();
    assert_eq!(evidence.fidelity(), Fidelity::Collapsed);
    assert_eq!(evidence.excerpts(&source).unwrap(), vec!["٢٣"]);
}

#[test]
fn evidence_from_a_raw_span_is_exact() {
    for text in [PERSIAN_BASIC, ZWNJ_NAMES, EMOJI, MIXED_SCRIPT] {
        for bom in [false, true] {
            let bytes = if bom { with_bom(text) } else { text.as_bytes().to_vec() };
            let source = decode(&bytes);
            let span = source.raw_span(source.bom_len(), source.raw_len()).unwrap();
            let evidence = EvidenceFragments::from_raw_span(&source, span).unwrap();
            assert_eq!(evidence.fidelity(), Fidelity::Exact);
            assert!(evidence.is_contiguous());
            assert_eq!(evidence.excerpts(&source).unwrap(), vec![text]);
        }
    }
}

#[test]
fn evidence_fragments_reject_invalid_shapes() {
    let source = decode(b"abcdefgh");
    let span = |a, b| source.raw_span(a, b).unwrap();

    assert_eq!(
        EvidenceFragments::new(&source, vec![], Fidelity::Exact).unwrap_err(),
        EvidenceError::Empty
    );
    assert_eq!(
        EvidenceFragments::new(&source, vec![span(2, 2)], Fidelity::Exact).unwrap_err(),
        EvidenceError::EmptyFragment { index: 0 }
    );
    assert_eq!(
        EvidenceFragments::new(&source, vec![span(4, 6), span(0, 2)], Fidelity::Exact).unwrap_err(),
        EvidenceError::NotSortedDisjoint { index: 1 }
    );
    assert_eq!(
        EvidenceFragments::new(&source, vec![span(0, 4), span(3, 6)], Fidelity::Exact).unwrap_err(),
        EvidenceError::NotSortedDisjoint { index: 1 }
    );
    assert_eq!(
        EvidenceFragments::new(&source, vec![span(0, 3), span(3, 6)], Fidelity::Exact).unwrap_err(),
        EvidenceError::Touching { index: 1 }
    );
    assert!(EvidenceFragments::new(&source, vec![span(0, 3), span(4, 6)], Fidelity::Exact).is_ok());
}

#[test]
fn evidence_cannot_point_into_the_preamble_or_a_foreign_source() {
    let source = decode(&with_bom("abc"));
    let preamble = source.raw_span(0, 3).unwrap();
    assert!(matches!(
        EvidenceFragments::new(&source, vec![preamble], Fidelity::Exact).unwrap_err(),
        EvidenceError::InvalidFragment {
            index: 0,
            cause: SpanError::TouchesPreamble { .. }
        }
    ));

    // A span minted for a longer source is revalidated against the one it is used with.
    let long = decode(b"abcdefgh");
    let span = long.raw_span(2, 8).unwrap();
    let short = decode(b"abc");
    assert!(matches!(
        EvidenceFragments::new(&short, vec![span], Fidelity::Exact).unwrap_err(),
        EvidenceError::InvalidFragment { index: 0, cause: SpanError::OutOfBounds { .. } }
    ));
}

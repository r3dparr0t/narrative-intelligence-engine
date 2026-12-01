//! Contract tests: S1, S4, D1–D6, I1/I2, E2.

mod fixtures;

use fixtures::*;
use nie_domain::{ContentHash, DecodeError, DecodedSource, HashAlgo, RawSource, SpanError};

// ---- S1 -------------------------------------------------------------------------------

#[test]
fn span_rejects_reversed_bounds() {
    let source = decode(b"abcdef");
    assert_eq!(
        source.raw_span(5, 3),
        Err(SpanError::Reversed { start: 5, end: 3 })
    );
    assert_eq!(
        source.decoded_span(2, 1),
        Err(SpanError::Reversed { start: 2, end: 1 })
    );
    // An empty span is a valid position.
    assert!(source.raw_span(3, 3).unwrap().is_empty());
}

#[test]
fn span_rejects_offsets_beyond_the_source() {
    let source = decode(b"abc");
    assert_eq!(
        source.raw_span(0, 4),
        Err(SpanError::OutOfBounds { offset: 4, len: 3 })
    );
    assert!(source.raw_span(0, 3).is_ok());
    assert_eq!(
        source.decoded_span(0, 9),
        Err(SpanError::OutOfBounds { offset: 9, len: 3 })
    );
}

// ---- S4 -------------------------------------------------------------------------------

#[test]
fn raw_span_rejects_mid_codepoint() {
    // علی: three 2-byte letters.
    let source = decode("علی".as_bytes());
    assert_eq!(
        source.raw_span(0, 1),
        Err(SpanError::NotOnBoundary { offset: 1 })
    );
    assert!(source.raw_span(0, 2).is_ok());
    assert!(source.raw_span(2, 6).is_ok());

    // a😀b: the emoji occupies raw 1..5.
    let source = decode(EMOJI.as_bytes());
    assert!(source.raw_span(1, 5).is_ok());
    for bad in [2, 3, 4] {
        assert_eq!(
            source.raw_span(0, bad),
            Err(SpanError::NotOnBoundary { offset: bad })
        );
    }
}

/// Exhaustive check against an independent oracle (`str::is_char_boundary`), with and
/// without a BOM, on every Persian/Unicode fixture.
#[test]
fn raw_span_accepts_exactly_character_boundaries() {
    for text in [
        PERSIAN_BASIC,
        ZWNJ_NAMES,
        EMOJI,
        MIXED_SCRIPT,
        ARABIC_YEH_KAF,
        DIGITS_MIXED,
    ] {
        for bom in [false, true] {
            let bytes = if bom {
                with_bom(text)
            } else {
                text.as_bytes().to_vec()
            };
            let source = decode(&bytes);
            let bom_len = if bom { 3 } else { 0 };
            let valid = |o: u64| o == 0 || (o >= bom_len && text.is_char_boundary((o - bom_len) as usize));
            let len = bytes.len() as u64;
            for start in 0..=len {
                for end in start..=len {
                    let expected_ok = valid(start) && valid(end);
                    assert_eq!(
                        source.raw_span(start, end).is_ok(),
                        expected_ok,
                        "text={text:?} bom={bom} span={start}..{end}"
                    );
                }
            }
        }
    }
}

// ---- D1 / D5 / D6 ---------------------------------------------------------------------

#[test]
fn invalid_utf8_is_undecodable_not_lossy() {
    let input = b"ab\xFFcd".to_vec();
    let failure = DecodedSource::decode(RawSource::new(input.clone())).unwrap_err();
    assert_eq!(failure.error, DecodeError::InvalidUtf8 { raw_offset: 2 });
    // The raw bytes come back untouched so an `undecodable` revision can still be stored.
    assert_eq!(failure.raw.bytes(), input.as_slice());

    // A truncated multi-byte sequence is also invalid.
    let failure = DecodedSource::decode(RawSource::new(b"ab\xD8".to_vec())).unwrap_err();
    assert_eq!(failure.error, DecodeError::InvalidUtf8 { raw_offset: 2 });
}

#[test]
fn utf16_bom_is_a_specific_diagnostic() {
    for bytes in [vec![0xFF, 0xFE, b'a', 0], vec![0xFE, 0xFF, 0, b'a']] {
        let failure = DecodedSource::decode(RawSource::new(bytes)).unwrap_err();
        assert_eq!(failure.error, DecodeError::Utf16Bom);
    }
}

#[test]
fn nul_bytes_mark_binary_suspect() {
    let failure = DecodedSource::decode(RawSource::new(b"ab\0cd".to_vec())).unwrap_err();
    assert_eq!(failure.error, DecodeError::BinarySuspect { raw_offset: 2 });

    // The offset is a raw offset, so it counts the BOM.
    let mut bytes = BOM.to_vec();
    bytes.extend_from_slice(b"a\0");
    let failure = DecodedSource::decode(RawSource::new(bytes)).unwrap_err();
    assert_eq!(failure.error, DecodeError::BinarySuspect { raw_offset: 4 });
}

// ---- D2 / D3 --------------------------------------------------------------------------

#[test]
fn bom_shifts_decoded_offsets_exactly() {
    let bytes = with_bom("علی");
    let source = decode(&bytes);
    assert_eq!(source.bom_len(), 3);
    assert_eq!(source.raw_len(), 9);
    assert_eq!(source.decoded_len(), 6);
    assert_eq!(source.text(), "علی");

    // The BOM itself is a valid raw span (the contract's Preamble) but has no decoded form.
    let preamble = source.raw_span(0, 3).unwrap();
    assert_eq!(
        source.raw_to_decoded(preamble),
        Err(SpanError::TouchesPreamble { start: 0, end: 3 })
    );
    // Offsets inside the BOM are not boundaries.
    assert_eq!(
        source.raw_span(1, 3),
        Err(SpanError::NotOnBoundary { offset: 1 })
    );

    // raw 3..7 is the first two letters; decoded 0..4.
    let raw = source.raw_span(3, 7).unwrap();
    let decoded = source.raw_to_decoded(raw).unwrap();
    assert_eq!((decoded.start(), decoded.end()), (0, 4));
    assert_eq!(source.text_of_decoded(decoded).unwrap(), "عل");
    assert_eq!(source.text_of_raw(raw).unwrap(), "عل");
    assert_eq!(source.decoded_to_raw(decoded).unwrap(), raw);
}

#[test]
fn only_the_leading_bom_is_stripped() {
    let mut bytes = BOM.to_vec();
    bytes.extend_from_slice(&BOM);
    bytes.push(b'a');
    let source = decode(&bytes);
    assert_eq!(source.bom_len(), 3);
    assert_eq!(source.text(), "\u{FEFF}a");
}

#[test]
fn spans_from_another_source_are_revalidated() {
    let long = decode(b"abcdefgh");
    let short = decode(b"abc");
    let span = long.raw_span(2, 8).unwrap();
    assert_eq!(
        short.raw_to_decoded(span),
        Err(SpanError::OutOfBounds { offset: 8, len: 3 })
    );
}

// ---- D4 -------------------------------------------------------------------------------

#[test]
fn line_endings_survive_roundtrip() {
    for bytes in [
        b"a\r\nb\r\nc".to_vec(),
        b"a\nb\nc".to_vec(),
        b"a\r\nb\nc\rd".to_vec(),
        b"a\rb\rc".to_vec(),
        with_bom("x\r\ny"),
    ] {
        let source = decode(&bytes);
        assert_eq!(
            source.text().as_bytes(),
            &bytes[source.bom_len() as usize..],
            "decoded text must equal raw minus BOM"
        );
        assert_eq!(source.reconstruct_raw(), bytes);
    }
}

#[test]
fn evidence_excerpt_verifies_against_the_source() {
    // E2: an excerpt re-read from the source equals the raw bytes it came from.
    for text in [PERSIAN_BASIC, EMOJI, ZWNJ_NAMES] {
        for bom in [false, true] {
            let bytes = if bom { with_bom(text) } else { text.as_bytes().to_vec() };
            let source = decode(&bytes);
            let start = source.bom_len();
            let span = source.raw_span(start, source.raw_len()).unwrap();
            assert_eq!(source.text_of_raw(span).unwrap(), text);
            assert_eq!(
                source.bytes_of_raw(span).unwrap(),
                text.as_bytes(),
            );
        }
    }
}

// ---- I1 / I2 --------------------------------------------------------------------------

#[test]
fn hash_changes_on_crlf_only_change() {
    let lf = RawSource::new(b"a\nb\n".to_vec());
    let crlf = RawSource::new(b"a\r\nb\r\n".to_vec());
    assert_ne!(lf.content_hash(), crlf.content_hash());
    assert_eq!(
        RawSource::new(b"a\nb\n".to_vec()).content_hash(),
        lf.content_hash()
    );
}

#[test]
fn hash_covers_the_bom() {
    let plain = RawSource::new(b"abc".to_vec());
    let with = RawSource::new(with_bom("abc"));
    assert_ne!(plain.content_hash(), with.content_hash());
    // The decoded text is identical, so a hash over decoded text would not tell them apart.
    assert_eq!(decode(plain.bytes()).text(), decode(with.bytes()).text());
}

#[test]
fn hash_is_over_raw_bytes_with_a_recorded_algorithm() {
    let bytes = with_bom(PERSIAN_BASIC);
    let source = RawSource::new(bytes.clone());
    assert_eq!(*source.content_hash(), ContentHash::of_raw_bytes(&bytes));
    assert_eq!(source.content_hash().algo(), HashAlgo::Blake3_256);
    assert_eq!(source.content_hash().algo().id(), "blake3-256");
    assert_eq!(source.content_hash().to_hex().len(), 64);
}

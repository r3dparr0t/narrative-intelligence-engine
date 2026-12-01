//! In-code fixtures (SOURCE_CONTRACT §11). File-based fixtures arrive with nie-ingest.
#![allow(dead_code)]

use nie_domain::{DecodedSource, RawSource};

pub const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

pub const PERSIAN_BASIC: &str = "علی به خانه رفت.";
pub const ZWNJ_NAMES: &str = "می\u{200C}رود و کتاب\u{200C}خانه";
pub const EMOJI: &str = "a😀b";
pub const MIXED_SCRIPT: &str = "فصل ۱۲: Chapter 3 — سلام!";
pub const ARABIC_YEH_KAF: &str = "كتابي و کتابی";
pub const DIGITS_MIXED: &str = "۱۲۳ ١٢٣ 123";

pub fn with_bom(text: &str) -> Vec<u8> {
    let mut bytes = BOM.to_vec();
    bytes.extend_from_slice(text.as_bytes());
    bytes
}

pub fn decode(bytes: &[u8]) -> DecodedSource {
    DecodedSource::decode(RawSource::new(bytes.to_vec())).expect("fixture must be decodable")
}

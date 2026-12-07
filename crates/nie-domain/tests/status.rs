//! RevisionStatus and DocumentLifecycle: stable persistence text and decode-error mapping.

use nie_domain::{
    ContinuityBasis, ContinuityHypothesis, ContinuityKind, ContinuityRank, DecodeError,
    DocumentId, DocumentLifecycle, ReviewState, RevisionStatus,
};
use uuid::Uuid;

#[test]
fn revision_status_text_round_trips_and_is_stable() {
    let all = [
        (RevisionStatus::Decoded, "decoded"),
        (RevisionStatus::Undecodable, "undecodable"),
        (RevisionStatus::BinarySuspect, "binary_suspect"),
        (RevisionStatus::TooLarge, "too_large"),
    ];
    for (status, text) in all {
        assert_eq!(status.as_str(), text);
        assert_eq!(RevisionStatus::parse(text), Some(status));
    }
    assert_eq!(RevisionStatus::parse("Decoded"), None);
    assert_eq!(RevisionStatus::parse(""), None);
}

#[test]
fn decode_errors_map_to_statuses_and_only_too_large_drops_the_bytes() {
    assert_eq!(RevisionStatus::from_decode_error(&DecodeError::Utf16Bom), RevisionStatus::Undecodable);
    assert_eq!(
        RevisionStatus::from_decode_error(&DecodeError::InvalidUtf8 { raw_offset: 3 }),
        RevisionStatus::Undecodable
    );
    assert_eq!(
        RevisionStatus::from_decode_error(&DecodeError::BinarySuspect { raw_offset: 0 }),
        RevisionStatus::BinarySuspect
    );
    assert!(RevisionStatus::Decoded.keeps_bytes());
    assert!(RevisionStatus::Undecodable.keeps_bytes());
    assert!(RevisionStatus::BinarySuspect.keeps_bytes());
    assert!(!RevisionStatus::TooLarge.keeps_bytes());
}

#[test]
fn document_lifecycle_text_round_trips() {
    assert_eq!(DocumentLifecycle::Live.as_str(), "live");
    assert_eq!(DocumentLifecycle::Tombstoned.as_str(), "tombstoned");
    assert_eq!(DocumentLifecycle::parse("live"), Some(DocumentLifecycle::Live));
    assert_eq!(DocumentLifecycle::parse("tombstoned"), Some(DocumentLifecycle::Tombstoned));
    assert_eq!(DocumentLifecycle::parse("deleted"), None);
}

#[test]
fn a_reloaded_hypothesis_can_carry_its_review_state_and_an_owned_rule() {
    let a = DocumentId::from_uuid(Uuid::from_u128(1));
    let b = DocumentId::from_uuid(Uuid::from_u128(2));
    let rule = String::from("loaded-from-storage");
    let h = ContinuityHypothesis::new(
        a, b, ContinuityKind::PathReuse, vec![ContinuityBasis::PathMatch], ContinuityRank::Low, rule,
    )
    .unwrap();
    assert_eq!(h.review_state(), ReviewState::Unreviewed);
    let h = h.with_review_state(ReviewState::Rejected);
    assert_eq!(h.review_state(), ReviewState::Rejected);
    assert_eq!(h.rule(), "loaded-from-storage");
}

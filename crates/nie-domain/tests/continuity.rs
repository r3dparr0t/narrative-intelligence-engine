//! ContinuityHypothesis shape rules (DEC-001, DEC-002).

use nie_domain::{
    ContinuityBasis as B, ContinuityError, ContinuityHypothesis, ContinuityKind as K,
    ContinuityRank, DocumentId, ReviewState, RevisionId,
};
use uuid::Uuid;

fn doc(n: u128) -> DocumentId {
    DocumentId::from_uuid(Uuid::from_u128(n))
}
fn rev(n: u128) -> RevisionId {
    RevisionId::from_uuid(Uuid::from_u128(n))
}
fn make(kind: K, basis: Vec<B>) -> Result<ContinuityHypothesis, ContinuityError> {
    ContinuityHypothesis::new(doc(1), doc(2), kind, basis, ContinuityRank::High, "test-rule")
}

#[test]
fn hypothesis_starts_unreviewed_and_keeps_its_provenance() {
    let h = make(K::Revival, vec![B::PathMatch, B::HashMatchRevision(rev(9))]).unwrap();
    assert_eq!(h.review_state(), ReviewState::Unreviewed);
    assert_eq!((h.from(), h.to()), (doc(1), doc(2)));
    assert_eq!(h.rule(), "test-rule");
    assert_eq!(h.basis().len(), 2);
    assert_eq!(h.rank(), ContinuityRank::High);
    assert_eq!(h.kind(), K::Revival);
}

#[test]
fn hypothesis_rejects_the_same_document_and_an_empty_basis() {
    let same = ContinuityHypothesis::new(
        doc(1), doc(1), K::Revival, vec![B::PathMatch], ContinuityRank::Low, "r",
    );
    assert_eq!(same.unwrap_err(), ContinuityError::SameDocument);
    assert_eq!(make(K::Revival, vec![]).unwrap_err(), ContinuityError::EmptyBasis);
}

#[test]
fn hypothesis_basis_must_fit_the_kind() {
    // Revival: path and/or revision hash.
    assert!(make(K::Revival, vec![B::PathMatch]).is_ok());
    assert!(make(K::Revival, vec![B::HashMatchRevision(rev(1))]).is_ok());
    assert!(make(K::Revival, vec![B::PartialContentSimilarity(900)]).is_err());
    // PathReuse: path alone.
    assert!(make(K::PathReuse, vec![B::PathMatch]).is_ok());
    assert_eq!(
        make(K::PathReuse, vec![B::PathMatch, B::HashMatchRevision(rev(1))]).unwrap_err(),
        ContinuityError::BasisKindMismatch(K::PathReuse)
    );
    // MoveAndEdit: similarity, never a path match (the path changed).
    assert!(make(K::MoveAndEdit, vec![B::PartialContentSimilarity(900)]).is_ok());
    assert!(make(K::MoveAndEdit, vec![B::PathMatch]).is_err());
    assert!(make(K::MoveAndEdit, vec![B::PartialContentSimilarity(900), B::PathMatch]).is_err());
    // Rename: a revision hash match.
    assert!(make(K::Rename, vec![B::HashMatchRevision(rev(1))]).is_ok());
    assert!(make(K::Rename, vec![B::PathMatch]).is_err());
}

#[test]
fn rank_orders_low_below_high() {
    assert!(ContinuityRank::Low < ContinuityRank::Medium);
    assert!(ContinuityRank::Medium < ContinuityRank::High);
}

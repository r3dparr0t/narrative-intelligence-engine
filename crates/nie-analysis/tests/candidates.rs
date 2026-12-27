//! Continuity candidates from content similarity (DEC-020): a moved and
//! lightly edited note is proposed as `move_and_edit` for human judgement,
//! never accepted automatically; below the threshold nothing is proposed.

use nie_analysis::{
    propose_move_and_edit, similarity_permille, CandidateText, MOVE_AND_EDIT_RULE,
    MOVE_AND_EDIT_THRESHOLD_PERMILLE,
};
use nie_domain::{ContinuityBasis, ContinuityKind, ContinuityRank, DocumentId, ReviewState};
use uuid::Uuid;

fn id(n: u128) -> DocumentId {
    DocumentId::from_uuid(Uuid::from_u128(n))
}

/// `count` distinct tokens starting at `offset`: w{offset} .. w{offset+count}.
fn tokens(offset: usize, count: usize) -> String {
    (offset..offset + count)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn doc(n: u128, text: String) -> CandidateText {
    CandidateText {
        document_id: id(n),
        text,
    }
}

#[test]
fn a_move_with_a_small_edit_is_proposed_with_its_score() {
    // 100 distinct tokens; the moved copy changes 5 of them.
    let earlier = doc(1, tokens(0, 100));
    let later = doc(2, format!("{} {}", tokens(0, 95), tokens(1000, 5)));

    let candidates = propose_move_and_edit(&[later], &[earlier]);
    assert_eq!(candidates.len(), 1);
    let candidate = &candidates[0];
    assert_eq!(candidate.from, id(1));
    assert_eq!(candidate.to, id(2));
    // Dice over token-form sets: 2*95 / (100+100) = 950 permille.
    assert_eq!(candidate.score_permille, 950);
    assert_eq!(candidate.rank, ContinuityRank::High);

    let hypothesis = candidate.hypothesis().unwrap();
    assert_eq!(hypothesis.kind(), ContinuityKind::MoveAndEdit);
    assert_eq!(hypothesis.review_state(), ReviewState::Unreviewed);
    assert_eq!(hypothesis.rule(), MOVE_AND_EDIT_RULE);
    assert_eq!(
        hypothesis.basis(),
        &[ContinuityBasis::PartialContentSimilarity(950)]
    );
}

#[test]
fn a_heavy_rewrite_below_the_threshold_is_not_proposed() {
    let earlier = doc(1, tokens(0, 100));
    // Only 30 of 100 tokens survive: Dice 300 permille, below the threshold.
    let later = doc(2, format!("{} {}", tokens(0, 30), tokens(1000, 70)));
    assert_eq!(similarity_permille(&earlier.text, &later.text), Some(300));
    const { assert!(300 < MOVE_AND_EDIT_THRESHOLD_PERMILLE) }
    assert!(propose_move_and_edit(&[later], &[earlier]).is_empty());
}

#[test]
fn rank_bands_follow_the_score() {
    let earlier = doc(1, tokens(0, 100));
    // 70 shared of 100+100: Dice 700 -> Medium. 55 shared: 550 -> Low.
    let medium = doc(2, format!("{} {}", tokens(0, 70), tokens(1000, 30)));
    let low = doc(3, format!("{} {}", tokens(0, 55), tokens(2000, 45)));
    let candidates = propose_move_and_edit(&[medium, low], &[earlier]);
    assert_eq!(candidates.len(), 2);
    let by_to = |n: u128| candidates.iter().find(|c| c.to == id(n)).unwrap();
    assert_eq!(by_to(2).rank, ContinuityRank::Medium);
    assert_eq!(by_to(3).rank, ContinuityRank::Low);
}

#[test]
fn arabic_script_variants_of_the_same_text_score_as_the_same() {
    // The same Persian paragraph, once with Arabic ي/ك/ة and Arabic-Indic
    // digits, once with Persian ی/ک/ه and Persian digits.
    let arabic = "كتاب كاتب در كتابخانه بود و يكي از داستانها را خواند \
                  قصه اي درباره ي مردي كه هر شب به كتابخانه مي رفت و \
                  كتابي تازه برمي داشت و تا صبح مي خواند و يادداشت برمي داشت \
                  در سال ١٩٨٤ و دوباره در سال ١٩٨٥ همان قصه را خواند";
    let persian = "کتاب کاتب در کتابخانه بود و یکی از داستانها را خواند \
                   قصه ای درباره ی مردی که هر شب به کتابخانه می رفت و \
                   کتابی تازه برمی داشت و تا صبح می خواند و یادداشت برمی داشت \
                   در سال ۱۹۸۴ و دوباره در سال ۱۹۸۵ همان قصه را خواند";
    let score = similarity_permille(arabic, persian).expect("enough tokens");
    assert!(
        score >= 900,
        "Arabic-script variant scored {score}, expected near-identical"
    );
    let candidates = propose_move_and_edit(&[doc(2, persian.into())], &[doc(1, arabic.into())]);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].rank, ContinuityRank::High);
}

#[test]
fn zwnj_forms_match_across_spellings() {
    // می‌رود (ZWNJ) against می رود (space) and میرود (joined), in a text
    // long enough to pass the minimum-token guard.
    let filler = tokens(0, 40);
    let zwnj = format!("{filler} او هر روز می‌رود و کتاب می‌خواند و نامه می‌نویسد");
    let spaced = format!("{filler} او هر روز می رود و کتاب می خواند و نامه می نویسد");
    let joined = format!("{filler} او هر روز میرود و کتاب میخواند و نامه مینویسد");
    for variant in [&spaced, &joined] {
        let score = similarity_permille(&zwnj, variant).expect("enough tokens");
        assert!(score >= 850, "ZWNJ variant scored {score}");
    }
}

#[test]
fn ambiguous_predecessors_are_all_proposed_ranked_none_chosen() {
    let later = doc(3, tokens(0, 100));
    let closer = doc(1, format!("{} {}", tokens(0, 90), tokens(1000, 10)));
    let farther = doc(2, format!("{} {}", tokens(0, 60), tokens(2000, 40)));
    let candidates = propose_move_and_edit(&[later], &[farther, closer]);
    assert_eq!(
        candidates.len(),
        2,
        "both predecessors, none silently chosen"
    );
    // Deterministic order: strongest first for the same new document.
    assert_eq!(candidates[0].from, id(1));
    assert_eq!(candidates[0].score_permille, 900);
    assert_eq!(candidates[1].from, id(2));
    assert_eq!(candidates[1].score_permille, 600);
}

#[test]
fn tiny_and_empty_documents_propose_nothing() {
    // Identical tiny texts: too few distinct tokens to mean anything.
    assert_eq!(similarity_permille("یک دو سه", "یک دو سه"), None);
    assert!(propose_move_and_edit(
        &[doc(2, "یک دو سه چهار".into())],
        &[doc(1, "یک دو سه پنج".into())]
    )
    .is_empty());
    // Empty and punctuation-only documents never crash and never match.
    assert_eq!(similarity_permille("", ""), None);
    assert!(propose_move_and_edit(&[doc(2, String::new())], &[doc(1, tokens(0, 100))]).is_empty());
    assert!(propose_move_and_edit(&[doc(2, tokens(0, 100))], &[doc(1, "…؟!".into())]).is_empty());
}

#[test]
fn a_document_is_never_its_own_predecessor() {
    let text = tokens(0, 100);
    assert!(propose_move_and_edit(&[doc(1, text.clone())], &[doc(1, text)]).is_empty());
}

#[test]
fn proposals_are_deterministic() {
    let new = vec![doc(3, tokens(0, 100)), doc(4, tokens(50, 100))];
    let predecessors = vec![doc(1, tokens(0, 100)), doc(2, tokens(40, 100))];
    let first = propose_move_and_edit(&new, &predecessors);
    let second = propose_move_and_edit(&new, &predecessors);
    assert_eq!(first, second);
    assert!(!first.is_empty());
}

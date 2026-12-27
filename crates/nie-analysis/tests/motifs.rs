//! Motif candidates from recurrence (DEC-024): a distinctive phrase
//! recurring across documents is proposed with its exact occurrences;
//! a phrase in one document, a ubiquitous phrase, and a stopword-only
//! phrase propose nothing. Candidates only — a human judgement decides.

use nie_analysis::{
    motif_label_key, propose_motif_candidates, MotifBlock, MotifDocument, MOTIF_MAX_CANDIDATES,
};
use nie_domain::{DocumentId, RevisionId};
use uuid::Uuid;

fn doc(n: u128, text: &str) -> MotifDocument {
    MotifDocument {
        document_id: DocumentId::from_uuid(Uuid::from_u128(n)),
        revision_id: RevisionId::from_uuid(Uuid::from_u128(1000 + n)),
        blocks: vec![MotifBlock {
            text: text.to_string(),
            raw_start: 0,
            block_id: None,
        }],
    }
}

#[test]
fn a_phrase_in_two_documents_is_proposed_with_exact_occurrences() {
    let a = doc(
        1,
        "شب بود و سایهٔ خط‌خطی روی دیوار افتاد. ایرج چراغ را خاموش کرد و خوابید.",
    );
    let b = doc(2, "صبح، سایهٔ خط‌خطی باز هم آنجا بود، کنار پنجرهٔ اتاق دکتر.");
    let scan = propose_motif_candidates(&[a, b]);
    let candidate = scan
        .proposals
        .iter()
        .find(|p| p.normalized_label == motif_label_key("سایهٔ خط‌خطی"))
        .unwrap_or_else(|| panic!("no motif candidate: {:?}", scan.proposals));
    assert_eq!(candidate.document_count, 2);
    assert_eq!(candidate.occurrence_total, 2);
    assert_eq!(candidate.occurrences.len(), 2);
    // The label is a surface form from the source, and every occurrence
    // is an exact fragment: the evidence is the block text at its span.
    assert!(candidate.label.contains("سایه"), "{}", candidate.label);
    for occurrence in &candidate.occurrences {
        assert!(
            occurrence.evidence_text.contains(&occurrence.surface_form),
            "{occurrence:?}"
        );
        assert!(occurrence.raw_start < occurrence.raw_end);
    }
    let docs: Vec<DocumentId> = candidate
        .occurrences
        .iter()
        .map(|o| o.document_id)
        .collect();
    assert!(docs.contains(&DocumentId::from_uuid(Uuid::from_u128(1))));
    assert!(docs.contains(&DocumentId::from_uuid(Uuid::from_u128(2))));
}

#[test]
fn a_phrase_in_one_document_only_proposes_nothing() {
    let a = doc(1, "سایهٔ خط‌خطی آمد. سایهٔ خط‌خطی رفت. باز سایهٔ خط‌خطی برگشت.");
    let b = doc(2, "متن دیگری دربارهٔ سفر و دریا و کشتی و بندر و موج.");
    let scan = propose_motif_candidates(&[a, b]);
    assert!(
        !scan
            .proposals
            .iter()
            .any(|p| p.normalized_label == motif_label_key("سایهٔ خط‌خطی")),
        "{:?}",
        scan.proposals
    );
}

#[test]
fn a_ubiquitous_phrase_is_suppressed() {
    // The same phrase in every one of six documents is the vault's
    // wallpaper, not a motif candidate.
    let docs: Vec<MotifDocument> = (1..=6)
        .map(|n| {
            doc(
                n,
                &format!("سایهٔ خط‌خطی روی دیوار بود. یادداشت شمارهٔ {n} دربارهٔ موضوعی دیگر و جدا."),
            )
        })
        .collect();
    let scan = propose_motif_candidates(&docs);
    assert!(
        !scan
            .proposals
            .iter()
            .any(|p| p.normalized_label == motif_label_key("سایهٔ خط‌خطی")),
        "{:?}",
        scan.proposals
    );
}

#[test]
fn stopword_only_and_single_content_phrases_propose_nothing() {
    let a = doc(1, "او به خانه رفت و در را بست و به اتاق برگشت.");
    let b = doc(2, "من به خانه آمدم و در را باز کردم و به حیاط رفتم.");
    let scan = propose_motif_candidates(&[a, b]);
    for proposal in &scan.proposals {
        assert_ne!(proposal.normalized_label, motif_label_key("و در"));
        assert_ne!(proposal.normalized_label, motif_label_key("به خانه"));
        assert_ne!(proposal.normalized_label, motif_label_key("در را"));
    }
}

#[test]
fn the_longest_phrase_wins_over_its_parts() {
    let a = doc(1, "سایهٔ خط‌خطی روی دیوار افتاد و ماند.");
    let b = doc(2, "باز سایهٔ خط‌خطی کنار پنجره بود.");
    let scan = propose_motif_candidates(&[a, b]);
    let labels: Vec<&str> = scan
        .proposals
        .iter()
        .map(|p| p.normalized_label.as_str())
        .collect();
    assert!(
        labels.contains(&motif_label_key("سایهٔ خط‌خطی").as_str()),
        "{labels:?}"
    );
    // Its parts recur in exactly the same documents; queueing them too
    // would make the author judge one recurrence three times.
    assert!(
        !labels.contains(&motif_label_key("سایهٔ خط").as_str()),
        "{labels:?}"
    );
    assert!(
        !labels.contains(&motif_label_key("خط خطی").as_str()),
        "{labels:?}"
    );
}

#[test]
fn arabic_and_zwnj_spellings_of_a_phrase_are_one_candidate() {
    let a = doc(1, "سایهٔ خط‌خطی روی دیوار افتاد.");
    // Arabic ي, and the compound written with a space instead of ZWNJ.
    let b = doc(2, "سايه خط خطي كنار پنجره بود.");
    let scan = propose_motif_candidates(&[a, b]);
    let matches: Vec<_> = scan
        .proposals
        .iter()
        .filter(|p| p.normalized_label == motif_label_key("سایهٔ خط‌خطی"))
        .collect();
    assert_eq!(matches.len(), 1, "{:?}", scan.proposals);
    assert_eq!(matches[0].document_count, 2);
}

#[test]
fn distinctive_phrases_rank_above_common_ones() {
    // «چراغ نفتی» tokens appear all over the vault (but the phrase only
    // in two documents); «سایهٔ خط‌خطی» appears nowhere else. The rare
    // phrase must not sit below the common one in the queue.
    let a = doc(1, "سایهٔ خط‌خطی آمد. چراغ نفتی روشن بود.");
    let b = doc(2, "سایهٔ خط‌خطی رفت. چراغ نفتی خاموش شد.");
    let c = doc(3, "چراغ در اتاق بود و نفت در انبار و نفتی دیگر هم بود.");
    let d = doc(4, "باز چراغ و نفت و بوی نفتی در راهرو پیچید.");
    let scan = propose_motif_candidates(&[a, b, c, d]);
    let position = |label: &str| {
        scan.proposals
            .iter()
            .position(|p| p.normalized_label == motif_label_key(label))
    };
    let rare = position("سایهٔ خط‌خطی").expect("rare phrase proposed");
    if let Some(common) = position("چراغ نفتی") {
        assert!(rare < common, "{:?}", scan.proposals);
    }
}

#[test]
fn candidates_are_capped_and_truncation_is_reported() {
    let phrases: Vec<String> = (0..60)
        .map(|i| format!("نشان{i} ویژه{i} دیده شد."))
        .collect();
    let text = phrases.join(" ");
    let scan = propose_motif_candidates(&[doc(1, &text), doc(2, &text)]);
    assert_eq!(scan.proposals.len(), MOTIF_MAX_CANDIDATES);
    assert!(scan.truncated >= 10, "truncated {}", scan.truncated);
}

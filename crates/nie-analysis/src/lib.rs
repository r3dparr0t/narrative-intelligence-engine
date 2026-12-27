//! Deterministic candidate generation (ARCHITECTURE §2.4, DEC-020).
//!
//! Extractors run deterministic-first and their outputs are candidates,
//! never canonical facts: this crate proposes, a recorded human judgement
//! decides. The first generator is continuity from content similarity: a
//! note that moved and changed in the same scan cannot continue its
//! identity automatically (SOURCE_CONTRACT §5.3 rule 5), so when the new
//! document's normalized token set is alike enough to an earlier
//! document's, a `move_and_edit` hypothesis is proposed for the review
//! queue (I8, I10). Nothing here accepts anything.
//!
//! Similarity is the Dice coefficient over token-form sets,
//! `2·|A∩B| / (|A|+|B|)`, in permille. Token forms come from the shared
//! normalizer (DEC-016, ZWNJ kept) tokenized as in search (DEC-017):
//! punctuation and whitespace are boundaries, a ZWNJ run contributes its
//! parts and its joined form, and forms are lowercased. Arabic-script
//! variants (ي/ك/ة), digit scripts and ZWNJ spellings (می‌رود / می رود /
//! میرود) therefore score as the same text. Dice is chosen over Jaccard
//! because a moved note that also grew or shrank should not be punished
//! twice for the size change, and over containment because a short note
//! wholly inside a long story is not thereby the same note.
//!
//! Work is bounded by an inverted index over predecessor tokens: a pair
//! is scored only when the two documents share at least one token form
//! and their set sizes are within the ratio the threshold allows
//! (Dice ≥ 500‰ needs min/max ≥ 1/3). Counting shared forms costs one
//! increment per (new-document token, predecessor containing it); there
//! is no all-pairs comparison.

use std::collections::{HashMap, HashSet};

use nie_domain::{
    ContinuityBasis, ContinuityError, ContinuityHypothesis, ContinuityKind, ContinuityRank,
    DocumentId,
};
use nie_normalize::{normalize_text, NormalizerPolicy};

/// Rule name recorded on every hypothesis this generator proposes
/// (provenance, DEC-001).
pub const MOVE_AND_EDIT_RULE: &str = "move-and-edit-token-similarity";

/// Minimum Dice similarity, in permille, for a `move_and_edit` proposal.
/// Below this, nothing is proposed: a heavy rewrite is a new note until a
/// human says otherwise.
pub const MOVE_AND_EDIT_THRESHOLD_PERMILLE: u16 = 500;

/// At or above this score the signal is [`ContinuityRank::High`].
pub const MOVE_AND_EDIT_HIGH_PERMILLE: u16 = 850;

/// At or above this score (and below high) the signal is
/// [`ContinuityRank::Medium`]; below it, down to the threshold,
/// [`ContinuityRank::Low`].
pub const MOVE_AND_EDIT_MEDIUM_PERMILLE: u16 = 650;

/// Minimum distinct token forms on each side. Tiny notes share most of
/// their few tokens with everything; below this a score means nothing
/// and nothing is proposed.
pub const MOVE_AND_EDIT_MIN_TOKENS: usize = 20;

const ZWNJ: char = '\u{200c}';

/// One document's decoded text, as candidate generation sees it. The
/// composition root decides which documents are new and which are
/// eligible predecessors; this crate only compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateText {
    /// The document's identity.
    pub document_id: DocumentId,
    /// Its decoded text (the active revision's, for a predecessor).
    pub text: String,
}

/// One proposed continuity candidate: the earlier document may continue
/// as the later one. A candidate is not a fact; it becomes a pending
/// hypothesis and only a human judgement links the ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimilarityCandidate {
    /// The earlier document.
    pub from: DocumentId,
    /// The later, newly appeared document.
    pub to: DocumentId,
    /// Dice similarity of the normalized token-form sets, in permille.
    pub score_permille: u16,
    /// Triage rank derived from the score bands. Not a truth value.
    pub rank: ContinuityRank,
}

impl SimilarityCandidate {
    /// The pending hypothesis this candidate proposes, with the score
    /// recorded in its basis so the human sees how alike the texts are.
    pub fn hypothesis(&self) -> Result<ContinuityHypothesis, ContinuityError> {
        ContinuityHypothesis::new(
            self.from,
            self.to,
            ContinuityKind::MoveAndEdit,
            vec![ContinuityBasis::PartialContentSimilarity(
                self.score_permille,
            )],
            self.rank,
            MOVE_AND_EDIT_RULE,
        )
    }
}

/// The token forms of a text: normalized (DEC-016), split on punctuation
/// and whitespace, ZWNJ runs contributing parts and the joined form,
/// lowercased — the same forms search indexes (DEC-017), minus the
/// adjacent-pair joins, which would inflate set overlap.
fn token_forms(text: &str) -> HashSet<String> {
    let normalized = normalize_text(text, &NormalizerPolicy::default());
    let mut forms = HashSet::new();
    // Runs of alphanumeric characters and internal ZWNJ; everything else
    // (punctuation, whitespace) is a boundary.
    for run in normalized.split(|c: char| !c.is_alphanumeric() && c != ZWNJ) {
        let parts: Vec<&str> = run.split(ZWNJ).filter(|part| !part.is_empty()).collect();
        for part in &parts {
            forms.insert(part.to_lowercase());
        }
        if parts.len() > 1 {
            forms.insert(parts.concat().to_lowercase());
        }
    }
    forms
}

fn dice_permille(shared: usize, a: usize, b: usize) -> u16 {
    // 2·shared/(a+b), rounded to the nearest permille; a+b > 0 here
    // because both sides passed the minimum-token guard.
    ((2 * shared * 1000 + (a + b) / 2) / (a + b)) as u16
}

fn rank_of(score_permille: u16) -> ContinuityRank {
    if score_permille >= MOVE_AND_EDIT_HIGH_PERMILLE {
        ContinuityRank::High
    } else if score_permille >= MOVE_AND_EDIT_MEDIUM_PERMILLE {
        ContinuityRank::Medium
    } else {
        ContinuityRank::Low
    }
}

/// Dice similarity of two texts' normalized token-form sets, in permille.
/// `None` when either side has fewer than
/// [`MOVE_AND_EDIT_MIN_TOKENS`] distinct forms: the score would mean
/// nothing, so there is no score.
pub fn similarity_permille(a: &str, b: &str) -> Option<u16> {
    let a = token_forms(a);
    let b = token_forms(b);
    if a.len() < MOVE_AND_EDIT_MIN_TOKENS || b.len() < MOVE_AND_EDIT_MIN_TOKENS {
        return None;
    }
    let shared = a.intersection(&b).count();
    Some(dice_permille(shared, a.len(), b.len()))
}

/// Propose `move_and_edit` candidates from each new document to each
/// eligible predecessor whose content is alike enough.
///
/// Every predecessor above the threshold is proposed, ranked; ambiguity
/// is shown to the human, never resolved here. A document is never its
/// own predecessor. The result is deterministic: ordered by new
/// document, then score descending, then predecessor id.
pub fn propose_move_and_edit(
    new_documents: &[CandidateText],
    predecessors: &[CandidateText],
) -> Vec<SimilarityCandidate> {
    // Token forms per predecessor, and the inverted index over them.
    let predecessor_forms: Vec<HashSet<String>> =
        predecessors.iter().map(|p| token_forms(&p.text)).collect();
    let mut postings: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, forms) in predecessor_forms.iter().enumerate() {
        if forms.len() < MOVE_AND_EDIT_MIN_TOKENS {
            continue;
        }
        for form in forms {
            postings.entry(form.as_str()).or_default().push(index);
        }
    }

    let mut candidates = Vec::new();
    for new in new_documents {
        let forms = token_forms(&new.text);
        if forms.len() < MOVE_AND_EDIT_MIN_TOKENS {
            continue;
        }
        // Shared-form counts, only for predecessors sharing a token.
        let mut shared: HashMap<usize, usize> = HashMap::new();
        for form in &forms {
            if let Some(indices) = postings.get(form.as_str()) {
                for &index in indices {
                    *shared.entry(index).or_default() += 1;
                }
            }
        }
        for (index, shared_count) in shared {
            let predecessor = &predecessors[index];
            if predecessor.document_id == new.document_id {
                continue;
            }
            let other = predecessor_forms[index].len();
            // Dice ≥ threshold needs min/max ≥ threshold/(2000−threshold)
            // = 1/3 at 500‰; skip pairs that cannot reach it.
            let (min, max) = (forms.len().min(other), forms.len().max(other));
            if min * 3 < max {
                continue;
            }
            let score = dice_permille(shared_count, forms.len(), other);
            if score >= MOVE_AND_EDIT_THRESHOLD_PERMILLE {
                candidates.push(SimilarityCandidate {
                    from: predecessor.document_id,
                    to: new.document_id,
                    score_permille: score,
                    rank: rank_of(score),
                });
            }
        }
    }
    candidates.sort_by(|a, b| {
        (
            a.to.as_uuid(),
            std::cmp::Reverse(a.score_permille),
            a.from.as_uuid(),
        )
            .cmp(&(
                b.to.as_uuid(),
                std::cmp::Reverse(b.score_permille),
                b.from.as_uuid(),
            ))
    });
    candidates
}

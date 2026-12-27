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

mod motif;

pub use motif::{
    motif_label_key, propose_motif_candidates, MotifBlock, MotifDocument, MotifOccurrence,
    MotifProposal, MotifScan, MOTIF_MAX_CANDIDATES, MOTIF_MAX_OCCURRENCES_STORED,
    MOTIF_MAX_TOKENS_PER_DOCUMENT, MOTIF_MIN_DOCUMENTS, MOTIF_NGRAM_MAX, MOTIF_NGRAM_MIN,
    MOTIF_RULE,
};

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

/// Rule name recorded on every membership candidate this generator
/// proposes (provenance, DEC-022).
pub const MEMBERSHIP_CANDIDATE_RULE: &str = "story-membership-signals";

/// Minimum Dice similarity, in permille, to a current member for a
/// membership proposal. Higher than continuity's 500‰ (DEC-020): the
/// same story is not the same document, chapters share a vocabulary
/// without being alike, and a false membership candidate costs the
/// author a judgement. A starting policy, not measured truth.
pub const MEMBERSHIP_SIMILARITY_THRESHOLD_PERMILLE: u16 = 700;

/// One live document as membership candidate generation sees it: identity,
/// file-name stem, first heading title, frontmatter values, wikilink
/// targets and decoded text. The composition root extracts these from
/// the stored parse; this crate only compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipDocument {
    /// The document's identity.
    pub document_id: DocumentId,
    /// File name without extension.
    pub file_stem: String,
    /// First heading's title text, when the document has one.
    pub heading_title: Option<String>,
    /// Frontmatter values (unquoted), every field.
    pub frontmatter_values: Vec<String>,
    /// Wikilink and embed targets (note names, may be empty).
    pub wikilink_targets: Vec<String>,
    /// Decoded text of the active revision.
    pub text: String,
}

/// One story as membership candidate generation sees it: identity, label,
/// and its current member documents (already resolved to documents;
/// block memberships count through their document).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipStory {
    /// The story's identity.
    pub story_id: nie_domain::StoryId,
    /// The story's current label.
    pub label: String,
    /// Current member documents, with their texts for similarity.
    pub members: Vec<MembershipDocument>,
}

/// One proposed membership candidate: this document may belong to this
/// story, on these signals. A candidate is not a membership; only a
/// recorded human judgement accepts it (ST5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipProposal {
    /// The story it may belong to.
    pub story_id: nie_domain::StoryId,
    /// The document that may be a member.
    pub document_id: DocumentId,
    /// Every signal that fired, strongest first.
    pub signals: Vec<nie_domain::MembershipCandidateSignal>,
}

/// A name reduced to its comparison key: normalized (DEC-016), trimmed,
/// lowercased, ZWNJ and whitespace removed so «می‌رود», «می رود» and
/// «میرود» name the same thing, as in search (DEC-017). This is also the
/// identity key for entity and relation candidates (DEC-023): the display
/// form stays the source form, the key decides sameness.
pub fn name_key(text: &str) -> String {
    normalize_text(text, &NormalizerPolicy::default())
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ZWNJ)
        .collect::<String>()
        .to_lowercase()
}

/// A frontmatter or wikilink reference reduced to a name key: `[[کاتب]]`,
/// `[[کاتب|نام]]` and `کاتب` all name the same note.
fn reference_key(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix("[[")
        .and_then(|rest| rest.strip_suffix("]]"))
        .unwrap_or(text);
    let text = text.split('|').next().unwrap_or(text);
    let text = text.split('#').next().unwrap_or(text);
    // A path reference names its last component.
    let text = text.rsplit('/').next().unwrap_or(text);
    name_key(text.strip_suffix(".md").unwrap_or(text))
}

/// Propose membership candidates for live documents against existing
/// stories, from deterministic signals only (DEC-022):
///
/// - the first heading title or the file name matches the story label;
/// - a frontmatter value or wikilink target names the story label or a
///   current member document;
/// - Dice similarity to a current member at or above
///   [`MEMBERSHIP_SIMILARITY_THRESHOLD_PERMILLE`].
///
/// Co-occurrence below every threshold proposes nothing (ST4). The
/// caller excludes documents that are already members (or whose
/// membership was superseded); a member is never proposed for its own
/// story here either. Similarity work is bounded by an inverted index
/// over member tokens, as in [`propose_move_and_edit`]: a pair is scored
/// only when it shares a token form and the set sizes can reach the
/// threshold (Dice ≥ 700‰ needs min/max ≥ 7/13). Deterministic order:
/// story, then document.
pub fn propose_membership_candidates(
    documents: &[MembershipDocument],
    stories: &[MembershipStory],
) -> Vec<MembershipProposal> {
    use nie_domain::MembershipCandidateSignal as Signal;

    // Token forms per document, once.
    let document_forms: Vec<HashSet<String>> =
        documents.iter().map(|d| token_forms(&d.text)).collect();

    let mut proposals = Vec::new();
    for story in stories {
        let label_key = name_key(&story.label);
        let member_ids: HashSet<DocumentId> = story.members.iter().map(|m| m.document_id).collect();
        // Names that reference this story: its label and its members'
        // file names and heading titles.
        let mut reference_keys: HashSet<String> = HashSet::new();
        if !label_key.is_empty() {
            reference_keys.insert(label_key.clone());
        }
        for member in &story.members {
            reference_keys.insert(name_key(&member.file_stem));
            if let Some(title) = &member.heading_title {
                reference_keys.insert(name_key(title));
            }
        }
        reference_keys.remove("");

        // Inverted index over member token forms for similarity.
        let member_forms: Vec<HashSet<String>> =
            story.members.iter().map(|m| token_forms(&m.text)).collect();
        let mut postings: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, forms) in member_forms.iter().enumerate() {
            if forms.len() < MOVE_AND_EDIT_MIN_TOKENS {
                continue;
            }
            for form in forms {
                postings.entry(form.as_str()).or_default().push(index);
            }
        }

        for (doc_index, document) in documents.iter().enumerate() {
            if member_ids.contains(&document.document_id) {
                continue;
            }
            let mut signals = Vec::new();
            if !label_key.is_empty()
                && document
                    .heading_title
                    .as_deref()
                    .is_some_and(|title| name_key(title) == label_key)
            {
                signals.push(Signal::HeadingTitle);
            }
            if !label_key.is_empty() && name_key(&document.file_stem) == label_key {
                signals.push(Signal::FileName);
            }
            if document
                .frontmatter_values
                .iter()
                .any(|value| reference_keys.contains(&reference_key(value)))
            {
                signals.push(Signal::Frontmatter);
            }
            if document
                .wikilink_targets
                .iter()
                .any(|target| reference_keys.contains(&reference_key(target)))
            {
                signals.push(Signal::Wikilink);
            }

            // Similarity to the best current member.
            let forms = &document_forms[doc_index];
            if forms.len() >= MOVE_AND_EDIT_MIN_TOKENS && !postings.is_empty() {
                let mut shared: HashMap<usize, usize> = HashMap::new();
                for form in forms {
                    if let Some(indices) = postings.get(form.as_str()) {
                        for &index in indices {
                            *shared.entry(index).or_default() += 1;
                        }
                    }
                }
                let mut best: Option<(u16, DocumentId)> = None;
                for (index, shared_count) in shared {
                    let other = member_forms[index].len();
                    let (min, max) = (forms.len().min(other), forms.len().max(other));
                    if min * 13 < max * 7 {
                        continue;
                    }
                    let score = dice_permille(shared_count, forms.len(), other);
                    if score >= MEMBERSHIP_SIMILARITY_THRESHOLD_PERMILLE
                        && best.is_none_or(|(best_score, _)| score > best_score)
                    {
                        best = Some((score, story.members[index].document_id));
                    }
                }
                if let Some((score_permille, member)) = best {
                    signals.push(Signal::MemberSimilarity {
                        score_permille,
                        member,
                    });
                }
            }

            if !signals.is_empty() {
                proposals.push(MembershipProposal {
                    story_id: story.story_id,
                    document_id: document.document_id,
                    signals,
                });
            }
        }
    }
    proposals.sort_by(|a, b| {
        (a.story_id.as_uuid(), a.document_id.as_uuid())
            .cmp(&(b.story_id.as_uuid(), b.document_id.as_uuid()))
    });
    proposals
}

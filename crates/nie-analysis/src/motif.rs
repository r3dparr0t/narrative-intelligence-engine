//! Motif candidates from recurrence (DEC-024, DATA_MODEL §6).
//!
//! A motif is recurrence, so its evidence is occurrences across
//! documents. This generator proposes distinctive normalized phrases
//! (token n-grams, n = 2..=4) that recur in at least
//! [`MOTIF_MIN_DOCUMENTS`] documents but not in most of the vault,
//! ranked by distinctiveness so filler never tops the queue. Every
//! occurrence is an exact source fragment with its provenance; the
//! label is the most common surface form. A candidate is not a motif:
//! whether a repeated phrase is a motif or a craft habit is the
//! author's judgement, never the statistic's.
//!
//! Policy (a starting policy, not tuned on real vault data):
//!
//! * Tokens are normalized per token (DEC-016) and ZWNJ compounds are
//!   split into parts, so «خط‌خطی», «خط خطی» and Arabic-script
//!   spellings are the same phrase. Phrases never cross a sentence or
//!   block boundary.
//! * A phrase needs at least two content tokens, first and last token
//!   content. Content excludes a small Persian/English function-word
//!   list, bare numbers, and one-character tokens, so a stopword-only
//!   phrase («و در را») and a one-content phrase («به خانه») propose
//!   nothing.
//! * Document frequency must be at least [`MOTIF_MIN_DOCUMENTS`] and
//!   at most half the documents (at least 2, so a two-document vault
//!   still works): a phrase in most of the vault is wallpaper.
//! * A phrase contained in a longer kept phrase with the same
//!   document frequency is not queued separately; the author judges
//!   one recurrence once.
//! * Ranking is distinctiveness: the sum of content-token idf
//!   (`ln(1 + documents/df)`) times `1 + ln(phrase df)`, stored as a
//!   milli-score in the basis. At most [`MOTIF_MAX_CANDIDATES`]
//!   candidates per run; the rest are counted as truncated.
//! * Stored occurrences are capped at
//!   [`MOTIF_MAX_OCCURRENCES_STORED`] (spread across documents first);
//!   the total count is recorded either way.
//!
//! Work is one pass building token streams plus n-gram counting over
//! them — an inverted index over phrases, no all-pairs comparison.
//! Tokens considered per document are capped at
//! [`MOTIF_MAX_TOKENS_PER_DOCUMENT`]; the caller bounds documents.

use std::collections::{HashMap, HashSet};

use nie_domain::{BlockId, DocumentId, RevisionId};
use nie_normalize::{normalize_text, NormalizerPolicy};

use crate::name_key;

/// Rule name recorded on every recurrence motif candidate (provenance,
/// DEC-001).
pub const MOTIF_RULE: &str = "motif-recurrence-ngrams";

/// A phrase must recur in at least this many documents.
pub const MOTIF_MIN_DOCUMENTS: usize = 2;

/// Shortest phrase, in tokens.
pub const MOTIF_NGRAM_MIN: usize = 2;

/// Longest phrase, in tokens.
pub const MOTIF_NGRAM_MAX: usize = 4;

/// Candidates proposed per run at most; the rest are truncated.
pub const MOTIF_MAX_CANDIDATES: usize = 50;

/// Occurrences stored per candidate at most (the total is recorded).
pub const MOTIF_MAX_OCCURRENCES_STORED: usize = 20;

/// Tokens considered per document at most.
pub const MOTIF_MAX_TOKENS_PER_DOCUMENT: usize = 20_000;

/// Longest evidence window around an occurrence, in characters.
const EVIDENCE_WINDOW_CHARS: usize = 240;

const ZWNJ: char = '\u{200c}';

/// One text block as motif generation sees it: exact source text and
/// the raw offset it starts at, so an occurrence names exact raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifBlock {
    /// Exact decoded text of the block.
    pub text: String,
    /// Raw byte offset of the block in its revision.
    pub raw_start: u64,
    /// The stored block, when known.
    pub block_id: Option<BlockId>,
}

/// One live document as motif generation sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifDocument {
    /// The document's identity.
    pub document_id: DocumentId,
    /// Its active revision, which occurrence offsets name.
    pub revision_id: RevisionId,
    /// Its text blocks, in order.
    pub blocks: Vec<MotifBlock>,
}

/// One exact occurrence of a proposed motif phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifOccurrence {
    /// The document it occurs in.
    pub document_id: DocumentId,
    /// The revision the offsets name.
    pub revision_id: RevisionId,
    /// The stored block containing it, when known.
    pub block_id: Option<BlockId>,
    /// Raw byte offset of the evidence fragment.
    pub raw_start: u64,
    /// Raw byte offset just past the evidence fragment.
    pub raw_end: u64,
    /// The phrase as it appears in the source at this occurrence.
    pub surface_form: String,
    /// The exact source fragment (the containing sentence, capped)
    /// supporting the candidate. It is the decoded text of the span.
    pub evidence_text: String,
}

/// One proposed motif candidate from recurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MotifProposal {
    /// Most common surface form of the phrase.
    pub label: String,
    /// Identity key: the phrase's token keys joined, so ZWNJ, spacing
    /// and Arabic-script spellings are one label.
    pub normalized_label: String,
    /// Documents the phrase recurs in.
    pub document_count: usize,
    /// Occurrences found in total (stored ones may be capped).
    pub occurrence_total: usize,
    /// Distinctiveness ranking score, thousandths.
    pub score_milli: i64,
    /// Stored occurrences, spread across documents first.
    pub occurrences: Vec<MotifOccurrence>,
}

/// What one recurrence scan proposed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MotifScan {
    /// Candidates, most distinctive first, capped.
    pub proposals: Vec<MotifProposal>,
    /// Qualifying candidates beyond the cap, not proposed this run.
    pub truncated: usize,
}

/// The identity key of a motif label, however it was proposed: its
/// token keys joined. A model label «سایهٔ خط‌خطی», a frontmatter
/// label «سایه خط خطی» and the recurrence phrase are one candidate.
pub fn motif_label_key(label: &str) -> String {
    let tokens = tokenize(label);
    if tokens.is_empty() {
        return name_key(label);
    }
    tokens.iter().map(|token| token.key.as_str()).collect()
}

/// Function words that carry no image: a phrase made only of these, or
/// with only one other token, is grammar, not a motif candidate.
fn is_stopword(key: &str) -> bool {
    matches!(
        key,
        // Persian function words (normalized forms).
        "و" | "در" | "به" | "از" | "که" | "را" | "این" | "آن" | "با" | "برای"
            | "است" | "بود" | "شد" | "می" | "نمی" | "هم" | "تا" | "بر" | "یا"
            | "اما" | "اگر" | "چون" | "چه" | "هر" | "یک" | "او" | "من" | "تو"
            | "ما" | "شما" | "ایشان" | "خود" | "دیگر" | "نیز" | "پس" | "پیش"
            | "روی" | "زیر" | "بین" | "بی" | "نه" | "شاید" | "هنوز" | "خیلی"
            | "کمی" | "بسیار" | "فقط" | "حتی" | "وقتی" | "همه" | "هیچ" | "چند"
            | "چرا" | "چگونه" | "کجا" | "ها" | "های" | "هایی" | "ام" | "ات"
            | "اش" | "مان" | "تان" | "شان" | "خواهد" | "خواست" | "کرد" | "کند"
            | "شود" | "شده" | "دارد" | "دارند" | "بودند" | "هست" | "نیست"
            // English function words.
            | "the" | "of" | "and" | "a" | "an" | "in" | "on" | "at" | "to"
            | "for" | "with" | "by" | "is" | "was" | "are" | "were" | "be"
            | "it" | "its" | "this" | "that" | "as" | "from" | "or" | "but"
            | "not" | "he" | "she" | "they" | "we" | "you" | "i" | "his"
            | "her" | "their" | "my" | "your" | "our" | "had" | "has" | "have"
            | "do" | "does" | "did" | "so" | "if" | "then" | "than" | "into"
            | "over" | "under"
    )
}

#[derive(Debug, Clone)]
struct Token {
    key: String,
    start: usize,
    end: usize,
    content: bool,
    /// A sentence boundary precedes this token.
    break_before: bool,
}

fn token_key(part: &str) -> String {
    normalize_text(part, &NormalizerPolicy::default())
        .chars()
        .filter(|c| *c != ZWNJ && !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

fn is_content(key: &str) -> bool {
    key.chars().count() >= 2 && key.chars().any(|c| c.is_alphabetic()) && !is_stopword(key)
}

/// Tokenize one block's exact text. Runs of alphanumeric characters,
/// internal ZWNJ and combining marks are words; a ZWNJ compound
/// contributes its parts as separate tokens with their own spans, so
/// «خط‌خطی» and «خط خطی» tokenize alike. Spans are byte offsets into
/// `text`; nothing is normalized in place.
fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut run: Option<(usize, usize)> = None; // (start, end) byte span
    let mut gap_break = true; // start of block is a boundary
    let flush =
        |run: &mut Option<(usize, usize)>, tokens: &mut Vec<Token>, gap_break: &mut bool| {
            if let Some((start, end)) = run.take() {
                let surface = &text[start..end];
                let mut offset = start;
                for part in surface.split(ZWNJ) {
                    let part_start = offset;
                    let part_end = offset + part.len();
                    offset = part_end + ZWNJ.len_utf8();
                    if part.is_empty() {
                        continue;
                    }
                    let key = token_key(part);
                    if key.is_empty() {
                        continue;
                    }
                    tokens.push(Token {
                        content: is_content(&key),
                        key,
                        start: part_start,
                        end: part_end,
                        break_before: *gap_break,
                    });
                    *gap_break = false;
                }
            }
        };
    for (index, c) in text.char_indices() {
        let in_word = c.is_alphanumeric()
            || c == ZWNJ
            || ('\u{0640}'..='\u{0655}').contains(&c)
            || c == '\u{0670}';
        if in_word {
            match &mut run {
                Some((_, end)) => *end = index + c.len_utf8(),
                None => run = Some((index, index + c.len_utf8())),
            }
        } else {
            flush(&mut run, &mut tokens, &mut gap_break);
            if matches!(c, '.' | '؟' | '?' | '!' | '…' | '\n' | '؛' | ';') {
                gap_break = true;
            }
        }
    }
    flush(&mut run, &mut tokens, &mut gap_break);
    tokens
}

/// The evidence window for a phrase span inside a block: its sentence,
/// capped at [`EVIDENCE_WINDOW_CHARS`] characters around the phrase.
/// Returns byte offsets into the block text; the fragment is exact.
fn evidence_window(text: &str, phrase_start: usize, phrase_end: usize) -> (usize, usize) {
    let boundary = |c: char| matches!(c, '.' | '؟' | '?' | '!' | '…' | '\n');
    let mut start = 0;
    for (index, c) in text[..phrase_start].char_indices() {
        if boundary(c) {
            start = index + c.len_utf8();
        }
    }
    let mut end = text.len();
    for (index, c) in text[phrase_end..].char_indices() {
        if boundary(c) {
            end = phrase_end + index + c.len_utf8();
            break;
        }
    }
    if text[start..end].chars().count() > EVIDENCE_WINDOW_CHARS {
        // Too long a sentence: keep a window around the phrase itself.
        let half = EVIDENCE_WINDOW_CHARS / 2;
        let mut window_start = phrase_start;
        for (index, _) in text[..phrase_start].char_indices().rev().take(half) {
            window_start = index;
        }
        let mut window_end = phrase_end;
        for (index, c) in text[phrase_end..].char_indices().take(half) {
            window_end = phrase_end + index + c.len_utf8();
        }
        start = window_start;
        end = window_end;
    }
    // Trim surrounding whitespace, keeping span and fragment in step.
    while start < phrase_start && text[start..].starts_with(char::is_whitespace) {
        start += text[start..].chars().next().map_or(0, char::len_utf8);
    }
    while end > phrase_end && text[..end].ends_with(char::is_whitespace) {
        end -= text[..end].chars().next_back().map_or(0, char::len_utf8);
    }
    (start, end)
}

struct PhraseStats {
    documents: HashSet<usize>,
    total: usize,
}

/// Propose motif candidates from phrase recurrence across `documents`
/// (the live documents of one vault, as the caller bounds them).
/// Deterministic: most distinctive first, ties by document count then
/// label key.
pub fn propose_motif_candidates(documents: &[MotifDocument]) -> MotifScan {
    let document_total = documents.len();
    if document_total < MOTIF_MIN_DOCUMENTS {
        return MotifScan::default();
    }
    // A phrase in most of the vault is wallpaper; at least 2 so a
    // two-document vault still proposes.
    let max_documents = (document_total / 2).max(MOTIF_MIN_DOCUMENTS);

    // Token streams per document (per block), capped per document.
    let mut streams: Vec<Vec<Vec<Token>>> = Vec::with_capacity(document_total);
    let mut token_documents: HashMap<String, HashSet<usize>> = HashMap::new();
    for (doc_index, document) in documents.iter().enumerate() {
        let mut blocks = Vec::new();
        let mut budget = MOTIF_MAX_TOKENS_PER_DOCUMENT;
        for block in &document.blocks {
            if budget == 0 {
                break;
            }
            let mut tokens = tokenize(&block.text);
            tokens.truncate(budget);
            budget -= tokens.len();
            for token in &tokens {
                token_documents
                    .entry(token.key.clone())
                    .or_default()
                    .insert(doc_index);
            }
            blocks.push(tokens);
        }
        streams.push(blocks);
    }

    // Count phrases: document frequency and total occurrences.
    let mut phrases: HashMap<Vec<String>, PhraseStats> = HashMap::new();
    for (doc_index, blocks) in streams.iter().enumerate() {
        for tokens in blocks {
            for n in MOTIF_NGRAM_MIN..=MOTIF_NGRAM_MAX {
                for window in tokens.windows(n) {
                    if window[1..].iter().any(|token| token.break_before) {
                        continue;
                    }
                    if !window.first().is_some_and(|t| t.content)
                        || !window.last().is_some_and(|t| t.content)
                        || window.iter().filter(|t| t.content).count() < 2
                    {
                        continue;
                    }
                    let key: Vec<String> = window.iter().map(|token| token.key.clone()).collect();
                    let stats = phrases.entry(key).or_insert_with(|| PhraseStats {
                        documents: HashSet::new(),
                        total: 0,
                    });
                    stats.documents.insert(doc_index);
                    stats.total += 1;
                }
            }
        }
    }

    // Qualify and score.
    struct Qualified {
        key: Vec<String>,
        document_count: usize,
        total: usize,
        score_milli: i64,
    }
    let idf = |key: &str| -> f64 {
        let df = token_documents.get(key).map_or(1, HashSet::len) as f64;
        (1.0 + document_total as f64 / df).ln()
    };
    let mut qualified: Vec<Qualified> = phrases
        .into_iter()
        .filter(|(_, stats)| {
            stats.documents.len() >= MOTIF_MIN_DOCUMENTS && stats.documents.len() <= max_documents
        })
        .map(|(key, stats)| {
            let distinctiveness: f64 = key
                .iter()
                .filter(|token| is_content(token))
                .map(|token| idf(token))
                .sum();
            let score = distinctiveness * (1.0 + (stats.documents.len() as f64).ln());
            Qualified {
                key,
                document_count: stats.documents.len(),
                total: stats.total,
                score_milli: (score * 1000.0).round() as i64,
            }
        })
        .collect();

    // Longest first: a phrase contained in a longer kept phrase with
    // the same document frequency is the same recurrence.
    qualified.sort_by(|a, b| {
        (b.key.len(), b.score_milli, b.document_count)
            .cmp(&(a.key.len(), a.score_milli, a.document_count))
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut kept: Vec<Qualified> = Vec::new();
    for candidate in qualified {
        let subsumed = kept.iter().any(|longer| {
            longer.document_count == candidate.document_count
                && longer
                    .key
                    .windows(candidate.key.len())
                    .any(|window| window == candidate.key.as_slice())
        });
        if !subsumed {
            kept.push(candidate);
        }
    }

    // Rank by distinctiveness and cap.
    kept.sort_by(|a, b| {
        (b.score_milli, b.document_count)
            .cmp(&(a.score_milli, a.document_count))
            .then_with(|| a.key.cmp(&b.key))
    });
    let truncated = kept.len().saturating_sub(MOTIF_MAX_CANDIDATES);
    kept.truncate(MOTIF_MAX_CANDIDATES);

    // Collect occurrences for the kept phrases only.
    let kept_keys: HashMap<Vec<String>, usize> = kept
        .iter()
        .enumerate()
        .map(|(index, q)| (q.key.clone(), index))
        .collect();
    let mut occurrences: Vec<Vec<MotifOccurrence>> = kept.iter().map(|_| Vec::new()).collect();
    let mut surfaces: Vec<HashMap<String, usize>> = kept.iter().map(|_| HashMap::new()).collect();
    for (doc_index, document) in documents.iter().enumerate() {
        for (block_index, tokens) in streams[doc_index].iter().enumerate() {
            let block = &document.blocks[block_index];
            for n in MOTIF_NGRAM_MIN..=MOTIF_NGRAM_MAX {
                for window in tokens.windows(n) {
                    if window[1..].iter().any(|token| token.break_before) {
                        continue;
                    }
                    let key: Vec<String> = window.iter().map(|token| token.key.clone()).collect();
                    let Some(&index) = kept_keys.get(&key) else {
                        continue;
                    };
                    let phrase_start = window.first().expect("window").start;
                    let phrase_end = window.last().expect("window").end;
                    let surface = block.text[phrase_start..phrase_end].to_string();
                    *surfaces[index].entry(surface.clone()).or_default() += 1;
                    let (win_start, win_end) =
                        evidence_window(&block.text, phrase_start, phrase_end);
                    occurrences[index].push(MotifOccurrence {
                        document_id: document.document_id,
                        revision_id: document.revision_id,
                        block_id: block.block_id,
                        raw_start: block.raw_start + win_start as u64,
                        raw_end: block.raw_start + win_end as u64,
                        surface_form: surface,
                        evidence_text: block.text[win_start..win_end].to_string(),
                    });
                }
            }
        }
    }

    let proposals = kept
        .into_iter()
        .enumerate()
        .map(|(index, qualified)| {
            // Most common surface form; ties by first spelling order.
            let label = surfaces[index]
                .iter()
                .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
                .map(|(surface, _)| surface.clone())
                .unwrap_or_else(|| qualified.key.join(" "));
            // Spread stored occurrences across documents first.
            let mut all = std::mem::take(&mut occurrences[index]);
            let mut stored: Vec<MotifOccurrence> = Vec::new();
            let mut seen_documents: HashSet<DocumentId> = HashSet::new();
            for occurrence in &all {
                if seen_documents.insert(occurrence.document_id) {
                    stored.push(occurrence.clone());
                }
            }
            for occurrence in all.drain(..) {
                if stored.len() >= MOTIF_MAX_OCCURRENCES_STORED {
                    break;
                }
                if !stored.contains(&occurrence) {
                    stored.push(occurrence);
                }
            }
            stored.truncate(MOTIF_MAX_OCCURRENCES_STORED);
            MotifProposal {
                label,
                normalized_label: qualified.key.concat(),
                document_count: qualified.document_count,
                occurrence_total: qualified.total,
                score_milli: qualified.score_milli,
                occurrences: stored,
            }
        })
        .collect();
    MotifScan {
        proposals,
        truncated,
    }
}

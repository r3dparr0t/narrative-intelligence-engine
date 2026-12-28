//! Lexical search over normalized derived views (ARCHITECTURE §2.7, DEC-017).
//!
//! The index is **derived and rebuildable**: it is built in memory from decoded sources,
//! holds no authoritative state, and can be dropped and rebuilt at any time. SQLite stays
//! authoritative; nothing here writes anywhere.
//!
//! ARCHITECTURE §2.7 names Tantivy for lexical retrieval. This step deliberately does not
//! add it: it is a heavy dependency for a Termux/offline build and the corpus is one
//! person's vault. [`SearchBackend`] is the seam a Tantivy backend can later replace;
//! [`InvertedIndex`] is the small in-memory implementation behind it (DEC-017).
//!
//! Matching rules:
//!
//! * Documents and queries are normalized with the identical rules (`nie-normalize`,
//!   ZWNJ kept), so Arabic ي/ك find Persian ی/ک and ۱۲۳ finds 123 and vice versa.
//! * ZWNJ is a token boundary **and** the joined form is indexed, and adjacent tokens
//!   separated by one space are also indexed joined. A query is expanded the same way,
//!   so می‌رود, می رود and میرود all find each other.
//! * Latin case is folded for the key; the evidence fragment keeps the original case.
//! * Every match carries the exact original fragment, mapped through the derived view's
//!   `OffsetMap` (contract M2/M6). Nothing synthetic is ever a match: normalization
//!   inserts no text, so a fragment is always real source text, original spelling included.
//!
//! Ranking is transparent, never an opaque merge (ARCHITECTURE §2.7). For each query term
//! `t` in a document, with `N` documents indexed and `df` documents containing `t`:
//!
//! ```text
//! idf(t)         = ln(1 + N / df)
//! weighted_tf    = body_tf + 3 * heading_tf
//! lexical_score += idf(t) * body_tf / (1 + body_tf)
//! heading_boost += idf(t) * (weighted_tf / (1 + weighted_tf) - body_tf / (1 + body_tf))
//! score          = lexical_score + heading_boost
//! ```
//!
//! The structural boost is reported separately from the lexical score. Ordering is score
//! descending, then path, then document id — the same query on the same index always
//! returns the same order.
//!
//! [`SearchBackend::search_filtered`] restricts a search to an eligible-document set
//! (story filtering, DEC-021): the filter applies before the hit cap, scores keep the
//! whole index's idf, and hits carry story-membership annotation filled in by the
//! composition root, never by the backend.
//!
//! Semantic retrieval (DEC-025) is the separate optional layer
//! ARCHITECTURE §2.7 names: [`semantic_hits`] ranks stored chunk
//! vectors by cosine similarity (brute force; the composition root
//! bounds how many chunks exist, and an approximate-nearest-neighbour
//! backend can replace this behind the same shape), and
//! [`fuse_hybrid`] merges a lexical and a semantic ranking by
//! reciprocal rank, keeping each signal's own score on the hit.
//! Semantic matches carry the chunk's exact source fragment, like
//! lexical matches carry theirs; nothing synthetic is ever shown.
//!
//! ```
//! use nie_domain::{DecodedSource, DocumentId, RawSource, RevisionId};
//! use nie_search::{InvertedIndex, SearchBackend, SearchDocument};
//!
//! let document = SearchDocument {
//!     document_id: DocumentId::from_uuid(uuid::Uuid::nil()),
//!     revision_id: RevisionId::from_uuid(uuid::Uuid::nil()),
//!     path: "story.md".to_string(),
//!     title: None,
//!     source: DecodedSource::decode(RawSource::new("يك كتاب".as_bytes().to_vec())).unwrap(),
//!     heading_ranges: Vec::new(),
//! };
//! let index = InvertedIndex::build(vec![document]).unwrap();
//! let results = index.search("کتاب");
//! assert_eq!(results.hits[0].matches[0].fragment, "كتاب"); // exact original spelling
//! ```

#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::ops::Range;

use nie_domain::{
    DecodedSource, DocumentId, EntityId, EntityKind, MembershipRole, MotifId, OffsetMapError,
    RelationId, RevisionId, StoryId,
};

/// How faithfully a match's fragment reproduces its source (contract §4).
pub use nie_domain::Fidelity;
use nie_normalize::{normalize_text, Normalizer, NormalizerPolicy};

mod semantic;

pub use semantic::{
    cosine_similarity, fuse_hybrid, semantic_hits, EmbeddedChunk,
    MAX_SEMANTIC_MATCHES_PER_DOCUMENT, RRF_K,
};

/// Most matches shown for one document; the true total is in [`SearchHit::match_count`].
pub const MAX_MATCHES_PER_DOCUMENT: usize = 5;
/// Most documents returned for one query.
pub const MAX_HITS: usize = 50;
/// Weight of a heading occurrence relative to a body occurrence.
const HEADING_WEIGHT: f64 = 3.0;
/// Characters of context kept on each side of a fragment.
const CONTEXT_CHARS: usize = 48;
const ZWNJ: char = '\u{200c}';

/// One document to index: its identity, where it lives, and its decoded source.
/// `heading_ranges` are decoded byte ranges (for example heading title spans) whose
/// matches earn the structural boost; empty means no boost anywhere.
#[derive(Debug)]
pub struct SearchDocument {
    /// Document identity.
    pub document_id: DocumentId,
    /// The revision being indexed.
    pub revision_id: RevisionId,
    /// Vault-relative path, for display and tie-breaking.
    pub path: String,
    /// Display title, when the caller knows one (first heading, file name).
    pub title: Option<String>,
    /// The decoded source. Borrowed by the derived view during indexing only;
    /// the index keeps exact fragments, not the source.
    pub source: DecodedSource,
    /// Decoded ranges that count as headings for the structural boost.
    pub heading_ranges: Vec<Range<u64>>,
}

/// One exact match inside a document.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchMatch {
    /// The normalized query term that matched.
    pub term: String,
    /// The exact original text, original spelling included (never synthetic).
    pub fragment: String,
    /// The fragment with its surroundings, for display.
    pub context: String,
    /// Byte range of the fragment inside `context`.
    pub fragment_start: u64,
    /// Byte range of the fragment inside `context`.
    pub fragment_end: u64,
    /// Decoded ranges the fragment came from (contract M2).
    pub decoded_ranges: Vec<Range<u64>>,
    /// Raw ranges of the same evidence (contract M6).
    pub raw_ranges: Vec<Range<u64>>,
    /// Weakest fidelity of the segments the match touched.
    pub fidelity: Fidelity,
    /// The match lies inside a heading range.
    pub in_heading: bool,
    /// The match lies inside a block that is a current story member
    /// (DEC-021). The backend leaves this `false`; the composition root,
    /// which knows the memberships, marks it after searching.
    pub in_member_block: bool,
}

/// A current story membership of a hit document, for display context
/// (DEC-021): «در داستان کاتب (اصلی)». Filled by the composition root,
/// which reads memberships fresh at search time; backends leave it empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitStory {
    /// The story's identity.
    pub story_id: StoryId,
    /// The story's current label.
    pub label: String,
    /// The registered role of the membership.
    pub role: MembershipRole,
    /// The membership names a block of the document, not the document itself.
    pub via_block: bool,
}

/// An accepted entity present in a hit document's active revision
/// (DEC-027): «ایرج (شخصیت)». Filled by the composition root, which
/// reads mentions fresh at search time; backends leave it empty.
/// Only mentions naming the document's active revision count — stale
/// evidence neither includes nor annotates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitEntity {
    /// The entity's identity.
    pub entity_id: EntityId,
    /// The entity's current label.
    pub label: String,
    /// The registered kind the author accepted it under.
    pub kind: EntityKind,
    /// Mentions in the document's active revision.
    pub mention_count: usize,
}

/// An accepted motif occurring in a hit document's active revision
/// (DEC-027), filled like [`HitEntity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitMotif {
    /// The motif's identity.
    pub motif_id: MotifId,
    /// The motif's current label.
    pub label: String,
    /// Stored occurrences in the document's active revision.
    pub occurrence_count: usize,
}

/// An accepted relation whose evidence sits in a hit document's
/// active revision (DEC-031): «ایرج — ساکن است در — تهران». Filled by
/// the composition root like [`HitEntity`]; only evidence naming the
/// active revision counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitRelation {
    /// The relation's identity.
    pub relation_id: RelationId,
    /// Subject name, in source form.
    pub subject: String,
    /// The predicate the author accepted (the relation type).
    pub predicate: String,
    /// Object name, in source form.
    pub object: String,
    /// Evidence fragments in the document's active revision.
    pub evidence_count: usize,
}

/// One document that matched, with its score broken into its parts.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// Document identity.
    pub document_id: DocumentId,
    /// The indexed revision.
    pub revision_id: RevisionId,
    /// Vault-relative path.
    pub path: String,
    /// Display title, when known.
    pub title: Option<String>,
    /// `lexical_score + heading_boost` for a lexical hit; the best
    /// chunk's cosine for a semantic hit; the reciprocal-rank fusion
    /// score for a hybrid hit (DEC-025). The parts below always say
    /// which signal contributed what — scores are never merged opaquely
    /// (ARCHITECTURE §2.7).
    pub score: f64,
    /// The lexical part of the score (see the crate formula); zero for
    /// a hit only semantic retrieval found.
    pub lexical_score: f64,
    /// The structural (heading) part of the score, reported separately.
    pub heading_boost: f64,
    /// The best chunk's cosine similarity, when semantic retrieval
    /// contributed this hit (DEC-025); `None` for a purely lexical hit.
    pub semantic_score: Option<f64>,
    /// Up to [`MAX_MATCHES_PER_DOCUMENT`] matches, heading matches first in
    /// selection, then shown in source order.
    pub matches: Vec<SearchMatch>,
    /// Total matches in the document, before the cap.
    pub match_count: usize,
    /// Current story memberships of the document (DEC-021), filled by the
    /// composition root after searching; empty from the backend itself.
    pub stories: Vec<HitStory>,
    /// Accepted entities present in the document's active revision
    /// (DEC-027), filled by the composition root; empty from the backend.
    pub entities: Vec<HitEntity>,
    /// Accepted motifs occurring in the document's active revision
    /// (DEC-027), filled by the composition root; empty from the backend.
    pub motifs: Vec<HitMotif>,
    /// Accepted relations evidenced in the document's active revision
    /// (DEC-031), filled by the composition root; empty from the backend.
    pub relations: Vec<HitRelation>,
    /// A human still owes a judgement on a candidate naming this
    /// document (DEC-031), filled by the composition root.
    pub pending_review: bool,
}

/// The answer to one query.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResults {
    /// The normalized query terms of the winning expansion, for display.
    pub query_terms: Vec<String>,
    /// Matching documents, best first (at most [`MAX_HITS`]).
    pub hits: Vec<SearchHit>,
    /// How many documents the index held.
    pub documents_searched: usize,
}

/// Why an index could not be built.
#[derive(Debug)]
pub enum SearchError {
    /// Normalizing a document failed (an offset-map invariant; a bug, reported).
    Normalize(OffsetMapError),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchError::Normalize(error) => write!(f, "normalizing for search failed: {error}"),
        }
    }
}

impl std::error::Error for SearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SearchError::Normalize(error) => Some(error),
        }
    }
}

impl From<OffsetMapError> for SearchError {
    fn from(error: OffsetMapError) -> Self {
        SearchError::Normalize(error)
    }
}

/// The backend seam (DEC-017): today [`InvertedIndex`], later possibly Tantivy.
/// Callers depend on this, not on the implementation.
pub trait SearchBackend {
    /// Search the indexed documents. An empty or punctuation-only query matches nothing.
    fn search(&self, query: &str) -> SearchResults;

    /// Search only `eligible` documents when a set is given (DEC-021, story
    /// filtering). The filter applies **before** ranking caps, so a filtered
    /// search is never starved by ineligible hits; scores keep the whole
    /// index's idf, so a hit's score is the same filtered or not.
    /// `documents_searched` counts the eligible indexed documents.
    fn search_filtered(
        &self,
        query: &str,
        eligible: Option<&BTreeSet<DocumentId>>,
    ) -> SearchResults;
}

#[derive(Debug, Clone)]
struct Occurrence {
    document: usize,
    fragment: String,
    context: String,
    fragment_start: u64,
    fragment_end: u64,
    decoded_ranges: Vec<Range<u64>>,
    raw_ranges: Vec<Range<u64>>,
    fidelity: Fidelity,
    in_heading: bool,
}

#[derive(Debug)]
struct IndexedDocument {
    document_id: DocumentId,
    revision_id: RevisionId,
    path: String,
    title: Option<String>,
}

/// A derived, rebuildable in-memory inverted index over normalized tokens.
#[derive(Debug, Default)]
pub struct InvertedIndex {
    documents: Vec<IndexedDocument>,
    postings: HashMap<String, Vec<Occurrence>>,
}

/// One token run in normalized text: alphanumeric characters and internal ZWNJ,
/// with the derived byte range it covers.
struct Run {
    start: usize,
    end: usize,
    parts: Vec<(usize, usize)>, // derived ranges of the ZWNJ-separated parts
}

fn is_token_char(c: char) -> bool {
    c.is_alphanumeric() || c == ZWNJ
}

/// Token runs of normalized text. Punctuation and whitespace are boundaries;
/// leading/trailing ZWNJ is trimmed from a run.
fn runs(text: &str) -> Vec<Run> {
    let mut result = Vec::new();
    let mut current: Option<(usize, usize)> = None; // start, end of the open run
    for (index, c) in text.char_indices() {
        if is_token_char(c) {
            match &mut current {
                Some((_, end)) => *end = index + c.len_utf8(),
                None => current = Some((index, index + c.len_utf8())),
            }
        } else if let Some((start, end)) = current.take() {
            push_run(text, start, end, &mut result);
        }
    }
    if let Some((start, end)) = current.take() {
        push_run(text, start, end, &mut result);
    }
    result
}

fn push_run(text: &str, mut start: usize, mut end: usize, result: &mut Vec<Run>) {
    while start < end && text[start..].starts_with(ZWNJ) {
        start += ZWNJ.len_utf8();
    }
    while end > start && text[..end].ends_with(ZWNJ) {
        end -= ZWNJ.len_utf8();
    }
    if start >= end {
        return;
    }
    let mut parts = Vec::new();
    let mut part_start = start;
    for (index, c) in text[start..end].char_indices() {
        if c == ZWNJ {
            if part_start < start + index {
                parts.push((part_start, start + index));
            }
            part_start = start + index + c.len_utf8();
        }
    }
    if part_start < end {
        parts.push((part_start, end));
    }
    if !parts.is_empty() {
        result.push(Run { start, end, parts });
    }
}

fn key(text: &str) -> String {
    text.to_lowercase()
}

impl InvertedIndex {
    /// Build an index over `documents`. Each document is normalized (ZWNJ kept) and
    /// tokenized; parts, ZWNJ-joined forms and space-adjacent joined pairs are indexed.
    pub fn build(documents: Vec<SearchDocument>) -> Result<Self, SearchError> {
        let normalizer = Normalizer::new(NormalizerPolicy::default());
        let mut index = InvertedIndex::default();
        for document in documents {
            let document_index = index.documents.len();
            let view = normalizer.normalize(&document.source)?;
            let text = view.text();
            let doc_runs = runs(text);

            // (term, derived start, derived end) for every indexed form.
            let mut forms: Vec<(String, usize, usize)> = Vec::new();
            for run in &doc_runs {
                for &(start, end) in &run.parts {
                    forms.push((key(&text[start..end]), start, end));
                }
                if run.parts.len() > 1 {
                    let joined: String = run
                        .parts
                        .iter()
                        .map(|&(start, end)| &text[start..end])
                        .collect();
                    forms.push((key(&joined), run.start, run.end));
                }
            }
            // Adjacent runs separated by exactly one space are also indexed joined,
            // so می رود is found by میرود. The occurrence spans both tokens and the
            // space between them, so its fragment is the exact original text.
            for pair in doc_runs.windows(2) {
                let (first, second) = (&pair[0], &pair[1]);
                if &text[first.end..second.start] == " " {
                    let joined: String = first
                        .parts
                        .iter()
                        .chain(second.parts.iter())
                        .map(|&(start, end)| &text[start..end])
                        .collect();
                    forms.push((key(&joined), first.start, second.end));
                }
            }

            for (term, start, end) in forms {
                let span = view
                    .map()
                    .derived_span(start as u64, end as u64)
                    .map_err(|_| {
                        SearchError::Normalize(OffsetMapError::SpanOutOfRange {
                            end: end as u64,
                            derived_len: view.map().derived_len(),
                        })
                    })?;
                let mapped = view.map().map_to_decoded(span)?;
                let decoded_ranges: Vec<Range<u64>> = mapped
                    .ranges()
                    .iter()
                    .map(|range| range.start()..range.end())
                    .collect();
                let fragment: String = mapped
                    .ranges()
                    .iter()
                    .filter_map(|range| document.source.text_of_decoded(*range).ok())
                    .collect();
                let evidence = mapped
                    .to_evidence_fragments()
                    .map_err(|_| SearchError::Normalize(OffsetMapError::NoSourceMapping))?;
                let raw_ranges: Vec<Range<u64>> = evidence
                    .fragments()
                    .iter()
                    .map(|range| range.start()..range.end())
                    .collect();
                let hull_start = decoded_ranges.first().map_or(0, |range| range.start);
                let hull_end = decoded_ranges.last().map_or(0, |range| range.end);
                let (context, fragment_start, fragment_end) =
                    context_of(document.source.text(), hull_start, hull_end);
                let in_heading = document
                    .heading_ranges
                    .iter()
                    .any(|range| range.start <= hull_start && hull_end <= range.end);
                index.postings.entry(term).or_default().push(Occurrence {
                    document: document_index,
                    fragment,
                    context,
                    fragment_start,
                    fragment_end,
                    decoded_ranges,
                    raw_ranges,
                    fidelity: mapped.fidelity(),
                    in_heading,
                });
            }

            index.documents.push(IndexedDocument {
                document_id: document.document_id,
                revision_id: document.revision_id,
                path: document.path,
                title: document.title,
            });
        }
        Ok(index)
    }

    /// How many documents the index holds.
    pub fn document_count(&self) -> usize {
        self.documents.len()
    }
}

/// The fragment's surroundings: up to [`CONTEXT_CHARS`] characters each side,
/// with the fragment's byte range inside the context.
fn context_of(text: &str, start: u64, end: u64) -> (String, u64, u64) {
    let (start, end) = (start as usize, end as usize);
    let mut context_start = start;
    for _ in 0..CONTEXT_CHARS {
        if context_start == 0 {
            break;
        }
        context_start = text[..context_start]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
    }
    let mut context_end = end;
    for _ in 0..CONTEXT_CHARS {
        if context_end >= text.len() {
            break;
        }
        context_end += text[context_end..].chars().next().map_or(0, char::len_utf8);
    }
    (
        text[context_start..context_end].to_string(),
        (start - context_start) as u64,
        (end - context_start) as u64,
    )
}

/// Query expansions: each alternative is a set of terms that must all be present.
/// A run may contribute its parts or its joined form, and adjacent runs may merge
/// into one joined term — the mirror of how documents are indexed, which is what
/// makes می‌رود, می رود and میرود find each other in both directions.
fn alternatives(query_runs: &[Vec<String>]) -> Vec<Vec<String>> {
    fn extend(
        runs: &[Vec<String>],
        position: usize,
        current: &mut Vec<String>,
        out: &mut Vec<Vec<String>>,
    ) {
        if out.len() >= 128 {
            return;
        }
        if position >= runs.len() {
            let mut terms = current.clone();
            terms.sort();
            terms.dedup();
            if !terms.is_empty() && !out.contains(&terms) {
                out.push(terms);
            }
            return;
        }
        // The run as its separate parts.
        let mark = current.len();
        current.extend(runs[position].iter().cloned());
        extend(runs, position + 1, current, out);
        current.truncate(mark);
        // The run (or several adjacent runs) as one joined term.
        let mut joined = String::new();
        for end in position..runs.len() {
            joined.extend(runs[end].iter().map(String::as_str));
            if end > position || runs[position].len() > 1 {
                current.push(joined.clone());
                extend(runs, end + 1, current, out);
                current.pop();
            }
        }
    }
    let mut out = Vec::new();
    extend(query_runs, 0, &mut Vec::new(), &mut out);
    out
}

impl SearchBackend for InvertedIndex {
    fn search(&self, query: &str) -> SearchResults {
        self.search_filtered(query, None)
    }

    fn search_filtered(
        &self,
        query: &str,
        eligible: Option<&BTreeSet<DocumentId>>,
    ) -> SearchResults {
        let normalized = normalize_text(query, &NormalizerPolicy::default());
        let query_runs: Vec<Vec<String>> = runs(&normalized)
            .iter()
            .map(|run| {
                run.parts
                    .iter()
                    .map(|&(start, end)| key(&normalized[start..end]))
                    .collect()
            })
            .collect();
        // Idf always uses the whole index, so scores do not move when a
        // filter is applied; `documents_searched` reports the eligible set.
        let index_size = self.documents.len();
        let documents_searched = match eligible {
            None => index_size,
            Some(eligible) => self
                .documents
                .iter()
                .filter(|document| eligible.contains(&document.document_id))
                .count(),
        };
        if query_runs.is_empty() || index_size == 0 {
            return SearchResults {
                query_terms: Vec::new(),
                hits: Vec::new(),
                documents_searched,
            };
        }

        // Best alternative per document: (score, lexical, boost, terms).
        let mut best: HashMap<usize, (f64, f64, f64, Vec<String>)> = HashMap::new();
        for alternative in alternatives(&query_runs) {
            // Documents containing every term, with per-term counts.
            let mut per_document: Option<HashMap<usize, Vec<(usize, usize)>>> = None;
            for term in &alternative {
                let Some(occurrences) = self.postings.get(term) else {
                    per_document = Some(HashMap::new());
                    break;
                };
                let mut counts: HashMap<usize, (usize, usize)> = HashMap::new();
                for occurrence in occurrences {
                    let entry = counts.entry(occurrence.document).or_insert((0, 0));
                    if occurrence.in_heading {
                        entry.1 += 1;
                    } else {
                        entry.0 += 1;
                    }
                }
                per_document = Some(match per_document {
                    None => counts
                        .into_iter()
                        .map(|(document, count)| (document, vec![count]))
                        .collect(),
                    Some(previous) => previous
                        .into_iter()
                        .filter_map(|(document, mut term_counts)| {
                            counts.get(&document).map(|count| {
                                term_counts.push(*count);
                                (document, term_counts)
                            })
                        })
                        .collect(),
                });
            }
            let Some(per_document) = per_document else {
                continue;
            };
            for (document, term_counts) in per_document {
                let (mut lexical, mut boost) = (0.0, 0.0);
                for (term, &(body_tf, heading_tf)) in alternative.iter().zip(term_counts.iter()) {
                    let df = self
                        .postings
                        .get(term)
                        .map(|occurrences| {
                            occurrences
                                .iter()
                                .map(|occurrence| occurrence.document)
                                .collect::<BTreeSet<_>>()
                                .len()
                        })
                        .unwrap_or(0) as f64;
                    let idf = (1.0 + index_size as f64 / df).ln();
                    let body = body_tf as f64;
                    let weighted = body + HEADING_WEIGHT * heading_tf as f64;
                    lexical += idf * body / (1.0 + body);
                    boost += idf * (weighted / (1.0 + weighted) - body / (1.0 + body));
                }
                let score = lexical + boost;
                let entry = best
                    .entry(document)
                    .or_insert((f64::MIN, 0.0, 0.0, Vec::new()));
                if score > entry.0 {
                    *entry = (score, lexical, boost, alternative.clone());
                }
            }
        }

        // The eligibility filter lands here, before matches are collected
        // and before the hit cap, so it cannot be starved by other hits.
        if let Some(eligible) = eligible {
            best.retain(|document, _| eligible.contains(&self.documents[*document].document_id));
        }

        let mut hits: Vec<SearchHit> = best
            .into_iter()
            .map(|(document, (score, lexical, boost, terms))| {
                let indexed = &self.documents[document];
                let mut matches: Vec<SearchMatch> = Vec::new();
                for term in &terms {
                    if let Some(occurrences) = self.postings.get(term) {
                        for occurrence in occurrences.iter().filter(|o| o.document == document) {
                            matches.push(SearchMatch {
                                term: term.clone(),
                                fragment: occurrence.fragment.clone(),
                                context: occurrence.context.clone(),
                                fragment_start: occurrence.fragment_start,
                                fragment_end: occurrence.fragment_end,
                                decoded_ranges: occurrence.decoded_ranges.clone(),
                                raw_ranges: occurrence.raw_ranges.clone(),
                                fidelity: occurrence.fidelity,
                                in_heading: occurrence.in_heading,
                                in_member_block: false,
                            });
                        }
                    }
                }
                // The same span found through two terms is shown once.
                matches.sort_by(|a, b| {
                    a.decoded_ranges
                        .first()
                        .map(|r| r.start)
                        .cmp(&b.decoded_ranges.first().map(|r| r.start))
                        .then_with(|| a.term.cmp(&b.term))
                });
                matches.dedup_by(|a, b| a.decoded_ranges == b.decoded_ranges);
                let match_count = matches.len();
                // Heading matches survive the cap; the shown order is source order.
                let mut selected: Vec<SearchMatch> = matches.clone();
                selected.sort_by(|a, b| {
                    b.in_heading.cmp(&a.in_heading).then_with(|| {
                        a.decoded_ranges
                            .first()
                            .map(|r| r.start)
                            .cmp(&b.decoded_ranges.first().map(|r| r.start))
                    })
                });
                selected.truncate(MAX_MATCHES_PER_DOCUMENT);
                selected.sort_by(|a, b| {
                    a.decoded_ranges
                        .first()
                        .map(|r| r.start)
                        .cmp(&b.decoded_ranges.first().map(|r| r.start))
                });
                SearchHit {
                    document_id: indexed.document_id,
                    revision_id: indexed.revision_id,
                    path: indexed.path.clone(),
                    title: indexed.title.clone(),
                    score,
                    lexical_score: lexical,
                    heading_boost: boost,
                    semantic_score: None,
                    matches: selected,
                    match_count,
                    stories: Vec::new(),
                    entities: Vec::new(),
                    motifs: Vec::new(),
                    relations: Vec::new(),
                    pending_review: false,
                }
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.document_id.as_uuid().cmp(&b.document_id.as_uuid()))
        });
        hits.truncate(MAX_HITS);
        let query_terms = hits
            .first()
            .map(|_| {
                // The winning expansion of the best hit, for display.
                let mut terms: Vec<String> = query_runs.iter().flatten().cloned().collect();
                terms.sort();
                terms.dedup();
                terms
            })
            .unwrap_or_default();
        SearchResults {
            query_terms,
            hits,
            documents_searched,
        }
    }
}

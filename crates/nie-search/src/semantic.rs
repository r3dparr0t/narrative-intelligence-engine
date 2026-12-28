//! Semantic retrieval over stored chunk vectors (ARCHITECTURE §2.7,
//! DEC-025): brute-force cosine similarity, and reciprocal-rank fusion
//! with the lexical ranking.
//!
//! The vectors and chunks are derived, rebuildable data the
//! composition root stores (schema v7); this module only ranks what
//! it is handed. Brute force is deliberate at vault scale — the
//! composition root caps the chunk count, so one query is a bounded
//! number of dot products — and an approximate-nearest-neighbour
//! backend can later sit behind the same shape. A semantic match
//! carries the chunk's exact source fragment with its raw and decoded
//! ranges, exactly like a lexical match carries its fragment;
//! similarity is a score, never evidence by itself, and nothing
//! synthetic is ever shown.

use std::collections::{BTreeSet, HashMap};

use nie_domain::{DocumentId, Fidelity, RevisionId};

use crate::{SearchHit, SearchMatch, SearchResults, MAX_HITS};

/// Most chunks shown for one document in a semantic hit; the true
/// count of positively-similar chunks is in [`SearchHit::match_count`].
pub const MAX_SEMANTIC_MATCHES_PER_DOCUMENT: usize = 3;

/// The reciprocal-rank fusion constant: a hit at rank `r` (1-based)
/// in one list contributes `1 / (RRF_K + r)`. 60 is the value the
/// original RRF paper settled on; it keeps the top of either list
/// from drowning the other signal entirely.
pub const RRF_K: f64 = 60.0;

/// One embedded chunk of a document, as the composition root stored
/// it: exact source fragment, its provenance ranges, and the vector
/// the chosen embedding model produced for that fragment.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddedChunk {
    /// Document identity.
    pub document_id: DocumentId,
    /// The revision the chunk was taken from.
    pub revision_id: RevisionId,
    /// Vault-relative path, for display and tie-breaking.
    pub path: String,
    /// Display title, when known.
    pub title: Option<String>,
    /// The exact source text that was embedded (never synthetic).
    pub fragment: String,
    /// Raw byte range of the fragment in the revision.
    pub raw_start: u64,
    /// Raw byte range of the fragment in the revision.
    pub raw_end: u64,
    /// Decoded byte range of the fragment in the revision.
    pub decoded_start: u64,
    /// Decoded byte range of the fragment in the revision.
    pub decoded_end: u64,
    /// The chunk came from a heading block.
    pub in_heading: bool,
    /// The embedding vector.
    pub vector: Vec<f32>,
}

/// Cosine similarity of two vectors, in `[-1, 1]`. `None` when the
/// dimensions differ or either vector has zero length: an undefined
/// similarity is reported as none, never guessed as zero.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f64> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (mut dot, mut norm_a, mut norm_b) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b.iter()) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    if norm_a == 0.0 || norm_b == 0.0 {
        return None;
    }
    Some(dot / (norm_a.sqrt() * norm_b.sqrt()))
}

/// Rank `chunks` against a query vector by cosine similarity,
/// grouped by document: a document's score is its best chunk's
/// cosine, its matches are its most similar chunks (shown in source
/// order), and `match_count` counts its positively-similar chunks.
/// Only positive similarity is a hit — an orthogonal or opposite
/// chunk is not evidence of relatedness, however the ranking would
/// order it. `eligible`, when given, restricts the documents before
/// the hit cap, exactly like lexical story filtering (DEC-021), so
/// a filtered semantic search is never starved by ineligible hits.
/// Ordering is score descending, then path, then document id.
// A semantic match carries exactly one range (the chunk), unlike a
// lexical match's occurrences; the shape is shared on purpose.
#[allow(clippy::single_range_in_vec_init)]
pub fn semantic_hits(
    query: &[f32],
    chunks: &[EmbeddedChunk],
    eligible: Option<&BTreeSet<DocumentId>>,
) -> Vec<SearchHit> {
    let mut by_document: HashMap<DocumentId, Vec<(f64, &EmbeddedChunk)>> = HashMap::new();
    for chunk in chunks {
        if eligible.is_some_and(|set| !set.contains(&chunk.document_id)) {
            continue;
        }
        let Some(cosine) = cosine_similarity(query, &chunk.vector) else {
            continue;
        };
        if cosine <= 0.0 {
            continue;
        }
        by_document
            .entry(chunk.document_id)
            .or_default()
            .push((cosine, chunk));
    }
    let mut hits: Vec<SearchHit> = by_document
        .into_values()
        .map(|mut scored| {
            scored.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
                    .then_with(|| a.1.raw_start.cmp(&b.1.raw_start))
            });
            let best = scored[0].0;
            let first = scored[0].1;
            let match_count = scored.len();
            let mut selected: Vec<&(f64, &EmbeddedChunk)> = scored
                .iter()
                .take(MAX_SEMANTIC_MATCHES_PER_DOCUMENT)
                .collect();
            selected.sort_by_key(|(_, chunk)| chunk.raw_start);
            let matches = selected
                .iter()
                .map(|(_, chunk)| SearchMatch {
                    // No query term matched: the whole chunk is the
                    // evidence, so the fragment is its own context.
                    term: String::new(),
                    fragment: chunk.fragment.clone(),
                    context: chunk.fragment.clone(),
                    fragment_start: 0,
                    fragment_end: chunk.fragment.len() as u64,
                    decoded_ranges: vec![chunk.decoded_start..chunk.decoded_end],
                    raw_ranges: vec![chunk.raw_start..chunk.raw_end],
                    fidelity: Fidelity::Exact,
                    in_heading: chunk.in_heading,
                    in_member_block: false,
                })
                .collect();
            SearchHit {
                document_id: first.document_id,
                revision_id: first.revision_id,
                path: first.path.clone(),
                title: first.title.clone(),
                score: best,
                lexical_score: 0.0,
                heading_boost: 0.0,
                semantic_score: Some(best),
                matches,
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
    hits
}

/// Merge a lexical ranking and a semantic ranking into one hybrid
/// ranking by reciprocal rank fusion (DEC-025): a document's fused
/// score is the sum over the lists it appears in of
/// `1 / (RRF_K + rank)`, rank 1-based. The two score scales are
/// never added together — lexical score, heading boost and semantic
/// cosine stay on the hit as their own parts (ARCHITECTURE §2.7),
/// and `score` is the fused rank score alone. Matches are the
/// lexical matches plus the semantic chunks that do not duplicate a
/// lexical match's raw range; `match_count` is the sum of both
/// signals' counts. `query_terms` and `documents_searched` are the
/// lexical search's.
pub fn fuse_hybrid(lexical: SearchResults, semantic: Vec<SearchHit>) -> SearchResults {
    let mut fused: HashMap<DocumentId, SearchHit> = HashMap::new();
    let mut scores: HashMap<DocumentId, f64> = HashMap::new();
    for (rank, hit) in lexical.hits.into_iter().enumerate() {
        *scores.entry(hit.document_id).or_insert(0.0) += 1.0 / (RRF_K + (rank + 1) as f64);
        fused.insert(hit.document_id, hit);
    }
    for (rank, hit) in semantic.into_iter().enumerate() {
        *scores.entry(hit.document_id).or_insert(0.0) += 1.0 / (RRF_K + (rank + 1) as f64);
        match fused.get_mut(&hit.document_id) {
            None => {
                fused.insert(hit.document_id, hit);
            }
            Some(existing) => {
                existing.semantic_score = hit.semantic_score;
                existing.match_count += hit.match_count;
                for found in hit.matches {
                    let duplicate = existing
                        .matches
                        .iter()
                        .any(|kept| kept.raw_ranges == found.raw_ranges);
                    if !duplicate {
                        existing.matches.push(found);
                    }
                }
            }
        }
    }
    let mut hits: Vec<SearchHit> = fused
        .into_iter()
        .map(|(document_id, mut hit)| {
            hit.score = scores.get(&document_id).copied().unwrap_or(0.0);
            hit
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.document_id.as_uuid().cmp(&b.document_id.as_uuid()))
    });
    hits.truncate(MAX_HITS);
    SearchResults {
        query_terms: lexical.query_terms,
        hits,
        documents_searched: lexical.documents_searched,
    }
}

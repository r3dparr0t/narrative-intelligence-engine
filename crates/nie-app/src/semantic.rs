//! Semantic retrieval wiring (ARCHITECTURE §2.7, DEC-025): embedding
//! indexing of text-block chunks and cosine search over the stored
//! vectors, beside lexical search (DEC-017) and under the same
//! story/role filter and membership annotation (DEC-021).
//!
//! Indexing is explicit and author-triggered, never silent on
//! ingest: the author chooses an embedding model (separate from the
//! generation model, no default) and asks for the index to be built.
//! Chunks are the text blocks (paragraph, heading, list item, quote)
//! of live documents' active revisions; a block longer than
//! [`CHUNK_CHARS`] characters is split into overlapping windows
//! ([`CHUNK_OVERLAP_CHARS`]) at whitespace where possible. Every
//! chunk is an exact source fragment with raw/decoded provenance and
//! a hash of its text; unchanged chunks (same document, revision,
//! span, model and hash) are skipped, so re-indexing after an ingest
//! only embeds what changed. Stale rows — old revision, tombstoned
//! document, other model, changed text — are kept and ignored by
//! the query, never deleted, and counted in the status.
//!
//! Bounds: at most [`MAX_SEMANTIC_DOCUMENTS`] live documents and
//! [`MAX_SEMANTIC_CHUNKS`] chunks are considered (the rest counted
//! as truncated), embedded in batches of [`EMBED_BATCH`]. The cap is
//! what makes brute-force cosine a bounded cost at vault scale; an
//! approximate-nearest-neighbour backend can replace it later
//! (nie-search ranks what it is handed).

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use nie_domain::{
    BlockId, BlockKind, DecodedSource, DocumentId, RevisionId, RevisionStatus, SourceRootId,
};
use nie_ollama::{embed, OllamaError, Timeouts};
use nie_search::{semantic_hits, EmbeddedChunk, SearchHit, SearchResults};
use nie_storage::{NewEmbeddingChunk, StoredDocument};

use crate::app::{App, AppError};
use crate::search::{file_title, headings, live_documents};

/// Live documents one indexing run considers at most.
pub const MAX_SEMANTIC_DOCUMENTS: usize = 1000;
/// Chunks considered at most; the brute-force query bound.
pub const MAX_SEMANTIC_CHUNKS: usize = 20_000;
/// Characters per chunk at most; longer blocks are windowed.
pub const CHUNK_CHARS: usize = 1200;
/// Overlap between consecutive windows of one long block, so a
/// passage crossing a window boundary is whole in one chunk.
pub const CHUNK_OVERLAP_CHARS: usize = 200;
/// Chunk texts sent to the embedding model per request.
pub const EMBED_BATCH: usize = 32;

/// How a search ranks: lexical (DEC-017, the default), semantic
/// (DEC-025), or hybrid reciprocal-rank fusion of both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    /// Normalized-token search only.
    Lexical,
    /// Embedding cosine search only.
    Semantic,
    /// Both rankings fused by reciprocal rank.
    Hybrid,
}

impl SearchMode {
    /// The mode's name in the API and on the page.
    pub fn as_str(self) -> &'static str {
        match self {
            SearchMode::Lexical => "lexical",
            SearchMode::Semantic => "semantic",
            SearchMode::Hybrid => "hybrid",
        }
    }

    /// Parse a mode name; anything else is refused, never guessed.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "lexical" => Some(SearchMode::Lexical),
            "semantic" => Some(SearchMode::Semantic),
            "hybrid" => Some(SearchMode::Hybrid),
            _ => None,
        }
    }
}

/// Why the embedding model did not answer, with the stable code the
/// page localizes — the same codes extraction reports (DEC-023):
/// `no_model`, `model_unreachable`, `model_http`, `model_malformed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticModelError {
    /// Stable code for the page to localize.
    pub code: &'static str,
    /// Detail for the author.
    pub message: String,
}

fn model_error(error: OllamaError, address: &str, model: &str) -> SemanticModelError {
    match error {
        OllamaError::Http { status } => SemanticModelError {
            code: "model_http",
            message: format!("Ollama answered HTTP {status} for model {model} (is it installed?)"),
        },
        OllamaError::Malformed(reason) => SemanticModelError {
            code: "model_malformed",
            message: format!("Ollama's answer was not understood: {reason}"),
        },
        other => SemanticModelError {
            code: "model_unreachable",
            message: format!("Ollama did not answer at {address}: {other}"),
        },
    }
}

fn no_model_error() -> SemanticModelError {
    SemanticModelError {
        code: "no_model",
        message: "no embedding model is chosen; semantic retrieval is not set up".to_string(),
    }
}

/// What one indexing run did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticIndexReport {
    /// Live documents considered.
    pub documents_scanned: usize,
    /// Live documents beyond the bound, not considered.
    pub truncated_documents: usize,
    /// Chunks the considered documents hold.
    pub chunks_considered: usize,
    /// Chunks embedded and stored by this run.
    pub chunks_indexed: usize,
    /// Chunks already indexed unchanged, not embedded again.
    pub chunks_skipped: usize,
    /// Chunks beyond the bound, not considered.
    pub chunks_truncated: usize,
    /// The embedding model used, when one was chosen.
    pub model: Option<String>,
    /// The vector dimension, when any vector is known.
    pub dimension: Option<usize>,
    /// Why indexing did not run or stopped, when it did not finish.
    /// Batches stored before a failure stay stored.
    pub model_error: Option<SemanticModelError>,
}

/// The state of the semantic index for the chosen embedding model:
/// what a query would use, what is missing, and what is stale.
/// An empty index is a clear status, never fake results.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SemanticStatus {
    /// The chosen embedding model, when one is.
    pub model: Option<String>,
    /// The dimension of the current vectors, when any are indexed.
    pub dimension: Option<usize>,
    /// Chunks of live documents' active revisions indexed under the
    /// chosen model with unchanged text: what a query searches.
    pub indexed_chunks: usize,
    /// Stored rows a query ignores: old revisions, tombstoned
    /// documents, other models, changed text. Kept, never deleted.
    pub stale_chunks: usize,
    /// Current chunks not yet indexed under the chosen model.
    pub missing_chunks: usize,
    /// Live documents holding at least one chunk.
    pub documents: usize,
    /// Live documents beyond the bound, not considered.
    pub truncated_documents: usize,
}

/// One search's answer with its mode and, for semantic and hybrid,
/// the index status and any model failure that shaped it. A hybrid
/// search whose embedding model fails still answers lexically and
/// says so here; a semantic search in that state is refused instead
/// (there is no honest semantic answer without the model).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchOutcome {
    /// The mode that ran.
    pub mode: SearchMode,
    /// The hits, with score parts and membership annotation.
    pub results: SearchResults,
    /// Index status, for semantic and hybrid searches.
    pub semantic_status: Option<SemanticStatus>,
    /// Why the semantic part did not run, when it did not.
    pub model_error: Option<SemanticModelError>,
}

/// One chunk the current vault state wants indexed.
struct DesiredChunk {
    document_id: DocumentId,
    revision_id: RevisionId,
    block_id: Option<BlockId>,
    raw_start: u64,
    raw_end: u64,
    decoded_start: u64,
    decoded_end: u64,
    in_heading: bool,
    text: String,
    hash: [u8; 32],
    path: String,
    title: Option<String>,
}

type ChunkKey = (DocumentId, RevisionId, u64, u64);

impl DesiredChunk {
    fn key(&self) -> ChunkKey {
        (
            self.document_id,
            self.revision_id,
            self.raw_start,
            self.raw_end,
        )
    }
}

struct ChunkSet {
    chunks: Vec<DesiredChunk>,
    documents_scanned: usize,
    truncated_documents: usize,
    truncated_chunks: usize,
    documents_with_chunks: usize,
}

/// Split one block's trimmed text into chunk windows: the whole block
/// when it fits, otherwise windows of at most [`CHUNK_CHARS`]
/// characters stepping back [`CHUNK_OVERLAP_CHARS`], preferring to
/// end a window at whitespace. Returns byte ranges into `text`;
/// every window is an exact substring, nothing is joined or
/// rewritten.
fn windows(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.len() <= CHUNK_CHARS {
        return vec![(0, text.len())];
    }
    let byte_of = |index: usize| chars.get(index).map_or(text.len(), |(byte, _)| *byte);
    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let mut end = (start + CHUNK_CHARS).min(chars.len());
        if end < chars.len() {
            // Prefer a whitespace boundary in the last stretch, so a
            // window does not cut a word when it does not have to.
            if let Some(at) = (start + CHUNK_CHARS - CHUNK_OVERLAP_CHARS..end)
                .rev()
                .find(|&index| chars[index].1.is_whitespace())
            {
                end = at;
            }
        }
        let mut chunk_end = end;
        while chunk_end > start && chars[chunk_end - 1].1.is_whitespace() {
            chunk_end -= 1;
        }
        if chunk_end > start {
            out.push((byte_of(start), byte_of(chunk_end)));
        }
        if end >= chars.len() {
            break;
        }
        start = end.saturating_sub(CHUNK_OVERLAP_CHARS).max(start + 1);
    }
    out
}

/// The chunks the vault's live documents currently want, in path
/// order so bounds truncate deterministically. A document without a
/// stored parse, or whose active revision has no text, contributes
/// no chunks and never fails the run.
fn desired_chunks(app: &App, vault: SourceRootId) -> Result<ChunkSet, AppError> {
    let mut documents = live_documents(app, vault)?;
    documents.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    let truncated_documents = documents.len().saturating_sub(MAX_SEMANTIC_DOCUMENTS);
    documents.truncate(MAX_SEMANTIC_DOCUMENTS);
    let mut set = ChunkSet {
        chunks: Vec::new(),
        documents_scanned: documents.len(),
        truncated_documents,
        truncated_chunks: 0,
        documents_with_chunks: 0,
    };
    for document in &documents {
        let before = set.chunks.len();
        collect_document_chunks(app, document, &mut set);
        if set.chunks.len() > before {
            set.documents_with_chunks += 1;
        }
    }
    Ok(set)
}

fn collect_document_chunks(app: &App, document: &StoredDocument, set: &mut ChunkSet) {
    let status = document
        .revisions
        .iter()
        .find(|revision| revision.revision_id == document.active_revision)
        .map(|revision| revision.status);
    if status != Some(RevisionStatus::Decoded) {
        return;
    }
    let Ok(raw) = app.store().raw_bytes(document.active_revision) else {
        return;
    };
    let Ok(source) = DecodedSource::decode(raw) else {
        return;
    };
    let Ok(Some(parsed)) = app
        .store()
        .load_parse(document.active_revision, app.parser_version())
    else {
        return;
    };
    let stored_blocks = app
        .store()
        .blocks_of_document(document.document_id)
        .unwrap_or_default();
    let (_, heading_title) = headings(app, document, &source);
    let title = heading_title.or_else(|| file_title(document));
    let path = document.path.as_str().to_string();
    for block in parsed.tree().blocks() {
        let in_heading = matches!(block.kind(), BlockKind::Heading { .. });
        if !matches!(
            block.kind(),
            BlockKind::Paragraph
                | BlockKind::Heading { .. }
                | BlockKind::ListItem
                | BlockKind::Quote
        ) {
            continue;
        }
        let Ok(text) = source.text_of_raw(block.span()) else {
            continue;
        };
        // Trim surrounding whitespace, moving the offsets with it, so
        // the fragment is the passage itself.
        let lead = text.len() - text.trim_start().len();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let block_raw_start = block.span().start() + lead as u64;
        let block_decoded_start = block_raw_start - source.bom_len();
        let block_id = stored_blocks
            .iter()
            .find(|stored| {
                stored.raw_start == block.span().start() as i64
                    && stored.raw_end == block.span().end() as i64
            })
            .map(|stored| stored.block_id);
        for (start, end) in windows(trimmed) {
            if set.chunks.len() >= MAX_SEMANTIC_CHUNKS {
                set.truncated_chunks += 1;
                continue;
            }
            let chunk_text = trimmed[start..end].to_string();
            set.chunks.push(DesiredChunk {
                document_id: document.document_id,
                revision_id: document.active_revision,
                block_id,
                raw_start: block_raw_start + start as u64,
                raw_end: block_raw_start + end as u64,
                decoded_start: block_decoded_start + start as u64,
                decoded_end: block_decoded_start + end as u64,
                in_heading,
                hash: sha256(chunk_text.as_bytes()),
                text: chunk_text,
                path: path.clone(),
                title: title.clone(),
            });
        }
    }
}

impl App {
    fn require_vault(&self, vault: SourceRootId) -> Result<(), AppError> {
        if self
            .store()
            .roots()?
            .iter()
            .any(|root| root.source_root_id == vault)
        {
            Ok(())
        } else {
            Err(AppError::UnknownVault(vault))
        }
    }

    /// The semantic index status for one vault and embedding model.
    pub fn semantic_status(
        &self,
        vault: SourceRootId,
        model: Option<&str>,
    ) -> Result<SemanticStatus, AppError> {
        self.require_vault(vault)?;
        let set = desired_chunks(self, vault)?;
        let total = self.store().embedding_chunk_count()?;
        let mut status = SemanticStatus {
            model: model.map(str::to_string),
            dimension: None,
            indexed_chunks: 0,
            stale_chunks: total,
            missing_chunks: set.chunks.len(),
            documents: set.documents_with_chunks,
            truncated_documents: set.truncated_documents,
        };
        if let Some(model) = model {
            let stored = self.store().embedding_chunks(model)?;
            let by_key: HashMap<ChunkKey, ([u8; 32], usize)> = stored
                .iter()
                .map(|chunk| {
                    (
                        (
                            chunk.document_id,
                            chunk.revision_id,
                            chunk.raw_start,
                            chunk.raw_end,
                        ),
                        (chunk.chunk_hash, chunk.dimension),
                    )
                })
                .collect();
            for chunk in &set.chunks {
                if let Some((hash, dimension)) = by_key.get(&chunk.key()) {
                    if *hash == chunk.hash {
                        status.indexed_chunks += 1;
                        status.dimension = Some(*dimension);
                    }
                }
            }
            status.missing_chunks = set.chunks.len() - status.indexed_chunks;
            status.stale_chunks = total - status.indexed_chunks;
        }
        Ok(status)
    }

    /// Build or refresh the embedding index for one vault: embed the
    /// chunks that are missing or changed under the chosen model,
    /// skip the unchanged, store each batch as it lands. Explicit
    /// and author-triggered; ingest never calls this. A model
    /// failure is reported, with earlier batches kept.
    pub fn index_embeddings(
        &mut self,
        vault: SourceRootId,
        ollama: Option<(&str, &str)>,
    ) -> Result<SemanticIndexReport, AppError> {
        self.require_vault(vault)?;
        let set = desired_chunks(self, vault)?;
        let mut report = SemanticIndexReport {
            documents_scanned: set.documents_scanned,
            truncated_documents: set.truncated_documents,
            chunks_considered: set.chunks.len(),
            chunks_truncated: set.truncated_chunks,
            ..SemanticIndexReport::default()
        };
        let Some((address, model)) = ollama else {
            report.model_error = Some(no_model_error());
            return Ok(report);
        };
        report.model = Some(model.to_string());
        let stored = self.store().embedding_chunks(model)?;
        let by_key: HashMap<ChunkKey, [u8; 32]> = stored
            .iter()
            .map(|chunk| {
                (
                    (
                        chunk.document_id,
                        chunk.revision_id,
                        chunk.raw_start,
                        chunk.raw_end,
                    ),
                    chunk.chunk_hash,
                )
            })
            .collect();
        let missing: Vec<&DesiredChunk> = set
            .chunks
            .iter()
            .filter(|chunk| by_key.get(&chunk.key()) != Some(&chunk.hash))
            .collect();
        report.chunks_skipped = set.chunks.len() - missing.len();
        // A first embedding run can take a while (the model loads);
        // the read deadline is the extraction one.
        let timeouts = Timeouts {
            connect: Duration::from_secs(2),
            read: Duration::from_secs(180),
        };
        for batch in missing.chunks(EMBED_BATCH) {
            let inputs: Vec<&str> = batch.iter().map(|chunk| chunk.text.as_str()).collect();
            let vectors = match embed(address, model, &inputs, &timeouts) {
                Ok(vectors) => vectors,
                Err(error) => {
                    report.model_error = Some(model_error(error, address, model));
                    break;
                }
            };
            let dimension = vectors.first().map(Vec::len);
            match (report.dimension, dimension) {
                (None, Some(dimension)) => report.dimension = Some(dimension),
                (Some(known), Some(dimension)) if known != dimension => {
                    report.model_error = Some(SemanticModelError {
                        code: "model_malformed",
                        message: format!(
                            "the embedding model changed dimension mid-run ({known} then {dimension})"
                        ),
                    });
                    break;
                }
                _ => {}
            }
            let rows: Vec<NewEmbeddingChunk> = batch
                .iter()
                .zip(vectors)
                .map(|(chunk, vector)| NewEmbeddingChunk {
                    document_id: chunk.document_id,
                    revision_id: chunk.revision_id,
                    block_id: chunk.block_id,
                    raw_start: chunk.raw_start,
                    raw_end: chunk.raw_end,
                    decoded_start: chunk.decoded_start,
                    decoded_end: chunk.decoded_end,
                    in_heading: chunk.in_heading,
                    chunk_text: chunk.text.clone(),
                    chunk_hash: chunk.hash,
                    model: model.to_string(),
                    vector,
                })
                .collect();
            let stored_count = rows.len();
            let now_ms = self.now_ms();
            self.store_mut().upsert_embedding_chunks(&rows, now_ms)?;
            report.chunks_indexed += stored_count;
        }
        if report.dimension.is_none() {
            report.dimension = self.semantic_status(vault, Some(model))?.dimension;
        }
        Ok(report)
    }

    /// Semantic hits for one query: embed the query with the chosen
    /// model and rank the current chunks by cosine. Only chunks of
    /// live documents' active revisions with unchanged text take
    /// part; stale rows are ignored. Returns the hits and how many
    /// eligible documents held indexed chunks. The caller checks the
    /// status first, so an empty index never reaches the model.
    pub(crate) fn semantic_search(
        &self,
        vault: SourceRootId,
        query: &str,
        address: &str,
        model: &str,
        eligible: Option<&BTreeSet<DocumentId>>,
    ) -> Result<(Vec<SearchHit>, usize), SemanticModelError> {
        let set = desired_chunks(self, vault).map_err(|error| SemanticModelError {
            code: "model_malformed",
            message: error.to_string(),
        })?;
        let wanted: HashMap<ChunkKey, &DesiredChunk> = set
            .chunks
            .iter()
            .map(|chunk| (chunk.key(), chunk))
            .collect();
        let stored = self
            .store()
            .embedding_chunks(model)
            .map_err(|error| SemanticModelError {
                code: "model_malformed",
                message: error.to_string(),
            })?;
        let mut chunks: Vec<EmbeddedChunk> = Vec::new();
        let mut documents: BTreeSet<DocumentId> = BTreeSet::new();
        for row in stored {
            let key = (row.document_id, row.revision_id, row.raw_start, row.raw_end);
            let Some(desired) = wanted.get(&key) else {
                continue; // stale: old revision, tombstoned, or beyond the bound
            };
            if row.chunk_hash != desired.hash {
                continue; // stale: the text at this span changed
            }
            if eligible.is_none_or(|set| set.contains(&row.document_id)) {
                documents.insert(row.document_id);
            }
            chunks.push(EmbeddedChunk {
                document_id: row.document_id,
                revision_id: row.revision_id,
                path: desired.path.clone(),
                title: desired.title.clone(),
                fragment: row.chunk_text,
                raw_start: row.raw_start,
                raw_end: row.raw_end,
                decoded_start: row.decoded_start,
                decoded_end: row.decoded_end,
                in_heading: row.in_heading,
                vector: row.vector,
            });
        }
        let timeouts = Timeouts {
            connect: Duration::from_secs(2),
            read: Duration::from_secs(60),
        };
        let vectors = embed(address, model, &[query], &timeouts)
            .map_err(|error| model_error(error, address, model))?;
        let query_vector = vectors.into_iter().next().unwrap_or_default();
        Ok((
            semantic_hits(&query_vector, &chunks, eligible),
            documents.len(),
        ))
    }
}

/// SHA-256 of the chunk text, for the unchanged-chunk check. Small
/// and dependency-free on purpose (Termux/offline build); the domain
/// `ContentHash` is deliberately only for raw file bytes (I1), and a
/// chunk hash must not be confused with a revision's identity.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut digest = [0u8; 32];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::sha256;

    #[test]
    fn sha256_matches_the_known_vectors() {
        let hex = |digest: [u8; 32]| {
            digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(sha256("سایهٔ خط‌خطی".as_bytes())),
            hex(sha256("سایهٔ خط‌خطی".as_bytes()))
        );
        assert_ne!(sha256(b"a"), sha256(b"b"));
    }
}

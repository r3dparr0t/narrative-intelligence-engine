//! Embedding chunk persistence (DEC-025): the derived vector index
//! for semantic retrieval, stored beside the facts it derives from.
//!
//! A chunk row names its document, immutable revision, stored block
//! when known, raw and decoded ranges, the exact fragment text, a
//! hash of that text, the embedding model, the dimension, and the
//! vector as little-endian f32. Rows are never deleted: a changed
//! revision, a tombstoned document or a different embedding model
//! makes a row stale, and the composition root's query ignores stale
//! rows while its status counts them. Re-indexing the same chunk
//! updates the derived row in place — this is an index, rebuildable
//! at any time, not a record of facts (ARCHITECTURE §2.8).

use nie_domain::{BlockId, DocumentId, RevisionId};
use rusqlite::params;
use uuid::Uuid;

use crate::error::StoreError;
use crate::store::{corrupt, Store};

/// One chunk to store: exact fragment, provenance, and its vector.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEmbeddingChunk {
    /// The document the chunk belongs to.
    pub document_id: DocumentId,
    /// The revision the chunk was taken from.
    pub revision_id: RevisionId,
    /// The stored block the chunk came from, when known.
    pub block_id: Option<BlockId>,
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
    /// The exact source text that was embedded.
    pub chunk_text: String,
    /// Hash of the chunk text, so re-indexing can skip unchanged
    /// chunks without comparing texts.
    pub chunk_hash: [u8; 32],
    /// The embedding model that produced the vector.
    pub model: String,
    /// The embedding vector.
    pub vector: Vec<f32>,
}

/// One stored chunk, read back with its dimension.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEmbeddingChunk {
    /// The document the chunk belongs to.
    pub document_id: DocumentId,
    /// The revision the chunk was taken from.
    pub revision_id: RevisionId,
    /// The stored block the chunk came from, when known.
    pub block_id: Option<BlockId>,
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
    /// The exact source text that was embedded.
    pub chunk_text: String,
    /// Hash of the chunk text.
    pub chunk_hash: [u8; 32],
    /// The embedding model that produced the vector.
    pub model: String,
    /// The vector's dimension.
    pub dimension: usize,
    /// The embedding vector.
    pub vector: Vec<f32>,
}

fn vector_blob(vector: &[f32]) -> Vec<u8> {
    let mut blob = Vec::with_capacity(vector.len() * 4);
    for component in vector {
        blob.extend_from_slice(&component.to_le_bytes());
    }
    blob
}

fn vector_from_blob(blob: &[u8], dimension: i64) -> Result<Vec<f32>, StoreError> {
    let dimension = usize::try_from(dimension).map_err(|_| {
        corrupt(format!(
            "stored embedding dimension {dimension} is not usable"
        ))
    })?;
    if blob.len() != dimension * 4 {
        return Err(corrupt(format!(
            "stored embedding holds {} bytes for dimension {dimension}",
            blob.len()
        )));
    }
    Ok(blob
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect())
}

fn id_from<T>(text: &str, wrap: impl Fn(Uuid) -> T) -> Result<T, StoreError> {
    Uuid::parse_str(text)
        .map(wrap)
        .map_err(|_| corrupt(format!("stored id `{text}` is not a uuid")))
}

impl Store {
    /// Store embedding chunks in one transaction. The same chunk —
    /// same document, revision, raw span and model — updates its
    /// derived row instead of duplicating it, so re-indexing after a
    /// parser change or a model re-run converges. Nothing is deleted:
    /// chunks of old revisions and other models stay, stale.
    pub fn upsert_embedding_chunks(
        &mut self,
        chunks: &[NewEmbeddingChunk],
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        for chunk in chunks {
            tx.execute(
                "INSERT INTO embedding_chunk
                     (document_id, revision_id, block_id, raw_start, raw_end,
                      decoded_start, decoded_end, in_heading, chunk_text,
                      chunk_hash, model, dimension, vector, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT (document_id, revision_id, raw_start, raw_end, model)
                 DO UPDATE SET block_id = excluded.block_id,
                               decoded_start = excluded.decoded_start,
                               decoded_end = excluded.decoded_end,
                               in_heading = excluded.in_heading,
                               chunk_text = excluded.chunk_text,
                               chunk_hash = excluded.chunk_hash,
                               dimension = excluded.dimension,
                               vector = excluded.vector,
                               created_at = excluded.created_at",
                params![
                    chunk.document_id.as_uuid().to_string(),
                    chunk.revision_id.as_uuid().to_string(),
                    chunk.block_id.map(BlockId::as_stored),
                    chunk.raw_start as i64,
                    chunk.raw_end as i64,
                    chunk.decoded_start as i64,
                    chunk.decoded_end as i64,
                    i64::from(chunk.in_heading),
                    chunk.chunk_text,
                    chunk.chunk_hash.as_slice(),
                    chunk.model,
                    chunk.vector.len() as i64,
                    vector_blob(&chunk.vector),
                    now_ms,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every stored chunk of one embedding model, stale ones
    /// included: deciding which rows are current (live document,
    /// active revision, unchanged text) is the composition root's
    /// job, because it knows the vault. Ordered by document and span
    /// so ranking ties break deterministically.
    pub fn embedding_chunks(&self, model: &str) -> Result<Vec<StoredEmbeddingChunk>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT document_id, revision_id, block_id, raw_start, raw_end,
                    decoded_start, decoded_end, in_heading, chunk_text,
                    chunk_hash, model, dimension, vector
             FROM embedding_chunk WHERE model = ?1
             ORDER BY document_id, raw_start, chunk_id",
        )?;
        let rows = statement.query_map([model], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, Vec<u8>>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, Vec<u8>>(12)?,
            ))
        })?;
        let mut chunks = Vec::new();
        for row in rows {
            let (
                document_id,
                revision_id,
                block_id,
                raw_start,
                raw_end,
                decoded_start,
                decoded_end,
                in_heading,
                chunk_text,
                chunk_hash,
                model,
                dimension,
                vector,
            ) = row?;
            let chunk_hash: [u8; 32] = chunk_hash
                .try_into()
                .map_err(|_| corrupt("stored chunk hash is not 32 bytes"))?;
            chunks.push(StoredEmbeddingChunk {
                document_id: id_from(&document_id, DocumentId::from_uuid)?,
                revision_id: id_from(&revision_id, RevisionId::from_uuid)?,
                block_id: block_id.and_then(BlockId::from_stored),
                raw_start: raw_start as u64,
                raw_end: raw_end as u64,
                decoded_start: decoded_start as u64,
                decoded_end: decoded_end as u64,
                in_heading: in_heading != 0,
                chunk_text,
                chunk_hash,
                model,
                dimension: usize::try_from(dimension).map_err(|_| {
                    corrupt(format!(
                        "stored embedding dimension {dimension} is not usable"
                    ))
                })?,
                vector: vector_from_blob(&vector, dimension)?,
            });
        }
        Ok(chunks)
    }

    /// How many chunk rows exist in total, every model and revision
    /// included — the stale count is this minus the current ones.
    pub fn embedding_chunk_count(&self) -> Result<usize, StoreError> {
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM embedding_chunk", [], |row| row.get(0))?;
        Ok(count.max(0) as usize)
    }
}

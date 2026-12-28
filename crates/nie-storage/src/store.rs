use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use nie_domain::{
    Block, BlockKind, BlockTree, ContentHash, ContinuityBasis, ContinuityHypothesis,
    ContinuityKind, ContinuityRank, DecodedSource, Diagnostic, DiagnosticKind, DocumentId,
    DocumentLifecycle, HashAlgo, ParsedDocument, RawSource, ReviewState, RevisionId,
    RevisionStatus, SourceRootId, VaultPath,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use uuid::Uuid;

use crate::blob::{BlobError, BlobStore};
use crate::codec::{decode_kind, encode_kind};
use crate::commit::{RevisionPayload, RevisionRecord, ScanCommit, ScanReceipt};
use crate::error::{IntegrityProblem, StoreError};
use crate::schema::migrate;

/// Name of the SQLite file inside the data directory.
pub const DATABASE_FILE: &str = "nie.sqlite";

/// Name of the blob directory inside the data directory.
pub const BLOB_DIR: &str = "blobs";

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// NIE's persistent state: a SQLite database and a blob store, both inside one data
/// directory that lives outside every vault (SOURCE_CONTRACT R2).
#[derive(Debug)]
pub struct Store {
    pub(crate) connection: Connection,
    blobs: BlobStore,
    data_dir: PathBuf,
}

/// A registered source root (a vault folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRoot {
    /// Its identity. Documents are stored relative to it, so the folder can move.
    pub source_root_id: SourceRootId,
    /// Where the folder currently is, as the user gave it.
    pub display_path: String,
}

/// A document as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDocument {
    /// Its identity.
    pub document_id: DocumentId,
    /// The root it lives under.
    pub source_root_id: SourceRootId,
    /// Its last known path.
    pub path: VaultPath,
    /// Live or tombstoned.
    pub lifecycle: DocumentLifecycle,
    /// Its active revision.
    pub active_revision: RevisionId,
    /// Every revision ever stored for it.
    pub revisions: Vec<StoredRevision>,
}

/// A revision as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRevision {
    /// Its identity.
    pub revision_id: RevisionId,
    /// Hash over the raw bytes.
    pub content_hash: ContentHash,
    /// What became of the bytes.
    pub status: RevisionStatus,
    /// Raw length in bytes.
    pub byte_length: u64,
    /// Length of the leading BOM.
    pub bom_len: u64,
}

/// One logged observation (I5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObservation {
    /// The scan that made it.
    pub scan_id: i64,
    /// The revision observed.
    pub revision_id: RevisionId,
    /// The path it was observed at.
    pub observed_path: VaultPath,
    /// Source modification time, when known.
    pub source_modified_at_ms: Option<i64>,
    /// When it was observed.
    pub observed_at_ms: i64,
}

/// A stored continuity hypothesis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredHypothesis {
    /// Its stored identity.
    pub id: nie_domain::HypothesisId,
    /// The scan that proposed it.
    pub scan_id: i64,
    /// The hypothesis, with its stored review state.
    pub hypothesis: ContinuityHypothesis,
}

// ---- small helpers ----------------------------------------------------------------------

pub(crate) fn corrupt(message: impl Into<String>) -> StoreError {
    StoreError::CorruptRow(message.into())
}

pub(crate) fn doc_text(id: DocumentId) -> String {
    id.as_uuid().to_string()
}

fn rev_text(id: RevisionId) -> String {
    id.as_uuid().to_string()
}

pub(crate) fn doc_from(text: &str) -> Result<DocumentId, StoreError> {
    Uuid::parse_str(text)
        .map(DocumentId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a document id")))
}

pub(crate) fn rev_from(text: &str) -> Result<RevisionId, StoreError> {
    Uuid::parse_str(text)
        .map(RevisionId::from_uuid)
        .map_err(|_| corrupt(format!("`{text}` is not a revision id")))
}

pub(crate) fn path_from(text: &str) -> Result<VaultPath, StoreError> {
    VaultPath::new(text).map_err(|e| corrupt(format!("stored path `{text}` is invalid: {e}")))
}

fn to_i64(value: u64, what: &str) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| corrupt(format!("{what} {value} does not fit a database integer")))
}

fn to_u64(value: i64, what: &str) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| corrupt(format!("{what} {value} is negative")))
}

fn hash_from(blob: &[u8], algo: &str) -> Result<ContentHash, StoreError> {
    if algo != HashAlgo::Blake3_256.id() {
        return Err(corrupt(format!("unknown hash algorithm `{algo}`")));
    }
    let digest: [u8; 32] = blob
        .try_into()
        .map_err(|_| corrupt("a content hash is not 32 bytes"))?;
    Ok(ContentHash::from_parts(HashAlgo::Blake3_256, digest))
}

/// Resolve a path that may not exist yet: canonicalize the deepest existing ancestor and
/// append the rest. Used so the overlap check runs *before* anything is created.
fn resolve_for_creation(path: &Path) -> Result<PathBuf, StoreError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| StoreError::Io { path: path.to_path_buf(), source })?
            .join(path)
    };
    let mut existing = absolute.clone();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    let mut resolved = fs::canonicalize(&existing)
        .map_err(|source| StoreError::Io { path: existing.clone(), source })?;
    for name in rest.into_iter().rev() {
        if name == Component::ParentDir.as_os_str() {
            resolved.pop();
        } else if name != Component::CurDir.as_os_str() {
            resolved.push(name);
        }
    }
    Ok(resolved)
}

pub(crate) fn kind_text(kind: ContinuityKind) -> &'static str {
    match kind {
        ContinuityKind::Rename => "rename",
        ContinuityKind::Revival => "revival",
        ContinuityKind::PathReuse => "path_reuse",
        ContinuityKind::MoveAndEdit => "move_and_edit",
    }
}

pub(crate) fn kind_from(text: &str) -> Result<ContinuityKind, StoreError> {
    Ok(match text {
        "rename" => ContinuityKind::Rename,
        "revival" => ContinuityKind::Revival,
        "path_reuse" => ContinuityKind::PathReuse,
        "move_and_edit" => ContinuityKind::MoveAndEdit,
        other => return Err(corrupt(format!("unknown continuity kind `{other}`"))),
    })
}

pub(crate) fn rank_text(rank: ContinuityRank) -> &'static str {
    match rank {
        ContinuityRank::Low => "low",
        ContinuityRank::Medium => "medium",
        ContinuityRank::High => "high",
    }
}

pub(crate) fn rank_from(text: &str) -> Result<ContinuityRank, StoreError> {
    Ok(match text {
        "low" => ContinuityRank::Low,
        "medium" => ContinuityRank::Medium,
        "high" => ContinuityRank::High,
        other => return Err(corrupt(format!("unknown continuity rank `{other}`"))),
    })
}

pub(crate) fn review_text(state: ReviewState) -> &'static str {
    match state {
        ReviewState::Unreviewed => "unreviewed",
        ReviewState::Accepted => "accepted",
        ReviewState::Rejected => "rejected",
        ReviewState::NeedsMoreEvidence => "needs_more_evidence",
    }
}

pub(crate) fn review_from(text: &str) -> Result<ReviewState, StoreError> {
    Ok(match text {
        "unreviewed" => ReviewState::Unreviewed,
        "accepted" => ReviewState::Accepted,
        "rejected" => ReviewState::Rejected,
        "needs_more_evidence" => ReviewState::NeedsMoreEvidence,
        other => return Err(corrupt(format!("unknown review state `{other}`"))),
    })
}

pub(crate) fn basis_json(basis: &[ContinuityBasis]) -> String {
    let items: Vec<serde_json::Value> = basis
        .iter()
        .map(|b| match b {
            ContinuityBasis::PathMatch => serde_json::json!({ "t": "path" }),
            ContinuityBasis::HashMatchRevision(r) => {
                serde_json::json!({ "t": "hash", "revision": rev_text(*r) })
            }
            ContinuityBasis::PartialContentSimilarity(score) => {
                serde_json::json!({ "t": "similarity", "score_permille": score })
            }
        })
        .collect();
    serde_json::Value::Array(items).to_string()
}

pub(crate) fn basis_from(text: &str) -> Result<Vec<ContinuityBasis>, StoreError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| corrupt(format!("basis is not JSON: {e}")))?;
    let items = value.as_array().ok_or_else(|| corrupt("basis is not an array"))?;
    items
        .iter()
        .map(|item| match item.get("t").and_then(|t| t.as_str()) {
            Some("path") => Ok(ContinuityBasis::PathMatch),
            // A missing score is a record from before scores were kept
            // (DEC-020): 0 means unrecorded, never a reason to refuse the row.
            Some("similarity") => Ok(ContinuityBasis::PartialContentSimilarity(
                item.get("score_permille")
                    .and_then(|s| s.as_u64())
                    .and_then(|s| u16::try_from(s).ok())
                    .unwrap_or(0),
            )),
            Some("hash") => {
                let revision = item
                    .get("revision")
                    .and_then(|r| r.as_str())
                    .ok_or_else(|| corrupt("a hash basis has no revision"))?;
                Ok(ContinuityBasis::HashMatchRevision(rev_from(revision)?))
            }
            other => Err(corrupt(format!("unknown basis `{other:?}`"))),
        })
        .collect()
}

fn diagnostic_text(kind: DiagnosticKind) -> &'static str {
    match kind {
        DiagnosticKind::UnterminatedFrontmatter => "unterminated_frontmatter",
        DiagnosticKind::UnterminatedFence => "unterminated_fence",
    }
}

fn diagnostic_from(text: &str) -> Result<DiagnosticKind, StoreError> {
    match text {
        "unterminated_frontmatter" => Ok(DiagnosticKind::UnterminatedFrontmatter),
        "unterminated_fence" => Ok(DiagnosticKind::UnterminatedFence),
        other => Err(corrupt(format!("unknown diagnostic kind `{other}`"))),
    }
}

// ---- writing ----------------------------------------------------------------------------

/// Consistency of one commit that needs no database: payloads, parses, ownership.
fn validate(commit: &ScanCommit) -> Result<(), StoreError> {
    let mut revisions: Vec<&RevisionRecord> = Vec::new();
    for created in &commit.created {
        if created.revision.document_id != created.document_id {
            return Err(StoreError::InvalidPayload {
                revision: created.revision.revision_id,
                reason: "the first revision names a different document".into(),
            });
        }
        revisions.push(&created.revision);
    }
    revisions.extend(commit.new_revisions.iter());

    for record in &revisions {
        if let RevisionPayload::Decoded { raw, bom_len } = &record.payload {
            let has_bom = raw.bytes().starts_with(&BOM);
            let consistent = (*bom_len == 3 && has_bom) || (*bom_len == 0 && !has_bom);
            if !consistent {
                return Err(StoreError::InvalidPayload {
                    revision: record.revision_id,
                    reason: format!("bom_len {bom_len} does not match the bytes"),
                });
            }
        }
    }

    // Every decoded revision has exactly one parse, and only decoded revisions have one.
    let mut parse_for: HashMap<RevisionId, &crate::commit::ParseRecord> = HashMap::new();
    for parse in &commit.parses {
        if parse_for.insert(parse.revision_id, parse).is_some() {
            return Err(StoreError::UnexpectedParse(parse.revision_id));
        }
    }
    for record in &revisions {
        let decoded = matches!(record.payload, RevisionPayload::Decoded { .. });
        match (decoded, parse_for.remove(&record.revision_id)) {
            (true, None) => return Err(StoreError::MissingParse(record.revision_id)),
            (true, Some(parse)) => check_parse_covers(record.revision_id, &record.payload, &parse.parsed)?,
            (false, Some(_)) => return Err(StoreError::UnexpectedParse(record.revision_id)),
            (false, None) => {}
        }
    }
    if let Some(stray) = parse_for.keys().next() {
        return Err(StoreError::UnexpectedParse(*stray));
    }
    Ok(())
}

/// A parse must describe the bytes it is stored with: its top level ends where the file ends.
fn check_parse_covers(
    revision: RevisionId,
    payload: &RevisionPayload,
    parsed: &ParsedDocument,
) -> Result<(), StoreError> {
    check_length(revision, payload.byte_length(), parsed)
}

fn check_length(revision: RevisionId, byte_length: u64, parsed: &ParsedDocument) -> Result<(), StoreError> {
    let end = parsed.tree().blocks().last().map_or(0, |b| b.span().end());
    if end != byte_length {
        return Err(StoreError::InvalidPayload {
            revision,
            reason: format!("the parse ends at byte {end} but the revision has {byte_length} bytes"),
        });
    }
    Ok(())
}

fn insert_revision(tx: &Transaction<'_>, record: &RevisionRecord, at: i64) -> Result<(), StoreError> {
    let hash = record.payload.content_hash();
    let bom_len = match &record.payload {
        RevisionPayload::Decoded { bom_len, .. } => *bom_len,
        _ => 0,
    };
    tx.execute(
        "INSERT INTO revision (revision_id, document_id, content_hash, content_hash_algo, byte_length, status, bom_len, first_observed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            rev_text(record.revision_id),
            doc_text(record.document_id),
            hash.digest().as_slice(),
            hash.algo().id(),
            to_i64(record.payload.byte_length(), "byte length")?,
            record.payload.status().as_str(),
            to_i64(bom_len, "bom length")?,
            at,
        ],
    )?;
    Ok(())
}

fn insert_block(
    tx: &Transaction<'_>,
    parse_id: i64,
    parent: Option<i64>,
    ordinal: usize,
    block: &Block,
) -> Result<(), StoreError> {
    let (block_type, payload) = encode_kind(block.kind());
    tx.execute(
        "INSERT INTO parsed_block (parse_id, parent_block_id, ordinal, block_type, raw_start, raw_end, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            parse_id,
            parent,
            to_i64(ordinal as u64, "ordinal")?,
            block_type,
            to_i64(block.span().start(), "span start")?,
            to_i64(block.span().end(), "span end")?,
            payload,
        ],
    )?;
    let block_id = tx.last_insert_rowid();
    for (child_ordinal, child) in block.children().iter().enumerate() {
        insert_block(tx, parse_id, Some(block_id), child_ordinal, child)?;
    }
    Ok(())
}

fn insert_parse(
    tx: &Transaction<'_>,
    revision: RevisionId,
    parsed: &ParsedDocument,
    at: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO revision_parse (revision_id, parser_version, parsed_at) VALUES (?1, ?2, ?3)",
        params![rev_text(revision), parsed.parser_version(), at],
    )?;
    let parse_id = tx.last_insert_rowid();
    for (ordinal, block) in parsed.tree().blocks().iter().enumerate() {
        insert_block(tx, parse_id, None, ordinal, block)?;
    }
    for diagnostic in parsed.diagnostics() {
        tx.execute(
            "INSERT INTO parse_diagnostic (parse_id, kind, raw_start, raw_end, message) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                parse_id,
                diagnostic_text(diagnostic.kind),
                to_i64(diagnostic.span.start(), "span start")?,
                to_i64(diagnostic.span.end(), "span end")?,
                diagnostic.message,
            ],
        )?;
    }
    Ok(())
}

/// The document must exist and be live. A tombstone is terminal (DEC-001).
fn require_live(tx: &Transaction<'_>, document: DocumentId) -> Result<(), StoreError> {
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM document WHERE document_id = ?1",
            [doc_text(document)],
            |row| row.get(0),
        )
        .optional()?;
    match state.as_deref() {
        None => Err(StoreError::UnknownDocument(document)),
        Some("live") => Ok(()),
        Some(_) => Err(StoreError::NotLive(document)),
    }
}

impl Store {
    /// Open or create the store in `data_dir`, refusing a directory that overlaps any of
    /// `vault_roots` (contract R2) and a database from a newer build. The overlap check runs
    /// before anything is created.
    pub fn open(data_dir: &Path, vault_roots: &[PathBuf]) -> Result<Self, StoreError> {
        let data = resolve_for_creation(data_dir)?;
        for root in vault_roots {
            // A vault that does not exist cannot contain or be contained by anything yet.
            let Ok(vault) = fs::canonicalize(root) else {
                continue;
            };
            if data.starts_with(&vault) || vault.starts_with(&data) {
                return Err(StoreError::VaultOverlap {
                    data_dir: data,
                    vault,
                });
            }
        }
        fs::create_dir_all(&data).map_err(|source| StoreError::Io { path: data.clone(), source })?;
        let blobs = BlobStore::open(data.join(BLOB_DIR))?;

        let connection = Connection::open(data.join(DATABASE_FILE))?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        migrate(&connection)?;
        let store = Self {
            connection,
            blobs,
            data_dir: data,
        };
        // Roots already registered are held to R2 as well.
        for root in store.roots()? {
            store.check_vault_outside_data(&root.display_path)?;
        }
        Ok(store)
    }

    /// The schema version recorded in the database.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    /// A vault folder that exists must neither contain nor be contained by the data directory
    /// (contract R2). Roots are checked when they are registered or moved, not only at open.
    fn check_vault_outside_data(&self, display_path: &str) -> Result<(), StoreError> {
        if let Ok(vault) = fs::canonicalize(display_path) {
            if self.data_dir.starts_with(&vault) || vault.starts_with(&self.data_dir) {
                return Err(StoreError::VaultOverlap {
                    data_dir: self.data_dir.clone(),
                    vault,
                });
            }
        }
        Ok(())
    }

    /// Register a source root (idempotent). Refused when the folder overlaps the data
    /// directory (contract R2).
    pub fn register_root(
        &mut self,
        id: SourceRootId,
        display_path: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.check_vault_outside_data(display_path)?;
        self.connection.execute(
            "INSERT OR IGNORE INTO source_root (source_root_id, display_path, registered_at) VALUES (?1, ?2, ?3)",
            params![id.as_uuid().to_string(), display_path, now_ms],
        )?;
        Ok(())
    }

    /// The folder of an existing root moved. Identities are root-relative, so no document
    /// changes. Refused when the new folder overlaps the data directory.
    pub fn set_root_path(&mut self, id: SourceRootId, display_path: &str) -> Result<(), StoreError> {
        self.check_vault_outside_data(display_path)?;
        let changed = self.connection.execute(
            "UPDATE source_root SET display_path = ?2 WHERE source_root_id = ?1",
            params![id.as_uuid().to_string(), display_path],
        )?;
        if changed == 0 {
            return Err(StoreError::UnknownRoot(id));
        }
        Ok(())
    }

    /// Every registered root, in registration order.
    pub fn roots(&self) -> Result<Vec<StoredRoot>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT source_root_id, display_path FROM source_root ORDER BY registered_at, rowid")?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut roots = Vec::new();
        for row in rows {
            let (id, display_path) = row?;
            roots.push(StoredRoot {
                source_root_id: Uuid::parse_str(&id)
                    .map(SourceRootId::from_uuid)
                    .map_err(|_| corrupt(format!("`{id}` is not a source root id")))?,
                display_path,
            });
        }
        Ok(roots)
    }

    /// Apply everything a scan decided, atomically (contract P3).
    ///
    /// Blobs are written first and are content-addressed, so an orphan left by a failed commit
    /// is harmless. All rows are then written in one transaction: either the scan run, its
    /// documents, revisions, parses, observations and hypotheses all exist, or none do.
    pub fn commit_scan(&mut self, commit: ScanCommit) -> Result<ScanReceipt, StoreError> {
        validate(&commit)?;
        let registered: Option<i64> = self
            .connection
            .query_row(
                "SELECT 1 FROM source_root WHERE source_root_id = ?1",
                [commit.source_root_id.as_uuid().to_string()],
                |row| row.get(0),
            )
            .optional()?;
        if registered.is_none() {
            return Err(StoreError::UnknownRoot(commit.source_root_id));
        }

        let payloads = commit
            .created
            .iter()
            .map(|c| &c.revision.payload)
            .chain(commit.new_revisions.iter().map(|r| &r.payload));
        for payload in payloads {
            if let Some(raw) = payload.raw() {
                self.blobs.put(raw)?;
            }
        }

        let at = commit.finished_at_ms;
        let root = commit.source_root_id.as_uuid().to_string();
        let tx = self.connection.transaction()?;

        let issues = serde_json::Value::from(commit.issues.clone()).to_string();
        tx.execute(
            "INSERT INTO scan_run (source_root_id, started_at, finished_at, issues_json) VALUES (?1, ?2, ?3, ?4)",
            params![root, commit.started_at_ms, at, issues],
        )?;
        let scan_id = tx.last_insert_rowid();

        // Tombstones first: they free paths that a rename or a new document may take.
        for tombstone in &commit.tombstones {
            require_live(&tx, tombstone.document_id)?;
            tx.execute(
                "UPDATE document SET state = 'tombstoned', tombstoned_at = ?2 WHERE document_id = ?1",
                params![doc_text(tombstone.document_id), at],
            )?;
        }
        for rename in &commit.renames {
            require_live(&tx, rename.document_id)?;
            tx.execute(
                "UPDATE document SET current_path = ?2 WHERE document_id = ?1",
                params![doc_text(rename.document_id), rename.new_path.as_str()],
            )?;
        }
        for created in &commit.created {
            tx.execute(
                "INSERT INTO document (document_id, source_root_id, current_path, state, active_revision_id, created_at)
                 VALUES (?1, ?2, ?3, 'live', ?4, ?5)",
                params![
                    doc_text(created.document_id),
                    root,
                    created.path.as_str(),
                    rev_text(created.revision.revision_id),
                    at
                ],
            )?;
            insert_revision(&tx, &created.revision, at)?;
        }
        for revision in &commit.new_revisions {
            require_live(&tx, revision.document_id)?;
            insert_revision(&tx, revision, at)?;
            tx.execute(
                "UPDATE document SET active_revision_id = ?2 WHERE document_id = ?1",
                params![doc_text(revision.document_id), rev_text(revision.revision_id)],
            )?;
        }
        for reactivation in &commit.reactivated {
            require_live(&tx, reactivation.document_id)?;
            let belongs: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM revision WHERE revision_id = ?1 AND document_id = ?2",
                    params![rev_text(reactivation.revision_id), doc_text(reactivation.document_id)],
                    |row| row.get(0),
                )
                .optional()?;
            if belongs.is_none() {
                return Err(StoreError::UnknownRevision(reactivation.revision_id));
            }
            tx.execute(
                "UPDATE document SET active_revision_id = ?2 WHERE document_id = ?1",
                params![doc_text(reactivation.document_id), rev_text(reactivation.revision_id)],
            )?;
        }
        for observation in &commit.observations {
            tx.execute(
                "INSERT INTO revision_observation (scan_id, document_id, revision_id, observed_path, source_modified_at, observed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    scan_id,
                    doc_text(observation.document_id),
                    rev_text(observation.revision_id),
                    observation.observed_path.as_str(),
                    observation.source_modified_at_ms,
                    at
                ],
            )?;
        }
        for hypothesis in &commit.hypotheses {
            // A hypothesis is remembered by its resurface key — the ordered
            // document pair and the kind (the table's UNIQUE). Re-proposing
            // the same key on a later scan changes nothing: a pending
            // hypothesis stays pending once, and a judged one keeps its
            // decision instead of resurfacing as unreviewed (I8, I10).
            tx.execute(
                "INSERT INTO continuity_hypothesis (scan_id, from_document_id, to_document_id, kind, basis_json, rank, review_state, rule, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (from_document_id, to_document_id, kind) DO NOTHING",
                params![
                    scan_id,
                    doc_text(hypothesis.from()),
                    doc_text(hypothesis.to()),
                    kind_text(hypothesis.kind()),
                    basis_json(hypothesis.basis()),
                    rank_text(hypothesis.rank()),
                    review_text(hypothesis.review_state()),
                    hypothesis.rule(),
                    at
                ],
            )?;
        }
        for parse in &commit.parses {
            insert_parse(&tx, parse.revision_id, &parse.parsed, at)?;
        }

        tx.commit()?;
        Ok(ScanReceipt { scan_id })
    }

    /// Store another parse of an existing decoded revision (a new parser version, I3).
    pub fn add_parse(
        &mut self,
        revision: RevisionId,
        parsed: &ParsedDocument,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let row: Option<(String, i64)> = self
            .connection
            .query_row(
                "SELECT status, byte_length FROM revision WHERE revision_id = ?1",
                [rev_text(revision)],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, byte_length)) = row else {
            return Err(StoreError::UnknownRevision(revision));
        };
        if RevisionStatus::parse(&status) != Some(RevisionStatus::Decoded) {
            return Err(StoreError::UnexpectedParse(revision));
        }
        check_length(revision, to_u64(byte_length, "byte length")?, parsed)?;
        let tx = self.connection.transaction()?;
        insert_parse(&tx, revision, parsed, now_ms)?;
        tx.commit()?;
        Ok(())
    }

    // ---- reading ----------------------------------------------------------------------

    /// Every document stored for a root, in path order.
    pub fn documents(&self, root: SourceRootId) -> Result<Vec<StoredDocument>, StoreError> {
        let mut documents = Vec::new();
        let mut statement = self.connection.prepare(
            "SELECT document_id, current_path, state, active_revision_id FROM document
             WHERE source_root_id = ?1 ORDER BY current_path, document_id",
        )?;
        let rows = statement.query_map([root.as_uuid().to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut revision_statement = self.connection.prepare(
            "SELECT revision_id, content_hash, content_hash_algo, status, byte_length, bom_len
             FROM revision WHERE document_id = ?1 ORDER BY first_observed_at, rowid",
        )?;
        for row in rows {
            let (document_id, path, state, active) = row?;
            let mut revisions = Vec::new();
            let revision_rows = revision_statement.query_map([&document_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?;
            for revision in revision_rows {
                let (id, hash, algo, status, length, bom) = revision?;
                revisions.push(StoredRevision {
                    revision_id: rev_from(&id)?,
                    content_hash: hash_from(&hash, &algo)?,
                    status: RevisionStatus::parse(&status)
                        .ok_or_else(|| corrupt(format!("unknown revision status `{status}`")))?,
                    byte_length: to_u64(length, "byte length")?,
                    bom_len: to_u64(bom, "bom length")?,
                });
            }
            documents.push(StoredDocument {
                document_id: doc_from(&document_id)?,
                source_root_id: root,
                path: path_from(&path)?,
                lifecycle: DocumentLifecycle::parse(&state)
                    .ok_or_else(|| corrupt(format!("unknown document state `{state}`")))?,
                active_revision: rev_from(&active)?,
                revisions,
            });
        }
        Ok(documents)
    }

    fn revision_row(&self, revision: RevisionId) -> Result<(ContentHash, RevisionStatus), StoreError> {
        let row: Option<(Vec<u8>, String, String)> = self
            .connection
            .query_row(
                "SELECT content_hash, content_hash_algo, status FROM revision WHERE revision_id = ?1",
                [rev_text(revision)],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((hash, algo, status)) = row else {
            return Err(StoreError::UnknownRevision(revision));
        };
        let status = RevisionStatus::parse(&status)
            .ok_or_else(|| corrupt(format!("unknown revision status `{status}`")))?;
        Ok((hash_from(&hash, &algo)?, status))
    }

    /// The exact bytes of a revision, read from the blob store (contract R3).
    pub fn raw_bytes(&self, revision: RevisionId) -> Result<RawSource, StoreError> {
        let (hash, status) = self.revision_row(revision)?;
        if !status.keeps_bytes() {
            return Err(StoreError::NoBytes(revision));
        }
        Ok(self.blobs.get(&hash)?)
    }

    /// A stored parse, rebuilt and re-validated against the revision's bytes.
    pub fn load_parse(
        &self,
        revision: RevisionId,
        parser_version: &str,
    ) -> Result<Option<ParsedDocument>, StoreError> {
        let parse_id: Option<i64> = self
            .connection
            .query_row(
                "SELECT parse_id FROM revision_parse WHERE revision_id = ?1 AND parser_version = ?2",
                params![rev_text(revision), parser_version],
                |row| row.get(0),
            )
            .optional()?;
        let Some(parse_id) = parse_id else {
            return Ok(None);
        };
        let raw = self.raw_bytes(revision)?;
        let source = DecodedSource::decode(raw)
            .map_err(|failure| corrupt(format!("stored bytes of {revision} no longer decode: {}", failure.error)))?;

        struct Row {
            id: i64,
            parent: Option<i64>,
            ordinal: i64,
            kind: BlockKind,
            span: nie_domain::RawSpan,
        }
        let mut rows: Vec<Row> = Vec::new();
        let mut statement = self.connection.prepare(
            "SELECT block_id, parent_block_id, ordinal, block_type, raw_start, raw_end, payload_json
             FROM parsed_block WHERE parse_id = ?1 ORDER BY block_id",
        )?;
        let raw_rows = statement.query_map([parse_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;
        for row in raw_rows {
            let (id, parent, ordinal, block_type, start, end, payload) = row?;
            let span = source
                .raw_span(to_u64(start, "span start")?, to_u64(end, "span end")?)
                .map_err(|e| corrupt(format!("stored block span {start}..{end} is invalid: {e}")))?;
            rows.push(Row {
                id,
                parent,
                ordinal,
                kind: decode_kind(&block_type, payload.as_deref(), &source)?,
                span,
            });
        }

        let mut children: HashMap<Option<i64>, Vec<usize>> = HashMap::new();
        for (index, row) in rows.iter().enumerate() {
            children.entry(row.parent).or_default().push(index);
        }
        for list in children.values_mut() {
            list.sort_by_key(|&i| rows[i].ordinal);
        }
        let build = |index: usize| -> Block {
            let row = &rows[index];
            let inline = children
                .get(&Some(row.id))
                .map(|list| {
                    list.iter()
                        .map(|&c| Block::new(rows[c].kind.clone(), rows[c].span, Vec::new()))
                        .collect()
                })
                .unwrap_or_default();
            Block::new(row.kind.clone(), row.span, inline)
        };
        let top: Vec<Block> = children
            .get(&None)
            .map(|list| list.iter().map(|&i| build(i)).collect())
            .unwrap_or_default();
        let tree = BlockTree::build(&source, top)?;

        let mut diagnostics = Vec::new();
        let mut statement = self.connection.prepare(
            "SELECT kind, raw_start, raw_end, message FROM parse_diagnostic WHERE parse_id = ?1 ORDER BY diagnostic_id",
        )?;
        let diagnostic_rows = statement.query_map([parse_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in diagnostic_rows {
            let (kind, start, end, message) = row?;
            diagnostics.push(Diagnostic {
                kind: diagnostic_from(&kind)?,
                span: source
                    .raw_span(to_u64(start, "span start")?, to_u64(end, "span end")?)
                    .map_err(|e| corrupt(format!("stored diagnostic span is invalid: {e}")))?,
                message,
            });
        }
        Ok(Some(ParsedDocument::new(tree, diagnostics, parser_version.to_string())))
    }

    /// Observations logged for a document, oldest first.
    pub fn observations(&self, document: DocumentId) -> Result<Vec<StoredObservation>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT scan_id, revision_id, observed_path, source_modified_at, observed_at
             FROM revision_observation WHERE document_id = ?1 ORDER BY observation_id",
        )?;
        let rows = statement.query_map([doc_text(document)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut observations = Vec::new();
        for row in rows {
            let (scan_id, revision, path, modified, observed) = row?;
            observations.push(StoredObservation {
                scan_id,
                revision_id: rev_from(&revision)?,
                observed_path: path_from(&path)?,
                source_modified_at_ms: modified,
                observed_at_ms: observed,
            });
        }
        Ok(observations)
    }

    /// Each live document of a root with the source file's modified
    /// time (Unix ms) at its latest observation of the active
    /// revision (DEC-031). `None` when the filesystem reported no
    /// modified time: such a document has no honest date and a date
    /// filter excludes it rather than guessing.
    pub fn document_modified_at_ms(
        &self,
        root: SourceRootId,
    ) -> Result<Vec<(DocumentId, Option<i64>)>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT d.document_id,
                    (SELECT o.source_modified_at FROM revision_observation o
                     WHERE o.document_id = d.document_id
                       AND o.revision_id = d.active_revision_id
                     ORDER BY o.observation_id DESC LIMIT 1)
             FROM document d
             WHERE d.source_root_id = ?1 AND d.state = 'live'
             ORDER BY d.current_path, d.document_id",
        )?;
        let rows = statement.query_map([root.as_uuid().to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (document, modified) = row?;
            out.push((doc_from(&document)?, modified));
        }
        Ok(out)
    }

    /// Documents a human still owes a judgement on (DEC-031): named by
    /// an unreviewed or needs-more-evidence candidate in any queue —
    /// continuity hypotheses (both documents), story-membership
    /// candidates, and entity, relation and motif candidates through
    /// their evidence. Evidence naming an older revision still counts:
    /// the judgement is owed whatever the current text says.
    pub fn pending_review_documents(&self) -> Result<Vec<DocumentId>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT document_id FROM (
                 SELECT from_document_id AS document_id FROM continuity_hypothesis
                  WHERE review_state IN ('unreviewed', 'needs_more_evidence')
                 UNION
                 SELECT to_document_id FROM continuity_hypothesis
                  WHERE review_state IN ('unreviewed', 'needs_more_evidence')
                 UNION
                 SELECT document_id FROM story_membership_candidate
                  WHERE review_state IN ('unreviewed', 'needs_more_evidence')
                 UNION
                 SELECT m.document_id FROM entity_mention m
                  JOIN entity_candidate c ON c.candidate_id = m.candidate_id
                  WHERE c.review_state IN ('unreviewed', 'needs_more_evidence')
                 UNION
                 SELECT ev.document_id FROM relation_evidence ev
                  JOIN relation_candidate c ON c.candidate_id = ev.candidate_id
                  WHERE c.review_state IN ('unreviewed', 'needs_more_evidence')
                 UNION
                 SELECT o.document_id FROM motif_occurrence o
                  JOIN motif_candidate c ON c.candidate_id = o.candidate_id
                  WHERE c.review_state IN ('unreviewed', 'needs_more_evidence')
             ) ORDER BY document_id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(doc_from(&row?)?);
        }
        Ok(out)
    }

    /// Every stored continuity hypothesis, oldest first.
    pub fn hypotheses(&self) -> Result<Vec<StoredHypothesis>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT hypothesis_id, scan_id, from_document_id, to_document_id, kind, basis_json, rank, review_state, rule
             FROM continuity_hypothesis ORDER BY hypothesis_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, scan_id, from, to, kind, basis, rank, review, rule) = row?;
            let hypothesis = ContinuityHypothesis::new(
                doc_from(&from)?,
                doc_from(&to)?,
                kind_from(&kind)?,
                basis_from(&basis)?,
                rank_from(&rank)?,
                rule,
            )
            .map_err(|e| corrupt(format!("stored hypothesis is invalid: {e}")))?
            .with_review_state(review_from(&review)?);
            let id = nie_domain::HypothesisId::from_stored(id)
                .ok_or_else(|| corrupt(format!("`{id}` is not a hypothesis id")))?;
            out.push(StoredHypothesis {
                id,
                scan_id,
                hypothesis,
            });
        }
        Ok(out)
    }

    /// Check the store's own invariants, including every blob against its hash.
    pub fn verify(&self) -> Result<Vec<IntegrityProblem>, StoreError> {
        let mut problems = Vec::new();

        let mut statement = self.connection.prepare(
            "SELECT d.document_id,
                    EXISTS (SELECT 1 FROM revision r
                            WHERE r.revision_id = d.active_revision_id AND r.document_id = d.document_id)
             FROM document d ORDER BY d.document_id",
        )?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)))?;
        for row in rows {
            let (document, valid) = row?;
            if !valid {
                problems.push(IntegrityProblem::ActiveRevisionInvalid(doc_from(&document)?));
            }
        }

        let mut statement = self.connection.prepare(
            "SELECT r.revision_id, r.content_hash, r.content_hash_algo, r.status,
                    EXISTS (SELECT 1 FROM revision_parse p WHERE p.revision_id = r.revision_id)
             FROM revision r ORDER BY r.rowid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (revision, hash, algo, status, has_parse) = row?;
            let revision = rev_from(&revision)?;
            let status = RevisionStatus::parse(&status)
                .ok_or_else(|| corrupt(format!("unknown revision status `{status}`")))?;
            if status.keeps_bytes() {
                match self.blobs.get(&hash_from(&hash, &algo)?) {
                    Ok(_) => {}
                    Err(BlobError::Missing(_)) => problems.push(IntegrityProblem::BlobMissing(revision)),
                    Err(BlobError::Corrupt { .. }) => problems.push(IntegrityProblem::BlobCorrupt(revision)),
                    Err(other) => return Err(other.into()),
                }
            }
            if status == RevisionStatus::Decoded && !has_parse {
                problems.push(IntegrityProblem::DecodedRevisionWithoutParse(revision));
            }
        }
        Ok(problems)
    }
}

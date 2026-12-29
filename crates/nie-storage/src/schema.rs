use rusqlite::Connection;

use crate::error::StoreError;

/// The schema version this build writes and understands (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 10;

/// Version 1. Strict tables, foreign keys on, one live document per path, one revision per
/// (document, hash). Blobs live outside the database, named by `content_hash`.
const V1: &str = "
CREATE TABLE source_root (
    source_root_id TEXT PRIMARY KEY,
    display_path   TEXT NOT NULL,
    registered_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE scan_run (
    scan_id        INTEGER PRIMARY KEY,
    source_root_id TEXT NOT NULL REFERENCES source_root (source_root_id),
    started_at     INTEGER NOT NULL,
    finished_at    INTEGER NOT NULL,
    issues_json    TEXT NOT NULL
) STRICT;

CREATE TABLE document (
    document_id        TEXT PRIMARY KEY,
    source_root_id     TEXT NOT NULL REFERENCES source_root (source_root_id),
    current_path       TEXT NOT NULL,
    state              TEXT NOT NULL CHECK (state IN ('live', 'tombstoned')),
    active_revision_id TEXT NOT NULL,
    created_at         INTEGER NOT NULL,
    tombstoned_at      INTEGER
) STRICT;
CREATE UNIQUE INDEX document_live_path ON document (source_root_id, current_path) WHERE state = 'live';

CREATE TABLE revision (
    revision_id       TEXT PRIMARY KEY,
    document_id       TEXT NOT NULL REFERENCES document (document_id),
    content_hash      BLOB NOT NULL CHECK (length(content_hash) = 32),
    content_hash_algo TEXT NOT NULL,
    byte_length       INTEGER NOT NULL CHECK (byte_length >= 0),
    status            TEXT NOT NULL CHECK (status IN ('decoded', 'undecodable', 'binary_suspect', 'too_large')),
    bom_len           INTEGER NOT NULL CHECK (bom_len IN (0, 3)),
    first_observed_at INTEGER NOT NULL,
    UNIQUE (document_id, content_hash_algo, content_hash)
) STRICT;
CREATE INDEX revision_hash ON revision (content_hash);

CREATE TABLE revision_observation (
    observation_id     INTEGER PRIMARY KEY,
    scan_id            INTEGER NOT NULL REFERENCES scan_run (scan_id),
    document_id        TEXT NOT NULL REFERENCES document (document_id),
    revision_id        TEXT NOT NULL REFERENCES revision (revision_id),
    observed_path      TEXT NOT NULL,
    source_modified_at INTEGER,
    observed_at        INTEGER NOT NULL
) STRICT;
CREATE INDEX observation_document ON revision_observation (document_id, observation_id);

CREATE TABLE revision_parse (
    parse_id       INTEGER PRIMARY KEY,
    revision_id    TEXT NOT NULL REFERENCES revision (revision_id),
    parser_version TEXT NOT NULL,
    parsed_at      INTEGER NOT NULL,
    UNIQUE (revision_id, parser_version)
) STRICT;

CREATE TABLE parsed_block (
    block_id        INTEGER PRIMARY KEY,
    parse_id        INTEGER NOT NULL REFERENCES revision_parse (parse_id),
    parent_block_id INTEGER REFERENCES parsed_block (block_id),
    ordinal         INTEGER NOT NULL,
    block_type      TEXT NOT NULL,
    raw_start       INTEGER NOT NULL,
    raw_end         INTEGER NOT NULL,
    payload_json    TEXT,
    CHECK (raw_start >= 0 AND raw_start <= raw_end)
) STRICT;
CREATE INDEX parsed_block_parse ON parsed_block (parse_id, block_id);

CREATE TABLE parse_diagnostic (
    diagnostic_id INTEGER PRIMARY KEY,
    parse_id      INTEGER NOT NULL REFERENCES revision_parse (parse_id),
    kind          TEXT NOT NULL,
    raw_start     INTEGER NOT NULL,
    raw_end       INTEGER NOT NULL,
    message       TEXT NOT NULL
) STRICT;

CREATE TABLE continuity_hypothesis (
    hypothesis_id    INTEGER PRIMARY KEY,
    scan_id          INTEGER NOT NULL REFERENCES scan_run (scan_id),
    from_document_id TEXT NOT NULL REFERENCES document (document_id),
    to_document_id   TEXT NOT NULL REFERENCES document (document_id),
    kind             TEXT NOT NULL,
    basis_json       TEXT NOT NULL,
    rank             TEXT NOT NULL,
    review_state     TEXT NOT NULL,
    rule             TEXT NOT NULL,
    created_at       INTEGER NOT NULL,
    UNIQUE (from_document_id, to_document_id, kind)
) STRICT;
";

/// Version 2. Story tables (DEC-006, DEC-018): identity, membership, links, and the
/// judgement record every one of them requires. Rows are superseded, never deleted:
/// there is no DELETE path for these tables, and `superseded_by*` columns carry the
/// replacement record and the judgement that decided it. A membership targets exactly
/// one document or one parsed block; its role is one of the registered five.
const V2: &str = "
CREATE TABLE story (
    story_id        TEXT PRIMARY KEY,
    canonical_label TEXT NOT NULL,
    description     TEXT,
    review_state    TEXT NOT NULL CHECK (review_state IN
                        ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
) STRICT;

CREATE TABLE story_judgement (
    judgement_id  TEXT PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN
                      ('create_story', 'rename_story', 'add_membership', 'accept_candidate',
                       'merge', 'unmerge', 'split', 'refine_membership')),
    decided_by    TEXT NOT NULL,
    reason        TEXT,
    candidate_ref TEXT,
    created_at    INTEGER NOT NULL
) STRICT;

CREATE TABLE story_membership (
    membership_id            TEXT PRIMARY KEY,
    story_id                 TEXT NOT NULL REFERENCES story (story_id),
    document_id              TEXT REFERENCES document (document_id),
    block_id                 INTEGER REFERENCES parsed_block (block_id),
    role                     TEXT NOT NULL CHECK (role IN
                                 ('primary', 'frame', 'embedded', 'parallel', 'excerpt')),
    judgement_id             TEXT NOT NULL REFERENCES story_judgement (judgement_id),
    superseded_by            TEXT REFERENCES story_membership (membership_id),
    superseded_by_judgement  TEXT REFERENCES story_judgement (judgement_id),
    created_at               INTEGER NOT NULL,
    CHECK ((document_id IS NULL) != (block_id IS NULL))
) STRICT;
CREATE INDEX story_membership_story ON story_membership (story_id, created_at);
CREATE INDEX story_membership_document ON story_membership (document_id);
CREATE INDEX story_membership_block ON story_membership (block_id);

CREATE TABLE story_link (
    link_id                  TEXT PRIMARY KEY,
    story_a                  TEXT NOT NULL REFERENCES story (story_id),
    story_b                  TEXT NOT NULL REFERENCES story (story_id),
    kind                     TEXT NOT NULL CHECK (kind IN ('merge', 'split')),
    judgement_id             TEXT NOT NULL REFERENCES story_judgement (judgement_id),
    superseded_by_judgement  TEXT REFERENCES story_judgement (judgement_id),
    created_at               INTEGER NOT NULL,
    CHECK (story_a != story_b)
) STRICT;
CREATE INDEX story_link_stories ON story_link (story_a, story_b);
";

/// Version 3. The continuity judgement record (DEC-019): who accepted or
/// rejected a continuity hypothesis, when, why, and which earlier judgement
/// it superseded when the decision changed. Judgements are never edited or
/// deleted; the hypothesis row's `review_state` is the current decision, this
/// table is its history. It sits beside `story_judgement` with the same
/// shape rather than replacing it, so story tables are untouched.
const V3: &str = "
CREATE TABLE continuity_judgement (
    judgement_id            TEXT PRIMARY KEY,
    hypothesis_id           INTEGER NOT NULL REFERENCES continuity_hypothesis (hypothesis_id),
    decision                TEXT NOT NULL CHECK (decision IN ('accept', 'reject')),
    decided_by              TEXT NOT NULL,
    reason                  TEXT,
    supersedes_judgement_id TEXT REFERENCES continuity_judgement (judgement_id),
    created_at              INTEGER NOT NULL
) STRICT;
CREATE INDEX continuity_judgement_hypothesis
    ON continuity_judgement (hypothesis_id, created_at);
";

/// Version 4. Story-membership candidates (DEC-022): deterministic signals
/// propose that a live document belongs to an existing story; only a
/// recorded human judgement accepts one, creating the membership through
/// the story judgement gate in the same transaction. The resurface key is
/// the (story, document) pair: a judged pair is never proposed again,
/// whatever signal fires later. Judgements are append-only, beside
/// `story_judgement` and `continuity_judgement` in shape.
const V4: &str = "
CREATE TABLE story_membership_candidate (
    candidate_id  INTEGER PRIMARY KEY,
    story_id      TEXT NOT NULL REFERENCES story (story_id),
    document_id   TEXT NOT NULL REFERENCES document (document_id),
    signals_json  TEXT NOT NULL,
    rule          TEXT NOT NULL,
    review_state  TEXT NOT NULL CHECK (review_state IN
                      ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    created_at    INTEGER NOT NULL,
    UNIQUE (story_id, document_id)
) STRICT;
CREATE INDEX story_membership_candidate_state
    ON story_membership_candidate (review_state, candidate_id);

CREATE TABLE story_membership_candidate_judgement (
    judgement_id            TEXT PRIMARY KEY,
    candidate_id            INTEGER NOT NULL
                                REFERENCES story_membership_candidate (candidate_id),
    decision                TEXT NOT NULL CHECK (decision IN ('accept', 'reject')),
    role                    TEXT CHECK (role IN
                                ('primary', 'frame', 'embedded', 'parallel', 'excerpt')),
    membership_id           TEXT REFERENCES story_membership (membership_id),
    decided_by              TEXT NOT NULL,
    reason                  TEXT,
    supersedes_judgement_id TEXT
                                REFERENCES story_membership_candidate_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK ((decision = 'accept') = (role IS NOT NULL)),
    CHECK ((decision = 'accept') = (membership_id IS NOT NULL))
) STRICT;
CREATE INDEX story_membership_candidate_judgement_candidate
    ON story_membership_candidate_judgement (candidate_id, created_at);
";

/// Version 5. Entity and relation candidates (DEC-023): deterministic
/// signals and a model propose, with exact evidence mentions; only a
/// recorded human judgement creates an `entity` or `relation` row.
/// The entity resurface key is (normalized_name, kind), with a
/// rejection suppressing that name under that kind only (DEC-023 as
/// amended 2026-12-29); the relation resurface key is the
/// normalized (subject, predicate, object) triple. Judgements are
/// append-only, beside the earlier judgement tables in shape. Evidence
/// spans are raw byte offsets into the named revision; the quoted text
/// is the exact decoded fragment of that span.
const V5: &str = "
CREATE TABLE entity (
    entity_id       TEXT PRIMARY KEY,
    canonical_label TEXT NOT NULL,
    normalized_name TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN
                        ('character', 'person', 'place', 'organization', 'object',
                         'event', 'concept', 'motif', 'document-world', 'unknown')),
    created_at      INTEGER NOT NULL,
    UNIQUE (normalized_name, kind)
) STRICT;

CREATE TABLE entity_candidate (
    candidate_id    INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    normalized_name TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN
                        ('character', 'person', 'place', 'organization', 'object',
                         'event', 'concept', 'motif', 'document-world', 'unknown')),
    source          TEXT NOT NULL CHECK (source IN ('wikilink', 'frontmatter', 'model')),
    model_name      TEXT,
    review_state    TEXT NOT NULL CHECK (review_state IN
                        ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    entity_id       TEXT REFERENCES entity (entity_id),
    created_at      INTEGER NOT NULL,
    UNIQUE (normalized_name, kind),
    CHECK ((review_state = 'accepted') = (entity_id IS NOT NULL))
) STRICT;
CREATE INDEX entity_candidate_state ON entity_candidate (review_state, candidate_id);
CREATE INDEX entity_candidate_name ON entity_candidate (normalized_name);

CREATE TABLE entity_mention (
    mention_id    INTEGER PRIMARY KEY,
    candidate_id  INTEGER NOT NULL REFERENCES entity_candidate (candidate_id),
    document_id   TEXT NOT NULL REFERENCES document (document_id),
    revision_id   TEXT NOT NULL REFERENCES revision (revision_id),
    block_id      INTEGER REFERENCES parsed_block (block_id),
    raw_start     INTEGER NOT NULL CHECK (raw_start >= 0),
    raw_end       INTEGER NOT NULL CHECK (raw_end > raw_start),
    surface_form  TEXT NOT NULL,
    evidence_text TEXT NOT NULL,
    source        TEXT NOT NULL CHECK (source IN ('wikilink', 'frontmatter', 'model')),
    created_at    INTEGER NOT NULL,
    UNIQUE (candidate_id, revision_id, raw_start, raw_end, source)
) STRICT;
CREATE INDEX entity_mention_candidate ON entity_mention (candidate_id, mention_id);

CREATE TABLE entity_candidate_judgement (
    judgement_id            TEXT PRIMARY KEY,
    candidate_id            INTEGER NOT NULL
                                REFERENCES entity_candidate (candidate_id),
    decision                TEXT NOT NULL CHECK (decision IN ('accept', 'reject')),
    kind                    TEXT CHECK (kind IN
                                ('character', 'person', 'place', 'organization', 'object',
                                 'event', 'concept', 'motif', 'document-world', 'unknown')),
    entity_id               TEXT REFERENCES entity (entity_id),
    decided_by              TEXT NOT NULL,
    reason                  TEXT,
    supersedes_judgement_id TEXT REFERENCES entity_candidate_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK ((decision = 'accept') = (kind IS NOT NULL)),
    CHECK ((decision = 'accept') = (entity_id IS NOT NULL))
) STRICT;
CREATE INDEX entity_candidate_judgement_candidate
    ON entity_candidate_judgement (candidate_id, created_at);

CREATE TABLE relation (
    relation_id         TEXT PRIMARY KEY,
    subject_name        TEXT NOT NULL,
    subject_normalized  TEXT NOT NULL,
    predicate           TEXT NOT NULL,
    predicate_normalized TEXT NOT NULL,
    object_name         TEXT NOT NULL,
    object_normalized   TEXT NOT NULL,
    created_at          INTEGER NOT NULL,
    UNIQUE (subject_normalized, predicate_normalized, object_normalized)
) STRICT;

CREATE TABLE relation_candidate (
    candidate_id         INTEGER PRIMARY KEY,
    subject_name         TEXT NOT NULL,
    subject_normalized   TEXT NOT NULL,
    predicate            TEXT NOT NULL,
    predicate_normalized TEXT NOT NULL,
    object_name          TEXT NOT NULL,
    object_normalized    TEXT NOT NULL,
    source               TEXT NOT NULL CHECK (source IN ('wikilink', 'frontmatter', 'model')),
    model_name           TEXT,
    review_state         TEXT NOT NULL CHECK (review_state IN
                             ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    relation_id          TEXT REFERENCES relation (relation_id),
    created_at           INTEGER NOT NULL,
    UNIQUE (subject_normalized, predicate_normalized, object_normalized),
    CHECK ((review_state = 'accepted') = (relation_id IS NOT NULL))
) STRICT;
CREATE INDEX relation_candidate_state ON relation_candidate (review_state, candidate_id);

CREATE TABLE relation_evidence (
    evidence_id   INTEGER PRIMARY KEY,
    candidate_id  INTEGER NOT NULL REFERENCES relation_candidate (candidate_id),
    document_id   TEXT NOT NULL REFERENCES document (document_id),
    revision_id   TEXT NOT NULL REFERENCES revision (revision_id),
    block_id      INTEGER REFERENCES parsed_block (block_id),
    raw_start     INTEGER NOT NULL CHECK (raw_start >= 0),
    raw_end       INTEGER NOT NULL CHECK (raw_end > raw_start),
    surface_form  TEXT NOT NULL,
    evidence_text TEXT NOT NULL,
    source        TEXT NOT NULL CHECK (source IN ('wikilink', 'frontmatter', 'model')),
    created_at    INTEGER NOT NULL,
    UNIQUE (candidate_id, revision_id, raw_start, raw_end, source)
) STRICT;
CREATE INDEX relation_evidence_candidate ON relation_evidence (candidate_id, evidence_id);

CREATE TABLE relation_candidate_judgement (
    judgement_id            TEXT PRIMARY KEY,
    candidate_id            INTEGER NOT NULL
                                REFERENCES relation_candidate (candidate_id),
    decision                TEXT NOT NULL CHECK (decision IN ('accept', 'reject')),
    predicate               TEXT,
    relation_id             TEXT REFERENCES relation (relation_id),
    decided_by              TEXT NOT NULL,
    reason                  TEXT,
    supersedes_judgement_id TEXT REFERENCES relation_candidate_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK ((decision = 'accept') = (predicate IS NOT NULL)),
    CHECK ((decision = 'accept') = (relation_id IS NOT NULL))
) STRICT;
CREATE INDEX relation_candidate_judgement_candidate
    ON relation_candidate_judgement (candidate_id, created_at);
";

/// Bring the database to [`SCHEMA_VERSION`]. A database from a newer build is refused, and
/// each migration runs in one transaction together with the version bump. Existing
/// databases upgrade in place; migrations add tables and widen CHECKs
/// (v8, v9) by rebuilding the table with every row copied — never
/// rewriting stored facts.
pub(crate) fn migrate(connection: &Connection) -> Result<(), StoreError> {
    let found: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if found > SCHEMA_VERSION {
        return Err(StoreError::SchemaTooNew {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    if found < 1 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V1)?;
        transaction.execute_batch("PRAGMA user_version = 1;")?;
        transaction.commit()?;
    }
    if found < 2 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V2)?;
        transaction.execute_batch("PRAGMA user_version = 2;")?;
        transaction.commit()?;
    }
    if found < 3 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V3)?;
        transaction.execute_batch("PRAGMA user_version = 3;")?;
        transaction.commit()?;
    }
    if found < 4 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V4)?;
        transaction.execute_batch("PRAGMA user_version = 4;")?;
        transaction.commit()?;
    }
    if found < 5 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V5)?;
        transaction.execute_batch("PRAGMA user_version = 5;")?;
        transaction.commit()?;
    }
    if found < 6 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V6)?;
        transaction.execute_batch("PRAGMA user_version = 6;")?;
        transaction.commit()?;
    }
    if found < 7 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(V7)?;
        transaction.execute_batch("PRAGMA user_version = 7;")?;
        transaction.commit()?;
    }
    if found < 8 {
        // The judgement-kind CHECK widens (DEC-028), so the table is
        // rebuilt and every row copied; foreign keys are off for the
        // rebuild and checked before they go back on. No judgement is
        // rewritten or lost — only the set of kinds it may name grows.
        rebuild(connection, V8, 8)?;
    }
    if found < 9 {
        // Entity/motif merge/split (DEC-029): link, judgement and
        // evidence-assignment tables, plus the entity candidate
        // source CHECK widened for split-created candidates, rebuilt
        // with every row copied like v8.
        rebuild(connection, V9, 9)?;
    }
    if found < 10 {
        // Relation merge/split (DEC-032): link, judgement and
        // evidence-assignment tables, plus the relation candidate
        // source CHECK widened for split-created candidates, rebuilt
        // with every row copied like v9.
        rebuild(connection, V10, 10)?;
    }
    Ok(())
}

/// Apply one migration that rebuilds a table: foreign keys off for
/// the rebuild, checked before they go back on.
fn rebuild(connection: &Connection, sql: &str, version: i64) -> Result<(), StoreError> {
    connection.pragma_update(None, "foreign_keys", false)?;
    let rebuilt = (|| -> Result<(), StoreError> {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(sql)?;
        transaction.execute_batch(&format!("PRAGMA user_version = {version};"))?;
        transaction.commit()?;
        let violations: i64 =
            connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        if violations > 0 {
            return Err(StoreError::CorruptRow(format!(
                "schema v{version} rebuild left {violations} foreign-key violations"
            )));
        }
        Ok(())
    })();
    connection.pragma_update(None, "foreign_keys", true)?;
    rebuilt
}

/// Version 6. Motif candidates (DEC-024, DATA_MODEL §6): recurrence
/// statistics, a frontmatter motif key, or a model propose a motif with
/// exact occurrence evidence; only a recorded human judgement creates
/// a `motif` row. The resurface key is the normalized label: a rejected
/// label never resurfaces and gains no occurrences, an accepted motif
/// absorbs new occurrences. `basis_json` records which signals
/// proposed it (recurrence counts and score, model name, frontmatter)
/// and merges as signals accumulate. `entity_name_key` is the label in
/// the entity identity key space, so an accepted entity of kind
/// `motif` and an accepted motif of the same name cannot both be
/// created. Judgements are append-only, beside the earlier judgement
/// tables in shape. Evidence spans are raw byte offsets into the named
/// revision; the quoted text is the exact decoded fragment of that span.
const V6: &str = "
CREATE TABLE motif (
    motif_id         TEXT PRIMARY KEY,
    canonical_label  TEXT NOT NULL,
    normalized_label TEXT NOT NULL UNIQUE,
    created_at       INTEGER NOT NULL
) STRICT;

CREATE TABLE motif_candidate (
    candidate_id     INTEGER PRIMARY KEY,
    label            TEXT NOT NULL,
    normalized_label TEXT NOT NULL UNIQUE,
    entity_name_key  TEXT NOT NULL,
    basis_json       TEXT NOT NULL,
    document_count   INTEGER NOT NULL CHECK (document_count >= 0),
    occurrence_total INTEGER NOT NULL CHECK (occurrence_total >= 0),
    review_state     TEXT NOT NULL CHECK (review_state IN
                         ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    motif_id         TEXT REFERENCES motif (motif_id),
    created_at       INTEGER NOT NULL,
    CHECK ((review_state = 'accepted') = (motif_id IS NOT NULL))
) STRICT;
CREATE INDEX motif_candidate_state ON motif_candidate (review_state, candidate_id);

CREATE TABLE motif_occurrence (
    occurrence_id INTEGER PRIMARY KEY,
    candidate_id  INTEGER NOT NULL REFERENCES motif_candidate (candidate_id),
    document_id   TEXT NOT NULL REFERENCES document (document_id),
    revision_id   TEXT NOT NULL REFERENCES revision (revision_id),
    block_id      INTEGER REFERENCES parsed_block (block_id),
    raw_start     INTEGER NOT NULL CHECK (raw_start >= 0),
    raw_end       INTEGER NOT NULL CHECK (raw_end > raw_start),
    surface_form  TEXT NOT NULL,
    evidence_text TEXT NOT NULL,
    source        TEXT NOT NULL CHECK (source IN ('recurrence', 'frontmatter', 'model')),
    created_at    INTEGER NOT NULL,
    UNIQUE (candidate_id, revision_id, raw_start, raw_end, source)
) STRICT;
CREATE INDEX motif_occurrence_candidate ON motif_occurrence (candidate_id, occurrence_id);

CREATE TABLE motif_candidate_judgement (
    judgement_id            TEXT PRIMARY KEY,
    candidate_id            INTEGER NOT NULL
                                REFERENCES motif_candidate (candidate_id),
    decision                TEXT NOT NULL CHECK (decision IN ('accept', 'reject')),
    label                   TEXT,
    motif_id                TEXT REFERENCES motif (motif_id),
    decided_by              TEXT NOT NULL,
    reason                  TEXT,
    supersedes_judgement_id TEXT REFERENCES motif_candidate_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK ((decision = 'accept') = (label IS NOT NULL)),
    CHECK ((decision = 'accept') = (motif_id IS NOT NULL))
) STRICT;
CREATE INDEX motif_candidate_judgement_candidate
    ON motif_candidate_judgement (candidate_id, created_at);
";

/// Version 7. Embedding chunks (DEC-025, ARCHITECTURE §2.7/§2.8): the
/// derived, rebuildable vector index for semantic retrieval. One row
/// per chunk of a revision's text blocks, with the exact fragment,
/// its raw and decoded provenance ranges, a hash of the chunk text
/// (so re-indexing can skip unchanged chunks), the embedding model
/// that produced the vector, its dimension, and the vector itself as
/// little-endian f32. Rows are never deleted: a changed revision, a
/// tombstoned document or a different model makes a row stale, and
/// the query ignores stale rows (it joins the live document's active
/// revision and the currently chosen model) while the status counts
/// them. Re-indexing the same chunk updates its derived row in
/// place — this table is an index, not a record of facts, and SQLite
/// stays coherent without it.
const V7: &str = "
CREATE TABLE embedding_chunk (
    chunk_id      INTEGER PRIMARY KEY,
    document_id   TEXT NOT NULL REFERENCES document (document_id),
    revision_id   TEXT NOT NULL REFERENCES revision (revision_id),
    block_id      INTEGER REFERENCES parsed_block (block_id),
    raw_start     INTEGER NOT NULL CHECK (raw_start >= 0),
    raw_end       INTEGER NOT NULL CHECK (raw_end > raw_start),
    decoded_start INTEGER NOT NULL CHECK (decoded_start >= 0),
    decoded_end   INTEGER NOT NULL CHECK (decoded_end > decoded_start),
    in_heading    INTEGER NOT NULL CHECK (in_heading IN (0, 1)),
    chunk_text    TEXT NOT NULL,
    chunk_hash    BLOB NOT NULL CHECK (length(chunk_hash) = 32),
    model         TEXT NOT NULL,
    dimension     INTEGER NOT NULL CHECK (dimension > 0),
    vector        BLOB NOT NULL CHECK (length(vector) = dimension * 4),
    created_at    INTEGER NOT NULL,
    UNIQUE (document_id, revision_id, raw_start, raw_end, model)
) STRICT;
CREATE INDEX embedding_chunk_model ON embedding_chunk (model, document_id);
CREATE INDEX embedding_chunk_document ON embedding_chunk (document_id, revision_id);
";

/// Version 8. Two more story judgement kinds (DEC-028): removing a
/// membership and changing its role, both supersessions recorded like
/// every other story write. The `story_judgement` table is rebuilt
/// with the wider kind CHECK and every row copied verbatim.
const V8: &str = "
CREATE TABLE story_judgement_v8 (
    judgement_id  TEXT PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN
                      ('create_story', 'rename_story', 'add_membership', 'accept_candidate',
                       'merge', 'unmerge', 'split', 'refine_membership',
                       'remove_membership', 'change_membership_role')),
    decided_by    TEXT NOT NULL,
    reason        TEXT,
    candidate_ref TEXT,
    created_at    INTEGER NOT NULL
) STRICT;
INSERT INTO story_judgement_v8
    (judgement_id, kind, decided_by, reason, candidate_ref, created_at)
    SELECT judgement_id, kind, decided_by, reason, candidate_ref, created_at
    FROM story_judgement;
DROP TABLE story_judgement;
ALTER TABLE story_judgement_v8 RENAME TO story_judgement;
";

/// Version 9. Entity and motif merge/split (DEC-029): merge links two
/// accepted records without destroying either (the story pattern,
/// DEC-006/DEC-018); split moves selected evidence onto a fresh
/// accepted record. Evidence rows are never rewritten or deleted: a
/// split records an assignment row naming the mention/occurrence, its
/// new owner and the judgement, superseding any earlier assignment —
/// the mention keeps its candidate, span and provenance, and its
/// current owner is the latest non-superseded assignment, else its
/// candidate's accepted record. The split also creates (or adopts)
/// an accepted candidate for the new label, source `split`, so later
/// extraction absorbs into the new record under the existing
/// resurface rules instead of re-proposing it; the entity candidate
/// table is rebuilt with that source in its CHECK, every row copied.
const V9: &str = "
CREATE TABLE entity_candidate_v9 (
    candidate_id    INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    normalized_name TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN
                        ('character', 'person', 'place', 'organization', 'object',
                         'event', 'concept', 'motif', 'document-world', 'unknown')),
    source          TEXT NOT NULL CHECK (source IN
                        ('wikilink', 'frontmatter', 'model', 'split')),
    model_name      TEXT,
    review_state    TEXT NOT NULL CHECK (review_state IN
                        ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    entity_id       TEXT REFERENCES entity (entity_id),
    created_at      INTEGER NOT NULL,
    UNIQUE (normalized_name, kind),
    CHECK ((review_state = 'accepted') = (entity_id IS NOT NULL))
) STRICT;
INSERT INTO entity_candidate_v9
    (candidate_id, name, normalized_name, kind, source, model_name,
     review_state, entity_id, created_at)
    SELECT candidate_id, name, normalized_name, kind, source, model_name,
           review_state, entity_id, created_at
    FROM entity_candidate;
DROP TABLE entity_candidate;
ALTER TABLE entity_candidate_v9 RENAME TO entity_candidate;
CREATE INDEX entity_candidate_state ON entity_candidate (review_state, candidate_id);
CREATE INDEX entity_candidate_name ON entity_candidate (normalized_name);

CREATE TABLE entity_judgement (
    judgement_id TEXT PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('merge', 'unmerge', 'split')),
    decided_by   TEXT NOT NULL,
    reason       TEXT,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE entity_link (
    link_id                 TEXT PRIMARY KEY,
    entity_a                TEXT NOT NULL REFERENCES entity (entity_id),
    entity_b                TEXT NOT NULL REFERENCES entity (entity_id),
    kind                    TEXT NOT NULL CHECK (kind IN ('merge', 'split')),
    judgement_id            TEXT NOT NULL REFERENCES entity_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES entity_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK (entity_a != entity_b)
) STRICT;
CREATE INDEX entity_link_entities ON entity_link (entity_a, entity_b);

CREATE TABLE entity_mention_assignment (
    assignment_id           INTEGER PRIMARY KEY,
    mention_id              INTEGER NOT NULL REFERENCES entity_mention (mention_id),
    entity_id               TEXT NOT NULL REFERENCES entity (entity_id),
    judgement_id            TEXT NOT NULL REFERENCES entity_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES entity_judgement (judgement_id),
    created_at              INTEGER NOT NULL
) STRICT;
CREATE INDEX entity_mention_assignment_mention
    ON entity_mention_assignment (mention_id, assignment_id);

CREATE TABLE motif_judgement (
    judgement_id TEXT PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('merge', 'unmerge', 'split')),
    decided_by   TEXT NOT NULL,
    reason       TEXT,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE motif_link (
    link_id                 TEXT PRIMARY KEY,
    motif_a                 TEXT NOT NULL REFERENCES motif (motif_id),
    motif_b                 TEXT NOT NULL REFERENCES motif (motif_id),
    kind                    TEXT NOT NULL CHECK (kind IN ('merge', 'split')),
    judgement_id            TEXT NOT NULL REFERENCES motif_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES motif_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK (motif_a != motif_b)
) STRICT;
CREATE INDEX motif_link_motifs ON motif_link (motif_a, motif_b);

CREATE TABLE motif_occurrence_assignment (
    assignment_id           INTEGER PRIMARY KEY,
    occurrence_id           INTEGER NOT NULL REFERENCES motif_occurrence (occurrence_id),
    motif_id                TEXT NOT NULL REFERENCES motif (motif_id),
    judgement_id            TEXT NOT NULL REFERENCES motif_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES motif_judgement (judgement_id),
    created_at              INTEGER NOT NULL
) STRICT;
CREATE INDEX motif_occurrence_assignment_occurrence
    ON motif_occurrence_assignment (occurrence_id, assignment_id);
";

/// Version 10. Relation merge/split (DEC-032): merge links two
/// accepted relations without destroying either (the DEC-029
/// pattern); split moves selected evidence onto a fresh accepted
/// relation. Evidence rows are never rewritten or deleted: a split
/// records an assignment row naming the evidence, its new owner and
/// the judgement, superseding any earlier assignment — the evidence
/// keeps its candidate, span and provenance, and its current owner
/// is the latest non-superseded assignment, else its candidate's
/// accepted relation. The split also creates (or adopts) an accepted
/// candidate for the new triple, source `split`, so later extraction
/// absorbs into the new record under the existing resurface rules
/// instead of re-proposing it; the relation candidate table is
/// rebuilt with that source in its CHECK, every row copied.
const V10: &str = "
CREATE TABLE relation_candidate_v10 (
    candidate_id         INTEGER PRIMARY KEY,
    subject_name         TEXT NOT NULL,
    subject_normalized   TEXT NOT NULL,
    predicate            TEXT NOT NULL,
    predicate_normalized TEXT NOT NULL,
    object_name          TEXT NOT NULL,
    object_normalized    TEXT NOT NULL,
    source               TEXT NOT NULL CHECK (source IN
                             ('wikilink', 'frontmatter', 'model', 'split')),
    model_name           TEXT,
    review_state         TEXT NOT NULL CHECK (review_state IN
                             ('unreviewed', 'accepted', 'rejected', 'needs_more_evidence')),
    relation_id          TEXT REFERENCES relation (relation_id),
    created_at           INTEGER NOT NULL,
    UNIQUE (subject_normalized, predicate_normalized, object_normalized),
    CHECK ((review_state = 'accepted') = (relation_id IS NOT NULL))
) STRICT;
INSERT INTO relation_candidate_v10
    (candidate_id, subject_name, subject_normalized, predicate,
     predicate_normalized, object_name, object_normalized, source,
     model_name, review_state, relation_id, created_at)
    SELECT candidate_id, subject_name, subject_normalized, predicate,
           predicate_normalized, object_name, object_normalized, source,
           model_name, review_state, relation_id, created_at
    FROM relation_candidate;
DROP TABLE relation_candidate;
ALTER TABLE relation_candidate_v10 RENAME TO relation_candidate;
CREATE INDEX relation_candidate_state ON relation_candidate (review_state, candidate_id);

CREATE TABLE relation_judgement (
    judgement_id TEXT PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('merge', 'unmerge', 'split')),
    decided_by   TEXT NOT NULL,
    reason       TEXT,
    created_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE relation_link (
    link_id                 TEXT PRIMARY KEY,
    relation_a              TEXT NOT NULL REFERENCES relation (relation_id),
    relation_b              TEXT NOT NULL REFERENCES relation (relation_id),
    kind                    TEXT NOT NULL CHECK (kind IN ('merge', 'split')),
    judgement_id            TEXT NOT NULL REFERENCES relation_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES relation_judgement (judgement_id),
    created_at              INTEGER NOT NULL,
    CHECK (relation_a != relation_b)
) STRICT;
CREATE INDEX relation_link_relations ON relation_link (relation_a, relation_b);

CREATE TABLE relation_evidence_assignment (
    assignment_id           INTEGER PRIMARY KEY,
    evidence_id             INTEGER NOT NULL REFERENCES relation_evidence (evidence_id),
    relation_id             TEXT NOT NULL REFERENCES relation (relation_id),
    judgement_id            TEXT NOT NULL REFERENCES relation_judgement (judgement_id),
    superseded_by_judgement TEXT REFERENCES relation_judgement (judgement_id),
    created_at              INTEGER NOT NULL
) STRICT;
CREATE INDEX relation_evidence_assignment_evidence
    ON relation_evidence_assignment (evidence_id, assignment_id);
";

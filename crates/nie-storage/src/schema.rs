use rusqlite::Connection;

use crate::error::StoreError;

/// The schema version this build writes and understands (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 1;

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

/// Bring the database to [`SCHEMA_VERSION`]. A database from a newer build is refused, and
/// each migration runs in one transaction together with the version bump.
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
    Ok(())
}

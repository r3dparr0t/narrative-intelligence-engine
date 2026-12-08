//! Store contract tests: R2 (data outside the vault), R3 (exact reconstruction), P3 (atomic
//! commits), I3/I4 (immutable, unique revisions), I5 (observations), DEC-001/005.
//!
//! Parsed documents are built by hand from domain types: storage must not depend on the
//! parser. The composition root will test scan -> parse -> commit end to end.

use std::fs;
use std::path::{Path, PathBuf};

use nie_domain::{
    Block, BlockKind as K, BlockTree, ContinuityBasis, ContinuityHypothesis, ContinuityKind,
    ContinuityRank, DecodedSource, Diagnostic, DiagnosticKind, DocumentId, DocumentLifecycle,
    FrontmatterField, FrontmatterValue, ParsedDocument, RawSource, ReviewState, RevisionId,
    RevisionStatus, SourceRootId, UnparsedReason, VaultPath, WikiTarget,
};
use nie_storage::{
    IntegrityProblem, NewDocumentRecord, ObservationRecord, ParseRecord, Reactivation,
    RenameRecord, RevisionPayload, RevisionRecord, ScanCommit, Store, StoreError, TombstoneRecord,
    BLOB_DIR, DATABASE_FILE, SCHEMA_VERSION,
};
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

// ---- harness --------------------------------------------------------------------------

fn vp(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}
fn did(n: u128) -> DocumentId {
    DocumentId::from_uuid(Uuid::from_u128(n))
}
fn rid(n: u128) -> RevisionId {
    RevisionId::from_uuid(Uuid::from_u128(n))
}

struct Fx {
    _dir: TempDir,
    data: PathBuf,
    store: Store,
    root: SourceRootId,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let vault = dir.path().join("vault");
        let data = dir.path().join("data");
        fs::create_dir_all(&vault).unwrap();
        let mut store = Store::open(&data, &[vault]).unwrap();
        let root = SourceRootId::from_uuid(Uuid::from_u128(7));
        store.register_root(root, "/vault", 1).unwrap();
        Self { _dir: dir, data, store, root }
    }

    fn commit(&mut self, f: impl FnOnce(&mut ScanCommit)) -> Result<i64, StoreError> {
        let mut c = ScanCommit::empty(self.root, 100, 200);
        f(&mut c);
        self.store.commit_scan(c).map(|r| r.scan_id)
    }

    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.data.join(DATABASE_FILE)).unwrap()
    }

    fn count(&self, table: &str) -> i64 {
        self.sql().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }
}

fn decoded_payload(bytes: &[u8]) -> RevisionPayload {
    let raw = RawSource::new(bytes.to_vec());
    let bom_len = if bytes.starts_with(&BOM) { 3 } else { 0 };
    RevisionPayload::Decoded { raw, bom_len }
}

/// A one-paragraph parse of a decodable revision (plus the preamble when there is a BOM).
fn parsed_for(raw: &RawSource, version: &str) -> ParsedDocument {
    let source = DecodedSource::decode(raw.clone()).unwrap();
    let bom = source.bom_len();
    let mut blocks = Vec::new();
    if bom > 0 {
        blocks.push(Block::new(K::Preamble, source.raw_span(0, bom).unwrap(), vec![]));
    }
    if source.raw_len() > bom {
        blocks.push(Block::new(K::Paragraph, source.raw_span(bom, source.raw_len()).unwrap(), vec![]));
    }
    ParsedDocument::new(BlockTree::build(&source, blocks).unwrap(), vec![], version.to_string())
}

fn revision(doc: u128, rev: u128, bytes: &[u8]) -> RevisionRecord {
    RevisionRecord { revision_id: rid(rev), document_id: did(doc), payload: decoded_payload(bytes) }
}

fn parse_of(rev: u128, bytes: &[u8]) -> ParseRecord {
    ParseRecord { revision_id: rid(rev), parsed: parsed_for(&RawSource::new(bytes.to_vec()), "v1") }
}

fn new_doc(doc: u128, rev: u128, path: &str, bytes: &[u8]) -> NewDocumentRecord {
    NewDocumentRecord { document_id: did(doc), path: vp(path), revision: revision(doc, rev, bytes) }
}

fn observation(doc: u128, rev: u128, path: &str) -> ObservationRecord {
    ObservationRecord {
        document_id: did(doc),
        revision_id: rid(rev),
        observed_path: vp(path),
        source_modified_at_ms: Some(5),
    }
}

/// Commit one decoded document with its parse and observation.
fn add_doc(fx: &mut Fx, doc: u128, rev: u128, path: &str, bytes: &[u8]) {
    fx.commit(|c| {
        c.created.push(new_doc(doc, rev, path, bytes));
        c.parses.push(parse_of(rev, bytes));
        c.observations.push(observation(doc, rev, path));
    })
    .unwrap();
}

const A: &[u8] = b"story A";
const B: &[u8] = b"story B";

// ---- open, schema, R2 -----------------------------------------------------------------

#[test]
fn open_creates_the_layout_and_schema() {
    let fx = Fx::new();
    assert!(fx.data.join(DATABASE_FILE).is_file());
    assert!(fx.data.join(BLOB_DIR).is_dir());
    assert_eq!(fx.store.schema_version().unwrap(), SCHEMA_VERSION);

    let conn = fx.sql();
    let mut names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    names.sort();
    for expected in [
        "continuity_hypothesis", "document", "parse_diagnostic", "parsed_block", "revision",
        "revision_observation", "revision_parse", "scan_run", "source_root",
    ] {
        assert!(names.iter().any(|n| n == expected), "missing table {expected}: {names:?}");
    }
    let foreign_keys: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    // The pragma is per connection; the store itself must have it on. Prove it through behaviour.
    let _ = foreign_keys;
}

#[test]
fn foreign_keys_are_enforced_by_the_store_itself() {
    let mut fx = Fx::new();
    // An observation of a document that does not exist is refused by the database.
    let err = fx.commit(|c| c.observations.push(observation(1, 1, "a.md"))).unwrap_err();
    assert!(matches!(err, StoreError::Sqlite(_) | StoreError::UnknownDocument(_) | StoreError::UnknownRevision(_)), "{err:?}");
    assert_eq!(fx.count("revision_observation"), 0);
}

#[test]
fn reopening_keeps_the_data_and_the_version() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, "/vault", 1).unwrap();
        let mut c = ScanCommit::empty(root, 1, 2);
        c.created.push(new_doc(1, 1, "a.md", A));
        c.parses.push(parse_of(1, A));
        store.commit_scan(c).unwrap();
    }
    let store = Store::open(&data, &[]).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let docs = store.documents(root).unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].path, vp("a.md"));
    assert_eq!(store.raw_bytes(rid(1)).unwrap().bytes(), A);
}

#[test]
fn a_database_from_a_newer_build_is_refused() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    drop(Store::open(&data, &[]).unwrap());
    let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
    conn.pragma_update(None, "user_version", 99).unwrap();
    drop(conn);
    match Store::open(&data, &[]) {
        Err(StoreError::SchemaTooNew { found: 99, supported }) => assert_eq!(supported, SCHEMA_VERSION),
        other => panic!("expected SchemaTooNew, got {other:?}"),
    }
}

#[test]
fn db_path_inside_vault_is_rejected() {
    let dir = tempdir().unwrap();
    let vault = dir.path().join("vault");
    fs::create_dir_all(vault.join("sub")).unwrap();

    // Data inside the vault, and data equal to the vault.
    assert!(matches!(Store::open(&vault.join(".nie"), &[vault.clone()]), Err(StoreError::VaultOverlap { .. })));
    assert!(matches!(Store::open(&vault.join("sub"), &[vault.clone()]), Err(StoreError::VaultOverlap { .. })));
    assert!(matches!(Store::open(&vault, &[vault.clone()]), Err(StoreError::VaultOverlap { .. })));
    // Nothing was created inside the vault by the refused attempts.
    assert!(!vault.join(".nie").exists());
    assert!(!vault.join(DATABASE_FILE).exists());

    // A vault inside the data directory is just as wrong.
    let data = dir.path().join("data");
    let inner = data.join("my-vault");
    fs::create_dir_all(&inner).unwrap();
    assert!(matches!(Store::open(&data, &[inner]), Err(StoreError::VaultOverlap { .. })));

    // A sibling directory is fine, also when another vault exists elsewhere.
    let sibling = dir.path().join("elsewhere");
    assert!(Store::open(&sibling, &[vault, dir.path().join("another-vault")]).is_ok());
}

#[cfg(unix)]
#[test]
fn a_symlink_cannot_smuggle_the_data_directory_into_the_vault() {
    let dir = tempdir().unwrap();
    let vault = dir.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let alias = dir.path().join("looks-outside");
    std::os::unix::fs::symlink(&vault, &alias).unwrap();
    assert!(matches!(Store::open(&alias, &[vault]), Err(StoreError::VaultOverlap { .. })));
}

// ---- first commit, R3 -----------------------------------------------------------------

#[test]
fn first_scan_persists_documents_revisions_blobs_and_parses() {
    let mut fx = Fx::new();
    let bom_doc = [&BOM[..], "علی به خانه رفت".as_bytes()].concat();
    fx.commit(|c| {
        c.created.push(new_doc(1, 1, "a.md", A));
        c.created.push(new_doc(2, 2, "sub/b.md", &bom_doc));
        c.parses.push(parse_of(1, A));
        c.parses.push(parse_of(2, &bom_doc));
        c.observations.push(observation(1, 1, "a.md"));
        c.observations.push(observation(2, 2, "sub/b.md"));
    })
    .unwrap();

    let docs = fx.store.documents(fx.root).unwrap();
    assert_eq!(docs.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), vec!["a.md", "sub/b.md"]);
    for d in &docs {
        assert_eq!(d.lifecycle, DocumentLifecycle::Live);
        assert_eq!(d.revisions.len(), 1);
        assert_eq!(d.revisions[0].revision_id, d.active_revision);
        assert_eq!(d.revisions[0].status, RevisionStatus::Decoded);
    }
    assert_eq!(docs[1].revisions[0].bom_len, 3);
    assert_eq!(docs[1].revisions[0].byte_length, bom_doc.len() as u64);

    assert_eq!(fx.store.raw_bytes(rid(2)).unwrap().bytes(), bom_doc.as_slice());
    let parsed = fx.store.load_parse(rid(2), "v1").unwrap().unwrap();
    assert_eq!(parsed, parsed_for(&RawSource::new(bom_doc.clone()), "v1"));
    assert_eq!(fx.store.load_parse(rid(2), "other-version").unwrap(), None);
    assert!(fx.store.verify().unwrap().is_empty());
}

#[test]
fn reconstruct_after_source_deleted() {
    // The vault is not involved at all: the exact bytes come from NIE's own store.
    let mut fx = Fx::new();
    let samples: Vec<(u128, &str, Vec<u8>)> = vec![
        (1, "bom.md", [&BOM[..], "علی".as_bytes()].concat()),
        (2, "crlf.md", b"a\r\nb\r\n".to_vec()),
        (3, "lone-cr.md", b"a\rb\r".to_vec()),
        (4, "zwnj.md", "می\u{200C}رود".as_bytes().to_vec()),
        (5, "empty.md", Vec::new()),
    ];
    for (n, path, bytes) in &samples {
        add_doc(&mut fx, *n, *n, path, bytes);
    }
    drop(fx.store);
    let reopened = Store::open(&fx.data, &[]).unwrap();
    for (n, _, bytes) in &samples {
        assert_eq!(reopened.raw_bytes(rid(*n)).unwrap().bytes(), bytes.as_slice(), "revision {n}");
    }
}

#[test]
fn undecodable_and_binary_revisions_keep_their_bytes_and_have_no_parse() {
    let mut fx = Fx::new();
    let invalid = RawSource::new(b"ab\xFFcd".to_vec());
    let nul = RawSource::new(b"ab\0cd".to_vec());
    fx.commit(|c| {
        c.created.push(NewDocumentRecord {
            document_id: did(1),
            path: vp("invalid.md"),
            revision: RevisionRecord { revision_id: rid(1), document_id: did(1), payload: RevisionPayload::Undecodable { raw: invalid.clone() } },
        });
        c.created.push(NewDocumentRecord {
            document_id: did(2),
            path: vp("nul.md"),
            revision: RevisionRecord { revision_id: rid(2), document_id: did(2), payload: RevisionPayload::BinarySuspect { raw: nul.clone() } },
        });
        c.observations.push(observation(1, 1, "invalid.md"));
    })
    .unwrap();
    let docs = fx.store.documents(fx.root).unwrap();
    assert_eq!(docs[0].revisions[0].status, RevisionStatus::Undecodable);
    assert_eq!(docs[1].revisions[0].status, RevisionStatus::BinarySuspect);
    assert_eq!(fx.store.raw_bytes(rid(1)).unwrap().bytes(), invalid.bytes());
    assert_eq!(fx.store.raw_bytes(rid(2)).unwrap().bytes(), nul.bytes());
    assert_eq!(fx.store.load_parse(rid(1), "v1").unwrap(), None);
    assert!(fx.store.verify().unwrap().is_empty(), "no parse is expected for these statuses");
}

#[test]
fn oversized_revision_has_no_blob_and_cannot_be_reconstructed() {
    let mut fx = Fx::new();
    let hash = nie_domain::ContentHash::of_raw_bytes(b"pretend this is enormous");
    fx.commit(|c| {
        c.created.push(NewDocumentRecord {
            document_id: did(1),
            path: vp("huge.md"),
            revision: RevisionRecord {
                revision_id: rid(1),
                document_id: did(1),
                payload: RevisionPayload::TooLarge { content_hash: hash, byte_length: 99_000_000 },
            },
        });
        c.observations.push(observation(1, 1, "huge.md"));
    })
    .unwrap();
    let docs = fx.store.documents(fx.root).unwrap();
    assert_eq!(docs[0].revisions[0].status, RevisionStatus::TooLarge);
    assert_eq!(docs[0].revisions[0].content_hash, hash);
    assert_eq!(docs[0].revisions[0].byte_length, 99_000_000);
    assert!(matches!(fx.store.raw_bytes(rid(1)), Err(StoreError::NoBytes(r)) if r == rid(1)));
    let blob_files = count_files(&fx.data.join(BLOB_DIR));
    assert_eq!(blob_files, 0, "an oversized file stores no bytes");
    assert!(fx.store.verify().unwrap().is_empty());
}

fn count_files(dir: &Path) -> usize {
    let mut n = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            n += count_files(&entry.path());
        } else {
            n += 1;
        }
    }
    n
}

// ---- revisions (I3, I4) ---------------------------------------------------------------

#[test]
fn a_new_revision_becomes_active_and_the_old_one_stays() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    fx.commit(|c| {
        c.new_revisions.push(revision(1, 2, B));
        c.parses.push(parse_of(2, B));
        c.observations.push(observation(1, 2, "a.md"));
    })
    .unwrap();
    let d = &fx.store.documents(fx.root).unwrap()[0];
    assert_eq!(d.active_revision, rid(2));
    assert_eq!(d.revisions.len(), 2);
    assert_eq!(fx.store.raw_bytes(rid(1)).unwrap().bytes(), A, "history is immutable");
    assert_eq!(fx.store.raw_bytes(rid(2)).unwrap().bytes(), B);
}

#[test]
fn reactivated_revision_switches_active_without_a_new_revision() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    fx.commit(|c| {
        c.new_revisions.push(revision(1, 2, B));
        c.parses.push(parse_of(2, B));
    })
    .unwrap();
    fx.commit(|c| {
        c.reactivated.push(Reactivation { document_id: did(1), revision_id: rid(1) });
        c.observations.push(observation(1, 1, "a.md"));
    })
    .unwrap();
    let d = &fx.store.documents(fx.root).unwrap()[0];
    assert_eq!(d.active_revision, rid(1));
    assert_eq!(d.revisions.len(), 2, "no duplicate revision (I4)");
}

#[test]
fn revision_unique_per_document_by_hash() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    let before = (fx.count("revision"), fx.count("scan_run"));
    // The same bytes again as a "new" revision of the same document: refused, nothing stored.
    let err = fx
        .commit(|c| {
            c.new_revisions.push(revision(1, 2, A));
            c.parses.push(parse_of(2, A));
            c.observations.push(observation(1, 2, "a.md"));
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::Sqlite(_)), "{err:?}");
    assert_eq!((fx.count("revision"), fx.count("scan_run")), before);
}

#[test]
fn reactivating_another_documents_revision_is_refused() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    add_doc(&mut fx, 2, 2, "b.md", B);
    let err = fx
        .commit(|c| c.reactivated.push(Reactivation { document_id: did(1), revision_id: rid(2) }))
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownRevision(r) if r == rid(2)), "{err:?}");
    assert_eq!(fx.store.documents(fx.root).unwrap()[0].active_revision, rid(1));
}

#[test]
fn unknown_documents_are_refused() {
    let mut fx = Fx::new();
    // A well-formed new revision (with its parse) for a document that does not exist.
    assert!(matches!(
        fx.commit(|c| {
            c.new_revisions.push(revision(9, 9, A));
            c.parses.push(parse_of(9, A));
        })
        .unwrap_err(),
        StoreError::UnknownDocument(d) if d == did(9)
    ));
    assert!(matches!(
        fx.commit(|c| c.renames.push(RenameRecord { document_id: did(9), new_path: vp("x.md") })).unwrap_err(),
        StoreError::UnknownDocument(d) if d == did(9)
    ));
    assert!(matches!(
        fx.commit(|c| c.tombstones.push(TombstoneRecord { document_id: did(9) })).unwrap_err(),
        StoreError::UnknownDocument(d) if d == did(9)
    ));
    assert_eq!(fx.count("scan_run"), 0);
}

// ---- paths, renames, tombstones (DEC-001) ---------------------------------------------

#[test]
fn rename_changes_only_the_path() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "old/a.md", A);
    fx.commit(|c| {
        c.renames.push(RenameRecord { document_id: did(1), new_path: vp("new/a.md") });
        c.observations.push(observation(1, 1, "new/a.md"));
    })
    .unwrap();
    let d = &fx.store.documents(fx.root).unwrap()[0];
    assert_eq!(d.path, vp("new/a.md"));
    assert_eq!(d.revisions.len(), 1);
    assert_eq!(d.lifecycle, DocumentLifecycle::Live);
}

#[test]
fn tombstone_keeps_everything_and_frees_the_path_in_the_same_commit() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    // The file vanishes and a different one appears at the same path, in one scan.
    fx.commit(|c| {
        c.tombstones.push(TombstoneRecord { document_id: did(1) });
        c.created.push(new_doc(2, 2, "a.md", B));
        c.parses.push(parse_of(2, B));
        c.observations.push(observation(2, 2, "a.md"));
    })
    .unwrap();
    let docs = fx.store.documents(fx.root).unwrap();
    assert_eq!(docs.len(), 2);
    let old = docs.iter().find(|d| d.document_id == did(1)).unwrap();
    let new = docs.iter().find(|d| d.document_id == did(2)).unwrap();
    assert_eq!(old.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(old.path, vp("a.md"), "a tombstone keeps its last path");
    assert_eq!(new.lifecycle, DocumentLifecycle::Live);
    assert_eq!(fx.store.raw_bytes(rid(1)).unwrap().bytes(), A, "a tombstone keeps its bytes");
    assert!(fx.store.load_parse(rid(1), "v1").unwrap().is_some());
}

#[test]
fn one_live_document_per_path_is_enforced_by_the_database() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    let err = fx
        .commit(|c| {
            c.created.push(new_doc(2, 2, "a.md", B));
            c.parses.push(parse_of(2, B));
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::Sqlite(_)), "{err:?}");
    assert_eq!(fx.store.documents(fx.root).unwrap().len(), 1);
}

// ---- observations and hypotheses ------------------------------------------------------

#[test]
fn observations_are_logged_per_scan() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    let second = fx.commit(|c| c.observations.push(observation(1, 1, "a.md"))).unwrap();
    let third = fx.commit(|c| c.observations.push(observation(1, 1, "a.md"))).unwrap();
    let observations = fx.store.observations(did(1)).unwrap();
    assert_eq!(observations.len(), 3);
    assert_eq!(observations[1].scan_id, second);
    assert_eq!(observations[2].scan_id, third);
    assert!(observations.iter().all(|o| o.revision_id == rid(1) && o.observed_path == vp("a.md")));
    assert_eq!(observations[0].source_modified_at_ms, Some(5));
    assert_eq!(observations[0].observed_at_ms, 200);
    assert_eq!(fx.count("revision"), 1, "observing again adds no revision (I5)");
}

#[test]
fn continuity_hypotheses_round_trip() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    let revival = ContinuityHypothesis::new(
        did(1), did(2), ContinuityKind::Revival,
        vec![ContinuityBasis::PathMatch, ContinuityBasis::HashMatchRevision(rid(1))],
        ContinuityRank::High, "revival-path-and-hash",
    )
    .unwrap();
    let reuse = ContinuityHypothesis::new(
        did(1), did(3), ContinuityKind::PathReuse, vec![ContinuityBasis::PathMatch], ContinuityRank::Low, "path-reuse",
    )
    .unwrap();
    let scan = fx
        .commit(|c| {
            c.tombstones.push(TombstoneRecord { document_id: did(1) });
            c.created.push(new_doc(2, 2, "a.md", A));
            c.created.push(new_doc(3, 3, "b.md", B));
            c.parses.push(parse_of(2, A));
            c.parses.push(parse_of(3, B));
            c.hypotheses.push(revival.clone());
            c.hypotheses.push(reuse.clone());
        })
        .unwrap();
    let stored = fx.store.hypotheses().unwrap();
    assert_eq!(stored.len(), 2);
    assert!(stored.iter().all(|h| h.scan_id == scan));
    assert_eq!(stored[0].hypothesis, revival);
    assert_eq!(stored[1].hypothesis, reuse);
    assert_eq!(stored[0].hypothesis.review_state(), ReviewState::Unreviewed);
    assert_eq!(stored[0].hypothesis.rule(), "revival-path-and-hash");
}

// ---- P3: atomicity and consistency ----------------------------------------------------

#[test]
fn decoded_revision_without_parse_is_refused() {
    let mut fx = Fx::new();
    let err = fx.commit(|c| c.created.push(new_doc(1, 1, "a.md", A))).unwrap_err();
    assert!(matches!(err, StoreError::MissingParse(r) if r == rid(1)), "{err:?}");
    assert_eq!(fx.count("document"), 0);
    assert_eq!(fx.count("revision"), 0);
}

#[test]
fn a_parse_for_the_wrong_revision_is_refused() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    // A parse for a revision that is not in this commit.
    let err = fx.commit(|c| c.parses.push(parse_of(1, A))).unwrap_err();
    assert!(matches!(err, StoreError::UnexpectedParse(r) if r == rid(1)), "{err:?}");
    // A parse for an undecodable revision.
    let err = fx
        .commit(|c| {
            c.created.push(NewDocumentRecord {
                document_id: did(2),
                path: vp("bad.md"),
                revision: RevisionRecord {
                    revision_id: rid(2),
                    document_id: did(2),
                    payload: RevisionPayload::Undecodable { raw: RawSource::new(b"x\xFF".to_vec()) },
                },
            });
            c.parses.push(parse_of(2, A));
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::UnexpectedParse(r) if r == rid(2)), "{err:?}");
}

#[test]
fn inconsistent_payloads_are_refused() {
    let mut fx = Fx::new();
    // BOM length that disagrees with the bytes, both ways.
    let with_bom = [&BOM[..], b"x"].concat();
    let lying_zero = RevisionRecord {
        revision_id: rid(1),
        document_id: did(1),
        payload: RevisionPayload::Decoded { raw: RawSource::new(with_bom.clone()), bom_len: 0 },
    };
    let lying_three = RevisionRecord {
        revision_id: rid(2),
        document_id: did(2),
        payload: RevisionPayload::Decoded { raw: RawSource::new(b"x".to_vec()), bom_len: 3 },
    };
    for (record, path) in [(lying_zero, "a.md"), (lying_three, "b.md")] {
        let n = if path == "a.md" { 1 } else { 2 };
        let err = fx
            .commit(|c| c.created.push(NewDocumentRecord { document_id: did(n), path: vp(path), revision: record }))
            .unwrap_err();
        assert!(matches!(err, StoreError::InvalidPayload { .. }), "{err:?}");
    }
    // A revision whose document id differs from the document it is created with.
    let err = fx
        .commit(|c| {
            c.created.push(NewDocumentRecord { document_id: did(3), path: vp("c.md"), revision: revision(4, 4, A) });
            c.parses.push(parse_of(4, A));
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidPayload { .. }), "{err:?}");
    assert_eq!(fx.count("document"), 0);
}

#[test]
fn interrupted_scan_is_atomic_per_revision() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "kept.md", A);
    let tables = ["scan_run", "document", "revision", "revision_observation", "revision_parse", "parsed_block", "continuity_hypothesis"];
    let before: Vec<i64> = tables.iter().map(|t| fx.count(t)).collect();
    let docs_before = fx.store.documents(fx.root).unwrap();

    // Everything is valid until the last element, which collides with a live path. Nothing may
    // survive: not the scan run, not the documents, revisions, parses or observations.
    let err = fx
        .commit(|c| {
            c.tombstones.push(TombstoneRecord { document_id: did(1) });
            c.created.push(new_doc(2, 2, "fresh1.md", B));
            c.created.push(new_doc(3, 3, "fresh2.md", b"third"));
            c.created.push(new_doc(4, 4, "fresh2.md", b"fourth")); // same live path as doc 3
            for (n, bytes) in [(2u128, B), (3, b"third".as_slice()), (4, b"fourth".as_slice())] {
                c.parses.push(parse_of(n, bytes));
                c.observations.push(observation(n, n, "x.md"));
            }
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::Sqlite(_)), "{err:?}");
    let after: Vec<i64> = tables.iter().map(|t| fx.count(t)).collect();
    assert_eq!(before, after, "a failed commit leaves the tables exactly as they were");
    assert_eq!(fx.store.documents(fx.root).unwrap(), docs_before, "including the tombstone it began with");
    assert!(fx.store.verify().unwrap().is_empty());
}

#[test]
fn commit_for_an_unregistered_root_is_refused() {
    let mut fx = Fx::new();
    let stranger = SourceRootId::from_uuid(Uuid::from_u128(999));
    let err = fx.store.commit_scan(ScanCommit::empty(stranger, 1, 2)).unwrap_err();
    assert!(matches!(err, StoreError::UnknownRoot(r) if r == stranger), "{err:?}");
    assert_eq!(fx.count("scan_run"), 0);
}

#[test]
fn registering_a_root_twice_is_harmless() {
    let mut fx = Fx::new();
    fx.store.register_root(fx.root, "/vault", 5).unwrap();
    assert_eq!(fx.count("source_root"), 1);
}

// ---- parses (I3) and the block codec --------------------------------------------------

#[test]
fn another_parser_version_adds_a_parse_and_keeps_the_old_one() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    let v2 = parsed_for(&RawSource::new(A.to_vec()), "v2");
    fx.store.add_parse(rid(1), &v2, 300).unwrap();
    assert_eq!(fx.store.load_parse(rid(1), "v1").unwrap().unwrap().parser_version(), "v1");
    assert_eq!(fx.store.load_parse(rid(1), "v2").unwrap().unwrap().parser_version(), "v2");
    // The same version twice is refused, and an unknown revision too.
    assert!(matches!(fx.store.add_parse(rid(1), &v2, 301), Err(StoreError::Sqlite(_))));
    assert!(matches!(fx.store.add_parse(rid(77), &v2, 301), Err(StoreError::UnknownRevision(_))));
}

struct Seg {
    kind: K,
    text: &'static str,
    children: Vec<(K, &'static str)>,
}

fn seg(kind: K, text: &'static str, children: Vec<(K, &'static str)>) -> Seg {
    Seg { kind, text, children }
}

/// A document that uses every block kind, with spans computed from the text itself.
fn every_kind(with_bom: bool) -> (RawSource, ParsedDocument) {
    let text = |s: &Seg| s.text;
    let mut segs: Vec<Seg> = Vec::new();
    segs.push(seg(K::Blank, "", vec![])); // placeholder replaced below
    segs.clear();

    // Frontmatter and heading carry payload spans, so they are built with the offsets below.
    let fm_text = "---\naliases: [a]\n---\n";
    let heading_text = "# Title #t\n";
    let rest = vec![
        seg(K::Blank, "\n", vec![]),
        seg(
            K::Paragraph,
            "See [[N#H#^b|al]] ![[img]] #tag ^ref\n",
            vec![
                (K::Wikilink(WikiTarget { target: "N".into(), heading: Some("H".into()), block: Some("b".into()), alias: Some("al".into()) }), "[[N#H#^b|al]]"),
                (K::Embed(WikiTarget { target: "img".into(), heading: None, block: None, alias: None }), "![[img]]"),
                (K::Tag { name: "tag".into() }, "#tag"),
                (K::BlockReference { id: "ref".into() }, "^ref"),
            ],
        ),
        seg(K::Blank, "\n", vec![]),
        seg(K::ListItem, "- item\n", vec![]),
        seg(K::Blank, "\n", vec![]),
        seg(K::Quote, "> quote\n", vec![]),
        seg(K::Blank, "\n", vec![]),
        seg(K::CodeBlock { info: "rs".into() }, "```rs\ncode\n```\n", vec![]),
        seg(K::Blank, "\n", vec![]),
        seg(K::ThematicBreak, "---\n", vec![]),
        seg(K::Blank, "\n", vec![]),
        seg(K::Unparsed(UnparsedReason::UnterminatedFence), "```\nopen", vec![]),
    ];

    let mut body = String::new();
    body.push_str(fm_text);
    body.push_str(heading_text);
    for s in &rest {
        body.push_str(text(s));
    }
    let mut bytes = if with_bom { BOM.to_vec() } else { Vec::new() };
    bytes.extend_from_slice(body.as_bytes());
    let raw = RawSource::new(bytes);
    let source = DecodedSource::decode(raw.clone()).unwrap();
    let shift = source.bom_len();
    let span = |start: u64, end: u64| source.raw_span(shift + start, shift + end).unwrap();

    let mut blocks = Vec::new();
    if with_bom {
        blocks.push(Block::new(K::Preamble, source.raw_span(0, shift).unwrap(), vec![]));
    }
    let mut cursor = 0u64;

    let key_start = fm_text.find("aliases").unwrap() as u64;
    let value_start = fm_text.find("[a]").unwrap() as u64 + 1;
    let fields = vec![FrontmatterField {
        key: "aliases".into(),
        key_span: span(key_start, key_start + 7),
        values: vec![FrontmatterValue { text: "a".into(), span: span(value_start, value_start + 1) }],
    }];
    blocks.push(Block::new(K::Frontmatter { fields }, span(0, fm_text.len() as u64), vec![]));
    cursor += fm_text.len() as u64;

    let title_start = cursor + heading_text.find("Title").unwrap() as u64;
    let tag_start = cursor + heading_text.find("#t").unwrap() as u64;
    blocks.push(Block::new(
        K::Heading { level: 1, title: span(title_start, title_start + 5) },
        span(cursor, cursor + heading_text.len() as u64),
        vec![Block::new(K::Tag { name: "t".into() }, span(tag_start, tag_start + 2), vec![])],
    ));
    cursor += heading_text.len() as u64;

    for s in rest {
        let start = cursor;
        let end = start + s.text.len() as u64;
        let children = s
            .children
            .into_iter()
            .map(|(kind, needle)| {
                let at = start + s.text.find(needle).unwrap() as u64;
                Block::new(kind, span(at, at + needle.len() as u64), vec![])
            })
            .collect();
        blocks.push(Block::new(s.kind, span(start, end), children));
        cursor = end;
    }

    let unparsed = blocks.last().unwrap().span();
    let diagnostics = vec![Diagnostic {
        kind: DiagnosticKind::UnterminatedFence,
        span: unparsed,
        message: "code fence opened but never closed".into(),
    }];
    let tree = BlockTree::build(&source, blocks).unwrap();
    (raw, ParsedDocument::new(tree, diagnostics, "v1".into()))
}

#[test]
fn block_kinds_roundtrip_exactly() {
    for with_bom in [false, true] {
        let mut fx = Fx::new();
        let (raw, parsed) = every_kind(with_bom);
        fx.commit(|c| {
            c.created.push(NewDocumentRecord {
                document_id: did(1),
                path: vp("all.md"),
                revision: RevisionRecord {
                    revision_id: rid(1),
                    document_id: did(1),
                    payload: RevisionPayload::Decoded { raw: raw.clone(), bom_len: if with_bom { 3 } else { 0 } },
                },
            });
            c.parses.push(ParseRecord { revision_id: rid(1), parsed: parsed.clone() });
        })
        .unwrap();
        let loaded = fx.store.load_parse(rid(1), "v1").unwrap().unwrap();
        assert_eq!(loaded, parsed, "bom={with_bom}: every kind, span, field, child and diagnostic survives");
        assert_eq!(loaded.diagnostics().len(), 1);
    }
}

#[test]
fn a_reloaded_parse_is_revalidated_against_the_bytes() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    // Tamper with the stored tree: the paragraph now claims one byte too many.
    fx.sql()
        .execute("UPDATE parsed_block SET raw_end = raw_end + 1 WHERE block_type = 'paragraph'", [])
        .unwrap();
    assert!(fx.store.load_parse(rid(1), "v1").is_err(), "a tree that no longer matches the bytes must not load");
}

// ---- verify ---------------------------------------------------------------------------

#[test]
fn verify_finds_missing_and_corrupt_blobs_and_broken_rows() {
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    add_doc(&mut fx, 2, 2, "b.md", B);
    add_doc(&mut fx, 3, 3, "c.md", b"story C");
    assert!(fx.store.verify().unwrap().is_empty());

    // Remove one blob, corrupt another.
    let hash_of = |n: u128| -> String {
        fx.sql()
            .query_row("SELECT hex(content_hash) FROM revision WHERE revision_id = ?1", [rid(n).to_string()], |r| r.get::<_, String>(0))
            .unwrap()
            .to_lowercase()
    };
    let blob_path = |hex: &str| fx.data.join(BLOB_DIR).join(&hex[..2]).join(hex);
    fs::remove_file(blob_path(&hash_of(1))).unwrap();
    let corrupt = blob_path(&hash_of(2));
    let mut bytes = fs::read(&corrupt).unwrap();
    bytes[0] ^= 1;
    fs::write(&corrupt, bytes).unwrap();
    // Point a document at a revision that does not exist; drop a parse.
    fx.sql().execute("UPDATE document SET active_revision_id = 'nonexistent' WHERE document_id = ?1", [did(3).to_string()]).unwrap();
    fx.sql().execute("DELETE FROM parsed_block WHERE parse_id IN (SELECT parse_id FROM revision_parse WHERE revision_id = ?1)", [rid(3).to_string()]).unwrap();
    fx.sql().execute("DELETE FROM parse_diagnostic WHERE parse_id IN (SELECT parse_id FROM revision_parse WHERE revision_id = ?1)", [rid(3).to_string()]).unwrap();
    fx.sql().execute("DELETE FROM revision_parse WHERE revision_id = ?1", [rid(3).to_string()]).unwrap();

    let problems = fx.store.verify().unwrap();
    assert!(problems.contains(&IntegrityProblem::BlobMissing(rid(1))), "{problems:?}");
    assert!(problems.contains(&IntegrityProblem::BlobCorrupt(rid(2))), "{problems:?}");
    assert!(problems.contains(&IntegrityProblem::ActiveRevisionInvalid(did(3))), "{problems:?}");
    assert!(problems.contains(&IntegrityProblem::DecodedRevisionWithoutParse(rid(3))), "{problems:?}");
}

// ---- more consistency rules ------------------------------------------------------------

#[test]
fn a_tombstoned_document_cannot_be_changed_automatically() {
    // DEC-001 is enforced below the identity step too: a tombstone is terminal.
    let mut fx = Fx::new();
    add_doc(&mut fx, 1, 1, "a.md", A);
    fx.commit(|c| c.tombstones.push(TombstoneRecord { document_id: did(1) })).unwrap();

    let not_live = |r: Result<i64, StoreError>| matches!(r, Err(StoreError::NotLive(d)) if d == did(1));
    assert!(not_live(fx.commit(|c| c.tombstones.push(TombstoneRecord { document_id: did(1) }))));
    assert!(not_live(fx.commit(|c| c.renames.push(RenameRecord { document_id: did(1), new_path: vp("b.md") }))));
    assert!(not_live(fx.commit(|c| {
        c.new_revisions.push(revision(1, 2, B));
        c.parses.push(parse_of(2, B));
    })));
    assert!(not_live(fx.commit(|c| c.reactivated.push(Reactivation { document_id: did(1), revision_id: rid(1) }))));
    let d = &fx.store.documents(fx.root).unwrap()[0];
    assert_eq!(d.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(d.revisions.len(), 1);
}

#[test]
fn a_parse_of_other_bytes_is_refused() {
    let mut fx = Fx::new();
    // The parse describes a 7-byte file, the revision holds 3 bytes.
    let err = fx
        .commit(|c| {
            c.created.push(new_doc(1, 1, "a.md", b"abc"));
            c.parses.push(ParseRecord { revision_id: rid(1), parsed: parsed_for(&RawSource::new(A.to_vec()), "v1") });
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidPayload { .. }), "{err:?}");
    assert_eq!(fx.count("document"), 0);
}

// ---- roots ------------------------------------------------------------------------------

#[test]
fn roots_are_listed_and_can_be_relocated() {
    let mut fx = Fx::new();
    let other = SourceRootId::from_uuid(Uuid::from_u128(8));
    fx.store.register_root(other, "/second", 2).unwrap();
    let roots = fx.store.roots().unwrap();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0].source_root_id, fx.root);
    assert_eq!(roots[0].display_path, "/vault");
    assert_eq!(roots[1].display_path, "/second");

    // Moving the folder on disk is a relocation of the same root: identities are root-relative.
    add_doc(&mut fx, 1, 1, "a.md", A);
    fx.store.set_root_path(fx.root, "/new/place").unwrap();
    assert_eq!(fx.store.roots().unwrap()[0].display_path, "/new/place");
    assert_eq!(fx.store.documents(fx.root).unwrap()[0].path, vp("a.md"), "no document changes");

    let stranger = SourceRootId::from_uuid(Uuid::from_u128(999));
    assert!(matches!(fx.store.set_root_path(stranger, "/x"), Err(StoreError::UnknownRoot(r)) if r == stranger));
}

#[test]
fn a_vault_inside_the_data_directory_cannot_be_registered_or_relocated_there() {
    // R2 holds for roots added after the store was opened, too.
    let mut fx = Fx::new();
    let inside = fx.data.join("my-vault");
    fs::create_dir_all(&inside).unwrap();
    let new_root = SourceRootId::from_uuid(Uuid::from_u128(8));
    let err = fx.store.register_root(new_root, inside.to_str().unwrap(), 3).unwrap_err();
    assert!(matches!(err, StoreError::VaultOverlap { .. }), "{err:?}");
    let err = fx.store.set_root_path(fx.root, inside.to_str().unwrap()).unwrap_err();
    assert!(matches!(err, StoreError::VaultOverlap { .. }), "{err:?}");
    // The data directory itself, and a parent of it, are just as wrong.
    assert!(matches!(fx.store.register_root(new_root, fx.data.to_str().unwrap(), 3), Err(StoreError::VaultOverlap { .. })));
    assert!(matches!(fx.store.register_root(new_root, fx.data.parent().unwrap().to_str().unwrap(), 3), Err(StoreError::VaultOverlap { .. })));
    assert_eq!(fx.store.roots().unwrap().len(), 1);
}

#[test]
fn opening_refuses_a_stored_root_that_now_overlaps_the_data_directory() {
    // R2 is re-checked on open for roots already in the database (the data directory may have
    // been moved, or the database edited by hand).
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let vault = dir.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let root = SourceRootId::from_uuid(Uuid::from_u128(7));
    {
        let mut store = Store::open(&data, &[]).unwrap();
        store.register_root(root, vault.to_str().unwrap(), 1).unwrap();
    }
    assert!(Store::open(&data, &[]).is_ok());

    let conn = rusqlite::Connection::open(data.join(DATABASE_FILE)).unwrap();
    conn.execute("UPDATE source_root SET display_path = ?1", [data.to_str().unwrap()]).unwrap();
    drop(conn);
    assert!(matches!(Store::open(&data, &[]), Err(StoreError::VaultOverlap { .. })));
}

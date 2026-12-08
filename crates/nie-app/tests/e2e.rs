//! End to end: a real vault on disk, scanned, identity-matched, parsed, committed, reloaded.
//! These tests exercise the whole chain the browser UI will drive.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::SystemTime;

use nie_app::{App, AppConfig, AppError, AppIds, Clock, IngestReport};
use nie_domain::{
    ContinuityKind, ContinuityRank, DecodedSource, DocumentId, DocumentLifecycle, ParsedDocument,
    RawSource, RevisionId, RevisionStatus, SourceRootId,
};
use nie_ingest::{IdGenerator, ParserConfig, ScanError};
use nie_storage::{StoreError, StoredDocument, BLOB_DIR};
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

// ---- harness --------------------------------------------------------------------------

struct TickClock(AtomicI64);
impl Clock for TickClock {
    fn now_ms(&self) -> i64 {
        self.0.fetch_add(10, Ordering::Relaxed)
    }
}

struct SeqIds {
    next: u128,
}
impl IdGenerator for SeqIds {
    fn document_id(&mut self) -> DocumentId {
        self.next += 1;
        DocumentId::from_uuid(Uuid::from_u128(self.next))
    }
    fn revision_id(&mut self) -> RevisionId {
        self.next += 1;
        RevisionId::from_uuid(Uuid::from_u128(self.next))
    }
}
impl AppIds for SeqIds {
    fn source_root_id(&mut self) -> SourceRootId {
        self.next += 1;
        SourceRootId::from_uuid(Uuid::from_u128(self.next))
    }
    fn as_generator(&mut self) -> &mut dyn IdGenerator {
        self
    }
}

struct Fx {
    _dir: TempDir,
    dir_path: PathBuf,
    vault: PathBuf,
    data: PathBuf,
    config: AppConfig,
    app: App,
    id: SourceRootId,
    generation: u128,
}

fn open_app(config: &AppConfig, generation: u128) -> App {
    App::with_parts(
        config.clone(),
        Box::new(TickClock(AtomicI64::new(1_000 * generation as i64))),
        Box::new(SeqIds { next: generation * 100_000 }),
    )
    .expect("app opens")
}

impl Fx {
    fn new() -> Self {
        Self::with_config(|_| {})
    }

    fn with_config(adjust: impl FnOnce(&mut AppConfig)) -> Self {
        let dir = tempdir().unwrap();
        let dir_path = fs::canonicalize(dir.path()).unwrap();
        let vault = dir_path.join("vault");
        let data = dir_path.join("data");
        fs::create_dir_all(&vault).unwrap();
        let mut config = AppConfig::new(data.clone());
        adjust(&mut config);
        let mut app = open_app(&config, 1);
        let id = app.add_vault(&vault).expect("vault registers");
        Self { _dir: dir, dir_path, vault, data, config, app, id, generation: 1 }
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        let path = self.vault.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn remove(&self, rel: &str) {
        fs::remove_file(self.vault.join(rel)).unwrap();
    }

    fn ingest(&mut self) -> IngestReport {
        self.app.ingest(self.id).expect("ingest succeeds")
    }

    fn docs(&self) -> Vec<StoredDocument> {
        self.app.store().documents(self.id).unwrap()
    }

    fn live(&self, path: &str) -> StoredDocument {
        self.docs()
            .into_iter()
            .find(|d| d.lifecycle == DocumentLifecycle::Live && d.path.as_str() == path)
            .unwrap_or_else(|| panic!("no live document at {path}"))
    }

    /// Close and reopen the application on the same data directory, with a changed config.
    fn reopen(&mut self, adjust: impl FnOnce(&mut AppConfig)) {
        self.generation += 1;
        adjust(&mut self.config);
        let placeholder = App::with_parts(
            AppConfig::new(self.dir_path.join("placeholder")),
            Box::new(TickClock(AtomicI64::new(0))),
            Box::new(SeqIds { next: 0 }),
        )
        .unwrap();
        drop(std::mem::replace(&mut self.app, placeholder));
        self.app = open_app(&self.config, self.generation);
    }
}

fn expected_parse(bytes: &[u8]) -> ParsedDocument {
    let source = DecodedSource::decode(RawSource::new(bytes.to_vec())).unwrap();
    nie_ingest::parse(&source, &ParserConfig::default()).unwrap()
}

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

fn story() -> Vec<u8> {
    let text = "---\naliases: [روزهای زمینی]\n---\n# فصل ۱\n\nعلی به خانه رفت و می\u{200C}رود [[مریم]] را دید #داستانک ^پایان\n";
    [&BOM[..], text.as_bytes()].concat()
}

fn count_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| if e.file_type().unwrap().is_dir() { count_files(&e.path()) } else { 1 })
        .sum()
}

type Snap = (bool, u64, Option<SystemTime>, Vec<u8>);
fn snapshot(root: &Path) -> BTreeMap<String, Snap> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Snap>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let bytes = if meta.is_file() { fs::read(entry.path()).unwrap() } else { Vec::new() };
            out.insert(rel, (meta.is_dir(), meta.len(), meta.modified().ok(), bytes));
            if meta.is_dir() {
                walk(&entry.path(), root, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

// ---- the whole chain ------------------------------------------------------------------

#[test]
fn first_ingest_stores_documents_blocks_and_bytes() {
    let mut fx = Fx::new();
    let crlf = b"line one\r\nline two [[x]]\r\n".to_vec();
    fx.write("stories/روزهای زمینی/۱.md", &story());
    fx.write("crlf.md", &crlf);
    fx.write("notes/readme.txt", b"not scanned");
    fx.write(".obsidian/workspace.md", b"ignored directory");

    let report = fx.ingest();
    assert_eq!((report.created, report.files_seen), (2, 2));
    assert_eq!(
        (report.new_revisions, report.renames, report.tombstones, report.hypotheses),
        (0, 0, 0, 0)
    );
    assert!(report.issues.is_empty(), "{:?}", report.issues);

    let docs = fx.docs();
    assert_eq!(docs.iter().map(|d| d.path.as_str()).collect::<Vec<_>>(), vec!["crlf.md", "stories/روزهای زمینی/۱.md"]);
    for (doc, bytes) in docs.iter().zip([&crlf, &story()]) {
        let revision = &doc.revisions[0];
        assert_eq!(revision.status, RevisionStatus::Decoded);
        assert_eq!(fx.app.store().raw_bytes(revision.revision_id).unwrap().bytes(), bytes.as_slice());
        // The stored parse is exactly what the parser produces for these bytes.
        let stored = fx.app.store().load_parse(revision.revision_id, "m0.0").unwrap().unwrap();
        assert_eq!(stored, expected_parse(bytes));
    }
    assert!(fx.app.store().verify().unwrap().is_empty());
}

#[test]
fn reconstruct_after_the_vault_is_deleted() {
    let mut fx = Fx::new();
    fx.write("a.md", &story());
    fx.write("b.md", b"a\rb\r");
    fx.ingest();
    let before: Vec<(RevisionId, Vec<u8>)> = fx
        .docs()
        .iter()
        .map(|d| (d.active_revision, fx.app.store().raw_bytes(d.active_revision).unwrap().bytes().to_vec()))
        .collect();

    fs::remove_dir_all(&fx.vault).unwrap();
    fx.reopen(|_| {});
    for (revision, bytes) in before {
        assert_eq!(fx.app.store().raw_bytes(revision).unwrap().bytes(), bytes.as_slice());
        assert!(fx.app.store().load_parse(revision, "m0.0").unwrap().is_some());
    }
}

#[test]
fn a_second_ingest_of_an_unchanged_vault_changes_nothing() {
    let mut fx = Fx::new();
    fx.write("a.md", b"alpha");
    fx.write("sub/b.md", b"beta");
    fx.ingest();
    let ids_before: Vec<_> = fx.docs().iter().map(|d| (d.document_id, d.active_revision)).collect();
    let again = fx.ingest();
    assert_eq!(
        (again.created, again.new_revisions, again.reactivated_revisions, again.renames, again.tombstones, again.hypotheses),
        (0, 0, 0, 0, 0, 0)
    );
    assert_eq!(again.files_seen, 2);
    let ids_after: Vec<_> = fx.docs().iter().map(|d| (d.document_id, d.active_revision)).collect();
    assert_eq!(ids_before, ids_after);
    for doc in fx.docs() {
        assert_eq!(doc.revisions.len(), 1);
        assert_eq!(fx.app.store().observations(doc.document_id).unwrap().len(), 2, "observed once per scan");
    }
    assert!(fx.app.store().verify().unwrap().is_empty());
}

#[test]
fn edit_revert_rename_delete_and_return_across_scans() {
    let mut fx = Fx::new();
    fx.write("a.md", b"version one");
    fx.write("b.md", b"story B");
    fx.ingest();
    let a = fx.live("a.md");
    let b = fx.live("b.md");

    // Edit: a new revision of the same document.
    fx.write("a.md", b"version two");
    let r = fx.ingest();
    assert_eq!((r.new_revisions, r.created), (1, 0));
    assert_eq!(fx.live("a.md").document_id, a.document_id);
    assert_eq!(fx.live("a.md").revisions.len(), 2);

    // Revert: the first revision is active again and no new revision is created (I4).
    fx.write("a.md", b"version one");
    let r = fx.ingest();
    assert_eq!((r.reactivated_revisions, r.new_revisions), (1, 0));
    assert_eq!(fx.live("a.md").active_revision, a.active_revision);
    assert_eq!(fx.live("a.md").revisions.len(), 2);

    // Rename: the same document at a new path.
    fs::rename(fx.vault.join("b.md"), fx.vault.join("c.md")).unwrap();
    let r = fx.ingest();
    assert_eq!((r.renames, r.created, r.tombstones), (1, 0, 0));
    assert_eq!(fx.live("c.md").document_id, b.document_id);

    // Delete: a tombstone that keeps everything.
    fx.remove("c.md");
    let r = fx.ingest();
    assert_eq!(r.tombstones, 1);
    let tomb = fx.docs().into_iter().find(|d| d.document_id == b.document_id).unwrap();
    assert_eq!(tomb.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(fx.app.store().raw_bytes(tomb.active_revision).unwrap().bytes(), b"story B");

    // The same bytes return at the same path: a NEW document and a revival hypothesis, never
    // a revived identity (DEC-001).
    fx.write("c.md", b"story B");
    let r = fx.ingest();
    assert_eq!((r.created, r.hypotheses), (1, 1));
    assert_ne!(fx.live("c.md").document_id, b.document_id);
    let still = fx.docs().into_iter().find(|d| d.document_id == b.document_id).unwrap();
    assert_eq!(still.lifecycle, DocumentLifecycle::Tombstoned);
    let hypotheses = fx.app.store().hypotheses().unwrap();
    assert_eq!(hypotheses.len(), 1);
    let h = &hypotheses[0].hypothesis;
    assert_eq!((h.from(), h.to()), (b.document_id, fx.live("c.md").document_id));
    assert_eq!((h.kind(), h.rank()), (ContinuityKind::Revival, ContinuityRank::High));
    assert!(fx.app.store().verify().unwrap().is_empty());
}

// ---- DEC-008 end to end ---------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_symlink_replacing_a_directory_does_not_tombstone_its_documents() {
    let mut fx = Fx::new();
    fx.write("stories/old/a.md", b"alpha");
    fx.write("stories/old/b.md", b"beta");
    fx.write("stories/keep.md", b"keep");
    fx.ingest();

    let elsewhere = tempdir().unwrap();
    fs::write(elsewhere.path().join("a.md"), b"somewhere else").unwrap();
    fs::remove_dir_all(fx.vault.join("stories/old")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), fx.vault.join("stories/old")).unwrap();

    let r = fx.ingest();
    assert_eq!(r.tombstones, 0, "documents behind a symlink are unobserved, not absent");
    assert_eq!(r.unobserved_scopes, 1);
    assert!(r.issues.iter().any(|i| i.contains("symlink")), "{:?}", r.issues);
    assert_eq!(fx.live("stories/old/a.md").revisions.len(), 1);
    assert_eq!(fx.live("stories/old/b.md").revisions.len(), 1);
}

#[test]
fn changing_the_ignore_list_does_not_tombstone_documents() {
    let mut fx = Fx::new();
    fx.write("keep/a.md", b"alpha");
    fx.write("other/b.md", b"beta");
    fx.ingest();

    fx.reopen(|c| c.scan.ignore.push("keep".into()));
    let r = fx.ingest();
    assert_eq!(r.tombstones, 0, "a configuration exclusion is not an observed absence");
    assert_eq!(fx.live("keep/a.md").revisions.len(), 1);
    // The exclusion really applied: the excluded file was not observed again, the other was.
    assert_eq!(r.files_seen, 1);
    assert_eq!(fx.app.store().observations(fx.live("keep/a.md").document_id).unwrap().len(), 1);
    assert_eq!(fx.app.store().observations(fx.live("other/b.md").document_id).unwrap().len(), 2);
    // Genuinely deleted files outside the exclusion are still tombstoned.
    fx.remove("other/b.md");
    assert_eq!(fx.ingest().tombstones, 1);
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_does_not_tombstone_its_documents() {
    use std::os::unix::fs::PermissionsExt;
    let mut fx = Fx::new();
    fx.write("locked/a.md", b"alpha");
    fx.write("open.md", b"open");
    fx.ingest();
    let locked = fx.vault.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&locked).is_ok() {
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if std::env::var("NIE_SKIP_PERMISSION_TESTS").as_deref() == Ok("1") {
            eprintln!("SKIPPED: permissions are not enforced here (running as root?)");
            return;
        }
        panic!("file permissions are not enforced here (running as root?); run as a regular user or set NIE_SKIP_PERMISSION_TESTS=1");
    }
    let r = fx.app.ingest(fx.id);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let r = r.unwrap();
    assert_eq!(r.tombstones, 0);
    assert_eq!(r.unobserved_scopes, 1);
    assert_eq!(fx.live("locked/a.md").revisions.len(), 1);
}

// ---- unusual files --------------------------------------------------------------------

#[test]
fn an_oversized_file_keeps_its_identity_and_stores_only_its_hash() {
    let mut fx = Fx::with_config(|c| c.scan.max_file_size = 20);
    fx.write("big.md", &[b'a'; 100]);
    let r = fx.ingest();
    assert_eq!((r.created, r.oversized_revisions), (1, 1));
    assert!(r.issues.iter().any(|i| i.contains("big.md")), "{:?}", r.issues);
    let doc = fx.live("big.md");
    assert_eq!(doc.revisions[0].status, RevisionStatus::TooLarge);
    assert_eq!(doc.revisions[0].byte_length, 100);
    assert!(matches!(
        fx.app.store().raw_bytes(doc.active_revision),
        Err(StoreError::NoBytes(_))
    ));
    assert_eq!(count_files(&fx.data.join(BLOB_DIR)), 0);

    // Unchanged: nothing happens and it is not tombstoned. Changed: a new oversized revision.
    let r = fx.ingest();
    assert_eq!((r.created, r.new_revisions, r.tombstones), (0, 0, 0));
    fx.write("big.md", &[b'b'; 100]);
    let r = fx.ingest();
    assert_eq!((r.new_revisions, r.oversized_revisions), (1, 1));
    assert_eq!(fx.live("big.md").document_id, doc.document_id);
}

#[test]
fn undecodable_files_are_stored_but_not_parsed() {
    let mut fx = Fx::new();
    let invalid = b"ab\xFFcd".to_vec();
    let utf16 = vec![0xFF, 0xFE, b'a', 0, b'b', 0];
    let nul = b"ab\0cd".to_vec();
    fx.write("invalid.md", &invalid);
    fx.write("utf16.md", &utf16);
    fx.write("nul.md", &nul);
    let r = fx.ingest();
    assert_eq!((r.created, r.unparsed_revisions), (3, 3));
    for (path, bytes, status) in [
        ("invalid.md", &invalid, RevisionStatus::Undecodable),
        ("utf16.md", &utf16, RevisionStatus::Undecodable),
        ("nul.md", &nul, RevisionStatus::BinarySuspect),
    ] {
        let doc = fx.live(path);
        assert_eq!(doc.revisions[0].status, status, "{path}");
        assert_eq!(fx.app.store().raw_bytes(doc.active_revision).unwrap().bytes(), bytes.as_slice(), "{path}");
        assert_eq!(fx.app.store().load_parse(doc.active_revision, "m0.0").unwrap(), None, "{path}");
    }
    assert!(fx.app.store().verify().unwrap().is_empty());
}

#[test]
fn spellings_that_differ_only_in_yeh_and_kaf_are_different_documents() {
    // No path is ever normalized: the filesystem decides what is the same.
    let mut fx = Fx::new();
    fx.write("كتاب.md", b"arabic yeh kaf");
    fx.write("کتاب.md", b"persian yeh kaf");
    fx.write("می\u{200C}رود.md", b"with zwnj");
    fx.write("میرود.md", b"without zwnj");
    assert_eq!(fx.ingest().created, 4);
    assert_eq!(fx.docs().len(), 4);
}

#[test]
fn identical_files_are_two_documents_sharing_one_blob() {
    let mut fx = Fx::new();
    fx.write("one.md", b"same bytes");
    fx.write("two.md", b"same bytes");
    let r = fx.ingest();
    assert_eq!((r.created, r.renames), (2, 0));
    assert_eq!(fx.docs().len(), 2);
    assert_eq!(count_files(&fx.data.join(BLOB_DIR)), 1, "content addressing stores the bytes once");
}

// ---- guarantees -----------------------------------------------------------------------

#[test]
fn ingest_never_touches_the_vault() {
    let mut fx = Fx::new();
    fx.write("a.md", &story());
    fx.write("sub/b.md", b"beta");
    fx.write(".obsidian/x.md", b"config");
    let before = snapshot(&fx.vault);
    fx.ingest();
    fx.write("sub/b.md", b"beta changed"); // the user's own edit, between ingests
    let after_edit = snapshot(&fx.vault);
    fx.ingest();
    fx.remove("a.md");
    let after_delete = snapshot(&fx.vault);
    fx.ingest();
    // Everything the user did is preserved exactly; nothing else appeared, vanished or changed.
    assert_eq!(snapshot(&fx.vault), after_delete);
    assert!(before.keys().all(|k| after_edit.contains_key(k)));
    assert_eq!(after_edit.len(), before.len());
    assert!(!fx.vault.join("nie.sqlite").exists());
}

#[test]
fn the_vault_can_move_without_losing_identity() {
    let mut fx = Fx::new();
    fx.write("a.md", b"alpha");
    fx.write("deep/b.md", b"beta");
    fx.ingest();
    let before: Vec<_> = fx.docs().iter().map(|d| (d.document_id, d.active_revision, d.path.clone())).collect();

    let moved = fx.dir_path.join("moved-vault");
    fs::rename(&fx.vault, &moved).unwrap();
    // Until NIE is told, the folder is simply missing.
    assert!(matches!(fx.app.ingest(fx.id), Err(AppError::Scan(ScanError::RootMissing(_)))));
    assert_eq!(fx.docs().len(), 2, "a failed scan changes nothing");

    fx.app.relocate_vault(fx.id, &moved).unwrap();
    let r = fx.app.ingest(fx.id).unwrap();
    assert_eq!((r.created, r.tombstones, r.renames, r.new_revisions), (0, 0, 0, 0));
    let after: Vec<_> = fx.docs().iter().map(|d| (d.document_id, d.active_revision, d.path.clone())).collect();
    assert_eq!(before, after, "moving the folder changes no identity");
}

#[test]
fn vault_registration_is_checked() {
    let mut fx = Fx::new();
    // Twice.
    assert!(matches!(fx.app.add_vault(&fx.vault), Err(AppError::VaultAlreadyRegistered(id)) if id == fx.id));
    // Not a directory, and not there.
    fx.write("file.md", b"x");
    assert!(matches!(fx.app.add_vault(&fx.vault.join("file.md")), Err(AppError::NotADirectory(_))));
    assert!(matches!(fx.app.add_vault(&fx.dir_path.join("missing")), Err(AppError::NotADirectory(_) | AppError::Io { .. })));
    // The data directory inside a vault, and a vault inside the data directory (R2).
    let inside_data = fx.data.join("vault-in-data");
    fs::create_dir_all(&inside_data).unwrap();
    assert!(matches!(fx.app.add_vault(&inside_data), Err(AppError::Store(StoreError::VaultOverlap { .. }))));
    assert!(matches!(fx.app.add_vault(&fx.dir_path), Err(AppError::Store(StoreError::VaultOverlap { .. }))));
    assert!(matches!(fx.app.ingest(SourceRootId::from_uuid(Uuid::from_u128(424_242))), Err(AppError::UnknownVault(_))));
    assert_eq!(fx.app.vaults().unwrap().len(), 1);
}

#[test]
fn identities_and_history_survive_reopening() {
    let mut fx = Fx::new();
    fx.write("a.md", b"alpha");
    fx.ingest();
    let before = fx.docs();
    fx.reopen(|_| {});
    assert_eq!(fx.docs(), before);
    fx.write("a.md", b"alpha two");
    let r = fx.ingest();
    assert_eq!((r.new_revisions, r.created), (1, 0));
    assert_eq!(fx.live("a.md").document_id, before[0].document_id);
    assert_eq!(fx.live("a.md").revisions.len(), 2);
}

#[test]
fn every_ingest_is_one_scan_run_with_its_own_observations() {
    let mut fx = Fx::new();
    fx.write("a.md", b"alpha");
    let first = fx.ingest().scan_id;
    let second = fx.ingest().scan_id;
    let third = fx.ingest().scan_id;
    assert!(first < second && second < third);
    let observations = fx.app.store().observations(fx.live("a.md").document_id).unwrap();
    assert_eq!(observations.iter().map(|o| o.scan_id).collect::<Vec<_>>(), vec![first, second, third]);
}

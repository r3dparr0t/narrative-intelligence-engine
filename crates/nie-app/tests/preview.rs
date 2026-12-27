//! Scan preview (DEC-026): the same scan and identity matching as
//! ingest, classified for the author, writing nothing.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use nie_app::{
    App, AppConfig, AppError, AppIds, Clock, PreviewKind, ScanPreview, PREVIEW_ITEM_CAP,
};
use nie_domain::{DocumentId, RevisionId, SourceRootId};
use nie_ingest::{IdGenerator, ScanError};
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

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
    vault: PathBuf,
    data: PathBuf,
    app: App,
    id: SourceRootId,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let vault = root.join("vault");
        let data = root.join("data");
        fs::create_dir_all(&vault).unwrap();
        let mut app = App::with_parts(
            AppConfig::new(data.clone()),
            Box::new(TickClock(AtomicI64::new(1_000))),
            Box::new(SeqIds { next: 0 }),
        )
        .expect("app opens");
        let id = app.add_vault(&vault).expect("vault registers");
        Self {
            _dir: dir,
            vault,
            data,
            app,
            id,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.vault.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn ingest(&mut self) {
        self.app.ingest(self.id).expect("ingest succeeds");
    }

    fn preview(&mut self) -> ScanPreview {
        self.app.preview_scan(self.id).expect("preview succeeds")
    }
}

fn kinds(preview: &ScanPreview) -> BTreeMap<&str, PreviewKind> {
    preview
        .items
        .iter()
        .map(|item| (item.path.as_str(), item.kind))
        .collect()
}

/// Every file under `root`, name to bytes: the store exactly as it is.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), root, out);
            } else {
                out.insert(rel, fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn preview_classifies_new_changed_moved_unchanged_and_absent() {
    let mut fx = Fx::new();
    fx.write("ثابت.md", "# ثابت\n\nهمان متن.\n");
    fx.write("تغییر.md", "# تغییر\n\nمتن نخست.\n");
    fx.write("قدیمی/جابه‌جا.md", "# جابه‌جا\n\nمتن جابه‌جا.\n");
    fx.write("حذف.md", "# حذف\n\nمتن حذف.\n");
    fx.write("بازگشت.md", "# بازگشت\n\nنسخهٔ یک.\n");
    fx.ingest();
    // A second revision, so returning to the first is a reactivation.
    fx.write("بازگشت.md", "# بازگشت\n\nنسخهٔ دو، بلندتر.\n");
    fx.ingest();

    fx.write("تازه.md", "# تازه\n\nمتن تازه.\n");
    fx.write("تغییر.md", "# تغییر\n\nمتن دوم، با افزوده.\n");
    fs::create_dir_all(fx.vault.join("نو")).unwrap();
    fs::rename(
        fx.vault.join("قدیمی/جابه‌جا.md"),
        fx.vault.join("نو/جابه‌جا.md"),
    )
    .unwrap();
    fs::remove_file(fx.vault.join("حذف.md")).unwrap();
    fx.write("بازگشت.md", "# بازگشت\n\nنسخهٔ یک.\n");

    let preview = fx.preview();
    assert_eq!(preview.files_seen, 5);
    assert_eq!(
        (
            preview.created,
            preview.changed,
            preview.reactivated,
            preview.moved,
            preview.unchanged,
            preview.absent,
            preview.unreadable,
        ),
        (1, 1, 1, 1, 1, 1, 0)
    );
    let by_path = kinds(&preview);
    assert_eq!(by_path["تازه.md"], PreviewKind::New);
    assert_eq!(by_path["تغییر.md"], PreviewKind::Changed);
    assert_eq!(by_path["بازگشت.md"], PreviewKind::Reactivated);
    assert_eq!(by_path["نو/جابه‌جا.md"], PreviewKind::Moved);
    assert_eq!(by_path["ثابت.md"], PreviewKind::Unchanged);
    assert_eq!(by_path["حذف.md"], PreviewKind::Absent);

    let moved = preview
        .items
        .iter()
        .find(|item| item.kind == PreviewKind::Moved)
        .unwrap();
    assert_eq!(moved.old_path.as_deref(), Some("قدیمی/جابه‌جا.md"));
    let changed = preview
        .items
        .iter()
        .find(|item| item.kind == PreviewKind::Changed)
        .unwrap();
    assert!(changed.size_bytes > changed.previous_size_bytes.unwrap());
    assert_eq!(preview.truncated, 0);
    assert!(preview.issues.is_empty(), "{:?}", preview.issues);
}

#[test]
fn preview_writes_nothing_and_ingest_then_matches_it() {
    let mut fx = Fx::new();
    fx.write("الف.md", "# الف\n\nمتن الف.\n");
    fx.write("ب.md", "# ب\n\nمتن ب.\n");
    fx.write("پ.md", "# پ\n\nمتن پ.\n");
    fx.ingest();

    fx.write("ت.md", "# ت\n\nمتن ت.\n");
    fx.write("الف.md", "# الف\n\nمتن الف، ویراسته.\n");
    fs::rename(fx.vault.join("ب.md"), fx.vault.join("ب-نو.md")).unwrap();
    fs::remove_file(fx.vault.join("پ.md")).unwrap();

    let before = snapshot(&fx.data);
    let documents_before = fx.app.store().documents(fx.id).unwrap();
    let hypotheses_before = fx.app.store().hypotheses().unwrap().len();

    let preview = fx.preview();

    // Nothing was written: not a scan row, not a candidate, not a byte.
    assert_eq!(snapshot(&fx.data), before);
    assert_eq!(fx.app.store().documents(fx.id).unwrap(), documents_before);
    assert_eq!(
        fx.app.store().hypotheses().unwrap().len(),
        hypotheses_before
    );

    // The ingest that follows does exactly what the preview said.
    let report = fx.app.ingest(fx.id).expect("ingest succeeds");
    assert_eq!(report.files_seen, preview.files_seen);
    assert_eq!(report.created, preview.created);
    assert_eq!(report.new_revisions, preview.changed);
    assert_eq!(report.reactivated_revisions, preview.reactivated);
    assert_eq!(report.renames, preview.moved);
    assert_eq!(report.tombstones, preview.absent);
    assert_eq!(report.unobserved_scopes, preview.unreadable);
    assert_eq!(report.hypotheses, preview.hypotheses);
    assert_eq!(report.issues, preview.issues);
}

#[cfg(unix)]
#[test]
fn an_unreadable_path_is_shown_unreadable_never_absent() {
    let mut fx = Fx::new();
    fx.write("خوانا.md", "# خوانا\n\nمتن.\n");
    fx.write("پوشه/نهفته.md", "# نهفته\n\nمتن.\n");
    fx.ingest();

    // A symlink where the folder was: the scan cannot observe beneath
    // it (DEC-008), so the document there is unknown, not deleted.
    fs::remove_dir_all(fx.vault.join("پوشه")).unwrap();
    std::os::unix::fs::symlink(&fx.vault, fx.vault.join("پوشه")).unwrap();

    let preview = fx.preview();
    assert_eq!(preview.absent, 0);
    assert_eq!(preview.unreadable, 1);
    let item = preview
        .items
        .iter()
        .find(|item| item.kind == PreviewKind::Unreadable)
        .expect("the unobserved scope is listed");
    assert_eq!(item.path, "پوشه");
    assert!(
        !preview
            .items
            .iter()
            .any(|item| item.path == "پوشه/نهفته.md"),
        "the hidden document is not classified at all"
    );
    assert!(!preview.issues.is_empty());

    // And the ingest agrees: no tombstone for the hidden document.
    let report = fx.app.ingest(fx.id).expect("ingest succeeds");
    assert_eq!(report.tombstones, 0);
    assert_eq!(report.unobserved_scopes, 1);
}

#[test]
fn preview_of_a_moved_vault_folder_is_the_scan_error() {
    let mut fx = Fx::new();
    fx.write("الف.md", "# الف\n\nمتن.\n");
    fx.ingest();
    let gone = fx.vault.with_file_name("vault-gone");
    fs::rename(&fx.vault, &gone).unwrap();

    let error = fx.app.preview_scan(fx.id).unwrap_err();
    assert!(
        matches!(error, AppError::Scan(ScanError::RootMissing(_))),
        "{error}"
    );
}

#[test]
fn preview_items_are_capped_and_truncation_is_reported() {
    let mut fx = Fx::new();
    for n in 0..(PREVIEW_ITEM_CAP + 5) {
        fx.write(&format!("یادداشت-{n:04}.md"), "# یادداشت\n\nمتن.\n");
    }
    let preview = fx.preview();
    assert_eq!(preview.created, PREVIEW_ITEM_CAP + 5);
    assert_eq!(preview.items.len(), PREVIEW_ITEM_CAP);
    assert_eq!(preview.truncated, 5);
}

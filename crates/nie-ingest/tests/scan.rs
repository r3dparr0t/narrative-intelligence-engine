//! Scanner contract tests: R1 (read-only), R4 (canonical root, relative identity), D7
//! (oversized files), P2 (determinism), plus per-file failure handling.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nie_domain::{ContentHash, ContentHasher, SourceRootId, VaultPath};
use nie_ingest::{scan, FileContent, ScanConfig, ScanError, ScanIssue, ScanResult};
use tempfile::tempdir;
use uuid::Uuid;

fn config(root: &Path) -> ScanConfig {
    ScanConfig::new(root.to_path_buf(), SourceRootId::from_uuid(Uuid::nil()))
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn paths(result: &ScanResult) -> Vec<&str> {
    result.entries.iter().map(|e| e.path.as_str()).collect()
}

fn vp(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

/// `(is_dir, len, mtime, bytes)` of one filesystem entry.
type Snap = (bool, u64, Option<SystemTime>, Vec<u8>);

/// Everything under `root`, keyed by relative path.
fn snapshot(root: &Path) -> BTreeMap<String, Snap> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Snap>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let meta = fs::symlink_metadata(entry.path()).unwrap();
            let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let is_dir = meta.is_dir();
            let bytes = if meta.is_file() { fs::read(entry.path()).unwrap() } else { Vec::new() };
            out.insert(rel, (is_dir, meta.len(), meta.modified().ok(), bytes));
            if is_dir {
                walk(&entry.path(), root, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

// ---- basics ---------------------------------------------------------------------------

#[test]
fn empty_vault_has_no_entries_and_no_issues() {
    let dir = tempdir().unwrap();
    let result = scan(&config(dir.path())).unwrap();
    assert!(result.entries.is_empty());
    assert!(result.issues.is_empty());
}

#[test]
fn entries_are_sorted_relative_utf8_paths() {
    let dir = tempdir().unwrap();
    for rel in ["b.md", "a/z.md", "a/y.md", "داستانک‌ها/روزهای زمینی/۱.md", "a/b/c/deep.md"] {
        write(dir.path(), rel, b"x");
    }
    let result = scan(&config(dir.path())).unwrap();
    let mut expected = vec![
        "a/b/c/deep.md",
        "a/y.md",
        "a/z.md",
        "b.md",
        "داستانک‌ها/روزهای زمینی/۱.md",
    ];
    expected.sort_unstable();
    assert_eq!(paths(&result), expected);
}

#[test]
fn only_configured_extensions_are_scanned_case_insensitively() {
    let dir = tempdir().unwrap();
    for rel in ["a.md", "b.MD", "c.Md", "d.txt", "noext", "e.md.bak", "f.mdx", ".md"] {
        write(dir.path(), rel, b"x");
    }
    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(paths(&result), vec!["a.md", "b.MD", "c.Md"]);

    let mut with_txt = config(dir.path());
    with_txt.include_extensions = vec![".TXT".into(), "md".into()];
    let result = scan(&with_txt).unwrap();
    assert_eq!(paths(&result), vec!["a.md", "b.MD", "c.Md", "d.txt"]);
}

#[test]
fn ignored_directories_are_skipped_at_any_depth() {
    let dir = tempdir().unwrap();
    for rel in [
        "keep.md",
        ".obsidian/workspace.md",
        ".git/notes.md",
        ".trash/old.md",
        "sub/.git/inner.md",
        "sub/keep2.md",
        "custom/skip.md",
    ] {
        write(dir.path(), rel, b"x");
    }
    let mut cfg = config(dir.path());
    cfg.ignore.push("custom".into());
    let result = scan(&cfg).unwrap();
    assert_eq!(paths(&result), vec!["keep.md", "sub/keep2.md"]);
    assert!(result.issues.is_empty(), "ignoring is silent by design");
}

// ---- bytes, hash, time ----------------------------------------------------------------

#[test]
fn entries_keep_the_exact_bytes_and_their_hash() {
    let dir = tempdir().unwrap();
    let samples: [(&str, Vec<u8>); 5] = [
        ("bom.md", [&[0xEF, 0xBB, 0xBF][..], "علی".as_bytes()].concat()),
        ("crlf.md", b"a\r\nb\r\n".to_vec()),
        ("invalid.md", b"ab\xFFcd".to_vec()),
        ("nul.md", b"ab\0cd".to_vec()),
        ("empty.md", Vec::new()),
    ];
    for (name, bytes) in &samples {
        write(dir.path(), name, bytes);
    }
    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(result.entries.len(), samples.len());
    for (name, bytes) in &samples {
        let entry = result.entries.iter().find(|e| e.path.as_str() == *name).unwrap();
        match &entry.content {
            FileContent::Read(raw) => {
                assert_eq!(raw.bytes(), bytes.as_slice(), "{name}: bytes must be untouched");
                assert_eq!(*raw.content_hash(), ContentHash::of_raw_bytes(bytes));
            }
            other => panic!("{name}: expected Read, got {other:?}"),
        }
        assert_eq!(entry.content.raw_len(), bytes.len() as u64);
    }
}

#[test]
fn modified_at_is_the_file_modification_time() {
    let dir = tempdir().unwrap();
    write(dir.path(), "a.md", b"x");
    let expected = fs::metadata(dir.path().join("a.md")).unwrap().modified().unwrap();
    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(result.entries[0].modified_at, Some(expected));
}

// ---- R1 -------------------------------------------------------------------------------

#[test]
fn scan_leaves_vault_bytes_and_mtimes_unchanged() {
    let dir = tempdir().unwrap();
    for rel in ["a.md", "sub/b.md", ".obsidian/x.md", "sub/skip.txt"] {
        write(dir.path(), rel, rel.as_bytes());
    }
    let before = snapshot(dir.path());
    scan(&config(dir.path())).unwrap();
    scan(&config(dir.path())).unwrap();
    assert_eq!(snapshot(dir.path()), before, "files, directories, mtimes and bytes are unchanged");
}

// ---- R4 -------------------------------------------------------------------------------

#[test]
fn root_is_canonicalized_once_and_identity_is_root_relative() {
    let dir = tempdir().unwrap();
    write(dir.path(), "sub/a.md", b"x");
    let direct = scan(&config(dir.path())).unwrap();
    assert_eq!(direct.root, fs::canonicalize(dir.path()).unwrap());

    // The same folder reached through a `..` detour yields the same relative identities.
    let detour: PathBuf = dir.path().join("sub").join("..");
    let via_detour = scan(&config(&detour)).unwrap();
    assert_eq!(via_detour.root, direct.root);
    assert_eq!(paths(&via_detour), paths(&direct));
}

#[cfg(unix)]
#[test]
fn a_symlinked_root_gives_the_same_relative_paths() {
    let dir = tempdir().unwrap();
    write(dir.path(), "real/a.md", b"x");
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
    let real = scan(&config(&dir.path().join("real"))).unwrap();
    let link = scan(&config(&dir.path().join("link"))).unwrap();
    assert_eq!(link.root, real.root);
    assert_eq!(paths(&link), paths(&real));
}

#[test]
fn root_errors_are_specific() {
    let dir = tempdir().unwrap();
    let missing = dir.path().join("nope");
    assert!(matches!(scan(&config(&missing)), Err(ScanError::RootMissing(p)) if p == missing));

    write(dir.path(), "file.md", b"x");
    let file = dir.path().join("file.md");
    assert!(matches!(scan(&config(&file)), Err(ScanError::RootNotDirectory(_))));
}

#[test]
fn following_symlinks_is_refused_not_ignored() {
    let dir = tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.follow_symlinks = true;
    assert!(matches!(scan(&cfg), Err(ScanError::FollowSymlinksUnsupported)));
}

// ---- D7 / DEC-005 ---------------------------------------------------------------------

#[test]
fn a_file_exactly_at_the_cap_is_read_and_one_byte_over_is_oversized() {
    let dir = tempdir().unwrap();
    write(dir.path(), "at.md", &[b'a'; 10]);
    write(dir.path(), "over.md", &[b'a'; 11]);
    let mut cfg = config(dir.path());
    cfg.max_file_size = 10;
    let result = scan(&cfg).unwrap();

    let at = &result.entries[0];
    let over = &result.entries[1];
    assert_eq!(at.path, vp("at.md"));
    assert!(matches!(at.content, FileContent::Read(_)));
    assert_eq!(over.path, vp("over.md"));
    match &over.content {
        FileContent::Oversized { content_hash, raw_len } => {
            assert_eq!(*raw_len, 11);
            assert_eq!(*content_hash, ContentHash::of_raw_bytes(&[b'a'; 11]));
        }
        other => panic!("expected Oversized, got {other:?}"),
    }
    assert_eq!(
        result.issues,
        vec![ScanIssue::TooLarge { path: vp("over.md"), size: 11, limit: 10 }]
    );
}

#[test]
fn oversized_files_are_hashed_by_streaming_without_being_kept() {
    let dir = tempdir().unwrap();
    // 3 MiB of non-repeating-ish data against a 1 MiB cap: exercises the streamed remainder.
    let data: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    write(dir.path(), "big.md", &data);
    let mut cfg = config(dir.path());
    cfg.max_file_size = 1024 * 1024;
    let result = scan(&cfg).unwrap();

    let mut hasher = ContentHasher::new();
    hasher.update(&data);
    match &result.entries[0].content {
        FileContent::Oversized { content_hash, raw_len } => {
            assert_eq!(*raw_len, data.len() as u64);
            assert_eq!(*content_hash, hasher.finalize());
        }
        other => panic!("expected Oversized, got {other:?}"),
    }
    assert!(matches!(
        result.issues.as_slice(),
        [ScanIssue::TooLarge { size, limit, .. }] if *size == data.len() as u64 && *limit == 1024 * 1024
    ));
}

// ---- symlinks, odd names --------------------------------------------------------------

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_with_an_issue_never_followed() {
    let dir = tempdir().unwrap();
    write(dir.path(), "real.md", b"x");
    write(dir.path(), "realdir/inner.md", b"x");
    let outside = tempdir().unwrap();
    write(outside.path(), "secret.md", b"outside the vault");

    std::os::unix::fs::symlink(dir.path().join("real.md"), dir.path().join("file-link.md")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("realdir"), dir.path().join("dir-link")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.md"), dir.path().join("escape.md")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("dangling.md")).unwrap();

    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(paths(&result), vec!["real.md", "realdir/inner.md"]);

    let mut skipped: Vec<&str> = result
        .issues
        .iter()
        .map(|i| match i {
            ScanIssue::SymlinkSkipped { path, .. } => path.as_str(),
            other => panic!("unexpected issue {other:?}"),
        })
        .collect();
    skipped.sort_unstable();
    assert_eq!(skipped, vec!["dangling.md", "dir-link", "escape.md", "file-link.md"]);
    let escape = result
        .issues
        .iter()
        .find_map(|i| match i {
            ScanIssue::SymlinkSkipped { path, target } if path.as_str() == "escape.md" => Some(target),
            _ => None,
        })
        .unwrap();
    assert_eq!(escape, &outside.path().join("secret.md"));
}

#[cfg(unix)]
#[test]
fn non_utf8_names_are_reported_not_scanned() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempdir().unwrap();
    write(dir.path(), "good.md", b"x");
    let bad_file = dir.path().join(OsStr::from_bytes(b"bad\xFF.md"));
    let bad_dir = dir.path().join(OsStr::from_bytes(b"dir\xFE"));
    if fs::write(&bad_file, b"x").is_err() || fs::create_dir(&bad_dir).is_err() {
        return; // this filesystem rejects non-UTF-8 names; nothing to test here
    }
    fs::write(bad_dir.join("inside.md"), b"x").unwrap();

    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(paths(&result), vec!["good.md"]);
    let non_utf8 = result
        .issues
        .iter()
        .filter(|i| matches!(i, ScanIssue::NonUtf8Name { .. }))
        .count();
    assert_eq!(non_utf8, 2, "the file and the directory are each reported once");
}

// ---- per-file failures ----------------------------------------------------------------

/// Make `path` unreadable and report whether the OS actually enforces that.
///
/// Permissions are not enforced for root, so under root these tests would pass without
/// testing anything. That is refused: the test fails loudly unless the run opts out with
/// `NIE_SKIP_PERMISSION_TESTS=1`, in which case it prints `SKIPPED` and returns false.
/// CI and normal developer shells run as a regular user, where the tests execute for real.
#[cfg(unix)]
fn permission_denied(path: &Path, directory: bool) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let still_readable = if directory { fs::read_dir(path).is_ok() } else { fs::File::open(path).is_ok() };
    if !still_readable {
        return true;
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    if std::env::var("NIE_SKIP_PERMISSION_TESTS").as_deref() == Ok("1") {
        eprintln!("SKIPPED: permissions are not enforced here (running as root?)");
        return false;
    }
    panic!(
        "file permissions are not enforced in this environment (running as root?), so this test \
         would pass without testing anything. Run it as a regular user, or set \
         NIE_SKIP_PERMISSION_TESTS=1 to skip it explicitly."
    );
}

#[cfg(unix)]
fn restore(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_an_issue_and_the_scan_continues() {
    let dir = tempdir().unwrap();
    write(dir.path(), "ok.md", b"x");
    write(dir.path(), "locked.md", b"x");
    let locked = dir.path().join("locked.md");
    if !permission_denied(&locked, false) {
        return;
    }
    let result = scan(&config(dir.path())).unwrap();
    restore(&locked);
    assert_eq!(paths(&result), vec!["ok.md"]);
    assert!(matches!(
        result.issues.as_slice(),
        [ScanIssue::Unreadable { path, .. }] if path.as_str() == "locked.md"
    ));
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_reported_by_its_own_path() {
    let dir = tempdir().unwrap();
    write(dir.path(), "ok.md", b"x");
    write(dir.path(), "locked/inner.md", b"x");
    let locked = dir.path().join("locked");
    if !permission_denied(&locked, true) {
        return;
    }
    let result = scan(&config(dir.path())).unwrap();
    restore(&locked);
    assert_eq!(paths(&result), vec!["ok.md"]);
    assert!(matches!(
        result.issues.as_slice(),
        [ScanIssue::Unreadable { path, .. }] if path.as_str() == "locked"
    ));
}

// ---- P2 -------------------------------------------------------------------------------

#[test]
fn scanning_the_same_vault_twice_is_identical() {
    let dir = tempdir().unwrap();
    for rel in ["b.md", "a/x.md", "a/y.md", "c/d/e.md", "ی.md", "ك.md"] {
        write(dir.path(), rel, rel.as_bytes());
    }
    let key = |r: &ScanResult| -> Vec<(String, ContentHash, u64)> {
        r.entries
            .iter()
            .map(|e| (e.path.as_str().to_string(), *e.content.content_hash(), e.content.raw_len()))
            .collect()
    };
    let first = scan(&config(dir.path())).unwrap();
    let second = scan(&config(dir.path())).unwrap();
    assert_eq!(key(&first), key(&second));
    assert_eq!(first.issues, second.issues);
}

// ---- coverage (DEC-008) ---------------------------------------------------------------

use nie_ingest::{ScanCoverage, UnobservedReason, UnobservedScope};

fn unobserved(result: &ScanResult) -> Vec<(&str, UnobservedReason)> {
    result.coverage.unobserved().iter().map(|s| (s.path.as_str(), s.reason)).collect()
}

#[cfg(unix)]
#[test]
fn a_symlink_replacing_a_directory_hides_all_of_its_former_descendants() {
    let dir = tempdir().unwrap();
    write(dir.path(), "stories/old/a.md", b"x");
    write(dir.path(), "stories/old/sub/b.md", b"x");
    write(dir.path(), "stories/older/c.md", b"x");
    // "stories/old" is replaced by a symlink to a directory outside the vault.
    let outside = tempdir().unwrap();
    write(outside.path(), "a.md", b"elsewhere");
    fs::remove_dir_all(dir.path().join("stories/old")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("stories/old")).unwrap();

    let result = scan(&config(dir.path())).unwrap();
    assert_eq!(paths(&result), vec!["stories/older/c.md"]);
    assert_eq!(unobserved(&result), vec![("stories/old", UnobservedReason::Symlink)]);

    let cov = &result.coverage;
    // The path and every former descendant are unknown, not absent.
    assert!(!cov.can_conclude_absent(&vp("stories/old")));
    assert!(!cov.can_conclude_absent(&vp("stories/old/a.md")));
    assert!(!cov.can_conclude_absent(&vp("stories/old/sub/b.md")));
    // A sibling whose name merely starts with the same letters is a different path.
    assert!(cov.can_conclude_absent(&vp("stories/older/gone.md")));
    assert!(cov.can_conclude_absent(&vp("stories/other.md")));
    assert!(cov.can_conclude_absent(&vp("elsewhere.md")));
}

#[cfg(unix)]
#[test]
fn a_symlink_standing_in_for_a_file_hides_only_that_path() {
    let dir = tempdir().unwrap();
    write(dir.path(), "real.md", b"x");
    std::os::unix::fs::symlink(dir.path().join("real.md"), dir.path().join("note.md")).unwrap();
    let result = scan(&config(dir.path())).unwrap();
    assert!(!result.coverage.can_conclude_absent(&vp("note.md")));
    assert!(result.coverage.can_conclude_absent(&vp("other.md")));
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_hides_its_descendants_and_an_unreadable_file_only_itself() {
    let dir = tempdir().unwrap();
    write(dir.path(), "ok.md", b"x");
    write(dir.path(), "locked-dir/inner/a.md", b"x");
    write(dir.path(), "locked-file.md", b"x");
    let locked_dir = dir.path().join("locked-dir");
    let locked_file = dir.path().join("locked-file.md");
    if !permission_denied(&locked_dir, true) {
        return;
    }
    if !permission_denied(&locked_file, false) {
        restore(&locked_dir);
        return;
    }
    let result = scan(&config(dir.path())).unwrap();
    restore(&locked_dir);
    restore(&locked_file);

    assert_eq!(paths(&result), vec!["ok.md"]);
    assert_eq!(
        unobserved(&result),
        vec![
            ("locked-dir", UnobservedReason::Unreadable),
            ("locked-file.md", UnobservedReason::Unreadable),
        ]
    );
    let cov = &result.coverage;
    assert!(!cov.can_conclude_absent(&vp("locked-dir/inner/a.md")));
    assert!(!cov.can_conclude_absent(&vp("locked-file.md")));
    assert!(cov.can_conclude_absent(&vp("locked-file2.md")));
    assert!(cov.can_conclude_absent(&vp("ok2.md")));
}

#[test]
fn configuration_excluded_paths_are_not_observed_absent() {
    let dir = tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.ignore.push("custom".into());
    let result = scan(&cfg).unwrap();
    let cov = &result.coverage;

    // Under an ignored directory, at any depth: excluded, not absent.
    assert!(!cov.can_conclude_absent(&vp("custom/x.md")));
    assert!(!cov.can_conclude_absent(&vp("a/custom/deep/x.md")));
    assert!(!cov.can_conclude_absent(&vp(".git/notes.md")));
    assert!(!cov.can_conclude_absent(&vp(".obsidian/workspace.md")));
    // An extension the configuration does not include.
    assert!(!cov.can_conclude_absent(&vp("a/b.txt")));
    assert!(!cov.can_conclude_absent(&vp("noext")));
    // Ordinary missing notes are genuinely absent.
    assert!(cov.can_conclude_absent(&vp("a/b.md")));
    assert!(cov.can_conclude_absent(&vp("a/B.MD")));
    // A directory name that only contains an ignored name is not ignored.
    assert!(cov.can_conclude_absent(&vp("my-custom/x.md")));
    assert!(result.coverage.unobserved().is_empty());
}

#[cfg(unix)]
#[test]
fn names_that_cannot_be_represented_hide_no_recorded_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempdir().unwrap();
    write(dir.path(), "stories/old/a.md", b"x");
    // `stories/old` is renamed to a non-UTF-8 name: the recorded path genuinely no longer exists.
    let moved = dir.path().join("stories").join(OsStr::from_bytes(b"old\xFF"));
    if fs::rename(dir.path().join("stories/old"), &moved).is_err() {
        return; // filesystem rejects non-UTF-8 names
    }
    let result = scan(&config(dir.path())).unwrap();
    assert!(result.entries.is_empty());
    assert!(result.issues.iter().any(|i| matches!(i, ScanIssue::NonUtf8Name { .. })));
    // No scope: a non-UTF-8 name can never equal a recorded VaultPath.
    assert!(result.coverage.unobserved().is_empty());
    assert!(result.coverage.can_conclude_absent(&vp("stories/old/a.md")));
}

#[test]
fn coverage_can_be_stated_directly_without_touching_the_filesystem() {
    // Identity tests (DEC-008) build coverage by hand, independent of OS permissions.
    let coverage = ScanCoverage::new(
        vec![".git".into()],
        vec![".MD".into()],
        vec![
            UnobservedScope { path: vp("z/locked"), reason: UnobservedReason::Unreadable },
            UnobservedScope { path: vp("a/link"), reason: UnobservedReason::Symlink },
            UnobservedScope { path: vp("a/link"), reason: UnobservedReason::Symlink },
        ],
    );
    let listed: Vec<_> = coverage.unobserved().iter().map(|s| s.path.as_str()).collect();
    assert_eq!(listed, vec!["a/link", "z/locked"], "sorted and de-duplicated");
    assert!(!coverage.can_conclude_absent(&vp("a/link/x.md")));
    assert!(!coverage.can_conclude_absent(&vp("z/locked/deep/y.md")));
    assert!(!coverage.can_conclude_absent(&vp("a/other.txt")), "extension not included");
    assert!(coverage.can_conclude_absent(&vp("a/other.md")));
    assert!(coverage.can_conclude_absent(&vp("a/linked/x.md")), "prefix must end at a segment boundary");
}

// ---- cooperative control (DEC-013) -----------------------------------------------------

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use nie_ingest::{scan_with, Control, Flow, NoControl, Phase};

/// Counts checkpoints, records progress, and says Stop at a chosen checkpoint.
struct Probe {
    checkpoints: AtomicUsize,
    stop_at: Option<usize>,
    progress: Mutex<Vec<(Phase, u64, Option<u64>)>>,
}

impl Probe {
    fn new(stop_at: Option<usize>) -> Self {
        Self { checkpoints: AtomicUsize::new(0), stop_at, progress: Mutex::new(Vec::new()) }
    }
}

impl Control for Probe {
    fn checkpoint(&self) -> Flow {
        let n = self.checkpoints.fetch_add(1, Ordering::SeqCst) + 1;
        if self.stop_at == Some(n) { Flow::Stop } else { Flow::Continue }
    }
    fn progress(&self, phase: Phase, done: u64, total: Option<u64>) {
        self.progress.lock().unwrap().push((phase, done, total));
    }
}

fn vault_with_files(count: usize) -> tempfile::TempDir {
    let dir = tempdir().unwrap();
    for i in 0..count {
        write(dir.path(), &format!("d{}/f{i}.md", i % 3), format!("note {i}").as_bytes());
    }
    dir
}

#[test]
fn a_scan_without_control_equals_one_that_never_stops() {
    let dir = vault_with_files(12);
    let plain = scan(&config(dir.path())).unwrap();
    let probe = Probe::new(None);
    let controlled = scan_with(&config(dir.path()), &probe).unwrap();
    assert_eq!(paths(&plain), paths(&controlled));
    assert_eq!(plain.issues, controlled.issues);
    let none = scan_with(&config(dir.path()), &NoControl).unwrap();
    assert_eq!(paths(&plain), paths(&none));
}

#[test]
fn a_stop_at_any_checkpoint_ends_the_scan_without_a_partial_result() {
    let dir = vault_with_files(10);
    let counting = Probe::new(None);
    scan_with(&config(dir.path()), &counting).unwrap();
    let total = counting.checkpoints.load(Ordering::SeqCst);
    assert!(total >= 10, "at least one checkpoint per file, saw {total}");

    for stop_at in 1..=total {
        let probe = Probe::new(Some(stop_at));
        match scan_with(&config(dir.path()), &probe) {
            Err(ScanError::Stopped) => {}
            other => panic!("stop at checkpoint {stop_at} must give Stopped, got {:?}", other.map(|r| r.entries.len())),
        }
        assert_eq!(probe.checkpoints.load(Ordering::SeqCst), stop_at, "work ends at the checkpoint that said Stop");
    }
}

#[test]
fn a_stop_inside_a_huge_file_ends_the_scan_too() {
    let dir = tempdir().unwrap();
    write(dir.path(), "big.md", &vec![b'a'; 3 * 1024 * 1024]);
    let mut cfg = config(dir.path());
    cfg.max_file_size = 1024;
    let counting = Probe::new(None);
    scan_with(&cfg, &counting).unwrap();
    let total = counting.checkpoints.load(Ordering::SeqCst);
    assert!(total > 5, "streaming a large file has its own checkpoints, saw {total}");
    let probe = Probe::new(Some(total - 1));
    assert!(matches!(scan_with(&cfg, &probe), Err(ScanError::Stopped)));
}

#[test]
fn scanning_reports_how_many_files_it_has_found() {
    let dir = vault_with_files(7);
    let probe = Probe::new(None);
    scan_with(&config(dir.path()), &probe).unwrap();
    let seen = probe.progress.lock().unwrap().clone();
    assert!(seen.iter().all(|(phase, _, total)| *phase == Phase::Scanning && total.is_none()));
    let counts: Vec<u64> = seen.iter().map(|(_, done, _)| *done).collect();
    assert_eq!(counts, (1..=7).collect::<Vec<u64>>(), "one report per file, counting up");
}

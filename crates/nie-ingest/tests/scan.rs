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

#[cfg(unix)]
fn permission_denied(path: &Path, directory: bool) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    let still_readable = if directory { fs::read_dir(path).is_ok() } else { fs::File::open(path).is_ok() };
    if still_readable {
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    !still_readable // false when running as root: permissions are not enforced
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

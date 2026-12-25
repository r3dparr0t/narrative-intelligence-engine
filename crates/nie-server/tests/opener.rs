//! Opening the browser: which program is chosen, and that failure never matters.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nie_server::open_browser_in;
use tempfile::tempdir;

/// Put an opener script `name` in `dir` that records its first argument in `record`.
fn opener(dir: &Path, name: &str, record: &Path, executable: bool) {
    let script = format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n", record.display());
    let path = dir.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 })).unwrap();
}

fn wait_for_file(path: &Path) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path) {
            if !text.is_empty() {
                return Some(text);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

const URL: &str = "http://127.0.0.1:7878/?a=1&b=two words";

#[test]
fn termux_open_url_is_preferred_over_xdg_open() {
    let dir = tempdir().unwrap();
    let (termux, xdg) = (dir.path().join("termux.out"), dir.path().join("xdg.out"));
    opener(dir.path(), "termux-open-url", &termux, true);
    opener(dir.path(), "xdg-open", &xdg, true);
    assert!(open_browser_in(URL, &[dir.path().to_path_buf()]));
    assert_eq!(wait_for_file(&termux).as_deref(), Some(URL), "the address arrives as one argument, unmangled");
    std::thread::sleep(Duration::from_millis(100));
    assert!(!xdg.exists(), "only one opener is started");
}

#[test]
fn xdg_open_is_used_when_it_is_all_there_is() {
    let dir = tempdir().unwrap();
    let out = dir.path().join("xdg.out");
    opener(dir.path(), "xdg-open", &out, true);
    assert!(open_browser_in(URL, &[dir.path().to_path_buf()]));
    assert_eq!(wait_for_file(&out).as_deref(), Some(URL));
}

#[test]
fn the_first_directory_that_has_an_opener_wins_and_later_ones_are_searched() {
    let first = tempdir().unwrap();
    let second = tempdir().unwrap();
    let out = second.path().join("xdg.out");
    opener(second.path(), "xdg-open", &out, true);
    assert!(open_browser_in(URL, &[first.path().to_path_buf(), second.path().to_path_buf()]));
    assert_eq!(wait_for_file(&out).as_deref(), Some(URL));
}

#[test]
fn without_an_opener_nothing_happens_and_the_answer_is_false() {
    let empty = tempdir().unwrap();
    assert!(!open_browser_in(URL, &[empty.path().to_path_buf()]));
    assert!(!open_browser_in(URL, &[]));
    // A file that is not executable is not an opener.
    let dir = tempdir().unwrap();
    opener(dir.path(), "xdg-open", &dir.path().join("never.out"), false);
    assert!(!open_browser_in(URL, &[dir.path().to_path_buf()]));
    assert!(!open_browser_in(URL, &[PathBuf::from("/definitely/not/a/directory")]));
}

#[test]
fn an_opener_that_fails_to_start_is_not_an_error() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("xdg-open");
    fs::write(&path, "no shebang, not a program\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    // It may or may not start (the shell can still run it); it must simply not panic.
    let _ = open_browser_in(URL, &[dir.path().to_path_buf()]);
}

#[test]
fn a_file_that_is_not_executable_does_not_hide_a_working_opener() {
    // `termux-open-url` is listed first but cannot run; `xdg-open` further on can.
    let broken = tempdir().unwrap();
    let working = tempdir().unwrap();
    opener(broken.path(), "termux-open-url", &broken.path().join("never.out"), false);
    let out = working.path().join("xdg.out");
    opener(working.path(), "xdg-open", &out, true);
    assert!(open_browser_in(URL, &[broken.path().to_path_buf(), working.path().to_path_buf()]));
    assert_eq!(wait_for_file(&out).as_deref(), Some(URL));
}

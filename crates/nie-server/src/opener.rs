use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The programs that open an address in the user's browser, best first. `termux-open-url` comes
/// first because Termux usually has no `xdg-open`.
const OPENERS: &[&str] = &["termux-open-url", "xdg-open", "open", "wslview"];

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The first opener found in `directories`, as a full path.
fn find_opener(directories: &[PathBuf]) -> Option<PathBuf> {
    OPENERS.iter().find_map(|name| {
        directories
            .iter()
            .map(|dir| dir.join(name))
            .find(|candidate| is_executable(candidate))
    })
}

/// Open `url` in the browser using an opener found in `directories`. Returns whether an opener
/// was started. It never waits for the browser and never fails the caller.
pub fn open_browser_in(url: &str, directories: &[PathBuf]) -> bool {
    let Some(program) = find_opener(directories) else {
        return false;
    };
    match Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            // Reap it in the background so a short-lived opener leaves no zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Open `url` in the user's browser using the programs on `PATH`. When nothing can be started
/// the caller should print the address instead.
pub fn open_browser(url: &str) -> bool {
    let directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    open_browser_in(url, &directories)
}

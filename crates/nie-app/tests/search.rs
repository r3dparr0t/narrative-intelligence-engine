//! Search end to end (DEC-017): ingest a Persian vault, then search it through the
//! workspace — Arabic-script queries, exact fragments, and the cache following ingest.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use nie_app::{AppConfig, Workspace, WorkspaceError};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    base: PathBuf,
    ws: Workspace,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let ws = Workspace::open(AppConfig::new(base.join("data"))).unwrap();
        Self {
            _dir: dir,
            base,
            ws,
        }
    }

    fn vault(&self, files: &[(&str, &str)]) -> PathBuf {
        let path = self.base.join("vault");
        fs::create_dir_all(&path).unwrap();
        for (name, text) in files {
            fs::write(path.join(name), text).unwrap();
        }
        path
    }

    fn ingest(&self) {
        self.ws.start_job().unwrap();
        assert!(
            self.ws.jobs().wait_idle(Duration::from_secs(30)),
            "the ingest job finishes"
        );
    }
}

#[test]
fn search_needs_an_active_vault() {
    let fx = Fx::new();
    assert!(matches!(
        fx.ws.search("کتاب"),
        Err(WorkspaceError::NoActiveVault)
    ));
}

#[test]
fn ingested_persian_vault_is_searchable_with_exact_fragments() {
    let fx = Fx::new();
    let vault = fx.vault(&[
        (
            "داستان.md",
            "# كتاب\nاو ك\u{650}ت\u{640}\u{640}اب را در ۱۲۳ صفحه خواند و می‌رود.\n",
        ),
        ("دیگر.md", "چیزی دربارهٔ میرود و کتاب خوب\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();

    // Arabic-script query, Persian-digit document: both files, exact fragments.
    let results = fx.ws.search("كتاب").unwrap();
    assert_eq!(results.documents_searched, 2);
    assert_eq!(results.hits.len(), 2);
    let story = results
        .hits
        .iter()
        .find(|hit| hit.path == "داستان.md")
        .expect("the story matches");
    let fragments: Vec<&str> = story.matches.iter().map(|m| m.fragment.as_str()).collect();
    assert!(
        fragments.contains(&"كتاب"),
        "heading fragment exact: {fragments:?}"
    );
    assert!(
        fragments.contains(&"ك\u{650}ت\u{640}\u{640}اب"),
        "diacritic/tatweel fragment exact: {fragments:?}"
    );
    assert!(
        story.matches.iter().any(|m| m.in_heading),
        "the heading match is marked"
    );
    assert!(story.heading_boost > 0.0);

    // Digits across scripts, and ZWNJ forms across files.
    assert_eq!(fx.ws.search("123").unwrap().hits.len(), 1);
    let zwnj = fx.ws.search("می رود").unwrap();
    assert_eq!(zwnj.hits.len(), 2, "می‌رود and میرود both match می رود");

    // Empty and unmatched queries are empty answers, not errors.
    assert!(fx.ws.search("").unwrap().hits.is_empty());
    assert!(fx.ws.search("نبود").unwrap().hits.is_empty());
}

#[test]
fn search_follows_the_vault_after_a_new_ingest() {
    let fx = Fx::new();
    let vault = fx.vault(&[("a.md", "یک کتاب\n")]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    assert!(fx.ws.search("دفتر").unwrap().hits.is_empty());

    // The cached index must not hide the new content after the next ingest.
    fs::write(vault.join("a.md"), "یک دفتر\n").unwrap();
    fx.ingest();
    let results = fx.ws.search("دفتر").unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].matches[0].fragment, "دفتر");
    assert!(fx.ws.search("کتاب").unwrap().hits.is_empty());
}

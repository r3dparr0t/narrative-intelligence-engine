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

// ---- story-aware filtering (DEC-021) ------------------------------------------------

use nie_app::{AppError, HumanJudgement, MembershipRole, MembershipTarget, StoreError, StoryId};

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", None).unwrap()
}

fn hit_paths(results: &nie_app::SearchResults) -> Vec<&str> {
    let mut paths: Vec<&str> = results.hits.iter().map(|hit| hit.path.as_str()).collect();
    paths.sort();
    paths
}

/// Three notes all containing کتاب; returns their document ids by path order
/// (a.md, b.md, c.md) after ingest.
fn three_notes(fx: &Fx) -> Vec<nie_app::DocumentId> {
    let vault = fx.vault(&[
        ("a.md", "# کاتب\nکتاب روی میز بود و او خواند.\n"),
        ("b.md", "# قاب\nکتاب دیگری هم اینجاست.\n"),
        ("c.md", "کتاب سوم بی‌ربط است.\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    let results = fx.ws.search("کتاب").unwrap();
    assert_eq!(results.hits.len(), 3);
    ["a.md", "b.md", "c.md"]
        .iter()
        .map(|path| {
            results
                .hits
                .iter()
                .find(|hit| hit.path == *path)
                .unwrap()
                .document_id
        })
        .collect()
}

#[test]
fn story_filter_returns_only_current_members_and_annotates_hits() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();
    let frame = fx.ws.create_story("قاب", None, &judgement()).unwrap();
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    // b.md joins through one of its blocks, as frame.
    let paragraph = fx
        .ws
        .document_blocks(docs[1])
        .unwrap()
        .into_iter()
        .find(|block| block.block_type == "paragraph")
        .expect("a paragraph block");
    fx.ws
        .add_membership(
            frame.id(),
            MembershipTarget::Block(paragraph.block_id),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();

    // Unfiltered: all three, annotated with their current memberships.
    let all = fx.ws.search("کتاب").unwrap();
    assert_eq!(hit_paths(&all), vec!["a.md", "b.md", "c.md"]);
    let a = all.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert_eq!(a.stories.len(), 1);
    assert_eq!(a.stories[0].label, "کاتب");
    assert_eq!(a.stories[0].role, MembershipRole::Primary);
    assert!(!a.stories[0].via_block);
    let b = all.hits.iter().find(|hit| hit.path == "b.md").unwrap();
    assert_eq!(b.stories.len(), 1);
    assert_eq!(b.stories[0].label, "قاب");
    assert_eq!(b.stories[0].role, MembershipRole::Frame);
    assert!(b.stories[0].via_block);
    assert!(
        b.matches.iter().any(|m| m.in_member_block),
        "the match inside the member block is marked"
    );
    let c = all.hits.iter().find(|hit| hit.path == "c.md").unwrap();
    assert!(c.stories.is_empty());

    // Filtered to one story: only its members, document- or block-level.
    let only_kateb = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&only_kateb), vec!["a.md"]);
    assert_eq!(only_kateb.documents_searched, 1);
    let only_frame = fx
        .ws
        .search_filtered("کتاب", Some(frame.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&only_frame), vec!["b.md"]);

    // Role filter, alone and combined with a story.
    let frames = fx
        .ws
        .search_filtered("کتاب", None, Some(MembershipRole::Frame))
        .unwrap();
    assert_eq!(hit_paths(&frames), vec!["b.md"]);
    let none = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), Some(MembershipRole::Frame))
        .unwrap();
    assert!(none.hits.is_empty());
    assert_eq!(none.documents_searched, 0);
}

#[test]
fn merged_stories_filter_together_and_superseded_memberships_never_include() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();
    let frame = fx.ws.create_story("قاب", None, &judgement()).unwrap();
    let other = fx.ws.create_story("دیگر", None, &judgement()).unwrap();
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    fx.ws
        .add_membership(
            frame.id(),
            MembershipTarget::Document(docs[1]),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();
    let moved = fx
        .ws
        .add_membership(
            other.id(),
            MembershipTarget::Document(docs[2]),
            MembershipRole::Excerpt,
            &judgement(),
        )
        .unwrap();
    // A second member so the split keeps both branches non-empty (ST8/ST9).
    fx.ws
        .add_membership(
            other.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Parallel,
            &judgement(),
        )
        .unwrap();

    // Merged stories are one story for filtering: either id finds both members.
    fx.ws
        .merge_stories(kateb.id(), frame.id(), &judgement())
        .unwrap();
    for id in [kateb.id(), frame.id()] {
        let results = fx.ws.search_filtered("کتاب", Some(id), None).unwrap();
        assert_eq!(hit_paths(&results), vec!["a.md", "b.md"]);
    }

    // Split supersedes c.md's membership in `other`; it must not include it
    // there any more, only in the branch that received it.
    let (branch, _link) = fx
        .ws
        .split_story(other.id(), "شاخه", &[moved.id()], &judgement())
        .unwrap();
    let in_other = fx
        .ws
        .search_filtered("کتاب", Some(other.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&in_other), vec!["a.md"]);
    let in_branch = fx
        .ws
        .search_filtered("کتاب", Some(branch.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&in_branch), vec!["c.md"]);
}

#[test]
fn story_filter_sees_membership_changes_without_restart_and_rejects_unknown_story() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();

    // Warm the index cache, then change membership: the next filtered search
    // must reflect it without a restart or a re-ingest.
    assert!(fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap()
        .hits
        .is_empty());
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let results = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&results), vec!["a.md"]);

    let unknown = StoryId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(matches!(
        fx.ws.search_filtered("کتاب", Some(unknown), None),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownStory(_)
        )))
    ));
}

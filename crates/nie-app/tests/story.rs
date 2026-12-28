//! Story tables end to end (DEC-006, DEC-018): ingest a Persian vault, then create
//! stories and memberships only through recorded human judgements. ST1–ST11.

use std::fs;
use std::path::PathBuf;

use nie_app::{
    App, AppConfig, HumanJudgement, MembershipRole, MembershipTarget, StoryCandidate, Workspace,
};
use nie_domain::{BlockId, DocumentId};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    _base: PathBuf,
    app: App,
    vault_id: nie_domain::SourceRootId,
}

impl Fx {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let vault = base.join("vault");
        fs::create_dir_all(&vault).unwrap();
        for (name, text) in files {
            fs::write(vault.join(name), text).unwrap();
        }
        let mut app = App::open(AppConfig::new(base.join("data"))).unwrap();
        let vault_id = app.add_vault(&vault).unwrap();
        app.ingest(vault_id).unwrap();
        Self {
            _dir: dir,
            _base: base,
            app,
            vault_id,
        }
    }

    fn document(&self, path: &str) -> DocumentId {
        self.app
            .store()
            .documents(self.vault_id)
            .unwrap()
            .into_iter()
            .find(|d| d.path.as_str() == path)
            .unwrap_or_else(|| panic!("document {path} ingested"))
            .document_id
    }

    fn first_block(&self, path: &str) -> BlockId {
        self.app
            .document_blocks(self.document(path))
            .unwrap()
            .into_iter()
            .next()
            .expect("a parsed block")
            .block_id
    }
}

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", Some("خواندم و تأیید می‌کنم".into())).unwrap()
}

#[test]
fn story_label_change_preserves_id() {
    let mut fx = Fx::new(&[("a.md", "# کاتب\nمتن\n")]);
    let story = fx.app.create_story("کاتب", None, &judgement()).unwrap();
    let renamed = fx
        .app
        .rename_story(story.id(), "کاتبِ دوم", &judgement())
        .unwrap();
    assert_eq!(renamed.id(), story.id());
    assert_eq!(renamed.label(), "کاتبِ دوم");
    let listed = fx.app.stories().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].story.id(), story.id());
    assert_eq!(listed[0].story.label(), "کاتبِ دوم");
}

#[test]
fn frame_narrative_block_has_two_memberships() {
    let mut fx = Fx::new(&[("frame.md", "راوی قصه را آغاز کرد.\n")]);
    let block = fx.first_block("frame.md");
    let inner = fx
        .app
        .create_story("قصهٔ درونی", None, &judgement())
        .unwrap();
    let outer = fx.app.create_story("قاب", None, &judgement()).unwrap();
    fx.app
        .add_membership(
            inner.id(),
            MembershipTarget::Block(block),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    fx.app
        .add_membership(
            outer.id(),
            MembershipTarget::Block(block),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();
    let stories = fx.app.stories().unwrap();
    assert_eq!(stories.len(), 2);
    for view in &stories {
        assert_eq!(view.memberships.len(), 1);
        assert_eq!(view.memberships[0].target(), MembershipTarget::Block(block));
    }
    let roles: Vec<MembershipRole> = stories.iter().map(|v| v.memberships[0].role()).collect();
    assert!(roles.contains(&MembershipRole::Primary));
    assert!(roles.contains(&MembershipRole::Frame));
}

#[test]
fn co_occurrence_does_not_create_membership() {
    // Two documents mentioning the same people: ingest alone creates no story,
    // no membership, nothing — co-occurrence is not membership (ST4).
    let fx = Fx::new(&[
        ("a.md", "ایرج و پزشک در اتاق بودند.\n"),
        ("b.md", "پزشک دوباره ایرج را دید.\n"),
    ]);
    assert!(fx.app.stories().unwrap().is_empty());
    assert!(fx
        .app
        .memberships_for_document(fx.document("a.md"))
        .unwrap()
        .is_empty());
}

#[test]
fn candidate_requires_judgement_to_become_membership() {
    let mut fx = Fx::new(&[("a.md", "یک داستان\n")]);
    let candidate = StoryCandidate::new(
        "نامزد",
        MembershipTarget::Document(fx.document("a.md")),
        MembershipRole::Primary,
        "هم‌نشینی نام‌ها",
    );
    // A candidate by itself writes nothing: there is no path from candidate to
    // Story/StoryMembership except accepting it with a recorded judgement.
    assert!(fx.app.stories().unwrap().is_empty());
    // An anonymous judgement is not a judgement.
    assert!(HumanJudgement::new("  ", None).is_err());
    let (story, membership) = fx.app.accept_candidate(&candidate, &judgement()).unwrap();
    assert_eq!(membership.story_id(), story.id());
    let listed = fx.app.stories().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].memberships.len(), 1);
    assert_eq!(listed[0].memberships[0].id(), membership.id());
}

#[test]
fn merge_preserves_ids_and_creates_link() {
    let mut fx = Fx::new(&[("a.md", "الف\n"), ("b.md", "ب\n")]);
    let a = fx.app.create_story("الف", None, &judgement()).unwrap();
    let b = fx.app.create_story("ب", None, &judgement()).unwrap();
    fx.app
        .add_membership(
            a.id(),
            MembershipTarget::Document(fx.document("a.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    fx.app
        .add_membership(
            b.id(),
            MembershipTarget::Document(fx.document("b.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let link = fx.app.merge_stories(a.id(), b.id(), &judgement()).unwrap();
    assert_eq!(link.story_a(), a.id());
    assert_eq!(link.story_b(), b.id());
    // Both identities survive, memberships unrewritten.
    let stories = fx.app.stories().unwrap();
    assert_eq!(stories.len(), 2);
    assert!(stories.iter().all(|v| v.memberships.len() == 1));
    assert!(stories.iter().all(|v| v.merged_with.len() == 1));
    // Merging the same pair again is refused, and self-merge too.
    assert!(fx.app.merge_stories(b.id(), a.id(), &judgement()).is_err());
    assert!(fx.app.merge_stories(a.id(), a.id(), &judgement()).is_err());
}

#[test]
fn unmerge_supersedes_link_without_rewriting_evidence() {
    let mut fx = Fx::new(&[("a.md", "الف\n"), ("b.md", "ب\n")]);
    let a = fx.app.create_story("الف", None, &judgement()).unwrap();
    let b = fx.app.create_story("ب", None, &judgement()).unwrap();
    let ma = fx
        .app
        .add_membership(
            a.id(),
            MembershipTarget::Document(fx.document("a.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let link = fx.app.merge_stories(a.id(), b.id(), &judgement()).unwrap();
    fx.app.unmerge(link.id(), &judgement()).unwrap();
    // Link superseded (still queryable in history), memberships untouched.
    assert!(fx.app.story_links(false).unwrap().is_empty());
    let history = fx.app.story_links(true).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].is_superseded());
    let stories = fx.app.stories().unwrap();
    assert!(stories.iter().all(|v| v.merged_with.is_empty()));
    let kept = stories.iter().find(|v| v.story.id() == a.id()).unwrap();
    assert_eq!(kept.memberships[0].id(), ma.id());
    assert!(!kept.memberships[0].is_superseded());
    // Unmerging twice is refused; re-merging after unmerge works.
    assert!(fx.app.unmerge(link.id(), &judgement()).is_err());
    fx.app.merge_stories(a.id(), b.id(), &judgement()).unwrap();
    assert_eq!(fx.app.story_links(false).unwrap().len(), 1);
}

#[test]
fn split_keeps_original_id_on_primary_branch() {
    let mut fx = Fx::new(&[("a.md", "الف\n"), ("b.md", "ب\n"), ("c.md", "ج\n")]);
    let story = fx.app.create_story("مجموعه", None, &judgement()).unwrap();
    let mut ids = Vec::new();
    for path in ["a.md", "b.md", "c.md"] {
        ids.push(
            fx.app
                .add_membership(
                    story.id(),
                    MembershipTarget::Document(fx.document(path)),
                    MembershipRole::Primary,
                    &judgement(),
                )
                .unwrap()
                .id(),
        );
    }
    let (branch, link) = fx
        .app
        .split_story(story.id(), "شاخهٔ تازه", &[ids[2]], &judgement())
        .unwrap();
    assert_ne!(branch.id(), story.id());
    assert_eq!(link.story_a(), story.id());
    assert_eq!(link.story_b(), branch.id());
    let stories = fx.app.stories().unwrap();
    let primary = stories.iter().find(|v| v.story.id() == story.id()).unwrap();
    assert_eq!(
        primary.memberships.len(),
        2,
        "original id keeps the primary branch"
    );
    let moved = stories
        .iter()
        .find(|v| v.story.id() == branch.id())
        .unwrap();
    assert_eq!(moved.memberships.len(), 1);
}

#[test]
fn split_supersedes_moved_memberships() {
    let mut fx = Fx::new(&[("a.md", "الف\n"), ("b.md", "ب\n")]);
    let story = fx.app.create_story("مجموعه", None, &judgement()).unwrap();
    let keep = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(fx.document("a.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let move_me = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(fx.document("b.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let (branch, _) = fx
        .app
        .split_story(story.id(), "تازه", &[move_me.id()], &judgement())
        .unwrap();
    // Nothing deleted: history still holds both original memberships.
    let history = fx.app.memberships_of(story.id(), true).unwrap();
    assert_eq!(history.len(), 2);
    let old = history.iter().find(|m| m.id() == move_me.id()).unwrap();
    assert!(old.is_superseded());
    assert!(old.superseded_by().is_some());
    let kept = history.iter().find(|m| m.id() == keep.id()).unwrap();
    assert!(!kept.is_superseded());
    let current = fx.app.memberships_of(branch.id(), false).unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(Some(current[0].id()), old.superseded_by());
    // Splitting everything away or nothing is refused.
    assert!(fx
        .app
        .split_story(story.id(), "x", &[], &judgement())
        .is_err());
    assert!(fx
        .app
        .split_story(story.id(), "x", &[keep.id()], &judgement())
        .is_err());
}

#[test]
fn missing_membership_is_not_evidence_of_absence() {
    let mut fx = Fx::new(&[("a.md", "هنوز بررسی نشده\n")]);
    let doc = fx.document("a.md");
    // No membership: an empty answer, not a rejection and not an error.
    assert!(fx.app.memberships_for_document(doc).unwrap().is_empty());
    assert!(fx.app.stories().unwrap().is_empty());
    // And it can still become a member later; nothing was decided by silence.
    let story = fx.app.create_story("بعداً", None, &judgement()).unwrap();
    fx.app
        .add_membership(
            story.id(),
            MembershipTarget::Document(doc),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    assert_eq!(fx.app.memberships_for_document(doc).unwrap().len(), 1);
}

#[test]
fn document_membership_superseded_by_block_memberships() {
    let mut fx = Fx::new(&[("a.md", "پاراگراف نخست\n\nپاراگراف دوم\n")]);
    let doc = fx.document("a.md");
    let blocks = fx.app.document_blocks(doc).unwrap();
    assert!(blocks.len() >= 2, "two paragraphs parsed: {}", blocks.len());
    let story = fx.app.create_story("داستان", None, &judgement()).unwrap();
    let whole = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(doc),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let refined = fx
        .app
        .refine_membership(
            whole.id(),
            &[
                (blocks[0].block_id, MembershipRole::Frame),
                (blocks[1].block_id, MembershipRole::Embedded),
            ],
            &judgement(),
        )
        .unwrap();
    assert_eq!(refined.len(), 2);
    let history = fx.app.memberships_of(story.id(), true).unwrap();
    assert_eq!(history.len(), 3, "superseded, not deleted");
    let old = history.iter().find(|m| m.id() == whole.id()).unwrap();
    assert!(old.is_superseded());
    let current = fx.app.memberships_of(story.id(), false).unwrap();
    assert_eq!(current.len(), 2);
    assert!(current
        .iter()
        .all(|m| matches!(m.target(), MembershipTarget::Block(_))));
}

#[test]
fn membership_targets_must_exist() {
    let mut fx = Fx::new(&[("a.md", "متن\n")]);
    let story = fx.app.create_story("داستان", None, &judgement()).unwrap();
    let ghost_doc = DocumentId::from_uuid(uuid::Uuid::from_u128(999));
    assert!(fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(ghost_doc),
            MembershipRole::Primary,
            &judgement()
        )
        .is_err());
    assert!(fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Block(BlockId::from_stored(999_999).unwrap()),
            MembershipRole::Primary,
            &judgement()
        )
        .is_err());
    assert!(fx.app.stories().unwrap()[0].memberships.is_empty());
}

#[test]
fn workspace_lists_and_creates_stories() {
    let dir = tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let ws = Workspace::open(AppConfig::new(base.join("data"))).unwrap();
    assert!(ws.stories().unwrap().is_empty());
    let story = ws.create_story("امپوسا", None, &judgement()).unwrap();
    let listed = ws.stories().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].story.id(), story.id());
}

#[test]
fn membership_removed_and_role_changed_by_judgement_supersede_not_delete() {
    let mut fx = Fx::new(&[("a.md", "# کاتب\nمتن\n"), ("b.md", "# قاب\nمتن\n")]);
    let story = fx.app.create_story("کاتب", None, &judgement()).unwrap();
    let first = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(fx.document("a.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let second = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(fx.document("b.md")),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();

    // Role change supersedes: a fresh membership, the old one kept.
    let changed = fx
        .app
        .change_membership_role(second.id(), MembershipRole::Parallel, &judgement())
        .unwrap();
    assert_eq!(changed.role(), MembershipRole::Parallel);
    assert_ne!(changed.id(), second.id());
    // The same role again is refused, not recorded twice.
    assert!(fx
        .app
        .change_membership_role(changed.id(), MembershipRole::Parallel, &judgement())
        .is_err());

    // Removal supersedes without a replacement; the row stays in history.
    fx.app.remove_membership(first.id(), &judgement()).unwrap();
    assert!(fx.app.remove_membership(first.id(), &judgement()).is_err());

    let detail = fx.app.story_detail(story.id()).unwrap().unwrap();
    let current: Vec<_> = detail
        .memberships
        .iter()
        .filter(|m| !m.membership.is_superseded())
        .collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].document_path.as_deref(), Some("b.md"));
    assert_eq!(detail.memberships.len(), 3, "superseded rows are kept");
    let kinds: Vec<&str> = detail
        .judgements
        .iter()
        .map(|j| j.kind().as_str())
        .collect();
    assert!(kinds.contains(&"remove_membership"), "{kinds:?}");
    assert!(kinds.contains(&"change_membership_role"), "{kinds:?}");
    assert!(detail.judgements.iter().all(|j| j.decided_by() == "منوچهر"));

    // The document picker lists live documents with paths.
    let (documents, truncated) = fx.app.document_choices(500).unwrap();
    assert!(!truncated);
    let paths: Vec<&str> = documents.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(paths, ["a.md", "b.md"]);
}

#[test]
fn document_block_choices_list_top_level_blocks_with_exact_previews() {
    // DEC-030: the picker lists a document's top-level blocks from its
    // stored parse — kind, heading context, exact preview — and adding
    // the same block to the same story twice is refused.
    let long = "سایه ".repeat(80);
    let text = format!(
        "# کاتب\n\nایرج وارد اتاق شد و [[پزشک]] را دید.\n\n## بخش دوم\n\n{long}\n\n- یک مورد\n"
    );
    let mut fx = Fx::new(&[("a.md", &text)]);
    let document = fx.document("a.md");
    let (blocks, truncated) = fx
        .app
        .document_block_choices(document, 500)
        .unwrap()
        .expect("a known document");
    assert!(!truncated);
    let kinds: Vec<&str> = blocks.iter().map(|b| b.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["heading", "paragraph", "heading", "paragraph", "list_item"],
        "top-level only: no blanks, no inline wikilink children"
    );
    assert_eq!(blocks[0].preview, "# کاتب");
    assert_eq!(blocks[0].heading, None);
    assert_eq!(blocks[1].preview, "ایرج وارد اتاق شد و [[پزشک]] را دید.");
    assert_eq!(blocks[1].heading.as_deref(), Some("کاتب"));
    assert!(!blocks[1].preview_truncated);
    assert_eq!(blocks[3].heading.as_deref(), Some("بخش دوم"));
    assert!(blocks[3].preview_truncated, "the long preview is capped");
    assert!(
        text.contains(blocks[3].preview.trim()),
        "the preview is an exact source fragment"
    );
    assert!(blocks[1].raw_start < blocks[1].raw_end);
    // The cap hides blocks honestly.
    let (capped, truncated) = fx.app.document_block_choices(document, 2).unwrap().unwrap();
    assert_eq!(capped.len(), 2);
    assert!(truncated);
    // An unknown document is None, never an empty list.
    assert!(fx
        .app
        .document_block_choices(
            DocumentId::parse("00000000-0000-0000-0000-000000000099").unwrap(),
            500
        )
        .unwrap()
        .is_none());

    // The same block twice in one story is refused; another story may
    // still take it (ST3), and after removal it can be added again.
    let story = fx.app.create_story("کاتب", None, &judgement()).unwrap();
    let other = fx.app.create_story("قاب", None, &judgement()).unwrap();
    let block = blocks[1].block_id;
    let member = fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Block(block),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    assert!(fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Block(block),
            MembershipRole::Frame,
            &judgement(),
        )
        .is_err());
    fx.app
        .add_membership(
            other.id(),
            MembershipTarget::Block(block),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();
    fx.app.remove_membership(member.id(), &judgement()).unwrap();
    fx.app
        .add_membership(
            story.id(),
            MembershipTarget::Block(block),
            MembershipRole::Excerpt,
            &judgement(),
        )
        .unwrap();
    // The same document twice is refused the same way.
    fx.app
        .add_membership(
            story.id(),
            MembershipTarget::Document(document),
            MembershipRole::Parallel,
            &judgement(),
        )
        .unwrap();
    assert!(fx
        .app
        .add_membership(
            story.id(),
            MembershipTarget::Document(document),
            MembershipRole::Primary,
            &judgement(),
        )
        .is_err());
}

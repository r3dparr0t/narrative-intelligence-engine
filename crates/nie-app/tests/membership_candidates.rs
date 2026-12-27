//! Story-membership candidates end to end (DEC-022): deterministic signals
//! propose that a live document belongs to an existing story; only a
//! recorded human judgement turns a candidate into a membership (ST4, ST5),
//! and a rejected candidate does not resurface.

use std::fs;
use std::path::PathBuf;

use nie_app::{App, AppConfig, HumanJudgement, MembershipCandidateRecord};
use nie_domain::{
    DocumentId, DocumentLifecycle, MembershipCandidateSignal, MembershipRole, MembershipTarget,
    ReviewState, SourceRootId, StoryId,
};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    vault: PathBuf,
    app: App,
    vault_id: SourceRootId,
}

/// `count` distinct tokens starting at `offset`, as a note body.
fn note(offset: usize, count: usize) -> String {
    let body = (offset..offset + count)
        .map(|i| format!("w{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!("# یادداشت\n{body}\n")
}

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", None).unwrap()
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let vault = base.join("vault");
        fs::create_dir_all(&vault).unwrap();
        let mut app = App::open(AppConfig::new(base.join("data"))).unwrap();
        let vault_id = app.add_vault(&vault).unwrap();
        Self {
            _dir: dir,
            vault,
            app,
            vault_id,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.vault.join(rel), text).unwrap();
    }

    fn ingest(&mut self) {
        self.app.ingest(self.vault_id).unwrap();
    }

    fn live_id(&self, path: &str) -> DocumentId {
        self.app
            .store()
            .documents(self.vault_id)
            .unwrap()
            .into_iter()
            .find(|d| d.path.as_str() == path && d.lifecycle == DocumentLifecycle::Live)
            .unwrap_or_else(|| panic!("live document at {path}"))
            .document_id
    }

    fn pending(&self) -> Vec<MembershipCandidateRecord> {
        self.app
            .membership_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
    }

    fn create_story(&mut self, label: &str) -> StoryId {
        self.app
            .create_story(label, None, &judgement())
            .unwrap()
            .id()
    }
}

#[test]
fn heading_label_match_is_proposed_and_acceptance_creates_the_membership() {
    let mut fx = Fx::new();
    fx.write("note.md", "# كاتب\nمتن داستان اینجاست و ادامه دارد.\n");
    fx.write("other.md", "# چیز دیگری\nمتن نامربوط.\n");
    fx.ingest();
    // Arabic-script heading, Persian label: the shared normalizer unifies them.
    let story = fx.create_story("کاتب");

    let pending = fx.pending();
    assert_eq!(pending.len(), 1, "only the heading match is proposed");
    let candidate = &pending[0];
    assert_eq!(candidate.story_id, story);
    assert_eq!(candidate.document_id, fx.live_id("note.md"));
    assert!(
        candidate
            .signals
            .contains(&MembershipCandidateSignal::HeadingTitle),
        "signals: {:?}",
        candidate.signals
    );

    let membership = fx
        .app
        .accept_membership_candidate(candidate.id, MembershipRole::Frame, &judgement())
        .unwrap();
    assert_eq!(membership.story_id(), story);
    assert_eq!(membership.role(), MembershipRole::Frame);
    assert_eq!(
        membership.target(),
        MembershipTarget::Document(fx.live_id("note.md"))
    );
    assert!(fx.pending().is_empty(), "accepted leaves the queue");
    let accepted = fx
        .app
        .membership_candidates(Some(ReviewState::Accepted))
        .unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].judgements.len(), 1);
    assert_eq!(accepted[0].judgements[0].decided_by(), "منوچهر");
}

#[test]
fn wikilink_and_frontmatter_signals_are_proposed() {
    let mut fx = Fx::new();
    let story = fx.create_story("کاتب");
    fx.write("member.md", "# آغاز\nمتن عضو.\n");
    fx.ingest();
    let member = fx.live_id("member.md");
    fx.app
        .add_membership(
            story,
            MembershipTarget::Document(member),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();

    fx.write("link.md", "این یادداشت به [[کاتب]] ارجاع می‌دهد.\n");
    fx.write("meta.md", "---\nstory: کاتب\n---\n# عنوانی دیگر\nمتن.\n");
    fx.write("member-link.md", "ارجاع به [[member]] در متن.\n");
    fx.ingest();

    let pending = fx.pending();
    let by_path: Vec<(&str, &Vec<MembershipCandidateSignal>)> = pending
        .iter()
        .map(|c| (c.document_path.as_str(), &c.signals))
        .collect();
    assert_eq!(pending.len(), 3, "candidates: {by_path:?}");
    assert!(pending
        .iter()
        .find(|c| c.document_path.as_str() == "link.md")
        .unwrap()
        .signals
        .contains(&MembershipCandidateSignal::Wikilink));
    assert!(pending
        .iter()
        .find(|c| c.document_path.as_str() == "meta.md")
        .unwrap()
        .signals
        .contains(&MembershipCandidateSignal::Frontmatter));
    assert!(pending
        .iter()
        .find(|c| c.document_path.as_str() == "member-link.md")
        .unwrap()
        .signals
        .contains(&MembershipCandidateSignal::Wikilink));
    assert!(
        pending.iter().all(|c| c.document_id != member),
        "the member itself is never re-proposed"
    );
}

#[test]
fn similarity_to_a_member_is_proposed_only_above_the_threshold() {
    let mut fx = Fx::new();
    fx.write("member.md", &note(0, 100));
    fx.ingest();
    let story = fx.create_story("داستان");
    fx.app
        .add_membership(
            story,
            MembershipTarget::Document(fx.live_id("member.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();

    // 80 of 100 tokens shared with the member: Dice 800 permille.
    fx.write("alike.md", &format!("{} {}", note(0, 80), note(1000, 20)));
    // 40 of 100 shared: Dice 400 permille, below the membership threshold.
    fx.write("unlike.md", &format!("{} {}", note(0, 40), note(2000, 60)));
    fx.ingest();

    let pending = fx.pending();
    assert_eq!(pending.len(), 1, "candidates: {pending:?}");
    assert_eq!(pending[0].document_path.as_str(), "alike.md");
    assert!(pending[0].signals.iter().any(|signal| matches!(
        signal,
        MembershipCandidateSignal::MemberSimilarity { score_permille, .. }
            if *score_permille >= 700
    )));
}

#[test]
fn co_occurrence_alone_proposes_nothing() {
    // ST4: sharing names and common words with a member, below every
    // threshold and with no explicit reference, is not a candidate.
    let mut fx = Fx::new();
    fx.write("member.md", &format!("# کاتب\nایران تهران {}", note(0, 60)));
    fx.ingest();
    let story = fx.create_story("کاتب");
    fx.app
        .add_membership(
            story,
            MembershipTarget::Document(fx.live_id("member.md")),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    fx.write(
        "neighbour.md",
        &format!("# سفر\nایران تهران {}", note(5000, 60)),
    );
    fx.ingest();
    assert!(
        fx.pending().is_empty(),
        "co-occurrence proposed: {:?}",
        fx.pending()
    );
}

#[test]
fn rejected_membership_candidate_does_not_resurface() {
    let mut fx = Fx::new();
    fx.write("note.md", "# کاتب\nمتن.\n");
    fx.ingest();
    fx.create_story("کاتب");
    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    fx.app
        .reject_membership_candidate(pending[0].id, &judgement())
        .unwrap();
    assert!(fx.pending().is_empty());

    // Rescan, and even a fresh story-creation-style regeneration, must not
    // bring the rejected pair back.
    fx.ingest();
    fx.ingest();
    assert!(fx.pending().is_empty());
    let rejected = fx
        .app
        .membership_candidates(Some(ReviewState::Rejected))
        .unwrap();
    assert_eq!(rejected.len(), 1, "the rejection is remembered, once");
}

#[test]
fn anonymous_judgement_is_refused_and_nothing_is_accepted() {
    let mut fx = Fx::new();
    fx.write("note.md", "# کاتب\nمتن.\n");
    fx.ingest();
    fx.create_story("کاتب");
    let candidate = fx.pending()[0].id;
    assert!(HumanJudgement::new("  ", None).is_err());
    // The candidate is still pending and no membership exists.
    assert_eq!(fx.pending().len(), 1);
    assert!(fx
        .app
        .memberships_for_document(fx.live_id("note.md"))
        .unwrap()
        .is_empty());
    let _ = candidate;
}

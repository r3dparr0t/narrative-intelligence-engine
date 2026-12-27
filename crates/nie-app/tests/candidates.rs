//! Candidate generation end to end (DEC-020): a note that moves and changes
//! in the same scan is proposed as a `move_and_edit` continuity hypothesis
//! for human judgement — never continued automatically, and a rejected
//! candidate does not resurface.

use std::fs;
use std::path::PathBuf;

use nie_app::{App, AppConfig, HumanJudgement, IngestReport};
use nie_domain::{
    ContinuityBasis, ContinuityKind, DocumentId, DocumentLifecycle, ReviewState, SourceRootId,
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

    fn remove(&self, rel: &str) {
        fs::remove_file(self.vault.join(rel)).unwrap();
    }

    fn ingest(&mut self) -> IngestReport {
        self.app.ingest(self.vault_id).unwrap()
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

    fn pending(&self) -> Vec<nie_app::HypothesisRecord> {
        self.app
            .hypotheses(self.vault_id, Some(ReviewState::Unreviewed))
            .unwrap()
    }

    /// کاتب.md is ingested, then moved to a new path with a small edit in
    /// the same scan: identity cannot continue it automatically.
    fn move_and_edit(&mut self) -> (DocumentId, DocumentId, IngestReport) {
        self.write("کاتب.md", &note(0, 100));
        self.ingest();
        let earlier = self.live_id("کاتب.md");
        self.remove("کاتب.md");
        // 95 of 100 tokens survive the move; 5 are new.
        let edited = format!("{} {}", note(0, 95), note(1000, 5));
        self.write("کاتب-تازه.md", &edited);
        let report = self.ingest();
        let later = self.live_id("کاتب-تازه.md");
        assert_ne!(earlier, later, "a move and edit never continues identity");
        (earlier, later, report)
    }
}

#[test]
fn a_moved_and_edited_note_is_proposed_for_judgement() {
    let mut fx = Fx::new();
    let (earlier, later, report) = fx.move_and_edit();

    assert_eq!(report.created, 1);
    assert_eq!(report.tombstones, 1);
    assert_eq!(report.hypotheses, 1);

    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    let record = &pending[0];
    assert_eq!(record.hypothesis.kind(), ContinuityKind::MoveAndEdit);
    assert_eq!(record.hypothesis.from(), earlier);
    assert_eq!(record.hypothesis.to(), later);
    assert_eq!(record.from.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(record.to.lifecycle, DocumentLifecycle::Live);
    let [ContinuityBasis::PartialContentSimilarity(score)] = record.hypothesis.basis() else {
        panic!(
            "basis is the similarity score: {:?}",
            record.hypothesis.basis()
        );
    };
    assert!(*score >= 850, "small edit scores high, got {score}");

    // Proposed, not decided: no link exists until a human judges.
    assert!(fx.app.continuity_links(earlier).unwrap().is_empty());
    fx.app
        .accept_hypothesis(
            record.id,
            &HumanJudgement::new("منوچهر", Some("همان کاتب است".into())).unwrap(),
        )
        .unwrap();
    assert_eq!(fx.app.continuity_links(later).unwrap().len(), 1);
}

#[test]
fn a_heavy_rewrite_after_a_move_is_not_proposed() {
    let mut fx = Fx::new();
    fx.write("a.md", &note(0, 100));
    fx.ingest();
    fx.remove("a.md");
    // Only 30 of 100 tokens survive: below the similarity threshold.
    fx.write("b.md", &format!("{} {}", note(0, 30), note(1000, 70)));
    let report = fx.ingest();
    assert_eq!(report.hypotheses, 0);
    assert!(fx.pending().is_empty());
}

#[test]
fn a_rejected_move_and_edit_candidate_does_not_resurface() {
    let mut fx = Fx::new();
    let (_earlier, _later, _report) = fx.move_and_edit();
    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    fx.app
        .reject_hypothesis(
            pending[0].id,
            &HumanJudgement::new("منوچهر", Some("یادداشت دیگری است".into())).unwrap(),
        )
        .unwrap();

    fx.ingest();
    fx.ingest();
    assert!(fx.pending().is_empty(), "rejected candidate stays rejected");
    let all = fx.app.hypotheses(fx.vault_id, None).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].hypothesis.review_state(), ReviewState::Rejected);
}

#[test]
fn two_similar_predecessors_are_both_proposed() {
    let mut fx = Fx::new();
    fx.write("a.md", &note(0, 100));
    fx.write("c.md", &format!("{} {}", note(0, 80), note(2000, 20)));
    fx.ingest();
    let a = fx.live_id("a.md");
    let c = fx.live_id("c.md");
    fx.remove("a.md");
    fx.remove("c.md");
    fx.write("b.md", &format!("{} {}", note(0, 95), note(1000, 5)));
    fx.ingest();
    let b = fx.live_id("b.md");

    let pending = fx.pending();
    assert_eq!(
        pending.len(),
        2,
        "ambiguity is shown, not resolved silently"
    );
    assert!(pending.iter().all(|r| r.hypothesis.to() == b));
    let froms: Vec<DocumentId> = pending.iter().map(|r| r.hypothesis.from()).collect();
    assert!(froms.contains(&a) && froms.contains(&c));
}

#[test]
fn a_similar_note_beside_a_live_note_is_not_proposed() {
    let mut fx = Fx::new();
    fx.write("a.md", &note(0, 100));
    fx.ingest();
    // a.md stays present; a near-copy appears beside it. Both live: no
    // continuity claim between them (contract §5.3).
    fx.write("b.md", &format!("{} {}", note(0, 95), note(1000, 5)));
    let report = fx.ingest();
    assert_eq!(report.hypotheses, 0);
    assert!(fx.pending().is_empty());
}

#[test]
fn a_tombstoned_predecessor_from_an_earlier_scan_is_proposed() {
    let mut fx = Fx::new();
    fx.write("a.md", &note(0, 100));
    fx.ingest();
    let earlier = fx.live_id("a.md");
    fx.remove("a.md");
    fx.ingest(); // tombstoned in an earlier scan
    fx.write("b.md", &format!("{} {}", note(0, 95), note(1000, 5)));
    let report = fx.ingest();
    assert_eq!(report.hypotheses, 1);
    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].hypothesis.kind(), ContinuityKind::MoveAndEdit);
    assert_eq!(pending[0].hypothesis.from(), earlier);
}

#[test]
fn tiny_notes_do_not_false_positive() {
    let mut fx = Fx::new();
    fx.write("a.md", "یک دو سه چهار پنج\n");
    fx.ingest();
    fx.remove("a.md");
    fx.write("b.md", "یک دو سه چهار شش\n");
    let report = fx.ingest();
    assert_eq!(report.hypotheses, 0);
    assert!(fx.pending().is_empty());
}

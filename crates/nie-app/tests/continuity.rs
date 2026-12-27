//! Human judgement on continuity hypotheses (DEC-001, DEC-019): a hypothesis
//! is accepted or rejected only by a recorded judgement; accepting links the
//! two document ids without merging them (I8, I10), and a rejected hypothesis
//! does not resurface on later scans.

use std::fs;
use std::path::PathBuf;

use nie_app::{App, AppConfig, HumanJudgement};
use nie_domain::{DocumentId, DocumentLifecycle, ReviewState, SourceRootId};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    vault: PathBuf,
    app: App,
    vault_id: SourceRootId,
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

    fn ingest(&mut self) {
        self.app.ingest(self.vault_id).unwrap();
    }

    fn document(&self, id: DocumentId) -> nie_storage::StoredDocument {
        self.app
            .store()
            .documents(self.vault_id)
            .unwrap()
            .into_iter()
            .find(|d| d.document_id == id)
            .expect("document stored")
    }

    /// a.md appears, disappears (tombstone), and the same bytes return at the
    /// same path: a new document plus one pending revival hypothesis.
    fn revival(&mut self) -> (DocumentId, DocumentId) {
        self.write("a.md", "# کاتب\nمتن داستان\n");
        self.ingest();
        let earlier = self
            .app
            .store()
            .documents(self.vault_id)
            .unwrap()
            .into_iter()
            .find(|d| d.path.as_str() == "a.md")
            .unwrap()
            .document_id;
        self.remove("a.md");
        self.ingest();
        assert_eq!(
            self.document(earlier).lifecycle,
            DocumentLifecycle::Tombstoned
        );
        self.write("a.md", "# کاتب\nمتن داستان\n");
        self.ingest();
        let later = self
            .app
            .store()
            .documents(self.vault_id)
            .unwrap()
            .into_iter()
            .find(|d| d.path.as_str() == "a.md" && d.lifecycle == DocumentLifecycle::Live)
            .unwrap()
            .document_id;
        assert_ne!(earlier, later);
        (earlier, later)
    }

    fn pending(&self) -> Vec<nie_app::HypothesisRecord> {
        self.app
            .hypotheses(self.vault_id, Some(ReviewState::Unreviewed))
            .unwrap()
    }
}

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", Some("خودش است، برگشته".into())).unwrap()
}

#[test]
fn accepted_continuity_links_ids_without_merging() {
    let mut fx = Fx::new();
    let (earlier, later) = fx.revival();

    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    let record = &pending[0];
    assert_eq!(record.hypothesis.from(), earlier);
    assert_eq!(record.hypothesis.to(), later);
    assert_eq!(record.from.path.as_str(), "a.md");
    assert_eq!(record.from.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(record.to.path.as_str(), "a.md");
    assert_eq!(record.to.lifecycle, DocumentLifecycle::Live);
    assert!(!record.hypothesis.rule().is_empty());
    assert!(!record.hypothesis.basis().is_empty());

    fx.app.accept_hypothesis(record.id, &judgement()).unwrap();

    // No pending hypothesis remains, and the link is queryable from both ends.
    assert!(fx.pending().is_empty());
    for document in [earlier, later] {
        let links = fx.app.continuity_links(document).unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].hypothesis.from(), earlier);
        assert_eq!(links[0].hypothesis.to(), later);
        assert_eq!(links[0].hypothesis.review_state(), ReviewState::Accepted);
    }

    // Linked, never merged: both identities, revisions and states stay distinct.
    let earlier_doc = fx.document(earlier);
    let later_doc = fx.document(later);
    assert_eq!(earlier_doc.lifecycle, DocumentLifecycle::Tombstoned);
    assert_eq!(later_doc.lifecycle, DocumentLifecycle::Live);
    assert_ne!(earlier_doc.active_revision, later_doc.active_revision);
    assert_eq!(earlier_doc.revisions.len(), 1);
    assert_eq!(later_doc.revisions.len(), 1);

    // The judgement is recorded with who decided and why.
    let history = fx.app.continuity_judgements(record.id).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].decided_by(), "منوچهر");
    assert_eq!(history[0].reason(), Some("خودش است، برگشته"));
    assert_eq!(history[0].supersedes(), None);
}

#[test]
fn rejected_continuity_does_not_resurface() {
    let mut fx = Fx::new();
    let (earlier, later) = fx.revival();
    let pending = fx.pending();
    assert_eq!(pending.len(), 1);
    let id = pending[0].id;

    fx.app.reject_hypothesis(id, &judgement()).unwrap();
    assert!(fx.pending().is_empty());
    assert!(fx.app.continuity_links(earlier).unwrap().is_empty());
    assert!(fx.app.continuity_links(later).unwrap().is_empty());

    // Later scans of the same vault must not propose it again as pending.
    fx.ingest();
    fx.ingest();
    assert!(fx.pending().is_empty());
    let all = fx.app.hypotheses(fx.vault_id, None).unwrap();
    assert_eq!(all.len(), 1, "the rejected hypothesis is remembered, once");
    assert_eq!(all[0].hypothesis.review_state(), ReviewState::Rejected);
    assert_eq!(fx.app.continuity_judgements(id).unwrap().len(), 1);
}

#[test]
fn changing_a_decision_supersedes_the_old_judgement() {
    let mut fx = Fx::new();
    fx.revival();
    let id = fx.pending()[0].id;

    fx.app.accept_hypothesis(id, &judgement()).unwrap();
    // The same decision again is refused, not silently re-recorded.
    assert!(fx.app.accept_hypothesis(id, &judgement()).is_err());

    // Changing one's mind is a new judgement superseding the old one.
    fx.app
        .reject_hypothesis(
            id,
            &HumanJudgement::new("منوچهر", Some("نه، یادداشت دیگری است".into())).unwrap(),
        )
        .unwrap();
    let history = fx.app.continuity_judgements(id).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].supersedes(), Some(history[0].id()));
    let all = fx.app.hypotheses(fx.vault_id, None).unwrap();
    assert_eq!(all[0].hypothesis.review_state(), ReviewState::Rejected);

    // And back again: history keeps every decision, in order.
    fx.app.accept_hypothesis(id, &judgement()).unwrap();
    let history = fx.app.continuity_judgements(id).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[2].supersedes(), Some(history[1].id()));
    let all = fx.app.hypotheses(fx.vault_id, None).unwrap();
    assert_eq!(all[0].hypothesis.review_state(), ReviewState::Accepted);
}

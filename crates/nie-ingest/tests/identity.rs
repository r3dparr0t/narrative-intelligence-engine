//! Identity matching: SOURCE_CONTRACT §5.3 (I4-I11) with DEC-001, DEC-002, DEC-005, DEC-008.
//!
//! Scans are built by hand (entries plus coverage), so none of these tests depends on
//! filesystem permissions or symlinks. `Catalog` is a test double for what storage will do
//! with a `ScanOutcome`; it deliberately contains no matching logic.

use std::path::PathBuf;

use nie_domain::{
    ContentHash, ContinuityBasis as B, ContinuityHypothesis, ContinuityKind as K, ContinuityRank,
    DocumentId, RawSource, ReviewState, RevisionId, SourceRootId, VaultPath,
};
use nie_ingest::{
    match_identity, DocumentLifecycle, FileContent, FileEntry, IdGenerator, IdentityConfig,
    IdentityError, KnownDocument, KnownRevision, PreviousState, RevisionObservation, ScanCoverage,
    ScanOutcome, ScanResult, UnobservedReason, UnobservedScope,
};
use proptest::prelude::*;
use uuid::Uuid;

// ---- harness --------------------------------------------------------------------------

fn root_id() -> SourceRootId {
    SourceRootId::from_uuid(Uuid::from_u128(7))
}

fn vp(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

struct SequentialIds {
    next: u128,
}

impl SequentialIds {
    fn new() -> Self {
        Self { next: 1000 }
    }
    fn bump(&mut self) -> Uuid {
        self.next += 1;
        Uuid::from_u128(self.next)
    }
}

impl IdGenerator for SequentialIds {
    fn document_id(&mut self) -> DocumentId {
        DocumentId::from_uuid(self.bump())
    }
    fn revision_id(&mut self) -> RevisionId {
        RevisionId::from_uuid(self.bump())
    }
}

fn read(bytes: &[u8]) -> FileContent {
    FileContent::Read(RawSource::new(bytes.to_vec()))
}

fn entry(path: &str, content: FileContent) -> FileEntry {
    FileEntry { path: vp(path), modified_at: None, content }
}

fn default_coverage(unobserved: &[(&str, UnobservedReason)]) -> ScanCoverage {
    ScanCoverage::new(
        vec![".git".into(), ".obsidian".into()],
        vec!["md".into()],
        unobserved
            .iter()
            .map(|(p, r)| UnobservedScope { path: vp(p), reason: *r })
            .collect(),
    )
}

/// A scan that saw exactly these files and could look everywhere.
fn scan_of(files: &[(&str, &[u8])]) -> ScanResult {
    scan_with(files, &[])
}

/// A scan that saw these files but could not observe the given scopes.
fn scan_with(files: &[(&str, &[u8])], unobserved: &[(&str, UnobservedReason)]) -> ScanResult {
    ScanResult {
        root: PathBuf::from("/vault"),
        source_root_id: root_id(),
        entries: files.iter().map(|(p, b)| entry(p, read(b))).collect(),
        issues: vec![],
        coverage: default_coverage(unobserved),
    }
}

/// Test double for storage: applies an outcome to a list of known documents.
struct Catalog {
    docs: Vec<KnownDocument>,
    observations: Vec<RevisionObservation>,
    hypotheses: Vec<ContinuityHypothesis>,
    ids: SequentialIds,
}

impl Catalog {
    fn new() -> Self {
        Self { docs: vec![], observations: vec![], hypotheses: vec![], ids: SequentialIds::new() }
    }

    fn previous(&self) -> PreviousState {
        PreviousState { source_root_id: root_id(), documents: self.docs.clone() }
    }

    fn run(&mut self, scan: ScanResult) -> ScanOutcome {
        let outcome = match_identity(&self.previous(), scan, &IdentityConfig::default(), &mut self.ids)
            .expect("identity must succeed");
        self.apply(&outcome);
        outcome
    }

    fn apply(&mut self, o: &ScanOutcome) {
        for c in &o.created {
            self.docs.push(KnownDocument {
                document_id: c.document_id,
                path: c.path.clone(),
                state: DocumentLifecycle::Live,
                active_revision: c.revision_id,
                revisions: vec![KnownRevision {
                    revision_id: c.revision_id,
                    content_hash: *c.content.content_hash(),
                }],
            });
        }
        for n in &o.new_revisions {
            let d = self.doc_mut(n.document_id);
            d.revisions.push(KnownRevision {
                revision_id: n.revision_id,
                content_hash: *n.content.content_hash(),
            });
            d.active_revision = n.revision_id;
        }
        for r in &o.reactivated_revisions {
            self.doc_mut(r.document_id).active_revision = r.revision_id;
        }
        for rn in &o.renames {
            self.doc_mut(rn.document_id).path = rn.new_path.clone();
        }
        for t in &o.tombstones {
            self.doc_mut(t.document_id).state = DocumentLifecycle::Tombstoned;
        }
        self.observations.extend(o.observations.iter().cloned());
        self.hypotheses.extend(o.continuity_hypotheses.iter().cloned());
    }

    fn doc_mut(&mut self, id: DocumentId) -> &mut KnownDocument {
        self.docs.iter_mut().find(|d| d.document_id == id).expect("document exists")
    }

    fn live_at(&self, path: &str) -> Option<&KnownDocument> {
        self.docs.iter().find(|d| d.state == DocumentLifecycle::Live && d.path.as_str() == path)
    }

    fn tombstoned_at(&self, path: &str) -> Vec<&KnownDocument> {
        self.docs
            .iter()
            .filter(|d| d.state == DocumentLifecycle::Tombstoned && d.path.as_str() == path)
            .collect()
    }

    fn doc(&self, id: DocumentId) -> &KnownDocument {
        self.docs.iter().find(|d| d.document_id == id).unwrap()
    }
}

fn is_empty(o: &ScanOutcome) -> bool {
    o.created.is_empty()
        && o.new_revisions.is_empty()
        && o.reactivated_revisions.is_empty()
        && o.renames.is_empty()
        && o.tombstones.is_empty()
        && o.continuity_hypotheses.is_empty()
}

const A: &[u8] = b"story A";
const B_: &[u8] = b"story B";
const C: &[u8] = b"story C";

// ---- rule 1: same path, live document (I4, I5, P1) ------------------------------------

#[test]
fn first_scan_creates_documents_with_first_revisions_and_observations() {
    let mut cat = Catalog::new();
    let o = cat.run(scan_of(&[("a.md", A), ("sub/b.md", B_)]));
    assert_eq!(o.created.len(), 2);
    assert_eq!(o.created[0].path, vp("a.md"));
    assert_eq!(o.created[1].path, vp("sub/b.md"));
    assert_ne!(o.created[0].document_id, o.created[1].document_id);
    assert_eq!(*o.created[0].content.content_hash(), ContentHash::of_raw_bytes(A));
    assert!(o.new_revisions.is_empty() && o.renames.is_empty() && o.tombstones.is_empty());
    assert!(o.continuity_hypotheses.is_empty());
    assert_eq!(o.observations.len(), 2, "one observation per file seen (I5)");
    for (c, obs) in o.created.iter().zip(&o.observations) {
        assert_eq!((obs.document_id, obs.revision_id), (c.document_id, c.revision_id));
        assert_eq!(obs.observed_path, c.path);
    }
}

#[test]
fn rescan_unchanged_creates_nothing() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("a.md", A), ("b.md", B_)]));
    let again = cat.run(scan_of(&[("a.md", A), ("b.md", B_)]));
    assert!(is_empty(&again));
    assert_eq!(again.observations.len(), 2, "observations are still logged (I5)");
    assert_eq!(cat.docs.len(), 2);
    assert!(cat.docs.iter().all(|d| d.revisions.len() == 1));
}

#[test]
fn repeated_scans_log_observations_only() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("a.md", A)]));
    for _ in 0..4 {
        cat.run(scan_of(&[("a.md", A)]));
    }
    assert_eq!(cat.observations.len(), 5);
    assert_eq!(cat.docs.len(), 1);
    assert_eq!(cat.docs[0].revisions.len(), 1);
    let revision = cat.docs[0].active_revision;
    assert!(cat.observations.iter().all(|o| o.revision_id == revision));
}

#[test]
fn an_edit_is_a_new_revision_of_the_same_document() {
    let mut cat = Catalog::new();
    let first = cat.run(scan_of(&[("a.md", A)]));
    let id = first.created[0].document_id;
    let o = cat.run(scan_of(&[("a.md", B_)]));
    assert!(o.created.is_empty() && o.tombstones.is_empty() && o.renames.is_empty());
    assert_eq!(o.new_revisions.len(), 1);
    assert_eq!(o.new_revisions[0].document_id, id);
    assert_eq!(*o.new_revisions[0].content.content_hash(), ContentHash::of_raw_bytes(B_));
    assert_eq!(cat.doc(id).revisions.len(), 2);
    assert_eq!(o.observations[0].revision_id, o.new_revisions[0].revision_id);
}

#[test]
fn revert_reactivates_existing_revision() {
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    let first_revision = cat.doc(id).active_revision;
    cat.run(scan_of(&[("a.md", B_)]));
    let o = cat.run(scan_of(&[("a.md", A)]));

    assert!(o.new_revisions.is_empty(), "no duplicate revision is created (I4)");
    assert_eq!(o.reactivated_revisions.len(), 1);
    assert_eq!(o.reactivated_revisions[0].document_id, id);
    assert_eq!(o.reactivated_revisions[0].revision_id, first_revision);
    assert_eq!(cat.doc(id).revisions.len(), 2);
    assert_eq!(cat.doc(id).active_revision, first_revision);
    assert_eq!(o.observations[0].revision_id, first_revision);
}

// ---- rule 2: rename within one scan ---------------------------------------------------

#[test]
fn unique_hash_move_is_rename() {
    let mut cat = Catalog::new();
    // Outcomes are in path order, so look the document up by path rather than by position.
    let first = cat.run(scan_of(&[("old/a.md", A), ("keep.md", B_)]));
    let id = first.created.iter().find(|c| c.path == vp("old/a.md")).unwrap().document_id;
    let revision = cat.doc(id).active_revision;
    let o = cat.run(scan_of(&[("new/a-renamed.md", A), ("keep.md", B_)]));

    assert!(o.created.is_empty() && o.tombstones.is_empty() && o.new_revisions.is_empty());
    assert_eq!(o.renames.len(), 1);
    assert_eq!(o.renames[0].document_id, id);
    assert_eq!(o.renames[0].old_path, vp("old/a.md"));
    assert_eq!(o.renames[0].new_path, vp("new/a-renamed.md"));
    assert_eq!(cat.doc(id).path, vp("new/a-renamed.md"));
    assert_eq!(cat.doc(id).state, DocumentLifecycle::Live);
    assert_eq!(cat.doc(id).revisions.len(), 1, "a rename adds no revision");
    let moved = o.observations.iter().find(|ob| ob.observed_path == vp("new/a-renamed.md")).unwrap();
    assert_eq!((moved.document_id, moved.revision_id), (id, revision));
}

#[test]
fn duplicate_content_is_not_rename() {
    // Two new files share the bytes of one disappeared document: ambiguous, so no rename.
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("old.md", A)])).created[0].document_id;
    let o = cat.run(scan_of(&[("copy1.md", A), ("copy2.md", A)]));
    assert!(o.renames.is_empty());
    assert_eq!(o.created.len(), 2);
    assert_eq!(o.tombstones.len(), 1);
    assert_eq!(o.tombstones[0].document_id, id);

    // The mirror case: two disappeared documents with the same bytes and one new file.
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("x.md", A), ("y.md", A)]));
    let o = cat.run(scan_of(&[("z.md", A)]));
    assert!(o.renames.is_empty());
    assert_eq!(o.created.len(), 1);
    assert_eq!(o.tombstones.len(), 2);
}

#[test]
fn move_and_edit_creates_new_document() {
    // DEC-002: path and content changed together. The new document is mandatory and, with no
    // similarity measure configured, no hypothesis is produced.
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("old.md", A)])).created[0].document_id;
    let o = cat.run(scan_of(&[("new.md", B_)]));
    assert!(o.renames.is_empty());
    assert_eq!(o.created.len(), 1);
    assert_ne!(o.created[0].document_id, old);
    assert_eq!(o.tombstones.len(), 1);
    assert_eq!(o.tombstones[0].document_id, old);
    assert!(o.continuity_hypotheses.is_empty());
}

#[test]
fn a_copy_of_a_live_document_is_a_new_document_without_hypothesis() {
    let mut cat = Catalog::new();
    let a = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    let o = cat.run(scan_of(&[("a.md", A), ("a-copy.md", A)]));
    assert_eq!(o.created.len(), 1);
    assert_eq!(o.created[0].path, vp("a-copy.md"));
    assert!(o.renames.is_empty() && o.tombstones.is_empty());
    assert!(o.continuity_hypotheses.is_empty());
    assert_eq!(cat.doc(a).state, DocumentLifecycle::Live);
}

// ---- tombstones (DEC-001, I7, I8, I10) -----------------------------------------------

#[test]
fn delete_tombstones_and_keeps_revisions() {
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    cat.run(scan_of(&[("a.md", B_)]));
    let o = cat.run(scan_of(&[]));
    assert_eq!(o.tombstones.len(), 1);
    assert_eq!(o.tombstones[0].document_id, id);
    assert_eq!(o.tombstones[0].last_path, vp("a.md"));
    assert!(o.observations.is_empty(), "an absent file is not observed");
    assert_eq!(cat.doc(id).state, DocumentLifecycle::Tombstoned);
    assert_eq!(cat.doc(id).revisions.len(), 2, "revisions are retained");
}

#[test]
fn path_reappearance_does_not_revive_tombstone() {
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("stories/old.md", A)])).created[0].document_id;
    cat.run(scan_of(&[]));
    // A completely different file shows up at the old path.
    let o = cat.run(scan_of(&[("stories/old.md", B_)]));

    assert_eq!(o.created.len(), 1);
    assert_ne!(o.created[0].document_id, old, "a returning path never revives a DocumentId");
    assert!(o.new_revisions.is_empty() && o.reactivated_revisions.is_empty());
    assert_eq!(cat.doc(old).state, DocumentLifecycle::Tombstoned);
    assert_eq!(cat.doc(old).revisions.len(), 1, "the tombstone's history is untouched");
    assert_eq!(cat.live_at("stories/old.md").unwrap().document_id, o.created[0].document_id);
}

#[test]
fn reappearance_same_bytes_makes_revival_hypothesis_not_revival() {
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    let old_revision = cat.doc(old).active_revision;
    cat.run(scan_of(&[]));
    let o = cat.run(scan_of(&[("a.md", A)]));

    let new = o.created[0].document_id;
    assert_ne!(new, old, "identical bytes may be a copy, so identity is not revived");
    assert_eq!(o.continuity_hypotheses.len(), 1);
    let h = &o.continuity_hypotheses[0];
    assert_eq!((h.from(), h.to()), (old, new));
    assert_eq!(h.kind(), K::Revival);
    assert_eq!(h.rank(), ContinuityRank::High);
    assert_eq!(h.basis(), &[B::PathMatch, B::HashMatchRevision(old_revision)]);
    assert_eq!(h.review_state(), ReviewState::Unreviewed);
    assert_eq!(cat.doc(old).state, DocumentLifecycle::Tombstoned);
}

#[test]
fn reappearance_different_bytes_makes_new_document_and_path_reuse_hypothesis() {
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("inbox.md", A)])).created[0].document_id;
    cat.run(scan_of(&[]));
    let o = cat.run(scan_of(&[("inbox.md", C)]));
    let h = &o.continuity_hypotheses[0];
    assert_eq!(o.continuity_hypotheses.len(), 1);
    assert_eq!((h.from(), h.to()), (old, o.created[0].document_id));
    assert_eq!(h.kind(), K::PathReuse);
    assert_eq!(h.rank(), ContinuityRank::Low);
    assert_eq!(h.basis(), &[B::PathMatch]);
}

#[test]
fn new_path_matching_tombstone_revision_makes_medium_revival_hypothesis() {
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("old/a.md", A)])).created[0].document_id;
    let revision = cat.doc(old).active_revision;
    cat.run(scan_of(&[]));
    let o = cat.run(scan_of(&[("elsewhere/a.md", A)]));
    assert_eq!(o.created.len(), 1);
    assert_eq!(o.continuity_hypotheses.len(), 1);
    let h = &o.continuity_hypotheses[0];
    assert_eq!(h.kind(), K::Revival);
    assert_eq!(h.rank(), ContinuityRank::Medium);
    assert_eq!(h.basis(), &[B::HashMatchRevision(revision)]);
    assert_eq!((h.from(), h.to()), (old, o.created[0].document_id));
}

#[test]
fn a_hash_shared_by_several_tombstones_makes_no_hash_only_hypothesis() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("x.md", A), ("y.md", A)]));
    cat.run(scan_of(&[]));
    let o = cat.run(scan_of(&[("z.md", A)]));
    assert_eq!(o.created.len(), 1);
    assert!(o.continuity_hypotheses.is_empty(), "the match is not unique");
}

#[test]
fn path_and_hash_hypotheses_can_point_at_different_tombstones() {
    let mut cat = Catalog::new();
    let at_path = cat.run(scan_of(&[("p.md", A)])).created[0].document_id;
    cat.run(scan_of(&[]));
    let elsewhere = cat.run(scan_of(&[("q.md", B_)])).created[0].document_id;
    cat.run(scan_of(&[]));
    // New file at p.md with the bytes of the q.md tombstone.
    let o = cat.run(scan_of(&[("p.md", B_)]));
    let kinds: Vec<_> = o
        .continuity_hypotheses
        .iter()
        .map(|h| (h.from(), h.kind(), h.rank()))
        .collect();
    assert!(kinds.contains(&(at_path, K::PathReuse, ContinuityRank::Low)));
    assert!(kinds.contains(&(elsewhere, K::Revival, ContinuityRank::Medium)));
    assert_eq!(kinds.len(), 2);
}

#[test]
fn tombstone_is_terminal_without_judgement() {
    let mut cat = Catalog::new();
    let old = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    cat.run(scan_of(&[]));
    let old_state = cat.doc(old).clone();
    // The file comes back, changes, is reverted, vanishes, and returns again.
    for files in [
        vec![("a.md", A)],
        vec![("a.md", B_)],
        vec![("a.md", A)],
        vec![],
        vec![("a.md", A)],
    ] {
        let o = cat.run(scan_of(&files));
        let touched: Vec<DocumentId> = o
            .new_revisions
            .iter()
            .map(|n| n.document_id)
            .chain(o.reactivated_revisions.iter().map(|r| r.document_id))
            .chain(o.renames.iter().map(|r| r.document_id))
            .chain(o.tombstones.iter().map(|t| t.document_id))
            .chain(o.observations.iter().map(|ob| ob.document_id))
            .collect();
        assert!(!touched.contains(&old), "no automatic outcome may touch a tombstone");
    }
    let now = cat.doc(old);
    assert_eq!(now.state, DocumentLifecycle::Tombstoned);
    assert_eq!(now.path, old_state.path);
    assert_eq!(now.active_revision, old_state.active_revision);
    assert_eq!(now.revisions.len(), old_state.revisions.len());
}

#[test]
fn scan_sequence_delete_then_recreate_same_path_two_scans() {
    let mut cat = Catalog::new();
    let first = cat.run(scan_of(&[("n.md", A)])).created[0].document_id;
    let gone = cat.run(scan_of(&[]));
    assert_eq!(gone.tombstones[0].document_id, first);
    let back = cat.run(scan_of(&[("n.md", B_)]));
    let second = back.created[0].document_id;
    assert_ne!(first, second);
    assert_eq!(cat.tombstoned_at("n.md").len(), 1);
    assert_eq!(cat.live_at("n.md").unwrap().document_id, second);
    // And it stays that way on the next scans.
    assert!(is_empty(&cat.run(scan_of(&[("n.md", B_)]))));
}

// ---- DEC-008: unobserved is not absent -------------------------------------------------

#[test]
fn unreadable_file_does_not_tombstone() {
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("a.md", A), ("b.md", B_)])).created[0].document_id;
    let o = cat.run(scan_with(&[("b.md", B_)], &[("a.md", UnobservedReason::Unreadable)]));
    assert!(o.tombstones.is_empty());
    assert!(is_empty(&o));
    assert_eq!(cat.doc(id).state, DocumentLifecycle::Live);
    assert_eq!(cat.doc(id).revisions.len(), 1);
}

#[test]
fn unreadable_directory_does_not_tombstone_documents_beneath_it() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("locked/a.md", A), ("locked/deep/b.md", B_), ("open.md", C)]));
    let o = cat.run(scan_with(&[("open.md", C)], &[("locked", UnobservedReason::Unreadable)]));
    assert!(o.tombstones.is_empty());
    assert!(cat.live_at("locked/a.md").is_some());
    assert!(cat.live_at("locked/deep/b.md").is_some());
}

#[test]
fn symlink_replacing_a_directory_does_not_tombstone_its_documents() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("stories/old/a.md", A), ("stories/old/b.md", B_), ("stories/older/c.md", C)]));
    let o = cat.run(scan_with(
        &[("stories/older/c.md", C)],
        &[("stories/old", UnobservedReason::Symlink)],
    ));
    assert!(o.tombstones.is_empty());
    assert!(cat.live_at("stories/old/a.md").is_some());
    assert!(cat.live_at("stories/old/b.md").is_some());
}

#[test]
fn configuration_excluded_documents_are_not_tombstoned() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("notes/a.md", A), (".obsidian/x.md", B_), ("plain.txt", C)]));
    // Nothing is scanned any more: the first is simply not in the scan, the other two sit
    // under an ignored directory and behind an excluded extension.
    let o = cat.run(scan_of(&[]));
    let tombstoned: Vec<&str> = o
        .tombstones
        .iter()
        .map(|t| t.last_path.as_str())
        .collect();
    assert_eq!(tombstoned, vec!["notes/a.md"], "only a genuinely absent, scannable path is tombstoned");
    assert!(cat.live_at(".obsidian/x.md").is_some());
    assert!(cat.live_at("plain.txt").is_some());
}

#[test]
fn unobserved_path_records_no_observation() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("a.md", A), ("b.md", B_)]));
    let o = cat.run(scan_with(&[("b.md", B_)], &[("a.md", UnobservedReason::Unreadable)]));
    assert_eq!(o.observations.len(), 1);
    assert_eq!(o.observations[0].observed_path, vp("b.md"));
}

#[test]
fn unobserved_document_is_not_a_rename_candidate() {
    let mut cat = Catalog::new();
    let a = cat.run(scan_of(&[("a.md", A)])).created[0].document_id;
    // a.md is unobservable, and a new file with the same bytes appears elsewhere.
    let o = cat.run(scan_with(&[("copy.md", A)], &[("a.md", UnobservedReason::Unreadable)]));
    assert!(o.renames.is_empty());
    assert!(o.tombstones.is_empty());
    assert_eq!(o.created.len(), 1);
    assert_eq!(cat.doc(a).path, vp("a.md"));
    assert_eq!(cat.doc(a).state, DocumentLifecycle::Live);
}

#[test]
fn other_documents_are_still_tombstoned_next_to_an_unobserved_scope() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("locked/a.md", A), ("gone.md", B_), ("stays.md", C)]));
    let o = cat.run(scan_with(&[("stays.md", C)], &[("locked", UnobservedReason::Unreadable)]));
    assert_eq!(o.tombstones.len(), 1);
    assert_eq!(o.tombstones[0].last_path, vp("gone.md"));
    assert!(cat.live_at("locked/a.md").is_some());
}

#[test]
fn genuinely_deleted_document_is_tombstoned_once_the_directory_is_readable_again() {
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("locked/a.md", A)])).created[0].document_id;
    let blocked = cat.run(scan_with(&[], &[("locked", UnobservedReason::Unreadable)]));
    assert!(blocked.tombstones.is_empty());
    let readable = cat.run(scan_of(&[]));
    assert_eq!(readable.tombstones.len(), 1, "the late tombstone arrives once the path can be observed");
    assert_eq!(readable.tombstones[0].document_id, id);
}

// ---- oversized content (DEC-005) -------------------------------------------------------

fn oversized(bytes: &[u8]) -> FileContent {
    FileContent::Oversized { content_hash: ContentHash::of_raw_bytes(bytes), raw_len: bytes.len() as u64 }
}

#[test]
fn oversized_entry_counts_as_present_and_keeps_identity() {
    let mut cat = Catalog::new();
    let id = cat.run(scan_of(&[("big.md", A)])).created[0].document_id;

    // Same hash: unchanged. A different hash: a new revision carrying the oversized content.
    let mut scan = scan_of(&[]);
    scan.entries.push(entry("big.md", oversized(A)));
    assert!(is_empty(&cat.run(scan)));

    let mut scan = scan_of(&[]);
    scan.entries.push(entry("big.md", oversized(B_)));
    let o = cat.run(scan);
    assert!(o.tombstones.is_empty());
    assert_eq!(o.new_revisions.len(), 1);
    assert_eq!(o.new_revisions[0].document_id, id);
    assert!(matches!(o.new_revisions[0].content, FileContent::Oversized { .. }));

    // A brand-new oversized file becomes a document too.
    let mut scan = scan_of(&[]);
    scan.entries.push(entry("big.md", oversized(B_)));
    scan.entries.push(entry("huge.md", oversized(C)));
    let o = cat.run(scan);
    assert_eq!(o.created.len(), 1);
    assert_eq!(o.created[0].path, vp("huge.md"));
}

// ---- input validation ------------------------------------------------------------------

#[test]
fn a_scan_for_another_root_is_refused() {
    let mut scan = scan_of(&[("a.md", A)]);
    scan.source_root_id = SourceRootId::from_uuid(Uuid::from_u128(99));
    let previous = PreviousState { source_root_id: root_id(), documents: vec![] };
    let err = match_identity(&previous, scan, &IdentityConfig::default(), &mut SequentialIds::new())
        .unwrap_err();
    assert!(matches!(err, IdentityError::RootMismatch { .. }));
}

#[test]
fn corrupt_previous_state_is_refused() {
    let mut cat = Catalog::new();
    cat.run(scan_of(&[("a.md", A)]));
    let ids = &mut SequentialIds::new();

    // Two live documents at the same path.
    let mut dup = cat.previous();
    let mut twin = dup.documents[0].clone();
    twin.document_id = DocumentId::from_uuid(Uuid::from_u128(5));
    dup.documents.push(twin);
    let err = match_identity(&dup, scan_of(&[("a.md", A)]), &IdentityConfig::default(), ids).unwrap_err();
    assert!(matches!(err, IdentityError::DuplicateLivePath(_)));

    // An active revision the document does not have.
    let mut bad = cat.previous();
    bad.documents[0].active_revision = RevisionId::from_uuid(Uuid::from_u128(6));
    let err = match_identity(&bad, scan_of(&[("a.md", A)]), &IdentityConfig::default(), ids).unwrap_err();
    assert!(matches!(err, IdentityError::UnknownActiveRevision(_)));
}

// ---- determinism (P2) ------------------------------------------------------------------

#[test]
fn clean_scan_is_reproducible_and_input_order_does_not_matter() {
    let files: [(&str, &[u8]); 4] = [("b.md", B_), ("a/z.md", C), ("a/y.md", A), ("c.md", A)];
    let shape = |o: &ScanOutcome| -> Vec<(String, ContentHash)> {
        o.created.iter().map(|c| (c.path.as_str().to_string(), *c.content.content_hash())).collect()
    };
    let first = Catalog::new().run(scan_of(&files));
    let mut reversed = files;
    reversed.reverse();
    let second = Catalog::new().run(scan_of(&reversed));
    assert_eq!(shape(&first), shape(&second));
    let paths: Vec<_> = shape(&first).into_iter().map(|(p, _)| p).collect();
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted, "outcomes are in path order");
}

// ---- a state machine over random scan sequences ----------------------------------------

const PATHS: [&str; 5] = ["a.md", "b.md", "c/d.md", "c/e.md", "f.md"];
const CONTENTS: [&[u8]; 3] = [A, B_, C];

fn step_strategy() -> impl Strategy<Value = (Vec<Option<usize>>, bool)> {
    (proptest::collection::vec(proptest::option::of(0usize..3), PATHS.len()), any::<bool>())
}

proptest! {
    /// Whatever sequence of scans happens, the catalog keeps its promises:
    /// one live document per path, tombstones never change, revisions are unique per
    /// document (I4), every present file ends up with a live document, and a document is
    /// tombstoned only if its path had no entry in that scan and was observable (DEC-008).
    #[test]
    fn random_scan_sequences_keep_every_identity_invariant(
        steps in proptest::collection::vec(step_strategy(), 1..12)
    ) {
        let mut cat = Catalog::new();
        for (assignment, directory_c_blocked) in steps {
            let mut files: Vec<(&str, &[u8])> = Vec::new();
            for (i, choice) in assignment.iter().enumerate() {
                if let Some(c) = choice {
                    // While `c/` is blocked its files are not seen.
                    if directory_c_blocked && PATHS[i].starts_with("c/") {
                        continue;
                    }
                    files.push((PATHS[i], CONTENTS[*c]));
                }
            }
            let blocked: &[(&str, UnobservedReason)] =
                if directory_c_blocked { &[("c", UnobservedReason::Unreadable)] } else { &[] };
            let before: Vec<KnownDocument> = cat.docs.clone();
            let present: Vec<&str> = files.iter().map(|(p, _)| *p).collect();
            let outcome = cat.run(scan_with(&files, blocked));

            // Tombstoned documents are frozen.
            for old in before.iter().filter(|d| d.state == DocumentLifecycle::Tombstoned) {
                let now = cat.doc(old.document_id);
                prop_assert_eq!(now.state, DocumentLifecycle::Tombstoned);
                prop_assert_eq!(&now.path, &old.path);
                prop_assert_eq!(now.revisions.len(), old.revisions.len());
                prop_assert_eq!(now.active_revision, old.active_revision);
            }
            // A tombstone appears only for an absent, observable path.
            for t in &outcome.tombstones {
                prop_assert!(!present.contains(&t.last_path.as_str()));
                prop_assert!(!(directory_c_blocked && t.last_path.as_str().starts_with("c/")));
            }
            // At most one live document per path; every present file has one.
            let live: Vec<&str> = cat
                .docs.iter()
                .filter(|d| d.state == DocumentLifecycle::Live)
                .map(|d| d.path.as_str())
                .collect();
            let mut unique = live.clone();
            unique.sort_unstable();
            unique.dedup();
            prop_assert_eq!(live.len(), unique.len());
            for p in &present {
                prop_assert!(live.contains(p));
            }
            // Revisions are unique per document, and the active one belongs to it.
            for d in &cat.docs {
                let mut hashes: Vec<_> = d.revisions.iter().map(|r| r.content_hash).collect();
                let n = hashes.len();
                hashes.sort_by_key(|h| *h.digest());
                hashes.dedup();
                prop_assert_eq!(hashes.len(), n);
                prop_assert!(d.revisions.iter().any(|r| r.revision_id == d.active_revision));
            }
            // A live document at a present path carries that file's content.
            for (p, bytes) in &files {
                let d = cat.live_at(p).unwrap();
                let active = d.revisions.iter().find(|r| r.revision_id == d.active_revision).unwrap();
                prop_assert_eq!(active.content_hash, ContentHash::of_raw_bytes(bytes));
            }
        }
    }
}

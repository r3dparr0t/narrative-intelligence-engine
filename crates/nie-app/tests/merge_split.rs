//! Entity and motif merge/split end to end (DEC-029): accepted records
//! merge by a recorded judgement and search reads through the group
//! transitively; split moves selected mentions/occurrences onto a fresh
//! accepted record, superseding nothing and deleting nothing; extraction
//! afterwards absorbs into the split record instead of duplicating it.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use nie_app::{
    AppConfig, EntityId, EntityKind, HumanJudgement, MentionId, MotifId, OccurrenceId, ReviewState,
    SearchFilters, Workspace,
};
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

    fn write(&self, name: &str, text: &str) {
        fs::write(self.base.join("vault").join(name), text).unwrap();
    }

    fn ingest(&self) {
        self.ws.start_job().unwrap();
        assert!(
            self.ws.jobs().wait_idle(Duration::from_secs(30)),
            "the ingest job finishes"
        );
    }

    fn setup(&self, files: &[(&str, &str)]) {
        let vault = self.vault(files);
        self.ws.switch_vault(&vault).unwrap();
        self.ingest();
        self.ws.extract_entities().unwrap();
    }

    fn accept_entity(&self, name: &str, kind: EntityKind) -> EntityId {
        let candidate = self
            .ws
            .entity_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.name == name && candidate.kind == kind)
            .unwrap_or_else(|| panic!("{name} ({kind:?}) proposed"));
        self.ws
            .accept_entity_candidate(candidate.id, None, &judgement())
            .unwrap()
            .id()
    }

    fn accept_motif(&self, label_part: &str) -> MotifId {
        let candidate = self
            .ws
            .motif_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.label.contains(label_part))
            .unwrap_or_else(|| panic!("motif {label_part} proposed"));
        self.ws
            .accept_motif_candidate(candidate.id, None, &judgement())
            .unwrap()
            .id()
    }

    fn entity_filter_paths(&self, entity: EntityId) -> Vec<String> {
        let mut paths: Vec<String> = self
            .ws
            .search_filtered_by(
                "کتاب",
                &SearchFilters {
                    entity: Some(entity),
                    ..SearchFilters::default()
                },
            )
            .unwrap()
            .hits
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        paths.sort();
        paths
    }

    fn motif_filter_paths(&self, motif: MotifId) -> Vec<String> {
        let mut paths: Vec<String> = self
            .ws
            .search_filtered_by(
                "کتاب",
                &SearchFilters {
                    motif: Some(motif),
                    ..SearchFilters::default()
                },
            )
            .unwrap()
            .hits
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        paths.sort();
        paths
    }
}

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", None).unwrap()
}

#[test]
fn merged_entities_filter_together_transitively_and_unmerge_restores() {
    let fx = Fx::new();
    fx.setup(&[
        (
            "a.md",
            "---\ncharacter: ایرج\nplace: مشهد\n---\nکتاب و [[مشهد]] و [[مشهد]] و [[مشهد]]\n",
        ),
        ("b.md", "---\ncharacter: آقای ایرج\n---\nکتاب دیگری\n"),
        ("c.md", "---\ncharacter: دکتر\n---\nکتاب سوم\n"),
        ("d.md", "کتاب بی‌ربط\n"),
    ]);
    let iraj = fx.accept_entity("ایرج", EntityKind::Character);
    let agha = fx.accept_entity("آقای ایرج", EntityKind::Character);
    let doctor = fx.accept_entity("دکتر", EntityKind::Character);
    fx.accept_entity("مشهد", EntityKind::Place);

    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md"]);

    // Merging with itself, and merging an unknown entity, are refused.
    assert!(fx.ws.merge_entities(iraj, iraj, &judgement()).is_err());
    let unknown = EntityId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(fx.ws.merge_entities(iraj, unknown, &judgement()).is_err());

    // ایرج = آقای ایرج, and آقای ایرج = دکتر: the group is transitive,
    // so filtering by any member covers every member's documents.
    let first = fx.ws.merge_entities(iraj, agha, &judgement()).unwrap();
    assert!(fx.ws.merge_entities(agha, iraj, &judgement()).is_err());
    let second = fx.ws.merge_entities(agha, doctor, &judgement()).unwrap();
    for entity in [iraj, agha, doctor] {
        assert_eq!(
            fx.entity_filter_paths(entity),
            vec!["a.md", "b.md", "c.md"],
            "filtering by {entity} covers the whole group"
        );
    }

    // Annotation names the entity actually present in the document, and
    // a group member sorts first even when another entity is mentioned
    // more: a.md mentions مشهد four times and ایرج once, but filtering
    // by آقای ایرج must still surface ایرج first on that hit.
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                entity: Some(agha),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    let a = results.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert_eq!(a.entities[0].entity_id, iraj, "{:?}", a.entities);
    let b = results.hits.iter().find(|hit| hit.path == "b.md").unwrap();
    assert_eq!(b.entities.len(), 1);
    assert_eq!(b.entities[0].label, "آقای ایرج");

    // Detail shows merge partners and the judgement history.
    let detail = fx.ws.entity_detail(iraj).unwrap().unwrap();
    assert_eq!(detail.links.len(), 1);
    assert_eq!(detail.links[0].other_label, "آقای ایرج");
    assert!(!detail.links[0].link.is_superseded());
    assert_eq!(detail.judgements.len(), 1);
    assert_eq!(detail.judgements[0].kind().as_str(), "merge");
    assert_eq!(detail.judgements[0].decided_by(), "منوچهر");

    // Unmerging the second link narrows the group again; unmerging it
    // twice is refused, and the superseded link stays in the history.
    fx.ws.unmerge_entity(second.id(), &judgement()).unwrap();
    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md", "b.md"]);
    assert_eq!(fx.entity_filter_paths(doctor), vec!["c.md"]);
    assert!(fx.ws.unmerge_entity(second.id(), &judgement()).is_err());
    let detail = fx.ws.entity_detail(agha).unwrap().unwrap();
    assert_eq!(detail.links.len(), 2);
    assert!(detail.links.iter().any(|link| link.link.is_superseded()));
    let kinds: Vec<&str> = detail
        .judgements
        .iter()
        .map(|judgement| judgement.kind().as_str())
        .collect();
    assert_eq!(kinds, vec!["merge", "merge", "unmerge"]);

    // After unmerging, the pair can merge again under a fresh link.
    fx.ws.unmerge_entity(first.id(), &judgement()).unwrap();
    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md"]);
    fx.ws.merge_entities(iraj, agha, &judgement()).unwrap();
    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md", "b.md"]);
}

#[test]
fn entity_merge_allows_a_kind_mismatch() {
    // The same person accepted once as a character and once as a
    // person (DEC-023's duplicate-kind queue): merging is how the
    // author says they are one, so kinds need not match and both
    // records keep theirs.
    let fx = Fx::new();
    fx.setup(&[
        ("a.md", "---\ncharacter: ایرج\n---\nکتاب\n"),
        ("b.md", "---\nperson: ایرج\n---\nکتاب\n"),
    ]);
    let character = fx.accept_entity("ایرج", EntityKind::Character);
    let person = fx.accept_entity("ایرج", EntityKind::Person);
    fx.ws
        .merge_entities(character, person, &judgement())
        .unwrap();
    assert_eq!(fx.entity_filter_paths(character), vec!["a.md", "b.md"]);
    assert_eq!(fx.entity_filter_paths(person), vec!["a.md", "b.md"]);
    let kinds: Vec<EntityKind> = fx
        .ws
        .entities()
        .unwrap()
        .iter()
        .map(|record| record.entity.kind())
        .collect();
    assert!(kinds.contains(&EntityKind::Character));
    assert!(kinds.contains(&EntityKind::Person));
}

#[test]
fn split_entity_moves_selected_mentions_only_and_extraction_absorbs() {
    let fx = Fx::new();
    fx.setup(&[
        (
            "a.md",
            "---\ncharacter: ایرج\n---\nکتاب و [[ایرج]] اینجاست.\n",
        ),
        ("b.md", "---\ncharacter: ایرج\n---\nکتاب دیگری\n"),
        ("c.md", "---\ncharacter: دکتر\n---\nکتاب سوم\n"),
    ]);
    let iraj = fx.accept_entity("ایرج", EntityKind::Character);
    // دکتر is rejected: splitting onto that name must not resurrect it.
    let doctor = fx
        .ws
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == "دکتر")
        .unwrap();
    fx.ws
        .reject_entity_candidate(doctor.id, &judgement())
        .unwrap();

    let detail = fx.ws.entity_detail(iraj).unwrap().unwrap();
    assert_eq!(detail.mentions.len(), 3, "{:?}", detail.mentions);
    let in_b: Vec<_> = detail
        .mentions
        .iter()
        .filter(|mention| mention.document_path.as_str() == "b.md")
        .map(|mention| MentionId::from_stored(mention.id).unwrap())
        .collect();
    assert_eq!(in_b.len(), 1);
    let all: Vec<_> = detail
        .mentions
        .iter()
        .map(|mention| MentionId::from_stored(mention.id).unwrap())
        .collect();

    // Split-none, split-all, a rejected label, and an unknown mention
    // are all refused; nothing moves.
    assert!(fx
        .ws
        .split_entity(iraj, "آقای ایرج", EntityKind::Character, &[], &judgement())
        .is_err());
    assert!(fx
        .ws
        .split_entity(iraj, "آقای ایرج", EntityKind::Character, &all, &judgement())
        .is_err());
    assert!(fx
        .ws
        .split_entity(iraj, "دکتر", EntityKind::Character, &in_b, &judgement())
        .is_err());
    assert!(fx
        .ws
        .split_entity(
            iraj,
            "آقای ایرج",
            EntityKind::Character,
            &[MentionId::from_stored(9999).unwrap()],
            &judgement()
        )
        .is_err());
    assert_eq!(
        fx.ws.entity_detail(iraj).unwrap().unwrap().mentions.len(),
        3
    );

    // Move b.md's mention onto a fresh accepted entity.
    let (agha, link) = fx
        .ws
        .split_entity(
            iraj,
            "آقای ایرج",
            EntityKind::Character,
            &in_b,
            &judgement(),
        )
        .unwrap();
    assert_eq!(link.kind().as_str(), "split");
    let original = fx.ws.entity_detail(iraj).unwrap().unwrap();
    assert_eq!(original.mentions.len(), 2);
    assert!(original
        .mentions
        .iter()
        .all(|mention| mention.document_path.as_str() == "a.md"));
    let branch = fx.ws.entity_detail(agha.id()).unwrap().unwrap();
    assert_eq!(branch.mentions.len(), 1);
    assert_eq!(branch.mentions[0].document_path.as_str(), "b.md");
    // The moved mention keeps its exact evidence and provenance.
    assert!(branch.mentions[0].evidence_text.contains("ایرج"));
    // Both histories record the split; the link names the other side.
    for detail in [&original, &branch] {
        assert_eq!(detail.links.len(), 1);
        assert_eq!(detail.judgements.len(), 1);
        assert_eq!(detail.judgements[0].kind().as_str(), "split");
    }
    assert_eq!(original.links[0].other_label, "آقای ایرج");
    assert_eq!(branch.links[0].other_label, "ایرج");
    // A split link cannot be unmerged.
    assert!(fx.ws.unmerge_entity(link.id(), &judgement()).is_err());

    // Counts and search follow the move.
    let counts: Vec<(String, usize)> = fx
        .ws
        .entities()
        .unwrap()
        .iter()
        .map(|record| (record.entity.label().to_string(), record.mention_count))
        .collect();
    assert!(counts.contains(&("ایرج".to_string(), 2)), "{counts:?}");
    assert!(counts.contains(&("آقای ایرج".to_string(), 1)), "{counts:?}");
    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md"]);
    assert_eq!(fx.entity_filter_paths(agha.id()), vec!["b.md"]);

    // Splitting onto an already accepted label+kind is refused (merge
    // is the way to join those), as is moving a mention the entity no
    // longer owns.
    let remaining: Vec<_> = original
        .mentions
        .iter()
        .map(|mention| MentionId::from_stored(mention.id).unwrap())
        .collect();
    assert!(fx
        .ws
        .split_entity(
            iraj,
            "آقای ایرج",
            EntityKind::Character,
            &remaining[..1],
            &judgement()
        )
        .is_err());
    assert!(fx
        .ws
        .split_entity(
            iraj,
            "ایرجِ دیگر",
            EntityKind::Character,
            &in_b,
            &judgement()
        )
        .is_err());

    // Extraction afterwards: a new note naming آقای ایرج absorbs into
    // the split entity — no pending candidate, no duplicate entity —
    // and a new ایرج mention still lands on the original.
    fx.write("d.md", "---\ncharacter: آقای ایرج\n---\nکتاب چهارم\n");
    fx.write("e.md", "---\ncharacter: ایرج\n---\nکتاب پنجم\n");
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let pending = fx
        .ws
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending
            .iter()
            .any(|candidate| candidate.name == "آقای ایرج"),
        "split label resurfaced: {pending:?}"
    );
    assert_eq!(fx.ws.entities().unwrap().len(), 2);
    assert_eq!(fx.entity_filter_paths(agha.id()), vec!["b.md", "d.md"]);
    assert_eq!(fx.entity_filter_paths(iraj), vec!["a.md", "e.md"]);
}

#[test]
fn motif_merge_split_filter_and_extraction() {
    let fx = Fx::new();
    fx.setup(&[
        ("a.md", "---\nmotif: سایهٔ خط‌خطی\n---\nکتاب\n"),
        ("a2.md", "---\nmotif: سایهٔ خط‌خطی\n---\nکتاب\n"),
        ("b.md", "---\nmotif: قاب خالی\n---\nکتاب\n"),
        ("c.md", "کتاب بی‌ربط\n"),
    ]);
    let shadow = fx.accept_motif("سایه");
    let frame = fx.accept_motif("قاب");

    assert_eq!(fx.motif_filter_paths(shadow), vec!["a.md", "a2.md"]);
    let link = fx.ws.merge_motifs(shadow, frame, &judgement()).unwrap();
    assert_eq!(fx.motif_filter_paths(shadow), vec!["a.md", "a2.md", "b.md"]);
    assert_eq!(fx.motif_filter_paths(frame), vec!["a.md", "a2.md", "b.md"]);
    // Annotation names the motif actually occurring in the document.
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                motif: Some(frame),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    let a = results.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert_eq!(a.motifs.len(), 1);
    assert_eq!(a.motifs[0].motif_id, shadow);

    fx.ws.unmerge_motif(link.id(), &judgement()).unwrap();
    assert_eq!(fx.motif_filter_paths(shadow), vec!["a.md", "a2.md"]);
    assert!(fx.ws.unmerge_motif(link.id(), &judgement()).is_err());

    // Split one occurrence onto a fresh motif.
    let detail = fx.ws.motif_detail(shadow).unwrap().unwrap();
    assert_eq!(detail.occurrences.len(), 2, "{:?}", detail.occurrences);
    let in_a2: Vec<_> = detail
        .occurrences
        .iter()
        .filter(|occurrence| occurrence.document_path.as_str() == "a2.md")
        .map(|occurrence| OccurrenceId::from_stored(occurrence.id).unwrap())
        .collect();
    let all: Vec<_> = detail
        .occurrences
        .iter()
        .map(|occurrence| OccurrenceId::from_stored(occurrence.id).unwrap())
        .collect();
    assert!(fx
        .ws
        .split_motif(shadow, "سایهٔ دیگر", &[], &judgement())
        .is_err());
    assert!(fx
        .ws
        .split_motif(shadow, "سایهٔ دیگر", &all, &judgement())
        .is_err());
    assert!(fx
        .ws
        .split_motif(shadow, "قاب خالی", &in_a2, &judgement())
        .is_err());
    let (other, split_link) = fx
        .ws
        .split_motif(shadow, "سایهٔ دیگر", &in_a2, &judgement())
        .unwrap();
    assert_eq!(split_link.kind().as_str(), "split");
    assert_eq!(fx.motif_filter_paths(shadow), vec!["a.md"]);
    assert_eq!(fx.motif_filter_paths(other.id()), vec!["a2.md"]);
    let branch = fx.ws.motif_detail(other.id()).unwrap().unwrap();
    assert_eq!(branch.occurrences.len(), 1);
    assert_eq!(branch.judgements.len(), 1);
    assert_eq!(branch.judgements[0].kind().as_str(), "split");

    // Extraction afterwards absorbs into the split motif.
    fx.write("d.md", "---\nmotif: سایهٔ دیگر\n---\nکتاب\n");
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let pending = fx
        .ws
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending
            .iter()
            .any(|candidate| candidate.label.contains("دیگر")),
        "split label resurfaced: {pending:?}"
    );
    assert_eq!(fx.motif_filter_paths(other.id()), vec!["a2.md", "d.md"]);
}

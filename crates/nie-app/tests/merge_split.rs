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

// ---- relation merge/split (DEC-032) ---------------------------------------------------

use nie_app::{RelationEvidenceId, RelationId};

/// A fake Ollama answering every generate request with `response`.
fn fake_generate_ollama(response: &'static str) -> String {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            let mut body_len = None;
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buffer[..n]);
                        if body_len.is_none() {
                            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                                body_len = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                                    .map(|len| end + 4 + len);
                            }
                        }
                        if body_len.is_some_and(|total| request.len() >= total) {
                            break;
                        }
                    }
                }
            }
            let body = format!(
                "{{\"response\":{},\"done\":true}}",
                serde_json::to_string(response).unwrap()
            );
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.flush();
        }
    });
    address
}

impl Fx {
    fn setup_model(&self, files: &[(&str, &str)], response: &'static str) {
        let vault = self.vault(files);
        self.ws.switch_vault(&vault).unwrap();
        self.ingest();
        let address = fake_generate_ollama(response);
        self.ws.change_ollama_address(Some(address)).unwrap();
        self.ws
            .change_ollama_model(Some("fake-model".to_string()))
            .unwrap();
        self.ws.extract_entities().unwrap();
    }

    fn accept_relation(&self, subject: &str, predicate: &str) -> RelationId {
        let candidate = self
            .ws
            .relation_candidates(Some(ReviewState::Unreviewed))
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.subject_name == subject && candidate.predicate == predicate)
            .unwrap_or_else(|| panic!("{subject} — {predicate} proposed"));
        self.ws
            .accept_relation_candidate(candidate.id, None, &judgement())
            .unwrap()
            .id()
    }

    fn relation_filter_paths(&self, predicate: &str) -> Vec<String> {
        let mut paths: Vec<String> = self
            .ws
            .search_filtered_by(
                "کتاب",
                &SearchFilters {
                    relation_type: Some(predicate.to_string()),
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

#[test]
fn merged_relations_filter_together_and_unmerge_restores() {
    let fx = Fx::new();
    fx.setup_model(
        &[
            ("a.md", "کتاب ایرج در تهران زندگی می‌کرد.\n"),
            ("b.md", "کتاب آقای ایرج در تهران ساکن بود.\n"),
            ("c.md", "کتاب دکتر در مشهد ساکن بود.\n"),
            ("d.md", "کتاب بی‌ربط ماند.\n"),
        ],
        r#"{"entities":[],"relations":[
            {"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"},
            {"subject":"آقای ایرج","predicate":"ساکن است در","object":"تهران","evidence":"آقای ایرج در تهران ساکن بود"},
            {"subject":"دکتر","predicate":"ساکن است در","object":"مشهد","evidence":"دکتر در مشهد ساکن بود"}
        ]}"#,
    );
    let lives = fx.accept_relation("ایرج", "زندگی می‌کند در");
    let resident = fx.accept_relation("آقای ایرج", "ساکن است در");
    fx.accept_relation("دکتر", "ساکن است در");

    assert_eq!(fx.relation_filter_paths("زندگی می‌کند در"), vec!["a.md"]);
    assert_eq!(
        fx.relation_filter_paths("ساکن است در"),
        vec!["b.md", "c.md"]
    );

    // Merging with itself, and merging an unknown relation, are refused.
    assert!(fx.ws.merge_relations(lives, lives, &judgement()).is_err());
    let unknown = RelationId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(fx.ws.merge_relations(lives, unknown, &judgement()).is_err());

    // The same fact under two wordings merges, and the author chose
    // predicate-level synonymy everywhere (DEC-032 amendment,
    // 2026-12-29): filtering by either predicate covers both
    // documents and دکتر's third relation under «ساکن است در» too,
    // though it was never merged itself.
    let link = fx
        .ws
        .merge_relations(lives, resident, &judgement())
        .unwrap();
    assert!(fx
        .ws
        .merge_relations(resident, lives, &judgement())
        .is_err());
    assert_eq!(
        fx.relation_filter_paths("زندگی می‌کند در"),
        vec!["a.md", "b.md", "c.md"]
    );
    assert_eq!(
        fx.relation_filter_paths("ساکن است در"),
        vec!["a.md", "b.md", "c.md"]
    );

    // Annotation names the relation actually evidenced in the
    // document, never its merge partner or a synonym's record, and
    // the filtered group sorts first.
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                relation_type: Some("زندگی می‌کند در".to_string()),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    let b = results.hits.iter().find(|hit| hit.path == "b.md").unwrap();
    assert_eq!(b.relations.len(), 1);
    assert_eq!(b.relations[0].relation_id, resident);
    assert_eq!(b.relations[0].subject, "آقای ایرج");
    // The third relation, covered only through predicate synonymy,
    // is annotated as itself.
    let c = results.hits.iter().find(|hit| hit.path == "c.md").unwrap();
    assert_eq!(c.relations.len(), 1);
    assert_eq!(c.relations[0].subject, "دکتر");
    assert_eq!(c.relations[0].predicate, "ساکن است در");

    // The dropdown values name the merged predicates together.
    let values = fx.ws.search_filter_values().unwrap();
    let lives_group = values
        .relation_type_groups
        .iter()
        .find(|group| group.predicate == "زندگی می‌کند در")
        .expect("predicate listed");
    assert_eq!(lives_group.merged_with, vec!["ساکن است در".to_string()]);

    // Detail shows the merge partner and the judgement history.
    let detail = fx.ws.relation_detail(lives).unwrap().unwrap();
    assert_eq!(detail.evidence.len(), 1);
    assert_eq!(detail.links.len(), 1);
    assert_eq!(detail.links[0].other_subject, "آقای ایرج");
    assert_eq!(detail.links[0].other_predicate, "ساکن است در");
    assert!(!detail.links[0].link.is_superseded());
    assert_eq!(detail.judgements.len(), 1);
    assert_eq!(detail.judgements[0].kind().as_str(), "merge");
    assert_eq!(detail.judgements[0].decided_by(), "منوچهر");

    // Extraction afterwards proposing either merged variant absorbs
    // into the accepted records: no pending candidate, no duplicate
    // relation.
    fx.ws.extract_entities().unwrap();
    assert_eq!(fx.ws.relations().unwrap().len(), 3);
    let pending = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(pending.is_empty(), "merged variant resurfaced: {pending:?}");

    // Unmerging narrows the filter again; twice is refused, and the
    // superseded link stays in the history. The pair may merge again.
    fx.ws.unmerge_relation(link.id(), &judgement()).unwrap();
    assert_eq!(fx.relation_filter_paths("زندگی می‌کند در"), vec!["a.md"]);
    assert!(fx.ws.unmerge_relation(link.id(), &judgement()).is_err());
    let detail = fx.ws.relation_detail(lives).unwrap().unwrap();
    assert_eq!(detail.links.len(), 1);
    assert!(detail.links[0].link.is_superseded());
    let kinds: Vec<&str> = detail
        .judgements
        .iter()
        .map(|judgement| judgement.kind().as_str())
        .collect();
    assert_eq!(kinds, vec!["merge", "unmerge"]);
    fx.ws
        .merge_relations(lives, resident, &judgement())
        .unwrap();
    assert_eq!(
        fx.relation_filter_paths("زندگی می‌کند در"),
        vec!["a.md", "b.md", "c.md"]
    );
}

#[test]
fn split_relation_moves_selected_evidence_only_and_extraction_absorbs() {
    let fx = Fx::new();
    fx.setup_model(
        &[
            ("a.md", "کتاب ایرج در تهران زندگی می‌کرد.\n"),
            ("a2.md", "کتاب ایرج در تهران زندگی می‌کرد و می‌خندید.\n"),
            ("c.md", "کتاب دکتر در مشهد ساکن بود.\n"),
        ],
        r#"{"entities":[],"relations":[
            {"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"},
            {"subject":"آقای ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"آقای ایرج در تهران زندگی می‌کرد"},
            {"subject":"دکتر","predicate":"ساکن است در","object":"مشهد","evidence":"دکتر در مشهد ساکن بود"}
        ]}"#,
    );
    let lives = fx.accept_relation("ایرج", "زندگی می‌کند در");
    // دکتر's relation is rejected: splitting onto that triple must
    // not resurrect it.
    let doctor = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.subject_name == "دکتر")
        .unwrap();
    fx.ws
        .reject_relation_candidate(doctor.id, &judgement())
        .unwrap();

    let detail = fx.ws.relation_detail(lives).unwrap().unwrap();
    assert_eq!(detail.evidence.len(), 2, "{:?}", detail.evidence);
    let in_a2: Vec<_> = detail
        .evidence
        .iter()
        .filter(|evidence| evidence.document_path.as_str() == "a2.md")
        .map(|evidence| RelationEvidenceId::from_stored(evidence.id).unwrap())
        .collect();
    assert_eq!(in_a2.len(), 1);
    let all: Vec<_> = detail
        .evidence
        .iter()
        .map(|evidence| RelationEvidenceId::from_stored(evidence.id).unwrap())
        .collect();

    // Split-none, split-all, a rejected triple, the same triple, and
    // an unknown evidence row are all refused; nothing moves.
    for (subject, predicate, object, moved) in [
        ("آقای ایرج", "زندگی می‌کند در", "تهران", &[][..]),
        ("آقای ایرج", "زندگی می‌کند در", "تهران", &all[..]),
        ("دکتر", "ساکن است در", "مشهد", &in_a2[..]),
        ("ایرج", "زندگی می‌کند در", "تهران", &in_a2[..]),
    ] {
        assert!(
            fx.ws
                .split_relation(lives, subject, predicate, object, moved, &judgement())
                .is_err(),
            "{subject} — {predicate} — {object}"
        );
    }
    assert!(fx
        .ws
        .split_relation(
            lives,
            "آقای ایرج",
            "زندگی می‌کند در",
            "تهران",
            &[RelationEvidenceId::from_stored(9999).unwrap()],
            &judgement()
        )
        .is_err());
    assert_eq!(
        fx.ws
            .relation_detail(lives)
            .unwrap()
            .unwrap()
            .evidence
            .len(),
        2
    );

    // Move a2.md's evidence onto a fresh accepted relation.
    let (branch, link) = fx
        .ws
        .split_relation(
            lives,
            "آقای ایرج",
            "زندگی می‌کند در",
            "تهران",
            &in_a2,
            &judgement(),
        )
        .unwrap();
    assert_eq!(link.kind().as_str(), "split");
    let original = fx.ws.relation_detail(lives).unwrap().unwrap();
    assert_eq!(original.evidence.len(), 1);
    assert_eq!(original.evidence[0].document_path.as_str(), "a.md");
    let split = fx.ws.relation_detail(branch.id()).unwrap().unwrap();
    assert_eq!(split.evidence.len(), 1);
    assert_eq!(split.evidence[0].document_path.as_str(), "a2.md");
    assert!(split.evidence[0].evidence_text.contains("ایرج"));
    for detail in [&original, &split] {
        assert_eq!(detail.links.len(), 1);
        assert_eq!(detail.judgements.len(), 1);
        assert_eq!(detail.judgements[0].kind().as_str(), "split");
    }
    assert_eq!(original.links[0].other_subject, "آقای ایرج");
    assert_eq!(split.links[0].other_subject, "ایرج");
    // A split link cannot be unmerged.
    assert!(fx.ws.unmerge_relation(link.id(), &judgement()).is_err());

    // Counts follow the move.
    let counts: Vec<(String, usize)> = fx
        .ws
        .relations()
        .unwrap()
        .iter()
        .map(|record| (record.relation.subject().to_string(), record.evidence_count))
        .collect();
    assert!(counts.contains(&("ایرج".to_string(), 1)), "{counts:?}");
    assert!(counts.contains(&("آقای ایرج".to_string(), 1)), "{counts:?}");

    // Extraction afterwards: a new note with the split triple absorbs
    // into the split relation — no pending candidate, no duplicate.
    fx.write("a3.md", "کتاب آقای ایرج در تهران زندگی می‌کرد.\n");
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let pending = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending
            .iter()
            .any(|candidate| candidate.subject_name == "آقای ایرج"),
        "split triple resurfaced: {pending:?}"
    );
    assert_eq!(fx.ws.relations().unwrap().len(), 2);
    let split = fx.ws.relation_detail(branch.id()).unwrap().unwrap();
    assert!(
        split
            .evidence
            .iter()
            .any(|evidence| evidence.document_path.as_str() == "a3.md"),
        "new evidence absorbed into the split relation: {:?}",
        split.evidence
    );
}

#[test]
fn extraction_absorbs_the_edited_predicate_of_an_accepted_relation() {
    // The author edits the predicate at accept time (DEC-023); the
    // model later proposing the edited wording is the same accepted
    // relation, not a new candidate to judge again.
    let fx = Fx::new();
    fx.setup_model(
        &[("a.md", "کتاب ایرج در تهران زندگی می‌کرد.\n")],
        r#"{"entities":[],"relations":[
            {"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"},
            {"subject":"ایرج","predicate":"ساکن است در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"}
        ]}"#,
    );
    let candidate = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.predicate == "زندگی می‌کند در")
        .unwrap();
    fx.ws
        .accept_relation_candidate(candidate.id, Some("ساکن است در".to_string()), &judgement())
        .unwrap();
    // The model's own «ساکن است در» candidate queued beside it; the
    // author rejects that duplicate. The accepted relation still
    // absorbs later evidence for its triple: rejection stops
    // queueing, it does not starve an accepted record.
    let duplicate = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.predicate == "ساکن است در")
        .unwrap();
    fx.ws
        .reject_relation_candidate(duplicate.id, &judgement())
        .unwrap();
    fx.write("b.md", "کتاب ایرج در تهران زندگی می‌کرد و کتاب می‌خواند.\n");
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let pending = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        pending.is_empty(),
        "edited predicate re-queued: {pending:?}"
    );
    assert_eq!(fx.ws.relations().unwrap().len(), 1);
    assert_eq!(
        fx.relation_filter_paths("ساکن است در"),
        vec!["a.md", "b.md"]
    );
}

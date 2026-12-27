//! Entity and relation candidates end to end (DEC-023): deterministic
//! wikilink/frontmatter signals and model proposals enter a review queue
//! with exact evidence; only a recorded human judgement accepts one, and
//! a rejected name or relation does not resurface.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use nie_app::{App, AppConfig, HumanJudgement};
use nie_domain::{EntityKind, ReviewState, SourceRootId};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    vault: PathBuf,
    app: App,
    vault_id: SourceRootId,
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
}

/// A fake Ollama answering every generate request with `response` as the
/// model's text. Returns its address.
fn fake_ollama(response: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            // Read headers, then the Content-Length body.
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
            let body = serde_json::json!({ "response": response, "done": true }).to_string();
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

#[test]
fn wikilink_and_frontmatter_propose_entities_with_exact_evidence() {
    let mut fx = Fx::new();
    fx.write(
        "note.md",
        "---\ncharacter: ایرج\nplace: [تهران]\ntitle: کاتب\n---\n# آغاز\nایرج به [[مشهد]] رفت و [[تهران|پایتخت]] را دید.\n",
    );
    fx.ingest();

    let report = fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    assert_eq!(report.model_error.as_ref().unwrap().code, "no_model");
    let pending = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let names: Vec<(&str, EntityKind)> = pending
        .iter()
        .map(|candidate| (candidate.name.as_str(), candidate.kind))
        .collect();
    assert!(
        names.contains(&("ایرج", EntityKind::Character)),
        "{names:?}"
    );
    assert!(names.contains(&("تهران", EntityKind::Place)), "{names:?}");
    assert!(names.contains(&("مشهد", EntityKind::Unknown)), "{names:?}");
    // The title is not an entity signal; nothing is auto-accepted.
    assert!(!names.iter().any(|(name, _)| *name == "کاتب"), "{names:?}");
    assert!(fx.app.entities().unwrap().is_empty());

    // Tehran was named twice (frontmatter and wikilink): one candidate,
    // both mentions kept with exact evidence and provenance.
    let tehran = pending.iter().find(|c| c.name == "تهران").unwrap();
    assert_eq!(tehran.mentions.len(), 2, "{tehran:?}");
    for mention in &tehran.mentions {
        assert_eq!(mention.document_path.as_str(), "note.md");
        assert!(mention.evidence_text.contains("تهران"));
        assert!(mention.raw_start < mention.raw_end);
    }

    // Acceptance is a named judgement and creates the entity.
    let entity = fx
        .app
        .accept_entity_candidate(tehran.id, None, &judgement())
        .unwrap();
    assert_eq!(entity.label(), "تهران");
    assert_eq!(entity.kind(), EntityKind::Place);
    let accepted = fx.app.entities().unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].mention_count, 2);
}

#[test]
fn anonymous_judgement_is_refused() {
    assert!(HumanJudgement::new("  ", None).is_err());
}

#[test]
fn model_proposals_are_validated_against_exact_evidence() {
    let mut fx = Fx::new();
    fx.write(
        "note.md",
        "# کاتب\nایرج در تهران زندگی می‌کرد و دکتر او را می‌شناخت.\n",
    );
    fx.ingest();
    // One good entity, one whose evidence is not in the source (discarded,
    // never stored), one good relation, one relation whose evidence does
    // not contain both names (discarded).
    let address = fake_ollama(
        r#"{"entities":[
          {"name":"ایرج","kind":"character","evidence":"ایرج در تهران زندگی می‌کرد"},
          {"name":"سارا","kind":"character","evidence":"سارا آمد"}
        ],"relations":[
          {"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"},
          {"subject":"دکتر","predicate":"می‌شناسد","object":"سارا","evidence":"دکتر او را می‌شناخت"}
        ]}"#,
    );
    let report = fx
        .app
        .extract_entity_candidates(fx.vault_id, Some((&address, "fake-model")))
        .unwrap();
    assert!(report.model_error.is_none(), "{report:?}");
    assert_eq!(report.discarded, 2, "{report:?}");

    let pending = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let names: Vec<&str> = pending.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"ایرج"), "{names:?}");
    assert!(names.contains(&"تهران"), "relation object: {names:?}");
    assert!(!names.contains(&"سارا"), "invented name stored: {names:?}");
    assert!(
        !names.contains(&"دکتر"),
        "discarded relation stored: {names:?}"
    );

    let relations = fx
        .app
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(relations.len(), 1);
    assert_eq!(relations[0].subject_name, "ایرج");
    assert_eq!(relations[0].object_name, "تهران");
    assert_eq!(relations[0].evidence.len(), 1);
    assert!(relations[0].evidence[0]
        .evidence_text
        .contains("ایرج در تهران"));

    // The author may rename the predicate at accept time.
    let relation = fx
        .app
        .accept_relation_candidate(
            relations[0].id,
            Some("ساکن است در".to_string()),
            &judgement(),
        )
        .unwrap();
    assert_eq!(relation.predicate(), "ساکن است در");
    assert_eq!(fx.app.relations().unwrap().len(), 1);
}

#[test]
fn rejected_names_and_relations_do_not_resurface_and_accepted_gain_mentions() {
    let mut fx = Fx::new();
    fx.write("a.md", "[[ایرج]] و [[مشهد]]\n");
    fx.ingest();
    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    let pending = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let iraj = pending.iter().find(|c| c.name == "ایرج").unwrap().id;
    let mashhad = pending.iter().find(|c| c.name == "مشهد").unwrap().id;
    fx.app.reject_entity_candidate(iraj, &judgement()).unwrap();
    fx.app
        .accept_entity_candidate(mashhad, Some(EntityKind::Place), &judgement())
        .unwrap();

    // A later note mentions both again; extraction runs again.
    fx.write("b.md", "باز [[ایرج]] و [[مشهد]]\n");
    fx.ingest();
    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();

    let pending = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending.iter().any(|c| c.name == "ایرج"),
        "rejected name resurfaced: {pending:?}"
    );
    // The accepted entity gained the new mention without re-judgement.
    let entities = fx.app.entities().unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].mention_count, 2);
    // The rejected candidate kept only its original mention.
    let rejected = fx
        .app
        .entity_candidates(Some(ReviewState::Rejected))
        .unwrap();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].mentions.len(), 1);
    // Re-judging the accepted candidate is refused.
    assert!(fx
        .app
        .reject_entity_candidate(mashhad, &judgement())
        .is_err());
}

#[test]
fn extraction_reports_an_unreachable_model_but_keeps_deterministic_candidates() {
    let mut fx = Fx::new();
    fx.write("a.md", "[[مشهد]]\n");
    fx.ingest();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let report = fx
        .app
        .extract_entity_candidates(fx.vault_id, Some((&address, "fake-model")))
        .unwrap();
    assert_eq!(
        report.model_error.as_ref().unwrap().code,
        "model_unreachable"
    );
    let pending = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].name, "مشهد");
}

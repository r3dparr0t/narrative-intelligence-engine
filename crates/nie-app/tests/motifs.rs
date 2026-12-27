//! Motif candidates end to end (DEC-024): recurrence across documents,
//! frontmatter motif keys, and model proposals enter one review queue
//! with exact occurrence evidence; only a recorded human judgement
//! accepts one (the label may be edited), and a rejected label does
//! not resurface. Motif rejection is scoped to motifs: it neither
//! suppresses an entity of the same name nor is suppressed by one.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;

use nie_app::{App, AppConfig, HumanJudgement};
use nie_domain::{ReviewState, SourceRootId};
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
fn recurrence_proposes_a_motif_and_acceptance_edits_the_label() {
    let mut fx = Fx::new();
    fx.write(
        "a.md",
        "# کاتب\nشب بود و سایهٔ خط‌خطی روی دیوار افتاد. ایرج چراغ را خاموش کرد.\n",
    );
    fx.write(
        "b.md",
        "# اسم\nصبح، سایهٔ خط‌خطی باز هم آنجا بود، کنار پنجرهٔ اتاق دکتر.\n",
    );
    fx.ingest();

    let report = fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    assert!(report.motif_candidates_new >= 1, "{report:?}");
    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let candidate = pending
        .iter()
        .find(|c| c.label.contains("سایه"))
        .unwrap_or_else(|| panic!("no motif candidate: {pending:?}"));
    assert_eq!(candidate.document_count, 2, "{candidate:?}");
    assert!(candidate.occurrence_total >= 2, "{candidate:?}");
    assert!(candidate.basis.recurrence.is_some(), "{candidate:?}");
    assert_eq!(candidate.occurrences.len(), 2, "{candidate:?}");
    for occurrence in &candidate.occurrences {
        assert!(occurrence.evidence_text.contains("سایه"), "{occurrence:?}");
        assert!(occurrence.raw_start < occurrence.raw_end);
    }
    // Nothing is auto-accepted.
    assert!(fx.app.motifs().unwrap().is_empty());

    // The author may rename the motif at accept time; the resurface key
    // does not move, so re-extraction absorbs instead of re-queueing.
    let motif = fx
        .app
        .accept_motif_candidate(
            candidate.id,
            Some("سایهٔ خط‌خطیِ دیوار".to_string()),
            &judgement(),
        )
        .unwrap();
    assert_eq!(motif.label(), "سایهٔ خط‌خطیِ دیوار");
    let accepted = fx.app.motifs().unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].occurrence_count, 2);

    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending.iter().any(|c| c.label.contains("سایه")),
        "accepted motif re-queued: {pending:?}"
    );
    // An accepted candidate cannot be judged again, and an empty label
    // is refused.
    assert!(fx
        .app
        .reject_motif_candidate(candidate.id, &judgement())
        .is_err());
}

#[test]
fn model_motifs_need_exact_evidence_and_merge_with_recurrence() {
    let mut fx = Fx::new();
    fx.write(
        "a.md",
        "شب بود و سایهٔ خط‌خطی روی دیوار افتاد. آینهٔ شکسته برق زد.\n",
    );
    fx.write("b.md", "صبح، سایهٔ خط‌خطی باز هم آنجا بود.\n");
    fx.ingest();
    // One motif the recurrence scan also finds (same label: one
    // candidate, both bases), one with invented evidence (discarded,
    // never stored), and an entity of kind motif, which is routed to
    // the motif queue instead of queueing twice.
    let address = fake_ollama(
        r#"{"entities":[
          {"name":"آینهٔ شکسته","kind":"motif","evidence":"آینهٔ شکسته برق زد"}
        ],"relations":[],"motifs":[
          {"label":"سایهٔ خط‌خطی","evidence":"سایهٔ خط‌خطی روی دیوار افتاد"},
          {"label":"پلکان بی‌پایان","evidence":"پلکان بی‌پایان در تاریکی بود"}
        ]}"#,
    );
    let report = fx
        .app
        .extract_entity_candidates(fx.vault_id, Some((&address, "fake-model")))
        .unwrap();
    assert!(report.model_error.is_none(), "{report:?}");
    assert!(report.discarded >= 1, "{report:?}");

    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let shadow: Vec<_> = pending
        .iter()
        .filter(|c| c.label.contains("سایه"))
        .collect();
    assert_eq!(shadow.len(), 1, "merged into one candidate: {pending:?}");
    assert!(shadow[0].basis.recurrence.is_some(), "{:?}", shadow[0]);
    assert!(shadow[0].basis.model_name.is_some(), "{:?}", shadow[0]);
    assert_eq!(shadow[0].document_count, 2, "{:?}", shadow[0]);
    assert!(
        pending.iter().any(|c| c.label == "آینهٔ شکسته"),
        "kind=motif entity routed to motifs: {pending:?}"
    );
    assert!(
        !pending.iter().any(|c| c.label.contains("پلکان")),
        "invented evidence stored: {pending:?}"
    );
    let entities = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !entities.iter().any(|c| c.name == "آینهٔ شکسته"),
        "motif queued as entity too: {entities:?}"
    );
}

#[test]
fn frontmatter_motif_key_proposes_a_motif() {
    let mut fx = Fx::new();
    fx.write(
        "a.md",
        "---\nmotif: سایهٔ خط‌خطی\ntitle: کاتب\n---\nمتن داستان اینجاست و ادامه دارد.\n",
    );
    fx.ingest();
    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let candidate = pending
        .iter()
        .find(|c| c.label == "سایهٔ خط‌خطی")
        .unwrap_or_else(|| panic!("no frontmatter motif: {pending:?}"));
    assert!(candidate.basis.frontmatter, "{candidate:?}");
    assert_eq!(candidate.occurrences.len(), 1);
}

#[test]
fn rejected_motif_does_not_resurface_and_rejection_is_scoped() {
    let mut fx = Fx::new();
    fx.write(
        "a.md",
        "[[آینهٔ شکسته]]\nشب بود و سایهٔ خط‌خطی روی دیوار افتاد. آینهٔ شکسته برق زد.\n",
    );
    fx.write(
        "b.md",
        "صبح، سایهٔ خط‌خطی باز هم آنجا بود. آینهٔ شکسته هنوز آنجا بود.\n",
    );
    fx.ingest();
    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();

    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let shadow = pending
        .iter()
        .find(|c| c.label.contains("سایه"))
        .unwrap_or_else(|| panic!("{pending:?}"))
        .id;
    let mirror_motif = pending
        .iter()
        .find(|c| c.label.contains("آینه"))
        .map(|c| c.id);
    fx.app.reject_motif_candidate(shadow, &judgement()).unwrap();

    // Rejecting the entity of the same name as a motif does not
    // suppress the motif, and rejecting the motif does not suppress
    // the entity: the two judgements are scoped to their own kind.
    let entities = fx
        .app
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    let mirror_entity = entities
        .iter()
        .find(|c| c.name == "آینهٔ شکسته")
        .unwrap_or_else(|| panic!("{entities:?}"))
        .id;
    fx.app
        .reject_entity_candidate(mirror_entity, &judgement())
        .unwrap();

    fx.app.extract_entity_candidates(fx.vault_id, None).unwrap();
    let pending = fx
        .app
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap();
    assert!(
        !pending.iter().any(|c| c.label.contains("سایه")),
        "rejected motif resurfaced: {pending:?}"
    );
    if let Some(mirror_motif) = mirror_motif {
        assert!(
            pending.iter().any(|c| c.id == mirror_motif),
            "entity rejection suppressed the motif: {pending:?}"
        );
    }
    // The rejected motif gained no new occurrences.
    let rejected = fx
        .app
        .motif_candidates(Some(ReviewState::Rejected))
        .unwrap();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].occurrences.len(), 2, "{:?}", rejected[0]);
    // Same decision again is refused.
    assert!(fx.app.reject_motif_candidate(shadow, &judgement()).is_err());
}

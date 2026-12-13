//! Stopping an ingest (PRODUCT_REQUIREMENTS UI-11, contract P4): a stop at ANY point commits
//! nothing, a stop that arrives while saving is too late, and progress is reported per phase.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::Mutex;

use nie_app::{App, AppConfig, AppError, AppIds, Clock};
use nie_domain::{DocumentId, RevisionId, SourceRootId};
use nie_ingest::{Control, Flow, IdGenerator, Phase};
use nie_storage::{StoredDocument, BLOB_DIR, DATABASE_FILE};
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

struct TickClock(AtomicI64);
impl Clock for TickClock {
    fn now_ms(&self) -> i64 {
        self.0.fetch_add(10, Ordering::Relaxed)
    }
}

struct SeqIds {
    next: u128,
}
impl IdGenerator for SeqIds {
    fn document_id(&mut self) -> DocumentId {
        self.next += 1;
        DocumentId::from_uuid(Uuid::from_u128(self.next))
    }
    fn revision_id(&mut self) -> RevisionId {
        self.next += 1;
        RevisionId::from_uuid(Uuid::from_u128(self.next))
    }
}
impl AppIds for SeqIds {
    fn source_root_id(&mut self) -> SourceRootId {
        self.next += 1;
        SourceRootId::from_uuid(Uuid::from_u128(self.next))
    }
    fn as_generator(&mut self) -> &mut dyn IdGenerator {
        self
    }
}

struct Fx {
    _dir: TempDir,
    vault: PathBuf,
    data: PathBuf,
    app: App,
    id: SourceRootId,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let vault = base.join("vault");
        let data = base.join("data");
        fs::create_dir_all(&vault).unwrap();
        let mut app = App::with_parts(
            AppConfig::new(data.clone()),
            Box::new(TickClock(AtomicI64::new(1_000))),
            Box::new(SeqIds { next: 0 }),
        )
        .unwrap();
        let id = app.add_vault(&vault).unwrap();
        Self { _dir: dir, vault, data, app, id }
    }

    fn write(&self, rel: &str, bytes: &[u8]) {
        let path = self.vault.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn count(&self, table: &str) -> i64 {
        rusqlite::Connection::open(self.data.join(DATABASE_FILE))
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// Everything the store holds that a committed scan could have changed.
    fn state(&self) -> State {
        let docs = self.app.store().documents(self.id).unwrap();
        let observations = docs.iter().map(|d| self.app.store().observations(d.document_id).unwrap().len()).collect();
        State {
            docs,
            observations,
            hypotheses: self.app.store().hypotheses().unwrap().len(),
            scan_runs: self.count("scan_run"),
            revisions: self.count("revision"),
            parses: self.count("revision_parse"),
            blocks: self.count("parsed_block"),
            blobs: count_files(&self.data.join(BLOB_DIR)),
        }
    }
}

#[derive(Debug, PartialEq)]
struct State {
    docs: Vec<StoredDocument>,
    observations: Vec<usize>,
    hypotheses: usize,
    scan_runs: i64,
    revisions: i64,
    parses: i64,
    blocks: i64,
    blobs: usize,
}

fn count_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| if e.file_type().unwrap().is_dir() { count_files(&e.path()) } else { 1 })
        .sum()
}

/// Says Stop at a chosen checkpoint and remembers the last phase it saw.
struct Probe {
    checkpoints: AtomicUsize,
    stop_at: Option<usize>,
    last_phase: Mutex<Option<Phase>>,
    progress: Mutex<Vec<(Phase, u64, Option<u64>)>>,
}

impl Probe {
    fn new(stop_at: Option<usize>) -> Self {
        Self {
            checkpoints: AtomicUsize::new(0),
            stop_at,
            last_phase: Mutex::new(None),
            progress: Mutex::new(Vec::new()),
        }
    }
}

impl Control for Probe {
    fn checkpoint(&self) -> Flow {
        let n = self.checkpoints.fetch_add(1, Ordering::SeqCst) + 1;
        if self.stop_at == Some(n) { Flow::Stop } else { Flow::Continue }
    }
    fn progress(&self, phase: Phase, done: u64, total: Option<u64>) {
        *self.last_phase.lock().unwrap() = Some(phase);
        self.progress.lock().unwrap().push((phase, done, total));
    }
}

fn seed(fx: &mut Fx) {
    for i in 0..8 {
        fx.write(&format!("d{}/note{i}.md", i % 3), format!("# note {i}\n\nbody [[x{i}]] #tag{i}\n").as_bytes());
    }
    fx.app.ingest(fx.id).unwrap();
}

/// A vault state with every kind of change waiting to be committed.
fn change_everything(fx: &Fx) {
    fx.write("d0/note0.md", b"# edited\n\nnew words\n"); // new revision
    fx.write("d1/note1.md", b"# note 1\n\nbody [[x1]] #tag1\n"); // revert-like: same bytes as seed? (unchanged)
    fx.write("fresh/a.md", b"# fresh a\n");
    fx.write("fresh/b.md", "# تازه\n\nمتن [[پیوند]]\n".as_bytes());
    fx.write("fresh/crlf.md", b"line\r\nline [[y]]\r\n");
    fs::remove_file(fx.vault.join("d2/note2.md")).unwrap(); // tombstone
    fs::rename(fx.vault.join("d0/note3.md"), fx.vault.join("moved3.md")).unwrap(); // rename
}

#[test]
fn a_stopped_ingest_commits_nothing() {
    let mut fx = Fx::new();
    seed(&mut fx);
    change_everything(&fx);
    let before = fx.state();

    // Stop at checkpoint 1, 2, 3, ... until a run is long enough to finish. Every stopped run
    // must leave the store exactly as it was; the first complete run must really commit.
    let mut stopped_in = Vec::new();
    let mut stops = 0;
    let report = loop {
        stops += 1;
        let probe = Probe::new(Some(stops));
        match fx.app.ingest_with(fx.id, &probe) {
            Err(AppError::Stopped) => {
                assert_eq!(fx.state(), before, "a stop at checkpoint {stops} changed the store");
                stopped_in.push((*probe.last_phase.lock().unwrap()).unwrap_or(Phase::Scanning));
            }
            Ok(report) => break report,
            Err(other) => panic!("unexpected error at checkpoint {stops}: {other}"),
        }
        assert!(stops < 500, "the ingest never finished");
    };
    assert!(stopped_in.len() >= 12, "expected many stop points, saw {}", stopped_in.len());
    for phase in [Phase::Scanning, Phase::Parsing] {
        assert!(stopped_in.contains(&phase), "no stop was exercised in {phase:?}: {stopped_in:?}");
    }
    assert_eq!(
        (report.created, report.new_revisions, report.renames, report.tombstones),
        (3, 1, 1, 1),
        "the run that was allowed to finish commits everything"
    );
    assert_ne!(fx.state(), before);
    assert!(fx.app.store().verify().unwrap().is_empty());
}

#[test]
fn a_stopped_ingest_of_a_first_scan_leaves_an_empty_store() {
    let mut fx = Fx::new();
    for i in 0..5 {
        fx.write(&format!("f{i}.md"), format!("# {i}\n").as_bytes());
    }
    let before = fx.state();
    for stop_at in [1, 2, 3, 5, 8] {
        let probe = Probe::new(Some(stop_at));
        assert!(matches!(fx.app.ingest_with(fx.id, &probe), Err(AppError::Stopped)), "stop at {stop_at}");
        assert_eq!(fx.state(), before);
    }
    assert_eq!(fx.state().scan_runs, 0);
    assert_eq!(fx.state().blobs, 0);
}

#[test]
fn a_stop_that_arrives_during_saving_is_too_late() {
    // The job asks to stop the moment saving begins. There is no checkpoint after that point: a
    // save is never cut in half, so the ingest completes and the result is committed.
    struct StopWhenSaving(AtomicBool);
    impl Control for StopWhenSaving {
        fn checkpoint(&self) -> Flow {
            if self.0.load(Ordering::SeqCst) { Flow::Stop } else { Flow::Continue }
        }
        fn progress(&self, phase: Phase, _done: u64, _total: Option<u64>) {
            if phase == Phase::Saving {
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }
    let mut fx = Fx::new();
    fx.write("a.md", b"# a\n");
    let control = StopWhenSaving(AtomicBool::new(false));
    let report = fx.app.ingest_with(fx.id, &control).expect("the save completes");
    assert_eq!(report.created, 1);
    assert_eq!(fx.state().scan_runs, 1);
}

#[test]
fn progress_is_reported_in_phase_order() {
    let mut fx = Fx::new();
    for i in 0..6 {
        fx.write(&format!("d/f{i}.md"), format!("# {i}\n").as_bytes());
    }
    let probe = Probe::new(None);
    fx.app.ingest_with(fx.id, &probe).unwrap();
    let seen = probe.progress.lock().unwrap().clone();

    let order = |p: Phase| match p {
        Phase::Scanning => 0,
        Phase::Matching => 1,
        Phase::Parsing => 2,
        Phase::Saving => 3,
    };
    assert!(seen.windows(2).all(|w| order(w[0].0) <= order(w[1].0)), "phases never go backwards: {seen:?}");
    let scanning: Vec<u64> = seen.iter().filter(|p| p.0 == Phase::Scanning).map(|p| p.1).collect();
    assert_eq!(scanning, (1..=6).collect::<Vec<u64>>());
    assert_eq!(seen.iter().filter(|p| p.0 == Phase::Matching).count(), 1);
    let parsing: Vec<(u64, Option<u64>)> = seen.iter().filter(|p| p.0 == Phase::Parsing).map(|p| (p.1, p.2)).collect();
    assert_eq!(parsing, (1..=6).map(|d| (d, Some(6))).collect::<Vec<_>>(), "files parsed out of the known total");
    assert_eq!(seen.iter().filter(|p| p.0 == Phase::Saving).count(), 1);
    assert_eq!(seen.last().unwrap().0, Phase::Saving);
}

#[test]
fn stopped_is_its_own_error_and_says_nothing_changed() {
    let message = AppError::Stopped.to_string();
    assert!(message.contains("stopped") && message.contains("nothing"), "{message}");
}

#[test]
fn a_stop_asked_for_just_before_saving_is_honoured() {
    // The stop is requested as the last file finishes parsing. The final checkpoint before the
    // save must still see it: nothing is committed.
    struct StopAfterLastParse(AtomicBool);
    impl Control for StopAfterLastParse {
        fn checkpoint(&self) -> Flow {
            if self.0.load(Ordering::SeqCst) { Flow::Stop } else { Flow::Continue }
        }
        fn progress(&self, phase: Phase, done: u64, total: Option<u64>) {
            if phase == Phase::Parsing && Some(done) == total {
                self.0.store(true, Ordering::SeqCst);
            }
        }
    }
    let mut fx = Fx::new();
    fx.write("a.md", b"# a\n");
    fx.write("b.md", b"# b\n");
    let before = fx.state();
    let control = StopAfterLastParse(AtomicBool::new(false));
    assert!(matches!(fx.app.ingest_with(fx.id, &control), Err(AppError::Stopped)));
    assert_eq!(fx.state(), before);
}

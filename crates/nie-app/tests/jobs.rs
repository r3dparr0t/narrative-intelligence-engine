//! The job controller (PRODUCT_REQUIREMENTS UI-11 to UI-13, DEC-013): one job at a time, pause and
//! resume between files, stop with nothing saved, honest outcomes.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nie_app::{
    App, AppConfig, AppError, AppIds, Clock, JobController, JobError, JobOutcome, JobState,
};
use nie_domain::{DocumentId, RevisionId, SourceRootId};
use nie_ingest::{Control, Flow, IdGenerator, Phase};
use nie_storage::{Store, DATABASE_FILE};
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
    data: PathBuf,
    config: AppConfig,
    id: SourceRootId,
    setup: App,
    controller: JobController,
}

impl Fx {
    fn new(files: usize) -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let vault = base.join("vault");
        let data = base.join("data");
        fs::create_dir_all(&vault).unwrap();
        for i in 0..files {
            let path = vault.join(format!("d{}/f{i}.md", i % 4));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("# note {i}\n\nbody [[x{i}]] #t{i}\n")).unwrap();
        }
        let config = AppConfig::new(data.clone());
        let mut setup = App::with_parts(config.clone(), Box::new(TickClock(AtomicI64::new(1))), Box::new(SeqIds { next: 0 })).unwrap();
        let id = setup.add_vault(&vault).unwrap();
        Self { _dir: dir, data, config, id, setup, controller: JobController::new() }
    }

    fn factory(&self) -> impl FnOnce() -> Result<App, AppError> + Send + 'static {
        let config = self.config.clone();
        move || {
            App::with_parts(config, Box::new(TickClock(AtomicI64::new(10_000))), Box::new(SeqIds { next: 100_000 }))
        }
    }

    fn count(&self, table: &str) -> i64 {
        rusqlite::Connection::open(self.data.join(DATABASE_FILE))
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// Start a job that is guaranteed to be parked at its first checkpoint: the pause is
    /// requested before the worker runs. Mirrors `JobController::start`.
    fn start_parked(&self) {
        let handle = self.controller.begin(self.id).unwrap();
        self.controller.pause().unwrap();
        let controller = self.controller.clone();
        let factory = self.factory();
        let id = self.id;
        thread::spawn(move || {
            let outcome = match factory() {
                Ok(mut app) => match app.ingest_with(id, &handle) {
                    Ok(report) => JobOutcome::Finished { report, stop_arrived_too_late: false },
                    Err(AppError::Stopped) => JobOutcome::Stopped,
                    Err(e) => JobOutcome::Failed(e.to_string()),
                },
                Err(e) => JobOutcome::Failed(e.to_string()),
            };
            controller.finish(outcome);
        });
    }

    fn wait_state(&self, wanted: JobState) {
        wait_for(|| self.controller.status().state == wanted, &format!("state {wanted:?}"));
    }
}

fn wait_for(mut condition: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

// ---- running to the end ---------------------------------------------------------------

#[test]
fn a_job_runs_to_completion_and_reports_its_outcome() {
    let fx = Fx::new(25);
    assert!(!fx.controller.is_busy());
    fx.controller.start(fx.id, fx.factory()).unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(20)));
    let status = fx.controller.status();
    assert_eq!(status.state, JobState::Idle);
    assert_eq!(status.job_number, 1);
    match status.last_outcome {
        Some(JobOutcome::Finished { report, stop_arrived_too_late }) => {
            assert_eq!(report.created, 25);
            assert!(!stop_arrived_too_late);
        }
        other => panic!("expected Finished, got {other:?}"),
    }
    assert_eq!(fx.count("scan_run"), 1);
    assert!(fx.setup.store().verify().unwrap().is_empty());
}

#[test]
fn job_numbers_increase_and_the_controller_is_reusable() {
    let fx = Fx::new(3);
    for expected in 1..=3u64 {
        fx.controller.start(fx.id, fx.factory()).unwrap();
        assert!(fx.controller.wait_idle(Duration::from_secs(20)));
        assert_eq!(fx.controller.status().job_number, expected);
    }
    assert_eq!(fx.count("scan_run"), 3);
}

#[test]
fn a_second_job_cannot_start_while_one_is_active() {
    let fx = Fx::new(5);
    fx.start_parked();
    fx.wait_state(JobState::Paused);
    assert!(matches!(fx.controller.start(fx.id, fx.factory()), Err(JobError::AlreadyRunning)));
    assert!(matches!(fx.controller.begin(fx.id), Err(JobError::AlreadyRunning)));
    fx.controller.stop().unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(10)));
}

// ---- pause and resume -----------------------------------------------------------------

#[test]
fn pause_parks_the_job_holding_no_lock_and_resume_continues() {
    let fx = Fx::new(60);
    fx.start_parked();
    fx.wait_state(JobState::Paused);
    assert!(fx.controller.is_busy());

    // Nothing moves while paused, and nothing is written.
    let frozen = fx.controller.status();
    thread::sleep(Duration::from_millis(150));
    let later = fx.controller.status();
    assert_eq!((frozen.phase, frozen.done), (later.phase, later.done));
    assert_eq!(fx.count("scan_run"), 0);

    // A paused job holds no transaction: another connection can write at once.
    let mut other = Store::open(&fx.data, &[]).unwrap();
    let started = Instant::now();
    other.register_root(SourceRootId::from_uuid(Uuid::from_u128(999)), "/elsewhere", 1).unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "the write must not wait for the paused job");

    fx.controller.resume().unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(20)));
    match fx.controller.status().last_outcome {
        Some(JobOutcome::Finished { report, .. }) => assert_eq!(report.created, 60),
        other => panic!("expected Finished, got {other:?}"),
    }
    assert_eq!(fx.count("scan_run"), 1);
}

#[test]
fn checkpoint_blocks_while_paused_and_wakes_on_resume_and_on_stop() {
    let controller = JobController::new();
    let vault = SourceRootId::from_uuid(Uuid::from_u128(1));
    let handle = controller.begin(vault).unwrap();

    // No pause: a checkpoint passes straight through.
    assert_eq!(handle.checkpoint(), Flow::Continue);

    controller.pause().unwrap();
    assert_eq!(controller.status().state, JobState::Pausing);
    let waiting = handle.clone();
    let worker = thread::spawn(move || waiting.checkpoint());
    wait_for(|| controller.status().state == JobState::Paused, "the worker to park");
    thread::sleep(Duration::from_millis(100));
    assert!(!worker.is_finished(), "a paused worker stays parked");
    controller.resume().unwrap();
    assert_eq!(worker.join().unwrap(), Flow::Continue);
    assert_eq!(controller.status().state, JobState::Running);

    // Stop wakes a parked worker and tells it to stop.
    controller.pause().unwrap();
    let waiting = handle.clone();
    let worker = thread::spawn(move || waiting.checkpoint());
    wait_for(|| controller.status().state == JobState::Paused, "the worker to park again");
    controller.stop().unwrap();
    assert_eq!(worker.join().unwrap(), Flow::Stop);
    assert_eq!(controller.status().state, JobState::Stopping);
    assert_eq!(handle.checkpoint(), Flow::Stop, "once stopped, every checkpoint says stop");
    controller.finish(JobOutcome::Stopped);
    assert_eq!(controller.status().state, JobState::Idle);
}

// ---- stop -----------------------------------------------------------------------------

#[test]
fn stop_while_paused_ends_the_job_and_changes_nothing() {
    let fx = Fx::new(40);
    fx.start_parked();
    fx.wait_state(JobState::Paused);
    fx.controller.stop().unwrap();
    assert_eq!(fx.controller.status().state, JobState::Stopping);
    assert!(fx.controller.wait_idle(Duration::from_secs(10)));
    assert_eq!(fx.controller.status().last_outcome, Some(JobOutcome::Stopped));
    assert_eq!(fx.count("scan_run"), 0);
    assert_eq!(fx.count("document"), 0);
    assert_eq!(fx.count("revision"), 0);
    assert!(fx.setup.store().documents(fx.id).unwrap().is_empty());
}

#[test]
fn stop_right_after_start_never_leaves_a_partial_scan() {
    for round in 0..12 {
        let fx = Fx::new(200);
        fx.controller.start(fx.id, fx.factory()).unwrap();
        if round % 2 == 1 {
            thread::sleep(Duration::from_millis(round as u64));
        }
        let _ = fx.controller.stop(); // may already be too late or even finished: that is allowed
        assert!(fx.controller.wait_idle(Duration::from_secs(20)));
        match fx.controller.status().last_outcome {
            Some(JobOutcome::Stopped) => {
                assert_eq!((fx.count("scan_run"), fx.count("document"), fx.count("revision")), (0, 0, 0), "round {round}");
            }
            Some(JobOutcome::Finished { report, .. }) => {
                assert_eq!(report.created, 200, "round {round}");
                assert_eq!(fx.count("scan_run"), 1);
                assert_eq!(fx.count("document"), 200);
            }
            other => panic!("round {round}: unexpected outcome {other:?}"),
        }
        assert!(fx.setup.store().verify().unwrap().is_empty(), "round {round}");
    }
}

#[test]
fn a_stop_after_saving_began_is_reported_too_late() {
    let controller = JobController::new();
    let handle = controller.begin(SourceRootId::from_uuid(Uuid::from_u128(1))).unwrap();
    handle.progress(Phase::Saving, 0, None);
    controller.stop().unwrap();
    let status = controller.status();
    assert!(status.stop_arrived_too_late);
    assert_eq!(status.state, JobState::Running, "the save continues; it is not stopped");
    assert_eq!(handle.checkpoint(), Flow::Continue);
    assert!(handle.stop_arrived_too_late());
    controller.finish(JobOutcome::Stopped);
}

// ---- requests that make no sense ------------------------------------------------------

#[test]
fn control_requests_need_a_running_job() {
    let controller = JobController::new();
    assert_eq!(controller.pause(), Err(JobError::NotRunning));
    assert_eq!(controller.resume(), Err(JobError::NotRunning));
    assert_eq!(controller.stop(), Err(JobError::NotRunning));

    let _handle = controller.begin(SourceRootId::from_uuid(Uuid::from_u128(1))).unwrap();
    assert_eq!(controller.resume(), Err(JobError::NotPaused), "nothing to resume while running");
    controller.pause().unwrap();
    controller.pause().unwrap(); // asking twice is harmless
    controller.resume().unwrap();
    controller.stop().unwrap();
    controller.stop().unwrap(); // and so is stopping twice
    assert_eq!(controller.resume(), Err(JobError::NotPaused));
    controller.finish(JobOutcome::Stopped);
    assert_eq!(controller.pause(), Err(JobError::NotRunning));
}

#[test]
fn is_busy_covers_running_paused_and_stopping_only() {
    let controller = JobController::new();
    assert!(!controller.is_busy());
    let _handle = controller.begin(SourceRootId::from_uuid(Uuid::from_u128(1))).unwrap();
    assert!(controller.is_busy());
    controller.pause().unwrap();
    assert!(controller.is_busy());
    controller.stop().unwrap();
    assert!(controller.is_busy());
    controller.finish(JobOutcome::Stopped);
    assert!(!controller.is_busy());
}

// ---- status ---------------------------------------------------------------------------

#[test]
fn status_exposes_progress_and_the_last_outcome() {
    let controller = JobController::new();
    let vault = SourceRootId::from_uuid(Uuid::from_u128(7));
    assert_eq!(controller.status().last_outcome, None);
    let handle = controller.begin(vault).unwrap();
    handle.progress(Phase::Parsing, 3, Some(10));
    let status = controller.status();
    assert_eq!((status.state, status.vault, status.phase, status.done, status.total), (JobState::Running, Some(vault), Some(Phase::Parsing), 3, Some(10)));
    controller.finish(JobOutcome::Failed("boom".into()));
    let status = controller.status();
    assert_eq!((status.state, status.vault, status.phase, status.total), (JobState::Idle, None, None, None));
    assert_eq!(status.last_outcome, Some(JobOutcome::Failed("boom".into())));
}

// ---- failure --------------------------------------------------------------------------

#[test]
fn a_failing_job_is_reported_as_failed_and_frees_the_controller() {
    let fx = Fx::new(3);
    let unknown = SourceRootId::from_uuid(Uuid::from_u128(424_242));
    fx.controller.start(unknown, fx.factory()).unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(10)));
    assert!(matches!(fx.controller.status().last_outcome, Some(JobOutcome::Failed(message)) if !message.is_empty()));
    assert_eq!(fx.count("scan_run"), 0);
    // The controller is free again.
    fx.controller.start(fx.id, fx.factory()).unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(10)));
    assert!(matches!(fx.controller.status().last_outcome, Some(JobOutcome::Finished { .. })));

    // A factory that cannot build the application fails the job the same way.
    fx.controller
        .start(fx.id, || Err(AppError::NotADirectory(PathBuf::from("/nowhere"))))
        .unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(10)));
    assert!(matches!(fx.controller.status().last_outcome, Some(JobOutcome::Failed(_))));
}

#[test]
fn a_panicking_job_is_reported_as_failed() {
    let fx = Fx::new(1);
    fx.controller
        .start(fx.id, || -> Result<App, AppError> { panic!("deliberate panic in a test job") })
        .unwrap();
    assert!(fx.controller.wait_idle(Duration::from_secs(10)), "a panic must not leave the controller busy forever");
    assert!(matches!(fx.controller.status().last_outcome, Some(JobOutcome::Failed(m)) if m.contains("internal error")));
    assert!(!fx.controller.is_busy());
}

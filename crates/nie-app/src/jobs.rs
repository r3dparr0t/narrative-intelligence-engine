use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use nie_domain::SourceRootId;
use nie_ingest::{Control, Flow, Phase};

use crate::app::{App, AppError, IngestReport};

/// What the controller is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    /// No job is active.
    Idle,
    /// A job is working.
    Running,
    /// A pause was asked for; the job parks at its next checkpoint.
    Pausing,
    /// The job is parked between files. It holds no transaction and no lock.
    Paused,
    /// A stop was asked for; the job ends at its next checkpoint, saving nothing.
    Stopping,
}

/// How the most recent job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    /// The job saved its result.
    Finished {
        /// What the ingest did.
        report: IngestReport,
        /// A stop was requested after saving had begun: the save completed (DEC-013).
        stop_arrived_too_late: bool,
    },
    /// The job was stopped and saved nothing: the store is exactly as it was (contract P4).
    Stopped,
    /// The job failed and saved nothing.
    Failed(String),
}

/// A snapshot of the controller for the page to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobStatus {
    /// Current state.
    pub state: JobState,
    /// The vault the active job works on.
    pub vault: Option<SourceRootId>,
    /// Phase of the active job, once it has reported one.
    pub phase: Option<Phase>,
    /// Units done in the phase.
    pub done: u64,
    /// Units in the phase, when known.
    pub total: Option<u64>,
    /// A stop was requested after saving began.
    pub stop_arrived_too_late: bool,
    /// How the previous job ended.
    pub last_outcome: Option<JobOutcome>,
    /// Counts jobs started, from 1; 0 before the first.
    pub job_number: u64,
}

/// Why a control request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// A job is already active; only one runs at a time.
    #[error("a job is already running")]
    AlreadyRunning,
    /// There is no active job.
    #[error("no job is running")]
    NotRunning,
    /// Resume was asked for a job that is not paused.
    #[error("the job is not paused")]
    NotPaused,
}

#[derive(Debug)]
struct Inner {
    state: JobState,
    vault: Option<SourceRootId>,
    phase: Option<Phase>,
    done: u64,
    total: Option<u64>,
    pause_requested: bool,
    stop_requested: bool,
    saving: bool,
    stop_arrived_too_late: bool,
    last_outcome: Option<JobOutcome>,
    job_number: u64,
}

#[derive(Debug)]
struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock cannot leave the data half-written: every update is a
        // few plain assignments. Carry on with the data as it is.
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Runs one job at a time in the background and lets the page start, pause, resume and stop it
/// and read its progress (PRODUCT_REQUIREMENTS UI-11 to UI-13, DEC-013).
///
/// Control is cooperative: the job checks in through a [`ControlHandle`] between files. A pause
/// blocks there, in memory; a stop ends the job there with nothing saved.
#[derive(Debug, Clone)]
pub struct JobController {
    shared: Arc<Shared>,
}

/// The job's side of the controller: it is the [`Control`] the work calls.
#[derive(Debug, Clone)]
pub struct ControlHandle {
    shared: Arc<Shared>,
}

impl Default for JobController {
    fn default() -> Self {
        Self::new()
    }
}

impl JobController {
    /// A controller with no job.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    state: JobState::Idle,
                    vault: None,
                    phase: None,
                    done: 0,
                    total: None,
                    pause_requested: false,
                    stop_requested: false,
                    saving: false,
                    stop_arrived_too_late: false,
                    last_outcome: None,
                    job_number: 0,
                }),
                changed: Condvar::new(),
            }),
        }
    }

    /// Mark a job as started and return the handle its work must call. Refused while another
    /// job is active.
    pub fn begin(&self, vault: SourceRootId) -> Result<ControlHandle, JobError> {
        let mut inner = self.shared.lock();
        if inner.state != JobState::Idle {
            return Err(JobError::AlreadyRunning);
        }
        inner.state = JobState::Running;
        inner.vault = Some(vault);
        inner.phase = None;
        inner.done = 0;
        inner.total = None;
        inner.pause_requested = false;
        inner.stop_requested = false;
        inner.saving = false;
        inner.stop_arrived_too_late = false;
        inner.job_number += 1;
        Ok(ControlHandle {
            shared: Arc::clone(&self.shared),
        })
    }

    /// Record how the active job ended and free the controller.
    pub fn finish(&self, outcome: JobOutcome) {
        let mut inner = self.shared.lock();
        inner.state = JobState::Idle;
        inner.vault = None;
        inner.phase = None;
        inner.done = 0;
        inner.total = None;
        inner.pause_requested = false;
        inner.stop_requested = false;
        inner.saving = false;
        inner.last_outcome = Some(outcome);
        self.shared.changed.notify_all();
    }

    /// Run an ingest of `vault` in a background thread. `factory` builds the application inside
    /// that thread (the job gets its own store connection; SQLite's WAL lets the page read
    /// beside it). Any failure, including a panic, ends the job as `Failed` and frees the
    /// controller.
    pub fn start<F>(&self, vault: SourceRootId, factory: F) -> Result<(), JobError>
    where
        F: FnOnce() -> Result<App, AppError> + Send + 'static,
    {
        let handle = self.begin(vault)?;
        let controller = self.clone();
        std::thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| -> JobOutcome {
                match factory() {
                    Err(error) => JobOutcome::Failed(error.to_string()),
                    Ok(mut app) => match app.ingest_with(vault, &handle) {
                        Ok(report) => JobOutcome::Finished {
                            report,
                            stop_arrived_too_late: handle.stop_arrived_too_late(),
                        },
                        Err(AppError::Stopped) => JobOutcome::Stopped,
                        Err(error) => JobOutcome::Failed(error.to_string()),
                    },
                }
            }));
            controller.finish(result.unwrap_or_else(|_| {
                JobOutcome::Failed("the job stopped unexpectedly (internal error)".into())
            }));
        });
        Ok(())
    }

    /// Ask the job to park at its next checkpoint. Asking twice is harmless.
    pub fn pause(&self) -> Result<(), JobError> {
        let mut inner = self.shared.lock();
        match inner.state {
            JobState::Idle => Err(JobError::NotRunning),
            JobState::Stopping => Ok(()),
            JobState::Running => {
                inner.pause_requested = true;
                inner.state = JobState::Pausing;
                Ok(())
            }
            JobState::Pausing | JobState::Paused => Ok(()),
        }
    }

    /// Let a paused (or pausing) job go on.
    pub fn resume(&self) -> Result<(), JobError> {
        let mut inner = self.shared.lock();
        match inner.state {
            JobState::Idle => Err(JobError::NotRunning),
            JobState::Running | JobState::Stopping => Err(JobError::NotPaused),
            JobState::Pausing | JobState::Paused => {
                inner.pause_requested = false;
                inner.state = JobState::Running;
                self.shared.changed.notify_all();
                Ok(())
            }
        }
    }

    /// Ask the job to end at its next checkpoint without saving. After saving has begun the
    /// request is too late: the save completes and the outcome says so.
    pub fn stop(&self) -> Result<(), JobError> {
        let mut inner = self.shared.lock();
        if inner.state == JobState::Idle {
            return Err(JobError::NotRunning);
        }
        if inner.saving {
            inner.stop_arrived_too_late = true;
            return Ok(());
        }
        inner.stop_requested = true;
        inner.state = JobState::Stopping;
        self.shared.changed.notify_all();
        Ok(())
    }

    /// The current state, progress and last outcome.
    pub fn status(&self) -> JobStatus {
        let inner = self.shared.lock();
        JobStatus {
            state: inner.state,
            vault: inner.vault,
            phase: inner.phase,
            done: inner.done,
            total: inner.total,
            stop_arrived_too_late: inner.stop_arrived_too_late,
            last_outcome: inner.last_outcome.clone(),
            job_number: inner.job_number,
        }
    }

    /// Whether a job is active in any way. Settings that a running job depends on are locked
    /// while this is true (PRODUCT_REQUIREMENTS UI-14).
    pub fn is_busy(&self) -> bool {
        self.shared.lock().state != JobState::Idle
    }

    /// Wait until no job is active; `false` when the time ran out first.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut inner = self.shared.lock();
        while inner.state != JobState::Idle {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, _) = self
                .shared
                .changed
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            inner = guard;
        }
        true
    }
}

impl ControlHandle {
    /// Whether a stop was requested after saving had begun.
    pub fn stop_arrived_too_late(&self) -> bool {
        self.shared.lock().stop_arrived_too_late
    }
}

impl Control for ControlHandle {
    fn checkpoint(&self) -> Flow {
        let mut inner = self.shared.lock();
        loop {
            if inner.stop_requested {
                return Flow::Stop;
            }
            if inner.pause_requested {
                inner.state = JobState::Paused;
                self.shared.changed.notify_all();
                inner = self
                    .shared
                    .changed
                    .wait(inner)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            }
            return Flow::Continue;
        }
    }

    fn progress(&self, phase: Phase, done: u64, total: Option<u64>) {
        let mut inner = self.shared.lock();
        inner.phase = Some(phase);
        inner.done = done;
        inner.total = total;
        if phase == Phase::Saving {
            inner.saving = true;
        }
    }
}

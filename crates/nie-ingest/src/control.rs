/// Whether work should go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Carry on with the next unit of work.
    Continue,
    /// End the work now. Nothing partial is kept (SOURCE_CONTRACT P4).
    Stop,
}

/// The stage a job is in, for progress reporting (PRODUCT_REQUIREMENTS UI-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Walking the folder and reading files.
    Scanning,
    /// Matching identities against what is stored.
    Matching,
    /// Parsing new revisions.
    Parsing,
    /// Writing everything in one transaction. A stop that arrives now is too late.
    Saving,
}

/// How long-running work cooperates with whoever started it (DEC-013).
///
/// The work calls [`checkpoint`](Control::checkpoint) between units (files, chunks). A checkpoint
/// may **block** — that is how a pause is implemented, in memory, holding no transaction — and
/// answers [`Flow::Stop`] when the work should end. No thread is ever killed.
pub trait Control: Sync {
    /// Called between units of work.
    fn checkpoint(&self) -> Flow;

    /// Progress report: `done` units finished, out of `total` when it is known.
    fn progress(&self, _phase: Phase, _done: u64, _total: Option<u64>) {}
}

/// Control that never pauses, never stops, and ignores progress.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoControl;

impl Control for NoControl {
    fn checkpoint(&self) -> Flow {
        Flow::Continue
    }
}

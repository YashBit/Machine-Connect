//! What the background worker runs (`lg-worker`): a [`Chore`] does what is due now and
//! says how it went. The loop around it, its pace and its shutdown are the worker's; what
//! is due, and doing it, is the engine's (P4).

use std::future::Future;

/// How one pass of a chore went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    /// How many things it moved on. More than none: there may be more at once.
    pub done: usize,
    /// What went wrong for some of them, if anything. The worker logs it and slows down;
    /// the work itself is kept and comes due again.
    pub trouble: Option<String>,
}

/// Something the worker does again and again. A pass is safe to repeat, to run beside
/// another worker's, and to be cut off at any point.
pub trait Chore: Send + Sync + 'static {
    /// Its name, for the log.
    fn name(&self) -> &'static str;

    /// Does what is due now. An error means the pass couldn't start or go on (the
    /// database is away), not that some of the work failed.
    fn run(&self) -> impl Future<Output = Result<Progress, String>> + Send;
}

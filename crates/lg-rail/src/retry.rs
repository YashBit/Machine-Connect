//! When a failed ledger call may be tried again (BUILD_README §3.1, rule 1).
//!
//! Ported from wallet-backend: `LedgerError.can_retry` (`common/services/ledger/error.py`),
//! the retry loop in `ledger_api_base_client.py`, and `loop_backoff`
//! (`common/util/retry.py`). Whether a retry is safe depends on what the call does
//! and on how it failed:
//!
//! | Failure | Read, Prepare, Deduplicated write | Undeduplicated write |
//! |---|---|---|
//! | Rejected, `Busy` (nothing committed, ledger overloaded) | retry | retry |
//! | Rejected, `Conflict` (409) | retry only if the call opted in | retry only if the call opted in |
//! | Rejected, anything else | never | never |
//! | Unknown, `Timeout` / `ConnectionLost` / `ServerError` | retry | **never**: reconciliation decides |
//! | Unknown, `Unavailable` / `Duplicate` / `Other` | never | never |
//!
//! A rejection means nothing happened, so repeating it can never pay twice; only
//! a transient one is worth repeating. An unknown outcome may have executed, so only
//! calls the participant deduplicates (or that change nothing) may repeat.
//!
//! Waits follow `loop_backoff`: after attempt *n* the ceiling is
//! `min(max_delay, base_delay × 2^n)`, and the actual wait is random between zero and
//! the ceiling ("full jitter"). The policy itself is pure: it never sleeps, reads a
//! clock or draws random numbers. [`with_retries`] runs the loop and hands each ceiling
//! to a `sleep` function the caller provides, which is where jitter happens.

use std::future::Future;
use std::time::Duration;

use thiserror::Error;

use crate::error::{LedgerError, RejectionKind, UnknownKind};

/// What a ledger call does, which decides whether repeating it is safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// Reads ledger state. Changes nothing.
    Read,
    /// Interactive prepare: builds a transaction to sign. Changes nothing.
    Prepare,
    /// A write the participant deduplicates (same command id inside the
    /// deduplication window), so a repeat cannot apply twice. Example: interactive
    /// execute, which wallet-backend retries with a 120 s deduplication period.
    DeduplicatedWrite,
    /// A write with no deduplication. An unknown outcome is never repeated.
    /// Example: wallet-backend's validator submit-and-wait.
    UndeduplicatedWrite,
}

/// One kind of call, plus whether it accepts retries on 409 Conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Call {
    kind: CallKind,
    retry_on_conflict: bool,
}

impl Call {
    /// A read.
    pub const fn read() -> Self {
        Call {
            kind: CallKind::Read,
            retry_on_conflict: false,
        }
    }

    /// An interactive prepare.
    pub const fn prepare() -> Self {
        Call {
            kind: CallKind::Prepare,
            retry_on_conflict: false,
        }
    }

    /// A write the participant deduplicates.
    pub const fn deduplicated_write() -> Self {
        Call {
            kind: CallKind::DeduplicatedWrite,
            retry_on_conflict: false,
        }
    }

    /// A write with no deduplication.
    pub const fn undeduplicated_write() -> Self {
        Call {
            kind: CallKind::UndeduplicatedWrite,
            retry_on_conflict: false,
        }
    }

    /// Also retry 409 Conflict. wallet-backend does this only for party allocation,
    /// where a 409 means "an identical allocation is still in flight".
    pub const fn retrying_conflicts(self) -> Self {
        Call {
            kind: self.kind,
            retry_on_conflict: true,
        }
    }

    /// The kind of call.
    pub const fn kind(self) -> CallKind {
        self.kind
    }
}

/// What to do after a failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Try again after a random wait between zero and this ceiling.
    RetryAfter(Duration),
    /// Stop, and return the error to the caller.
    GiveUp,
}

/// Why a [`RetryPolicy`] could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum PolicyError {
    /// `max_attempts` must be at least 1 (the first attempt counts).
    #[error("max_attempts must be at least 1")]
    NoAttempts,
    /// The base delay must not exceed the cap.
    #[error("base_delay must not exceed max_delay")]
    BaseAboveMax,
}

/// How many attempts a call gets, and the ceilings on the waits between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    max_attempts: u32,
    base_delay: Duration,
    max_delay: Duration,
}

impl RetryPolicy {
    /// wallet-backend's defaults (`CantonLedgerApiBaseClient`, `retry=True`): 3 attempts,
    /// 0.5 s base, 10 s cap. Ceilings: 1 s after the first attempt, 2 s after the second.
    pub const DEFAULT: RetryPolicy = RetryPolicy {
        max_attempts: 3,
        base_delay: Duration::from_millis(500),
        max_delay: Duration::from_secs(10),
    };

    /// One attempt, no retries: wallet-backend's `retry=False`, its default per call.
    pub const ONCE: RetryPolicy = RetryPolicy {
        max_attempts: 1,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
    };

    /// Checks and builds a policy. `max_attempts` counts the first attempt.
    pub const fn new(
        max_attempts: u32,
        base_delay: Duration,
        max_delay: Duration,
    ) -> Result<Self, PolicyError> {
        if max_attempts == 0 {
            return Err(PolicyError::NoAttempts);
        }
        if base_delay.as_nanos() > max_delay.as_nanos() {
            return Err(PolicyError::BaseAboveMax);
        }
        Ok(RetryPolicy {
            max_attempts,
            base_delay,
            max_delay,
        })
    }

    /// The total number of attempts, the first included.
    pub const fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// The ceiling on the wait after attempt `attempt` (counting from 1):
    /// `min(max_delay, base_delay × 2^attempt)`, as in `loop_backoff`. Never overflows.
    pub fn ceiling_after(&self, attempt: u32) -> Duration {
        let factor = 1u32.checked_shl(attempt).unwrap_or(u32::MAX);
        self.base_delay.saturating_mul(factor).min(self.max_delay)
    }

    /// What to do after attempt `attempt` (counting from 1) of `call` failed with
    /// `error`.
    pub fn decide(&self, call: Call, attempt: u32, error: &LedgerError) -> Decision {
        if attempt >= self.max_attempts || !retry_is_safe(call, error) {
            return Decision::GiveUp;
        }
        Decision::RetryAfter(self.ceiling_after(attempt))
    }
}

/// The table at the top of this module.
fn retry_is_safe(call: Call, error: &LedgerError) -> bool {
    match error {
        LedgerError::DefinitelyRejected { kind, .. } => match kind {
            RejectionKind::Busy => true,
            RejectionKind::Conflict => call.retry_on_conflict,
            RejectionKind::InvalidRequest
            | RejectionKind::Unauthorized
            | RejectionKind::NotFound
            | RejectionKind::StaleContract
            | RejectionKind::LedgerRule
            | RejectionKind::Other => false,
        },
        LedgerError::OutcomeUnknown { kind, .. } => {
            let repeatable = match call.kind {
                CallKind::Read | CallKind::Prepare | CallKind::DeduplicatedWrite => true,
                CallKind::UndeduplicatedWrite => false,
            };
            let transient = match kind {
                UnknownKind::Timeout | UnknownKind::ConnectionLost | UnknownKind::ServerError => {
                    true
                }
                UnknownKind::Unavailable | UnknownKind::Duplicate | UnknownKind::Other => false,
            };
            repeatable && transient
        }
    }
}

/// Runs `op` under `policy`, retrying as [`RetryPolicy::decide`] allows.
///
/// `op` receives the attempt number (from 1), so the caller can refresh credentials
/// or log per attempt. Between attempts this awaits `sleep(ceiling)`; production code
/// sleeps a random duration between zero and the ceiling, as wallet-backend does,
/// and tests can return at once. Returns the first success, or the last error.
pub async fn with_retries<T, Op, OpFut, Sleep, SleepFut>(
    policy: &RetryPolicy,
    call: Call,
    mut op: Op,
    mut sleep: Sleep,
) -> Result<T, LedgerError>
where
    Op: FnMut(u32) -> OpFut,
    OpFut: Future<Output = Result<T, LedgerError>>,
    Sleep: FnMut(Duration) -> SleepFut,
    SleepFut: Future<Output = ()>,
{
    let mut attempt = 1;
    loop {
        match op(attempt).await {
            Ok(value) => return Ok(value),
            Err(error) => match policy.decide(call, attempt, &error) {
                Decision::GiveUp => return Err(error),
                Decision::RetryAfter(ceiling) => {
                    sleep(ceiling).await;
                    attempt += 1;
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ALL_CALLS: [Call; 4] = [
        Call::read(),
        Call::prepare(),
        Call::deduplicated_write(),
        Call::undeduplicated_write(),
    ];
    const NEVER_RETRIED_REJECTIONS: [RejectionKind; 6] = [
        RejectionKind::InvalidRequest,
        RejectionKind::Unauthorized,
        RejectionKind::NotFound,
        RejectionKind::StaleContract,
        RejectionKind::LedgerRule,
        RejectionKind::Other,
    ];
    const ALL_UNKNOWNS: [UnknownKind; 6] = [
        UnknownKind::Timeout,
        UnknownKind::ConnectionLost,
        UnknownKind::ServerError,
        UnknownKind::Unavailable,
        UnknownKind::Duplicate,
        UnknownKind::Other,
    ];

    fn transient(kind: UnknownKind) -> bool {
        matches!(
            kind,
            UnknownKind::Timeout | UnknownKind::ConnectionLost | UnknownKind::ServerError
        )
    }

    #[test]
    fn rty_01_a_definite_rejection_is_not_retried_unless_busy_or_an_opted_in_conflict() {
        let policy = RetryPolicy::DEFAULT;
        for call in ALL_CALLS {
            for kind in NEVER_RETRIED_REJECTIONS {
                let e = LedgerError::rejected(kind, "refused");
                assert_eq!(
                    policy.decide(call, 1, &e),
                    Decision::GiveUp,
                    "{call:?} {kind}"
                );
            }
            let conflict = LedgerError::rejected(RejectionKind::Conflict, "409");
            assert_eq!(
                policy.decide(call, 1, &conflict),
                Decision::GiveUp,
                "{call:?}"
            );
            assert!(matches!(
                policy.decide(call.retrying_conflicts(), 1, &conflict),
                Decision::RetryAfter(_)
            ));
        }
    }

    #[test]
    fn rty_02_a_write_without_deduplication_never_repeats_an_unknown_outcome() {
        let policy = RetryPolicy::DEFAULT;
        for kind in ALL_UNKNOWNS {
            let e = LedgerError::unknown(kind, "no answer");
            assert_eq!(
                policy.decide(Call::undeduplicated_write(), 1, &e),
                Decision::GiveUp,
                "{kind}"
            );
        }
    }

    #[test]
    fn rty_03_safe_calls_retry_transient_unknowns_until_the_limit() {
        let policy = RetryPolicy::DEFAULT;
        for call in [Call::read(), Call::prepare(), Call::deduplicated_write()] {
            for kind in ALL_UNKNOWNS {
                let e = LedgerError::unknown(kind, "no answer");
                for attempt in 1..policy.max_attempts() {
                    let expected = if transient(kind) {
                        Decision::RetryAfter(policy.ceiling_after(attempt))
                    } else {
                        Decision::GiveUp
                    };
                    assert_eq!(
                        policy.decide(call, attempt, &e),
                        expected,
                        "{call:?} {kind} #{attempt}"
                    );
                }
                assert_eq!(
                    policy.decide(call, policy.max_attempts(), &e),
                    Decision::GiveUp
                );
            }
        }
    }

    #[test]
    fn rty_03_busy_rejections_retry_for_every_call() {
        let policy = RetryPolicy::DEFAULT;
        let busy = LedgerError::rejected(RejectionKind::Busy, "SEQUENCER_BACKPRESSURE");
        for call in ALL_CALLS {
            assert_eq!(
                policy.decide(call, 1, &busy),
                Decision::RetryAfter(Duration::from_secs(1)),
                "{call:?}"
            );
        }
    }

    #[test]
    fn rty_04_ceilings_follow_wallet_backends_loop_backoff() {
        let policy = RetryPolicy::DEFAULT;
        // min(10 s, 0.5 s × 2^n)
        assert_eq!(policy.ceiling_after(1), Duration::from_secs(1));
        assert_eq!(policy.ceiling_after(2), Duration::from_secs(2));
        assert_eq!(policy.ceiling_after(3), Duration::from_secs(4));
        assert_eq!(policy.ceiling_after(4), Duration::from_secs(8));
        assert_eq!(policy.ceiling_after(5), Duration::from_secs(10));
        assert_eq!(
            policy.ceiling_after(u32::MAX),
            Duration::from_secs(10),
            "no overflow"
        );
        let mut previous = Duration::ZERO;
        for attempt in 1..200 {
            let c = policy.ceiling_after(attempt);
            assert!(c >= previous && c <= Duration::from_secs(10));
            previous = c;
        }
    }

    #[test]
    fn rty_04_policies_are_checked_when_built() {
        let s = Duration::from_secs(1);
        assert_eq!(RetryPolicy::new(0, s, s), Err(PolicyError::NoAttempts));
        assert_eq!(
            RetryPolicy::new(3, s * 2, s),
            Err(PolicyError::BaseAboveMax)
        );
        // Party allocation in wallet-backend: 5 attempts, 2 s base.
        let allocation = RetryPolicy::new(5, Duration::from_secs(2), Duration::from_secs(10));
        assert!(allocation.is_ok());
        let e = LedgerError::unknown(UnknownKind::Timeout, "slow");
        assert_eq!(
            RetryPolicy::ONCE.decide(Call::read(), 1, &e),
            Decision::GiveUp
        );
    }

    /// Drives a future that never actually waits (our `op` and `sleep` are ready at once).
    fn run<F: Future>(future: F) -> F::Output {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    #[test]
    fn rty_05_the_loop_retries_until_success_and_sleeps_each_ceiling() {
        let slept = RefCell::new(Vec::new());
        let result = run(with_retries(
            &RetryPolicy::DEFAULT,
            Call::read(),
            |attempt| async move {
                if attempt < 3 {
                    Err(LedgerError::unknown(UnknownKind::Timeout, "slow"))
                } else {
                    Ok(attempt)
                }
            },
            |ceiling| {
                slept.borrow_mut().push(ceiling);
                async {}
            },
        ));
        assert_eq!(result, Ok(3));
        assert_eq!(
            *slept.borrow(),
            [Duration::from_secs(1), Duration::from_secs(2)]
        );
    }

    #[test]
    fn rty_05_the_loop_returns_the_last_error_and_stops_early_when_unsafe() {
        let calls = RefCell::new(0);
        let result: Result<(), _> = run(with_retries(
            &RetryPolicy::DEFAULT,
            Call::read(),
            |_| {
                *calls.borrow_mut() += 1;
                async { Err(LedgerError::unknown(UnknownKind::ServerError, "500")) }
            },
            |_| async {},
        ));
        assert_eq!(
            result,
            Err(LedgerError::unknown(UnknownKind::ServerError, "500"))
        );
        assert_eq!(*calls.borrow(), 3, "all three attempts used");

        *calls.borrow_mut() = 0;
        let result: Result<(), _> = run(with_retries(
            &RetryPolicy::DEFAULT,
            Call::deduplicated_write(),
            |_| {
                *calls.borrow_mut() += 1;
                async {
                    Err(LedgerError::rejected(
                        RejectionKind::LedgerRule,
                        "Nonce mismatch",
                    ))
                }
            },
            |_| async {},
        ));
        assert!(result.is_err());
        assert_eq!(*calls.borrow(), 1, "a ledger rule rejection is not retried");
    }
}

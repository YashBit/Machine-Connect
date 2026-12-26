//! The background worker: lg-runtime plus lg-worker. It sends waiting payments to the
//! ledger, settles those whose outcome isn't recorded yet, and finishes the
//! organisation's signed actions (milestones 7 and 9).
//!
//! ```text
//! liquid-gate-worker
//! ```
//!
//! Settings come from the environment (`lg_runtime::Config`, listed in `dev/README.md`).
//! It stops on Ctrl-C or SIGTERM, after the pass in hand. Several may run at once: give
//! each its own `LG_INSTANCE`.

use std::process::ExitCode;
use std::time::Duration;

use lg_runtime::{Chores, Config};
use lg_worker::{Pace, Worker};
use tokio::signal::unix::{SignalKind, signal};

/// How soon a new payment is noticed, and the most one organisation's trouble slows the
/// others' payments.
const SEND: Pace = Pace {
    idle: Duration::from_secs(1),
    slowest: Duration::from_secs(5),
};
const SETTLE: Pace = Pace {
    idle: Duration::from_secs(2),
    slowest: Duration::from_secs(30),
};
const SIGNED: Pace = Pace {
    idle: Duration::from_secs(5),
    slowest: Duration::from_secs(60),
};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("liquid-gate-worker: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = Config::from_env().map_err(|e| e.to_string())?;
    let Chores {
        send,
        settle,
        signed,
    } = lg_runtime::chores(&config)
        .await
        .map_err(|e| e.to_string())?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut worker = Worker::new(|line| eprintln!("liquid-gate-worker: {line}"));
    worker.start(send, SEND);
    worker.start(settle, SETTLE);
    worker.start(signed, SIGNED);
    eprintln!("liquid-gate-worker: running");
    worker
        .run_until(async {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        })
        .await
}

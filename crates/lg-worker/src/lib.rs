//! Loops only: when each of the engine's chores runs, and how the worker stops
//! (BUILD_README §2). What is due, and doing it, is `lg-engine`'s.
//!
//! Every chore has a loop of its own, so a slow submission never holds back a
//! reconciliation. A chore's work is claimed in the database, so several workers may run
//! at once, and a worker that dies leaves nothing that another won't pick up.
//!
//! Ported from wallet-backend's `signed_batch/drainer.py` (`run_forever`): drain again at
//! once while there is work, sleep a poll interval when there is none, log a failed pass
//! and go on. What changed: a pass that met trouble backs off instead of retrying at the
//! same pace, and stopping lets the pass in hand finish.

use std::time::Duration;

use lg_engine::chore::Chore;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

/// How long stopping waits for the passes in hand. A pass cut off after that loses
/// nothing: its leases run out and the next worker settles what it left.
pub const GRACE: Duration = Duration::from_secs(10);

/// The first wait after trouble; it doubles from there.
const FIRST_BACKOFF: Duration = Duration::from_secs(1);

/// How often a chore runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// The wait after a pass that found nothing to do.
    pub idle: Duration,
    /// The longest wait after repeated trouble. A chore serves every organisation, so
    /// one's trouble must not slow the others by more than this.
    pub slowest: Duration,
}

/// The wait before the next pass, and what it depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rhythm {
    pace: Pace,
    /// Passes with trouble, in a row.
    troubled: u32,
}

impl Rhythm {
    fn new(pace: Pace) -> Self {
        Rhythm { pace, troubled: 0 }
    }

    /// After a pass that moved `done` things on, with or without trouble.
    fn next(&mut self, done: usize, trouble: bool) -> Duration {
        if trouble {
            let doubled = FIRST_BACKOFF.saturating_mul(1 << self.troubled.min(16));
            self.troubled = self.troubled.saturating_add(1);
            return doubled.min(self.pace.slowest);
        }
        self.troubled = 0;
        if done > 0 {
            Duration::ZERO
        } else {
            self.pace.idle
        }
    }
}

/// The worker: its chores' loops, and the signal that stops them.
#[derive(Debug)]
pub struct Worker {
    stop: watch::Sender<bool>,
    loops: JoinSet<&'static str>,
    log: fn(&str),
}

impl Worker {
    /// A worker with nothing to do yet, reporting trouble to `log`.
    pub fn new(log: fn(&str)) -> Self {
        Worker {
            stop: watch::Sender::new(false),
            loops: JoinSet::new(),
            log,
        }
    }

    /// Starts `chore`'s loop. Must be called inside a tokio runtime.
    pub fn start<C: Chore>(&mut self, chore: C, pace: Pace) {
        let stop = self.stop.subscribe();
        self.loops.spawn(repeat(chore, pace, stop, self.log));
    }

    /// Runs until `stop` resolves, then lets the passes in hand finish, for [`GRACE`] at
    /// most. An error means a loop died (a bug): the process should end and be started
    /// again, rather than run on with a chore missing.
    pub async fn run_until(mut self, stop: impl Future<Output = ()>) -> Result<(), String> {
        let died = tokio::select! {
            () = stop => None,
            ended = self.loops.join_next() => Some(match ended {
                Some(Ok(name)) => format!("{name} ended by itself"),
                Some(Err(error)) => format!("a chore died: {error}"),
                None => "there is nothing to run".to_owned(),
            }),
        };
        self.stop.send_replace(true);
        let finished = timeout(GRACE, async {
            while self.loops.join_next().await.is_some() {}
        });
        if finished.await.is_err() {
            (self.log)("stopping: a pass was still running and is cut off");
            self.loops.shutdown().await;
        }
        died.map_or(Ok(()), Err)
    }
}

/// Runs `chore` at `pace` until told to stop, always between two passes.
async fn repeat<C: Chore>(
    chore: C,
    pace: Pace,
    mut stop: watch::Receiver<bool>,
    log: fn(&str),
) -> &'static str {
    let name = chore.name();
    let mut rhythm = Rhythm::new(pace);
    while !*stop.borrow() {
        let (done, trouble) = match chore.run().await {
            Ok(progress) => (progress.done, progress.trouble),
            Err(error) => (0, Some(error)),
        };
        if let Some(trouble) = &trouble {
            log(&format!("{name}: {trouble}"));
        }
        let wait = rhythm.next(done, trouble.is_some());
        tokio::select! {
            () = sleep(wait) => {}
            // An error means the worker is gone, which is a stop too.
            _ = stop.wait_for(|stop| *stop) => break,
        }
    }
    name
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use lg_engine::chore::Progress;
    use tokio::time::Instant;

    use super::*;

    const PACE: Pace = Pace {
        idle: Duration::from_millis(500),
        slowest: Duration::from_secs(5),
    };

    /// Answers from a script, then "nothing to do", and notes when each pass began.
    struct Scripted {
        answers: Mutex<Vec<Result<Progress, String>>>,
        passes: Arc<Mutex<Vec<Instant>>>,
        takes: Duration,
    }

    impl Chore for Scripted {
        fn name(&self) -> &'static str {
            "scripted"
        }

        async fn run(&self) -> Result<Progress, String> {
            self.passes.lock().unwrap().push(Instant::now());
            sleep(self.takes).await;
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                Ok(Progress::default())
            } else {
                answers.remove(0)
            }
        }
    }

    fn done(done: usize) -> Result<Progress, String> {
        Ok(Progress {
            done,
            trouble: None,
        })
    }

    #[tokio::test(start_paused = true)]
    async fn wrk_01_a_chore_runs_again_at_once_while_there_is_work_and_backs_off_on_trouble() {
        let passes = Arc::new(Mutex::new(Vec::new()));
        let mut worker = Worker::new(|_| {});
        let partly = Ok(Progress {
            done: 3,
            trouble: Some("one organisation's ledger read failed".to_owned()),
        });
        let away = || Err("the database is away".to_owned());
        worker.start(
            Scripted {
                answers: Mutex::new(vec![
                    done(2),
                    done(0),
                    partly,
                    away(),
                    away(),
                    away(),
                    done(0),
                    away(),
                ]),
                passes: passes.clone(),
                takes: Duration::ZERO,
            },
            PACE,
        );
        worker
            .run_until(sleep(Duration::from_secs(16)))
            .await
            .unwrap();
        let waits: Vec<u128> = passes
            .lock()
            .unwrap()
            .windows(2)
            .take(8)
            .map(|pair| (pair[1] - pair[0]).as_millis())
            .collect();
        // Work: at once. Nothing: the idle wait. Trouble: 1 s, doubling to the slowest,
        // and from the start again after a clean pass.
        assert_eq!(waits, [0, 500, 1000, 2000, 4000, 5000, 500, 1000]);
    }

    #[tokio::test(start_paused = true)]
    async fn wrk_02_stopping_lets_a_pass_finish_and_a_dead_chore_ends_the_worker() {
        let started = Instant::now();
        let passes = Arc::new(Mutex::new(Vec::new()));
        let slow = |takes| Scripted {
            answers: Mutex::new(vec![done(1), done(1)]),
            passes: passes.clone(),
            takes,
        };
        let mut worker = Worker::new(|_| {});
        worker.start(slow(Duration::from_secs(4)), PACE);
        worker
            .run_until(sleep(Duration::from_secs(1)))
            .await
            .unwrap();
        assert_eq!(started.elapsed(), Duration::from_secs(4), "it finished");
        assert_eq!(passes.lock().unwrap().len(), 1, "and no other pass began");

        let started = Instant::now();
        let mut worker = Worker::new(|_| {});
        worker.start(slow(Duration::from_secs(600)), PACE);
        worker
            .run_until(sleep(Duration::from_secs(1)))
            .await
            .unwrap();
        assert_eq!(started.elapsed(), Duration::from_secs(1) + GRACE, "cut off");

        struct Buggy;
        impl Chore for Buggy {
            fn name(&self) -> &'static str {
                "buggy"
            }
            async fn run(&self) -> Result<Progress, String> {
                panic!("a bug")
            }
        }
        let mut worker = Worker::new(|_| {});
        worker.start(slow(Duration::ZERO), PACE);
        worker.start(Buggy, PACE);
        let died = worker.run_until(std::future::pending()).await.unwrap_err();
        assert!(died.starts_with("a chore died"), "{died}");
    }
}

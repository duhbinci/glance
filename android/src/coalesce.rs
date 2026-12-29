//! A one-at-a-time background worker that keeps only the newest waiting job.
//!
//! Jobs run in order on a single thread, so a later job's effect always lands after an earlier
//! one. While a job runs, further submissions replace each other; the last one is never lost.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};

struct State<J> {
    running: bool,
    queued: Option<J>,
}

type Runner<J> = Arc<dyn Fn(J) + Send + Sync + 'static>;

/// Runs submitted jobs off the calling thread, coalescing those that arrive while busy.
pub struct Coalescer<J> {
    name: &'static str,
    state: Arc<Mutex<State<J>>>,
    run: Runner<J>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl<J: Send + 'static> Coalescer<J> {
    /// Creates an idle worker; `name` is given to its threads.
    pub fn new(name: &'static str, run: impl Fn(J) + Send + Sync + 'static) -> Self {
        Self {
            name,
            state: Arc::new(Mutex::new(State {
                running: false,
                queued: None,
            })),
            run: Arc::new(run),
        }
    }

    /// Runs `job` now, or right after the running one in place of any job already waiting.
    /// An error means no worker thread could be started and the job was dropped.
    pub fn submit(&self, job: J) -> io::Result<()> {
        let mut state = lock(&self.state);
        if state.running {
            state.queued = Some(job);
            return Ok(());
        }
        let shared = Arc::clone(&self.state);
        let run = Arc::clone(&self.run);
        // The new thread cannot touch the state until this guard is released.
        std::thread::Builder::new()
            .name(self.name.to_owned())
            .spawn(move || {
                let mut next = Some(job);
                while let Some(job) = next {
                    // A panicking job must not leave the worker marked busy for ever.
                    let _ = catch_unwind(AssertUnwindSafe(|| run(job)));
                    let mut state = lock(&shared);
                    next = state.queued.take();
                    state.running = next.is_some();
                }
            })?;
        state.running = true;
        Ok(())
    }

    /// True when no job is running or waiting.
    pub fn is_idle(&self) -> bool {
        !lock(&self.state).running
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(5);

    fn wait_idle<J: Send + 'static>(worker: &Coalescer<J>) {
        let deadline = Instant::now() + WAIT;
        while !worker.is_idle() {
            assert!(Instant::now() < deadline, "worker stayed busy");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn jobs_submitted_while_busy_collapse_into_the_newest() {
        let (started_tx, started) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let worker = Coalescer::new("test", move |job: u32| {
            started_tx.send(job).unwrap();
            lock(&gate).recv_timeout(WAIT).unwrap();
        });
        worker.submit(1).unwrap();
        assert_eq!(started.recv_timeout(WAIT).unwrap(), 1);
        worker.submit(2).unwrap();
        worker.submit(3).unwrap();
        assert!(!worker.is_idle());
        assert!(started.try_recv().is_err(), "only one job runs at a time");
        release.send(()).unwrap();
        assert_eq!(started.recv_timeout(WAIT).unwrap(), 3);
        release.send(()).unwrap();
        wait_idle(&worker);
        assert!(started.try_recv().is_err());
    }

    #[test]
    fn a_panicking_job_does_not_wedge_the_worker() {
        let (done_tx, done) = mpsc::channel();
        let worker = Coalescer::new("test", move |job: u32| {
            assert!(job != 1, "first job fails");
            done_tx.send(job).unwrap();
        });
        worker.submit(1).unwrap();
        wait_idle(&worker);
        worker.submit(2).unwrap();
        assert_eq!(done.recv_timeout(WAIT).unwrap(), 2);
    }
}

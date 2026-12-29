//! Runs secret store work off the UI thread and hands the results back to it.
//!
//! Android Keystore calls can take long enough to drop frames. Every save, remove and load goes
//! to one background thread, in the order the UI asked, so a save followed by a remove always
//! ends removed. Results come back on the UI thread through `slint::invoke_from_event_loop`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc::{Sender, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};

type Job = Box<dyn FnOnce() + Send>;
/// The rest of a finished job, ready to run on the UI thread.
type Action = Box<dyn FnOnce()>;
/// Yields the action once its job has finished.
type Waiting = Box<dyn FnMut() -> Option<Action>>;

static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

thread_local! {
    /// Jobs submitted by this (UI) thread and not yet delivered, oldest first.
    static WAITING: RefCell<VecDeque<Waiting>> = const { RefCell::new(VecDeque::new()) };
}

/// The background thread could not be started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unavailable;

fn send(job: Job) -> Result<(), Unavailable> {
    let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
    let job = match worker.as_ref() {
        Some(sender) => match sender.send(job) {
            Ok(()) => return Ok(()),
            Err(unsent) => unsent.0,
        },
        None => job,
    };
    let (sender, receiver) = channel::<Job>();
    std::thread::Builder::new()
        .name("glance-secrets".to_owned())
        .spawn(move || {
            for job in receiver {
                job();
            }
        })
        .map_err(|_| Unavailable)?;
    sender.send(job).map_err(|_| Unavailable)?;
    *worker = Some(sender);
    Ok(())
}

/// Queues `job` for the secret thread; `done` later runs on the calling UI thread with its
/// result, or `None` if the job was lost. Jobs run and are delivered in submission order.
pub fn submit<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(Option<T>) + 'static,
) -> Result<(), Unavailable> {
    let (result, receiver) = channel();
    send(Box::new(move || {
        let _ = result.send(job());
        drop(result);
        // Fails only without an event loop (tests) or once it has quit.
        let _ = slint::invoke_from_event_loop(deliver);
    }))?;
    let mut done = Some(done);
    WAITING.with_borrow_mut(|waiting| {
        waiting.push_back(Box::new(move || {
            let outcome = match receiver.try_recv() {
                Ok(value) => Some(value),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => None,
            };
            let done = done.take()?;
            Some(Box::new(move || done(outcome)) as Action)
        }));
    });
    Ok(())
}

/// Runs the callbacks of finished jobs. Must be called on the thread that submitted them.
pub fn deliver() {
    loop {
        // The borrow ends before the action runs, so an action may submit more jobs.
        let action = WAITING.with_borrow_mut(|waiting| {
            let action = waiting.front_mut().and_then(|poll| poll());
            if action.is_some() {
                waiting.pop_front();
            }
            action
        });
        match action {
            Some(action) => action(),
            None => return,
        }
    }
}

/// Tests have no event loop: waits for this thread's jobs and delivers them.
#[cfg(test)]
#[allow(clippy::panic)]
pub(crate) fn settle() {
    let started = std::time::Instant::now();
    loop {
        deliver();
        if WAITING.with_borrow(VecDeque::is_empty) {
            return;
        }
        if started.elapsed() > std::time::Duration::from_secs(10) {
            panic!("secret jobs did not finish");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Tests that publish key masks into the process-wide snapshot take this so they cannot
/// overwrite each other's.
#[cfg(test)]
pub(crate) fn snapshot_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::sync::Arc;

    #[test]
    fn jobs_run_and_deliver_in_submission_order_off_the_calling_thread() {
        let caller = std::thread::current().id();
        let log = Arc::new(Mutex::new(Vec::new()));
        let delivered = Rc::new(RefCell::new(Vec::new()));
        let (release, gate) = channel::<()>();
        let mut gate = Some(gate);
        for number in 0..3 {
            let log = log.clone();
            let delivered = delivered.clone();
            // The first job is held back; the later ones must still wait their turn.
            let gate = gate.take();
            submit(
                move || {
                    if let Some(gate) = gate {
                        gate.recv().unwrap();
                    }
                    assert_ne!(std::thread::current().id(), caller);
                    log.lock().unwrap().push(number);
                    number
                },
                move |value| delivered.borrow_mut().push(value),
            )
            .unwrap();
        }
        deliver();
        assert!(delivered.borrow().is_empty());
        release.send(()).unwrap();
        settle();
        assert_eq!(*log.lock().unwrap(), vec![0, 1, 2]);
        assert_eq!(*delivered.borrow(), vec![Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn a_callback_may_submit_another_job() {
        let seen = Rc::new(RefCell::new(0));
        let inner = seen.clone();
        submit(
            || 1,
            move |_| {
                submit(|| 2, move |value| *inner.borrow_mut() = value.unwrap()).unwrap();
            },
        )
        .unwrap();
        settle();
        assert_eq!(*seen.borrow(), 2);
    }
}

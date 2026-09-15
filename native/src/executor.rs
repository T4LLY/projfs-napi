use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, mpsc},
    thread,
};

type ExecutorJob = Box<dyn FnOnce() + Send + 'static>;

#[derive(Debug)]
pub(crate) enum ExecutorStartError {
    ZeroWorkers,
    Spawn(std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExecutorUnavailable;

/// Package-owned worker pool for blocking native work.
///
/// The pool bounds simultaneous work by `worker_count` and isolates panics so
/// one submitted job cannot permanently shrink the worker set. Queue policy is
/// deliberately not part of this primitive yet; callers own workload lanes and
/// backpressure semantics.
pub(crate) struct BlockingExecutor {
    sender: mpsc::Sender<ExecutorJob>,
}

impl BlockingExecutor {
    pub(crate) fn new(
        worker_count: usize,
        thread_name_prefix: &str,
    ) -> Result<Self, ExecutorStartError> {
        if worker_count == 0 {
            return Err(ExecutorStartError::ZeroWorkers);
        }

        let (sender, receiver) = mpsc::channel::<ExecutorJob>();
        let receiver = Arc::new(Mutex::new(receiver));

        for index in 0..worker_count {
            let receiver = receiver.clone();
            thread::Builder::new()
                .name(format!("{thread_name_prefix}-{index}"))
                .spawn(move || worker_loop(receiver))
                .map_err(ExecutorStartError::Spawn)?;
        }

        Ok(Self { sender })
    }

    pub(crate) fn submit(
        &self,
        operation: impl FnOnce() + Send + 'static,
    ) -> Result<(), ExecutorUnavailable> {
        self.sender
            .send(Box::new(operation))
            .map_err(|_| ExecutorUnavailable)
    }
}

fn worker_loop(receiver: Arc<Mutex<mpsc::Receiver<ExecutorJob>>>) {
    loop {
        let job = {
            // The mutex protects only the mpsc receiver. No submitted job runs
            // while it is held, so there is no package state invariant to
            // reconstruct if the guard was poisoned; recovering the receiver
            // is safe and keeps the worker set available.
            let receiver = receiver
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            receiver.recv()
        };

        let Ok(job) = job else {
            return;
        };

        // A panic in one submitted operation must not permanently shrink the
        // worker set. Each caller remains responsible for its own normal error
        // and deferred-completion boundary.
        let _ = catch_unwind(AssertUnwindSafe(|| job()));
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc, Barrier,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    };

    use super::*;

    #[test]
    fn executor_requires_at_least_one_worker() {
        assert!(matches!(
            BlockingExecutor::new(0, "projfs-test-worker"),
            Err(ExecutorStartError::ZeroWorkers)
        ));
    }

    #[test]
    fn executor_bounds_simultaneous_jobs_to_worker_count() {
        const WORKERS: usize = 2;
        const JOBS: usize = 8;

        let executor = BlockingExecutor::new(WORKERS, "projfs-test-worker").expect("executor");
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(WORKERS + 1));
        let release = Arc::new(Barrier::new(WORKERS + 1));
        let (done_tx, done_rx) = mpsc::channel();

        for index in 0..JOBS {
            let active = active.clone();
            let peak = peak.clone();
            let entered = entered.clone();
            let release = release.clone();
            let done_tx = done_tx.clone();
            executor
                .submit(move || {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    if index < WORKERS {
                        entered.wait();
                        release.wait();
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                    done_tx.send(()).expect("announce completion");
                })
                .expect("submit job");
        }
        drop(done_tx);

        entered.wait();
        assert_eq!(active.load(Ordering::SeqCst), WORKERS);
        assert_eq!(peak.load(Ordering::SeqCst), WORKERS);
        release.wait();

        for _ in 0..JOBS {
            done_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("job completion");
        }
        assert!(peak.load(Ordering::SeqCst) <= WORKERS);
    }

    #[test]
    fn executor_keeps_worker_available_after_job_panic() {
        let executor = BlockingExecutor::new(1, "projfs-test-worker").expect("executor");
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        executor
            .submit(move || {
                started_tx.send(()).expect("announce panic job");
                panic!("intentional executor test panic");
            })
            .expect("submit panic job");

        started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("panic job started");

        executor
            .submit(move || done_tx.send(()).expect("announce completion"))
            .expect("submit follow-up job");

        done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("worker survived panic");
    }
}

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
};

type NativeJob = Box<dyn FnOnce() + Send + 'static>;

/// Package-owned worker set for blocking ProjectedFSLib calls initiated from
/// JavaScript. Keeping this executor separate from libuv avoids starving JS
/// work that a ProjectedFSLib call may itself cause, while bounding native OS
/// thread creation under bursty state/mutation workloads.
struct NativeOperationExecutor {
    sender: mpsc::Sender<NativeJob>,
}

impl NativeOperationExecutor {
    fn new(worker_count: usize) -> Result<Self, String> {
        if worker_count == 0 {
            return Err("native operation executor requires at least one worker".to_owned());
        }

        let (sender, receiver) = mpsc::channel::<NativeJob>();
        let receiver = Arc::new(Mutex::new(receiver));

        for index in 0..worker_count {
            let receiver = receiver.clone();
            thread::Builder::new()
                .name(format!("projfs-native-operation-{index}"))
                .spawn(move || worker_loop(receiver))
                .map_err(|error| format!("failed to start native operation worker: {error}"))?;
        }

        Ok(Self { sender })
    }

    fn submit(&self, job: NativeJob) -> Result<(), String> {
        self.sender
            .send(job)
            .map_err(|_| "native operation executor is unavailable".to_owned())
    }
}

fn worker_loop(receiver: Arc<Mutex<mpsc::Receiver<NativeJob>>>) {
    loop {
        let job = {
            // The mutex protects only the mpsc receiver. No submitted job runs
            // while it is held, so there is no package state invariant to
            // reconstruct if the guard was poisoned; recovering the receiver
            // is safe and keeps the bounded worker set available.
            let receiver = receiver
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            receiver.recv()
        };

        let Ok(job) = job else {
            return;
        };

        // A panic in one submitted operation must not permanently shrink the
        // bounded worker set. The operation's existing deferred/error boundary
        // remains responsible for normal ProjectedFSLib failures.
        let _ = catch_unwind(AssertUnwindSafe(|| job()));
    }
}

fn global_executor() -> Result<&'static NativeOperationExecutor, String> {
    static EXECUTOR: OnceLock<Result<NativeOperationExecutor, String>> = OnceLock::new();
    let worker_count = thread::available_parallelism().map_or(1, |count| count.get());
    EXECUTOR
        .get_or_init(|| NativeOperationExecutor::new(worker_count))
        .as_ref()
        .map_err(|error| error.clone())
}

pub(super) fn submit_native_operation(
    operation: impl FnOnce() + Send + 'static,
) -> ::napi::Result<()> {
    global_executor()
        .and_then(|executor| executor.submit(Box::new(operation)))
        .map_err(::napi::Error::from_reason)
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
    fn executor_bounds_simultaneous_native_jobs_to_worker_count() {
        const WORKERS: usize = 2;
        const JOBS: usize = 8;

        let executor = NativeOperationExecutor::new(WORKERS).expect("executor");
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
                .submit(Box::new(move || {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    if index < WORKERS {
                        entered.wait();
                        release.wait();
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                    done_tx.send(()).expect("announce completion");
                }))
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
}

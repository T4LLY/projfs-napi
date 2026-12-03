use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, OnceLock,
    },
    thread,
};

use crate::executor::{BlockingExecutor, ExecutorStartError, ExecutorSubmitError};

fn start_error_message(error: ExecutorStartError) -> String {
    match error {
        ExecutorStartError::ZeroWorkers => {
            "native operation executor requires at least one worker".to_owned()
        }
        ExecutorStartError::Spawn(error) => {
            format!("failed to start native operation worker: {error}")
        }
    }
}

fn submit_error(error: ExecutorSubmitError) -> ::napi::Error {
    match error {
        ExecutorSubmitError::QueueFull => ::napi::Error::new(
            ::napi::Status::QueueFull,
            "native operation executor queue is full",
        ),
        ExecutorSubmitError::Unavailable => {
            ::napi::Error::from_reason("native operation executor is unavailable")
        }
    }
}

struct NativeOperationExecutor {
    pool: BlockingExecutor,
    waiting: Arc<AtomicUsize>,
    capacity: usize,
}

impl NativeOperationExecutor {
    fn new(worker_count: usize) -> Result<Self, ExecutorStartError> {
        // Match native file-read admission: one waiting slot per worker.
        Ok(Self {
            pool: BlockingExecutor::new_bounded(
                worker_count,
                worker_count,
                "projfs-native-operation",
            )?,
            waiting: Arc::new(AtomicUsize::new(0)),
            capacity: worker_count,
        })
    }

    fn reserve(&self) -> Result<NativeOperationAdmission<'_>, ExecutorSubmitError> {
        self.waiting
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |waiting| {
                if waiting < self.capacity {
                    Some(waiting + 1)
                } else {
                    None
                }
            })
            .map_err(|_| ExecutorSubmitError::QueueFull)?;
        Ok(NativeOperationAdmission {
            pool: &self.pool,
            slot: WaitingSlot(self.waiting.clone()),
        })
    }
}

struct WaitingSlot(Arc<AtomicUsize>);

impl Drop for WaitingSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Reserve before creating a Node deferred or acquiring a provider lease.
/// The reservation covers both preparation and time spent in the queue.
/// Dropping it before submission rolls back admission automatically.
pub(super) struct NativeOperationAdmission<'a> {
    pool: &'a BlockingExecutor,
    slot: WaitingSlot,
}

impl NativeOperationAdmission<'_> {
    pub(super) fn submit(self, operation: impl FnOnce() + Send + 'static) -> ::napi::Result<()> {
        let Self { pool, slot } = self;
        // Every queued job owns a slot, so the physical queue cannot be full
        // for a successfully reserved admission. Release at worker entry,
        // not completion, so running jobs do not consume waiting capacity.
        pool.submit(move || {
            drop(slot);
            operation();
        })
        .map_err(submit_error)
    }
}

pub(super) fn reserve_native_operation() -> ::napi::Result<NativeOperationAdmission<'static>> {
    static EXECUTOR: OnceLock<Result<NativeOperationExecutor, String>> = OnceLock::new();
    let executor = EXECUTOR
        .get_or_init(|| {
            let worker_count = thread::available_parallelism().map_or(1, |count| count.get());
            NativeOperationExecutor::new(worker_count).map_err(start_error_message)
        })
        .as_ref()
        .map_err(|error| ::napi::Error::from_reason(error.clone()))?;
    executor.reserve().map_err(submit_error)
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    #[test]
    fn abandoned_reservation_releases_capacity() {
        let executor = NativeOperationExecutor::new(1).expect("executor");
        let reservation = executor.reserve().expect("reserve");
        assert!(matches!(
            executor.reserve(),
            Err(ExecutorSubmitError::QueueFull)
        ));
        drop(reservation);
        assert!(executor.reserve().is_ok());
        assert_eq!(executor.waiting.load(Ordering::Acquire), 0);
    }

    #[test]
    fn saturation_rejects_new_work_and_completes_accepted_work() {
        let executor = NativeOperationExecutor::new(1).expect("executor");
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        executor
            .reserve()
            .expect("first reservation")
            .submit(move || {
                entered_tx.send(()).expect("worker entered");
                release_rx.recv().expect("release worker");
            })
            .expect("first submission");
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker running");
        executor
            .reserve()
            .expect("second reservation")
            .submit(move || done_tx.send(()).expect("queued job completed"))
            .expect("second submission");
        let result = executor.reserve();
        assert!(matches!(result, Err(ExecutorSubmitError::QueueFull)));
        assert_eq!(
            submit_error(ExecutorSubmitError::QueueFull).status,
            ::napi::Status::QueueFull
        );
        release_tx.send(()).expect("release worker");
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("accepted job completed");
        assert_eq!(executor.waiting.load(Ordering::Acquire), 0);
        assert!(executor.reserve().is_ok());
    }
}

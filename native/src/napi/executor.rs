use std::{sync::OnceLock, thread};

use crate::executor::{BlockingExecutor, ExecutorStartError};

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

fn global_executor() -> Result<&'static BlockingExecutor, String> {
    static EXECUTOR: OnceLock<Result<BlockingExecutor, String>> = OnceLock::new();
    let worker_count = thread::available_parallelism().map_or(1, |count| count.get());
    EXECUTOR
        .get_or_init(|| {
            BlockingExecutor::new(worker_count, "projfs-native-operation")
                .map_err(start_error_message)
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) fn submit_native_operation(
    operation: impl FnOnce() + Send + 'static,
) -> ::napi::Result<()> {
    global_executor()
        .and_then(|executor| {
            executor
                .submit(operation)
                .map_err(|_| "native operation executor is unavailable".to_owned())
        })
        .map_err(::napi::Error::from_reason)
}

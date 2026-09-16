use std::{
    cell::Cell,
    fs::File,
    os::windows::fs::FileExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use crate::{
    executor::{BlockingExecutor, ExecutorStartError, ExecutorSubmitError},
    namespace::{EntryKind, PlaceholderInfo},
};

use super::super::{
    BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingRetirement, FileData,
    FileReadRequest,
};
use super::NativeFileBackingBuildError;

#[cfg(debug_assertions)]
use std::ffi::OsString;

const NATIVE_FILE_READ_MAX_BYTES: u32 = 4 * 1024 * 1024;

#[cfg(debug_assertions)]
const TEST_READ_CAP_MIB_ENV: &str = "PROJFS_TEST_NATIVE_FILE_READ_MAX_MIB";
#[cfg(debug_assertions)]
const TEST_WORKER_COUNT_ENV: &str = "PROJFS_TEST_NATIVE_FILE_WORKER_COUNT";

pub(super) fn max_file_read_length() -> u32 {
    #[cfg(debug_assertions)]
    if let Some(value) = debug_mib_override(std::env::var_os(TEST_READ_CAP_MIB_ENV)) {
        return value;
    }

    NATIVE_FILE_READ_MAX_BYTES
}

pub(super) fn dispatch_read(
    source_path: Option<PathBuf>,
    projected_size: u64,
    request: FileReadRequest,
    completion: BackingCompletion<FileData>,
) -> BackingDispatch<FileData> {
    if let Err(error) = validate_read_request(source_path.as_ref(), projected_size, &request) {
        return BackingDispatch::fail(error);
    }
    if request.length() == 0 {
        return BackingDispatch::complete(FileData::new(Vec::new()));
    }

    let executor = match native_file_executor() {
        Ok(executor) => executor,
        Err(error) => return BackingDispatch::fail(error),
    };
    dispatch_deferred_read(executor, completion, move || {
        read_source(source_path.as_ref(), projected_size, &request)
    })
}

thread_local! {
    static IN_NATIVE_FILE_COMPLETION: Cell<bool> = const { Cell::new(false) };
}

fn dispatch_deferred_read(
    executor: &NativeFileReadExecutor,
    completion: BackingCompletion<FileData>,
    read: impl FnOnce() -> Result<FileData, BackingError> + Send + 'static,
) -> BackingDispatch<FileData> {
    let pending = Arc::new(PendingFileRead::new(completion));
    let worker_pending = pending.clone();
    let job = move || {
        // Retirement before admission to a worker should avoid the local file
        // operation entirely. If retirement races after this check, the read
        // may finish, but `complete` still observes the retired continuation
        // and discards the late result.
        if !worker_pending.is_active() {
            return;
        }

        let result = catch_unwind(AssertUnwindSafe(read)).unwrap_or_else(|_| {
            Err(BackingError::new(
                BackingErrorKind::Unavailable,
                "native file backing read panicked",
            ))
        });
        with_native_file_completion(|| worker_pending.complete(result));
    };

    let submit = if in_native_file_completion() {
        let failed_pending = pending.clone();
        executor.submit_continuation(job, move |error| {
            failed_pending.complete(Err(executor_submit_error(error)));
        })
    } else {
        executor.submit_new(job)
    };

    if let Err(error) = submit {
        return BackingDispatch::fail(executor_submit_error(error));
    }

    BackingDispatch::pending_with(PendingFileRead::retirement(&pending))
}

struct NativeFileReadExecutor {
    io: Arc<BlockingExecutor>,
    continuation_admission: BlockingExecutor,
    waiting_continuations: Arc<AtomicUsize>,
}

impl NativeFileReadExecutor {
    fn new(worker_count: usize, queue_capacity: usize) -> Result<Self, ExecutorStartError> {
        Ok(Self {
            io: Arc::new(BlockingExecutor::new_bounded(
                worker_count,
                queue_capacity,
                "projfs-native-file-io",
            )?),
            // Continuation admission never performs file I/O. A single
            // package-owned waiter is enough to transfer already-accepted
            // hydration chunks back into the bounded I/O lane as capacity
            // becomes available.
            continuation_admission: BlockingExecutor::new(
                1,
                "projfs-native-file-admission",
            )?,
            waiting_continuations: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn submit_new(
        &self,
        operation: impl FnOnce() + Send + 'static,
    ) -> Result<(), ExecutorSubmitError> {
        // Once an accepted hydration is waiting for its next chunk, preserve
        // progress for that command instead of allowing newly arriving reads
        // to refill every freed queue slot. New ProjFS callbacks still fail
        // closed without waiting.
        if self.waiting_continuations.load(Ordering::Acquire) != 0 {
            return Err(ExecutorSubmitError::QueueFull);
        }
        self.io.submit(operation)
    }

    fn submit_continuation(
        &self,
        operation: impl FnOnce() + Send + 'static,
        on_failure: impl FnOnce(ExecutorSubmitError) + Send + 'static,
    ) -> Result<(), ExecutorSubmitError> {
        self.waiting_continuations.fetch_add(1, Ordering::AcqRel);
        let io = self.io.clone();
        let waiting = self.waiting_continuations.clone();
        let submit = self.continuation_admission.submit(move || {
            let result = io.submit_wait(operation);
            waiting.fetch_sub(1, Ordering::AcqRel);
            if let Err(error) = result {
                on_failure(error);
            }
        });
        if let Err(error) = submit {
            self.waiting_continuations.fetch_sub(1, Ordering::AcqRel);
            return Err(error);
        }
        Ok(())
    }
}

fn in_native_file_completion() -> bool {
    IN_NATIVE_FILE_COMPLETION.with(Cell::get)
}

fn with_native_file_completion<T>(complete: impl FnOnce() -> T) -> T {
    struct RestoreCompletionContext(bool);

    impl Drop for RestoreCompletionContext {
        fn drop(&mut self) {
            IN_NATIVE_FILE_COMPLETION.with(|active| active.set(self.0));
        }
    }

    IN_NATIVE_FILE_COMPLETION.with(|active| {
        let previous = active.replace(true);
        let _restore = RestoreCompletionContext(previous);
        complete()
    })
}

fn native_file_executor() -> Result<&'static NativeFileReadExecutor, BackingError> {
    static EXECUTOR: OnceLock<Result<NativeFileReadExecutor, String>> = OnceLock::new();
    let worker_count = {
        #[cfg(debug_assertions)]
        if let Some(value) = debug_worker_count_override(std::env::var_os(TEST_WORKER_COUNT_ENV)) {
            value
        } else {
            thread::available_parallelism().map_or(1, |count| count.get())
        }
        #[cfg(not(debug_assertions))]
        {
            thread::available_parallelism().map_or(1, |count| count.get())
        }
    };
    EXECUTOR
        .get_or_init(|| {
            NativeFileReadExecutor::new(worker_count, native_file_queue_capacity(worker_count))
                .map_err(executor_start_error_message)
        })
        .as_ref()
        .map_err(|message| BackingError::new(BackingErrorKind::Unavailable, message.clone()))
}

fn executor_submit_error(error: ExecutorSubmitError) -> BackingError {
    let message = match error {
        ExecutorSubmitError::QueueFull => "native file backing executor queue is full",
        ExecutorSubmitError::Unavailable => "native file backing executor is unavailable",
    };
    BackingError::new(BackingErrorKind::Unavailable, message)
}

fn native_file_queue_capacity(worker_count: usize) -> usize {
    // Keep at most one waiting read for each active worker. Together with the
    // running worker set this bounds accepted native-file work to 2W without
    // introducing a machine-independent magic queue size. This is a private
    // admission limit, not a public concurrency guarantee.
    worker_count
}

#[cfg(debug_assertions)]
fn debug_mib_override(raw: Option<OsString>) -> Option<u32> {
    let raw = raw?.into_string().ok()?;
    let mib = raw.parse::<u64>().ok()?;
    if mib == 0 {
        return None;
    }
    let bytes = mib.checked_mul(1024 * 1024)?;
    u32::try_from(bytes).ok()
}

#[cfg(debug_assertions)]
fn debug_worker_count_override(raw: Option<OsString>) -> Option<usize> {
    let raw = raw?.into_string().ok()?;
    let workers = raw.parse::<usize>().ok()?;
    (workers > 0).then_some(workers)
}

fn executor_start_error_message(error: ExecutorStartError) -> String {
    match error {
        ExecutorStartError::ZeroWorkers => {
            "native file backing executor requires at least one worker".to_owned()
        }
        ExecutorStartError::Spawn(error) => {
            format!("failed to start native file backing worker: {error}")
        }
    }
}

struct PendingFileRead {
    completion: Mutex<Option<BackingCompletion<FileData>>>,
}

impl PendingFileRead {
    fn new(completion: BackingCompletion<FileData>) -> Self {
        Self {
            completion: Mutex::new(Some(completion)),
        }
    }

    fn is_active(&self) -> bool {
        lock_completion(&self.completion).is_some()
    }

    fn complete(&self, result: Result<FileData, BackingError>) {
        let completion = lock_completion(&self.completion).take();
        if let Some(completion) = completion {
            completion.complete(result);
        }
    }

    fn retirement(pending: &Arc<Self>) -> BackingRetirement {
        let pending = Arc::downgrade(pending);
        BackingRetirement::new(move || {
            if let Some(pending) = pending.upgrade() {
                let _ = lock_completion(&pending.completion).take();
            }
        })
    }
}

fn lock_completion<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // One pending read owns only one completion continuation. Poison recovery
    // cannot violate provider command ownership because the CommandCoordinator
    // independently owns cancellation, native access, and final completion.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn validate_read_request(
    source_path: Option<&PathBuf>,
    projected_size: u64,
    request: &FileReadRequest,
) -> Result<(), BackingError> {
    if source_path.is_none() {
        return Err(BackingError::new(
            BackingErrorKind::InvalidData,
            format!(
                "projected path is not backed by file data: {:?}",
                request.path()
            ),
        ));
    }
    let end = request
        .byte_offset()
        .checked_add(request.length() as u64)
        .ok_or_else(|| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                "file read range overflows u64",
            )
        })?;
    if end > projected_size {
        return Err(BackingError::new(
            BackingErrorKind::InvalidData,
            format!(
                "file read range {:#x}..{:#x} exceeds projected size {}",
                request.byte_offset(),
                end,
                projected_size
            ),
        ));
    }
    Ok(())
}

pub(super) fn read_source(
    source_path: Option<&PathBuf>,
    projected_size: u64,
    request: &FileReadRequest,
) -> Result<FileData, BackingError> {
    validate_read_request(source_path, projected_size, request)?;
    let source_path = source_path.expect("validated source path");
    if request.length() == 0 {
        return Ok(FileData::new(Vec::new()));
    }

    let file = File::open(source_path).map_err(|error| io_error(source_path, error))?;
    let metadata = file
        .metadata()
        .map_err(|error| io_error(source_path, error))?;
    if !metadata.is_file() {
        return Err(BackingError::new(
            BackingErrorKind::InvalidData,
            format!(
                "backing source is not a regular file: {}",
                source_path.display()
            ),
        ));
    }
    if metadata.len() != projected_size {
        return Err(BackingError::new(
            BackingErrorKind::InvalidData,
            format!(
                "backing source size changed for {}: expected {}, got {}",
                source_path.display(),
                projected_size,
                metadata.len()
            ),
        ));
    }

    let mut bytes = vec![0_u8; request.length() as usize];
    let mut filled = 0usize;
    while filled < bytes.len() {
        let offset = request.byte_offset() + filled as u64;
        let read = file
            .seek_read(&mut bytes[filled..], offset)
            .map_err(|error| io_error(source_path, error))?;
        if read == 0 {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!(
                    "backing source returned an early EOF at offset {}: {}",
                    offset,
                    source_path.display()
                ),
            ));
        }
        filled += read;
    }

    Ok(FileData::new(bytes))
}

pub(super) fn validate_source(
    virtual_path: &Path,
    placeholder: &PlaceholderInfo,
    source_path: Option<&PathBuf>,
) -> Result<(), NativeFileBackingBuildError> {
    let is_symlink = placeholder.extended_info().is_some();
    let is_file = placeholder.metadata().kind() == EntryKind::File;

    match (is_file, is_symlink, source_path) {
        (true, false, Some(source_path)) => {
            let file = File::open(source_path).map_err(|error| {
                NativeFileBackingBuildError::SourceUnavailable {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    detail: error.to_string(),
                }
            })?;
            let metadata = file.metadata().map_err(|error| {
                NativeFileBackingBuildError::SourceUnavailable {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    detail: error.to_string(),
                }
            })?;
            if !metadata.is_file() {
                return Err(NativeFileBackingBuildError::SourceNotRegularFile {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                });
            }
            let expected = placeholder.metadata().file_size();
            if metadata.len() != expected {
                return Err(NativeFileBackingBuildError::SourceSizeMismatch {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    expected,
                    actual: metadata.len(),
                });
            }
            Ok(())
        }
        (true, false, None) => Err(NativeFileBackingBuildError::MissingSource {
            path: virtual_path.to_path_buf(),
        }),
        (_, _, Some(source_path)) => Err(NativeFileBackingBuildError::UnexpectedSource {
            path: virtual_path.to_path_buf(),
            source_path: source_path.clone(),
        }),
        (_, _, None) => Ok(()),
    }
}

fn io_error(path: &Path, error: std::io::Error) -> BackingError {
    let kind = match error.kind() {
        std::io::ErrorKind::NotFound => BackingErrorKind::NotFound,
        std::io::ErrorKind::PermissionDenied => BackingErrorKind::AccessDenied,
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof => {
            BackingErrorKind::InvalidData
        }
        _ => BackingErrorKind::Other,
    };
    BackingError::new(kind, format!("backing file {}: {error}", path.display()))
}

#[cfg(test)]
mod tests;

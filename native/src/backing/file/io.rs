use std::{
    fs::File,
    os::windows::fs::FileExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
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

#[cfg(debug_assertions)]
const TEST_READ_CAP_MIB_ENV: &str = "PROJFS_TEST_NATIVE_FILE_READ_MAX_MIB";
#[cfg(debug_assertions)]
const TEST_WORKER_COUNT_ENV: &str = "PROJFS_TEST_NATIVE_FILE_WORKER_COUNT";

pub(super) fn max_file_read_length() -> u32 {
    #[cfg(debug_assertions)]
    if let Some(value) = debug_mib_override(std::env::var_os(TEST_READ_CAP_MIB_ENV)) {
        return value;
    }

    u32::MAX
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
    let pending = Arc::new(PendingFileRead::new(completion));
    let worker_pending = pending.clone();

    let submit = executor.submit(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            read_source(source_path.as_ref(), projected_size, &request)
        }))
        .unwrap_or_else(|_| {
            Err(BackingError::new(
                BackingErrorKind::Unavailable,
                "native file backing read panicked",
            ))
        });
        worker_pending.complete(result);
    });

    if let Err(error) = submit {
        return BackingDispatch::fail(executor_submit_error(error));
    }

    BackingDispatch::pending_with(PendingFileRead::retirement(&pending))
}

fn native_file_executor() -> Result<&'static BlockingExecutor, BackingError> {
    static EXECUTOR: OnceLock<Result<BlockingExecutor, String>> = OnceLock::new();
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
            BlockingExecutor::new_bounded(
                worker_count,
                native_file_queue_capacity(worker_count),
                "projfs-native-file-io",
            )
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
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;

    fn pending_completion() -> (
        Arc<PendingFileRead>,
        mpsc::Receiver<Result<FileData, BackingError>>,
    ) {
        let (tx, rx) = mpsc::channel();
        let completion = BackingCompletion::new(move |result| {
            tx.send(result).expect("deliver pending file read result");
        });
        (Arc::new(PendingFileRead::new(completion)), rx)
    }

    #[test]
    fn executor_queue_saturation_fails_closed_as_unavailable() {
        let error = executor_submit_error(ExecutorSubmitError::QueueFull);
        assert_eq!(error.kind(), BackingErrorKind::Unavailable);
        assert_eq!(error.to_string(), "native file backing executor queue is full");
    }

    #[test]
    fn native_file_queue_capacity_tracks_worker_count() {
        assert_eq!(native_file_queue_capacity(1), 1);
        assert_eq!(native_file_queue_capacity(8), 8);
    }

    #[test]
    fn debug_read_cap_override_accepts_positive_mib_values() {
        assert_eq!(
            debug_mib_override(Some(OsString::from("4"))),
            Some(4 * 1024 * 1024)
        );
        assert_eq!(debug_mib_override(Some(OsString::from("0"))), None);
        assert_eq!(debug_mib_override(Some(OsString::from("invalid"))), None);
    }

    #[test]
    fn debug_worker_count_override_requires_positive_integer() {
        assert_eq!(
            debug_worker_count_override(Some(OsString::from("3"))),
            Some(3)
        );
        assert_eq!(debug_worker_count_override(Some(OsString::from("0"))), None);
        assert_eq!(
            debug_worker_count_override(Some(OsString::from("invalid"))),
            None
        );
    }

    #[test]
    fn retirement_discards_late_file_read_completion() {
        let (pending, result) = pending_completion();
        PendingFileRead::retirement(&pending).retire();

        pending.complete(Ok(FileData::new(vec![1, 2, 3])));

        assert!(result.recv_timeout(Duration::from_millis(20)).is_err());
    }

    #[test]
    fn pending_file_read_completion_is_one_shot() {
        let (pending, result) = pending_completion();

        pending.complete(Ok(FileData::new(vec![1])));
        pending.complete(Ok(FileData::new(vec![2])));

        let data = result
            .recv_timeout(Duration::from_secs(1))
            .expect("first completion")
            .expect("successful file data");
        assert_eq!(data.as_slice(), &[1]);
        assert!(result.try_recv().is_err());
    }
}

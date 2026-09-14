use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use ::napi::{
    Env, Status,
    bindgen_prelude::{BigInt, Buffer},
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;

use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingRetirement,
        BackingSource,
        DirectoryEnumerationRequest, FileData, FileReadRequest, PlaceholderRequest,
    },
    namespace::{NamespaceEntry, PlaceholderInfo},
};

use super::{
    diagnostics::NativeDiagnosticHandlerHandle,
    notification::{
        NativeNotificationHandlerHandle, NativeNotificationMapping, notification_registration,
    },
    provider::{start_provider, NativeProviderHandle},
    unref_threadsafe_function,
    types::{
        file_data_from_buffer, NativeBackingError, NativeDirectoryEnumerationRequest,
        NativeFileReadRequest, NativeNamespaceEntry, NativePlaceholderInfo,
        NativePlaceholderRequest, NativeProviderStartOptions,
    },
};

// These callbacks carry only request values. `CalleeHandled = false` is
// intentional: the default `true` form prepends an `Error | null` argument
// when invoking JavaScript, which would not match the private unary callback
// contract used by `src/backing-store.ts`.
type PlaceholderCallback =
    ThreadsafeFunction<NativePlaceholderRequest, (), NativePlaceholderRequest, Status, false>;
type EnumerationCallback = ThreadsafeFunction<
    NativeDirectoryEnumerationRequest,
    (),
    NativeDirectoryEnumerationRequest,
    Status,
    false,
>;
type FileReadCallback =
    ThreadsafeFunction<NativeFileReadRequest, (), NativeFileReadRequest, Status, false>;

// Keep host-backed hydration bounded even when ProjFS requests a very large
// range. Microsoft's Projected File System sample demonstrates 1 MiB
// PrjWriteFileData transfers for this exact split-range pattern. This remains
// a private adapter tuning value rather than a public callback-size contract.
const CALLBACK_FILE_READ_MAX_LENGTH: u32 = 1024 * 1024;

/// Private N-API handle consumed by the TypeScript callback-backing adapter.
///
/// ProjFS worker threads enqueue owned request values through napi-rs
/// `ThreadsafeFunction`s. JavaScript later resolves or rejects the opaque
/// request id through this handle. The core-facing [`BackingSource`] contract
/// therefore remains entirely independent from Node/N-API values.
#[napi(js_name = "NativeCallbackBacking")]
pub struct NativeCallbackBackingHandle {
    inner: Arc<CallbackBacking>,
}

#[napi]
impl NativeCallbackBackingHandle {
    #[napi(constructor)]
    pub fn new(
        get_placeholder: Arc<PlaceholderCallback>,
        enumerate_directory: Arc<EnumerationCallback>,
        read_file: Arc<FileReadCallback>,
    ) -> Self {
        Self {
            inner: Arc::new(CallbackBacking::new(
                get_placeholder,
                enumerate_directory,
                read_file,
            )),
        }
    }

    #[napi]
    pub fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        self.inner.release_event_loop(env)
    }

    #[napi]
    pub fn resolve_placeholder(
        &self,
        request_id: BigInt,
        value: Option<NativePlaceholderInfo>,
    ) -> ::napi::Result<()> {
        let request_id = request_id_from_bigint(&request_id)?;
        self.inner.resolve_placeholder(request_id, value)
    }

    #[napi]
    pub fn resolve_directory(
        &self,
        request_id: BigInt,
        entries: Vec<NativeNamespaceEntry>,
    ) -> ::napi::Result<()> {
        let request_id = request_id_from_bigint(&request_id)?;
        self.inner.resolve_directory(request_id, entries)
    }

    #[napi]
    pub fn resolve_file_read(&self, request_id: BigInt, data: Buffer) -> ::napi::Result<()> {
        let request_id = request_id_from_bigint(&request_id)?;
        self.inner.resolve_file_read(request_id, data)
    }

    #[napi]
    pub fn reject(&self, request_id: BigInt, error: NativeBackingError) -> ::napi::Result<()> {
        let request_id = request_id_from_bigint(&request_id)?;
        self.inner.reject(request_id, error.into_core())
    }

    #[napi]
    pub fn start_provider(
        &self,
        root: std::ffi::OsString,
        options: NativeProviderStartOptions,
        notification_handler: Option<&NativeNotificationHandlerHandle>,
        notification_mappings: Option<Vec<NativeNotificationMapping>>,
        diagnostic_handler: Option<&NativeDiagnosticHandlerHandle>,
    ) -> ::napi::Result<NativeProviderHandle> {
        let notifications =
            notification_registration(notification_handler, notification_mappings)?;
        let diagnostics = diagnostic_handler.map(NativeDiagnosticHandlerHandle::sink);
        start_provider(root, self.inner.clone(), options, notifications, diagnostics)
    }
}


struct PendingFileRead {
    expected_length: u32,
    completion: BackingCompletion<FileData>,
}

struct CallbackBacking {
    next_request_id: AtomicU64,
    event_loop_released: AtomicBool,
    get_placeholder: Arc<PlaceholderCallback>,
    enumerate_directory: Arc<EnumerationCallback>,
    read_file: Arc<FileReadCallback>,
    pending_placeholders: Arc<Mutex<HashMap<u64, BackingCompletion<Option<PlaceholderInfo>>>>>,
    pending_directories: Arc<Mutex<HashMap<u64, BackingCompletion<Vec<NamespaceEntry>>>>>,
    pending_file_reads: Arc<Mutex<HashMap<u64, PendingFileRead>>>,
}

impl CallbackBacking {
    fn new(
        get_placeholder: Arc<PlaceholderCallback>,
        enumerate_directory: Arc<EnumerationCallback>,
        read_file: Arc<FileReadCallback>,
    ) -> Self {
        Self {
            next_request_id: AtomicU64::new(1),
            event_loop_released: AtomicBool::new(false),
            get_placeholder,
            enumerate_directory,
            read_file,
            pending_placeholders: Arc::new(Mutex::new(HashMap::new())),
            pending_directories: Arc::new(Mutex::new(HashMap::new())),
            pending_file_reads: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        if self.event_loop_released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }

        let callbacks = [
            (self.get_placeholder.raw(), "placeholder callback"),
            (self.enumerate_directory.raw(), "enumeration callback"),
            (self.read_file.raw(), "file-read callback"),
        ];
        let mut first_error = None;
        for (raw, label) in callbacks {
            if let Err(error) = unref_threadsafe_function(env, raw, label) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn allocate_request_id(&self) -> Result<u64, BackingError> {
        self.next_request_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| {
                BackingError::new(
                    BackingErrorKind::Unavailable,
                    "callback backing request id space exhausted",
                )
            })
    }

    fn resolve_placeholder(
        &self,
        request_id: u64,
        value: Option<NativePlaceholderInfo>,
    ) -> ::napi::Result<()> {
        let completion = take_pending(&self.pending_placeholders, request_id, "placeholder")?;
        let result = value.map(NativePlaceholderInfo::into_core).transpose();
        completion.complete(result);
        Ok(())
    }

    fn resolve_directory(
        &self,
        request_id: u64,
        entries: Vec<NativeNamespaceEntry>,
    ) -> ::napi::Result<()> {
        let completion = take_pending(&self.pending_directories, request_id, "directory")?;
        let result = entries
            .into_iter()
            .map(NativeNamespaceEntry::into_core)
            .collect();
        completion.complete(result);
        Ok(())
    }

    fn resolve_file_read(&self, request_id: u64, data: Buffer) -> ::napi::Result<()> {
        let pending = take_pending(&self.pending_file_reads, request_id, "file read")?;
        let data = file_data_from_buffer(data);
        let result = if data.as_slice().len() == pending.expected_length as usize {
            Ok(data)
        } else {
            Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!(
                    "callback file read returned {} bytes, expected {}",
                    data.as_slice().len(),
                    pending.expected_length
                ),
            ))
        };
        pending.completion.complete(result);
        Ok(())
    }

    fn reject(&self, request_id: u64, error: BackingError) -> ::napi::Result<()> {
        if let Some(completion) = remove_pending(&self.pending_placeholders, request_id) {
            completion.complete(Err(error));
            return Ok(());
        }
        if let Some(completion) = remove_pending(&self.pending_directories, request_id) {
            completion.complete(Err(error));
            return Ok(());
        }
        if let Some(pending) = remove_pending(&self.pending_file_reads, request_id) {
            pending.completion.complete(Err(error));
            return Ok(());
        }

        Err(unknown_request(request_id, "callback"))
    }

    fn dispatch_placeholder(
        &self,
        request: PlaceholderRequest,
        completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        let request_id = match self.allocate_request_id() {
            Ok(request_id) => request_id,
            Err(error) => return BackingDispatch::fail(error),
        };
        lock(&self.pending_placeholders).insert(request_id, completion);

        let status = self.get_placeholder.call(
            NativePlaceholderRequest {
                request_id: BigInt::from(request_id),
                path: request.path().to_os_string(),
            },
            ThreadsafeFunctionCallMode::NonBlocking,
        );
        if status != Status::Ok {
            let _ = remove_pending(&self.pending_placeholders, request_id);
            return BackingDispatch::fail(dispatch_error("placeholder", status));
        }

        BackingDispatch::pending_with(pending_retirement(
            &self.pending_placeholders,
            request_id,
        ))
    }

    fn dispatch_directory(
        &self,
        request: DirectoryEnumerationRequest,
        completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        let request_id = match self.allocate_request_id() {
            Ok(request_id) => request_id,
            Err(error) => return BackingDispatch::fail(error),
        };
        lock(&self.pending_directories).insert(request_id, completion);

        let status = self.enumerate_directory.call(
            NativeDirectoryEnumerationRequest {
                request_id: BigInt::from(request_id),
                path: request.path().to_os_string(),
            },
            ThreadsafeFunctionCallMode::NonBlocking,
        );
        if status != Status::Ok {
            let _ = remove_pending(&self.pending_directories, request_id);
            return BackingDispatch::fail(dispatch_error("directory enumeration", status));
        }

        BackingDispatch::pending_with(pending_retirement(
            &self.pending_directories,
            request_id,
        ))
    }

    fn dispatch_file_read(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        let request_id = match self.allocate_request_id() {
            Ok(request_id) => request_id,
            Err(error) => return BackingDispatch::fail(error),
        };
        lock(&self.pending_file_reads).insert(
            request_id,
            PendingFileRead {
                expected_length: request.length(),
                completion,
            },
        );

        let status = self.read_file.call(
            NativeFileReadRequest {
                request_id: BigInt::from(request_id),
                path: request.path().to_os_string(),
                byte_offset: BigInt::from(request.byte_offset()),
                length: request.length(),
            },
            ThreadsafeFunctionCallMode::NonBlocking,
        );
        if status != Status::Ok {
            let _ = remove_pending(&self.pending_file_reads, request_id);
            return BackingDispatch::fail(dispatch_error("file read", status));
        }

        BackingDispatch::pending_with(pending_retirement(
            &self.pending_file_reads,
            request_id,
        ))
    }
}

impl BackingSource for CallbackBacking {
    fn max_file_read_length(&self) -> u32 {
        CALLBACK_FILE_READ_MAX_LENGTH
    }

    fn get_placeholder(
        &self,
        request: PlaceholderRequest,
        completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        self.dispatch_placeholder(request, completion)
    }

    fn enumerate_directory(
        &self,
        request: DirectoryEnumerationRequest,
        completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        self.dispatch_directory(request, completion)
    }

    fn read_file(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        self.dispatch_file_read(request, completion)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Pending callback maps use one request id as their only ownership index;
    // no provider command phase is encoded in this mutex. Recovering the guard
    // avoids stranding unrelated JS completions after a contained panic.
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn remove_pending<T>(pending: &Mutex<HashMap<u64, T>>, request_id: u64) -> Option<T> {
    lock(pending).remove(&request_id)
}

fn pending_retirement<T: Send + 'static>(
    pending: &Arc<Mutex<HashMap<u64, T>>>,
    request_id: u64,
) -> BackingRetirement {
    let pending = Arc::downgrade(pending);
    BackingRetirement::new(move || {
        if let Some(pending) = pending.upgrade() {
            let _ = remove_pending(pending.as_ref(), request_id);
        }
    })
}

fn take_pending<T>(
    pending: &Mutex<HashMap<u64, T>>,
    request_id: u64,
    operation: &str,
) -> ::napi::Result<T> {
    remove_pending(pending, request_id).ok_or_else(|| unknown_request(request_id, operation))
}

fn unknown_request(request_id: u64, operation: &str) -> ::napi::Error {
    ::napi::Error::from_reason(format!(
        "unknown or already completed {operation} request id {request_id}"
    ))
}

fn request_id_from_bigint(value: &BigInt) -> ::napi::Result<u64> {
    let (negative, value, lossless) = value.get_u64();
    if negative || !lossless || value == 0 {
        return Err(::napi::Error::from_reason(
            "callback request id must be a positive unsigned 64-bit bigint",
        ));
    }
    Ok(value)
}

fn dispatch_error(operation: &str, status: Status) -> BackingError {
    let kind = if status == Status::Closing {
        BackingErrorKind::Cancelled
    } else {
        BackingErrorKind::Unavailable
    };
    BackingError::new(
        kind,
        format!("failed to dispatch callback-backed {operation}: {status:?}"),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn pending_completion_is_removed_before_it_runs() {
        let observed = Arc::new(Mutex::new(false));
        let sink = Arc::clone(&observed);
        let completion = BackingCompletion::new(move |result: Result<FileData, BackingError>| {
            assert!(result.is_ok());
            *sink.lock().expect("test mutex") = true;
        });
        let pending = Mutex::new(HashMap::from([(
            7,
            PendingFileRead {
                expected_length: 1,
                completion,
            },
        )]));

        let item = take_pending(&pending, 7, "file read").expect("pending request");
        assert!(take_pending(&pending, 7, "file read").is_err());
        item.completion.complete(Ok(FileData::new(vec![1])));
        assert!(*observed.lock().expect("test mutex"));
    }

    #[test]
    fn retirement_removes_pending_completion_without_running_it() {
        let observed = Arc::new(Mutex::new(false));
        let sink = Arc::clone(&observed);
        let completion = BackingCompletion::new(move |_: Result<FileData, BackingError>| {
            *sink.lock().expect("test mutex") = true;
        });
        let pending = Arc::new(Mutex::new(HashMap::from([
            (
                9,
                PendingFileRead {
                    expected_length: 1,
                    completion,
                },
            ),
        ])));
        let retirement = pending_retirement(&pending, 9);

        retirement.retire();

        assert!(take_pending(pending.as_ref(), 9, "file read").is_err());
        assert!(!*observed.lock().expect("test mutex"));
    }

    #[test]
    fn rejecting_unknown_id_is_detectable_without_touching_other_requests() {
        let pending: Mutex<HashMap<u64, u32>> = Mutex::new(HashMap::from([(2, 10)]));
        assert!(take_pending(&pending, 1, "placeholder").is_err());
        assert_eq!(remove_pending(&pending, 2), Some(10));
    }

    #[test]
    fn request_ids_must_be_lossless_and_nonzero() {
        assert!(request_id_from_bigint(&BigInt::from(1_u64)).is_ok());
        assert!(request_id_from_bigint(&BigInt::from(0_u64)).is_err());
    }
}

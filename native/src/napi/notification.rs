use std::{
    collections::HashMap,
    ffi::OsString,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use ::napi::{
    Env, Status,
    bindgen_prelude::BigInt,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
};
use napi_derive::napi;

use crate::{
    backing::BackingRetirement,
    notification::{
        NotificationCompletion, NotificationDispatch, NotificationEvent, NotificationHandler,
        NotificationKind, NotificationMapping, NotificationMaskUpdate, NotificationRegistration,
        NotificationResponse, NotificationSelection, NotificationSet,
    },
    windows::{E_FAIL, ERROR_INVALID_PARAMETER, ERROR_OPERATION_ABORTED, HResult},
};

use super::unref_threadsafe_function;

type NotificationCallback =
    ThreadsafeFunction<NativeNotificationRequest, (), NativeNotificationRequest, Status, false>;

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeNotificationKind {
    FileOpened,
    NewFileCreated,
    FileOverwritten,
    PreDelete,
    PreRename,
    PreSetHardlink,
    FileRenamed,
    HardlinkCreated,
    FileHandleClosedNoModification,
    FileHandleClosedFileModified,
    FileHandleClosedFileDeleted,
    FilePreConvertToFull,
}

impl NativeNotificationKind {
    const fn into_core(self) -> NotificationKind {
        match self {
            Self::FileOpened => NotificationKind::FileOpened,
            Self::NewFileCreated => NotificationKind::NewFileCreated,
            Self::FileOverwritten => NotificationKind::FileOverwritten,
            Self::PreDelete => NotificationKind::PreDelete,
            Self::PreRename => NotificationKind::PreRename,
            Self::PreSetHardlink => NotificationKind::PreSetHardlink,
            Self::FileRenamed => NotificationKind::FileRenamed,
            Self::HardlinkCreated => NotificationKind::HardlinkCreated,
            Self::FileHandleClosedNoModification => {
                NotificationKind::FileHandleClosedNoModification
            }
            Self::FileHandleClosedFileModified => {
                NotificationKind::FileHandleClosedFileModified
            }
            Self::FileHandleClosedFileDeleted => {
                NotificationKind::FileHandleClosedFileDeleted
            }
            Self::FilePreConvertToFull => NotificationKind::FilePreConvertToFull,
        }
    }

    pub(super) const fn from_core(value: NotificationKind) -> Self {
        match value {
            NotificationKind::FileOpened => Self::FileOpened,
            NotificationKind::NewFileCreated => Self::NewFileCreated,
            NotificationKind::FileOverwritten => Self::FileOverwritten,
            NotificationKind::PreDelete => Self::PreDelete,
            NotificationKind::PreRename => Self::PreRename,
            NotificationKind::PreSetHardlink => Self::PreSetHardlink,
            NotificationKind::FileRenamed => Self::FileRenamed,
            NotificationKind::HardlinkCreated => Self::HardlinkCreated,
            NotificationKind::FileHandleClosedNoModification => {
                Self::FileHandleClosedNoModification
            }
            NotificationKind::FileHandleClosedFileModified => {
                Self::FileHandleClosedFileModified
            }
            NotificationKind::FileHandleClosedFileDeleted => {
                Self::FileHandleClosedFileDeleted
            }
            NotificationKind::FilePreConvertToFull => Self::FilePreConvertToFull,
        }
    }
}

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeNotificationSelectionMode {
    Events,
    Suppress,
}

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeNotificationMaskMode {
    UseExisting,
    Events,
    Suppress,
}

#[napi(object)]
pub struct NativeNotificationMapping {
    pub root: OsString,
    pub mode: NativeNotificationSelectionMode,
    pub notifications: Vec<NativeNotificationKind>,
}

impl NativeNotificationMapping {
    fn into_core(self) -> ::napi::Result<NotificationMapping> {
        let selection = match self.mode {
            NativeNotificationSelectionMode::Events => {
                NotificationSelection::Events(notification_set(self.notifications))
            }
            NativeNotificationSelectionMode::Suppress => {
                if !self.notifications.is_empty() {
                    return Err(::napi::Error::from_reason(
                        "suppressed notification mappings cannot also list events",
                    ));
                }
                NotificationSelection::Suppress
            }
        };
        NotificationMapping::new(self.root, selection).map_err(|error| {
            ::napi::Error::from_reason(format!("invalid notification mapping: {error:?}"))
        })
    }
}

#[napi(object)]
pub struct NativeNotificationRequest {
    pub request_id: BigInt,
    pub kind: NativeNotificationKind,
    pub path: OsString,
    pub destination_path: Option<OsString>,
    pub is_directory: bool,
    pub deleted_was_modified: Option<bool>,
    pub triggering_process_id: u32,
    pub triggering_process_image_file_name: Option<OsString>,
}

impl NativeNotificationRequest {
    fn from_core(request_id: u64, event: NotificationEvent) -> Self {
        Self {
            request_id: BigInt::from(request_id),
            kind: NativeNotificationKind::from_core(event.kind()),
            path: event.path().clone(),
            destination_path: event.destination_path().cloned(),
            is_directory: event.is_directory(),
            deleted_was_modified: event.deleted_was_modified(),
            triggering_process_id: event.triggering_process().id(),
            triggering_process_image_file_name: event
                .triggering_process()
                .image_file_name()
                .cloned(),
        }
    }
}

#[napi(object)]
pub struct NativeNotificationHandlerResponse {
    pub hresult: i32,
    pub mask_mode: Option<NativeNotificationMaskMode>,
    pub notifications: Vec<NativeNotificationKind>,
}

impl NativeNotificationHandlerResponse {
    fn into_core(self) -> ::napi::Result<NotificationResponse> {
        let response = NotificationResponse::from_hresult(HResult::new(self.hresult));
        let Some(mode) = self.mask_mode else {
            if !self.notifications.is_empty() {
                return Err(::napi::Error::from_reason(
                    "notification events require a notification mask mode",
                ));
            }
            return Ok(response);
        };
        let update = match mode {
            NativeNotificationMaskMode::UseExisting => {
                if !self.notifications.is_empty() {
                    return Err(::napi::Error::from_reason(
                        "use-existing notification masks cannot also list events",
                    ));
                }
                NotificationMaskUpdate::UseExisting
            }
            NativeNotificationMaskMode::Suppress => {
                if !self.notifications.is_empty() {
                    return Err(::napi::Error::from_reason(
                        "suppressed notification masks cannot also list events",
                    ));
                }
                NotificationMaskUpdate::Suppress
            }
            NativeNotificationMaskMode::Events => {
                NotificationMaskUpdate::Events(notification_set(self.notifications))
            }
        };
        Ok(response.with_mask_update(update))
    }
}

#[napi(js_name = "NativeNotificationHandler")]
pub struct NativeNotificationHandlerHandle {
    inner: Arc<NapiNotificationHandler>,
}

#[napi]
impl NativeNotificationHandlerHandle {
    #[napi(constructor)]
    pub fn new(callback: Arc<NotificationCallback>) -> Self {
        Self {
            inner: Arc::new(NapiNotificationHandler::new(callback)),
        }
    }

    #[napi]
    pub fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        self.inner.release_event_loop(env)
    }

    #[napi]
    pub fn resolve_notification(
        &self,
        request_id: BigInt,
        response: NativeNotificationHandlerResponse,
    ) -> ::napi::Result<()> {
        let request_id = request_id_from_bigint(&request_id)?;
        match response.into_core() {
            Ok(response) => self.inner.resolve(request_id, response),
            Err(error) => {
                self.inner.record_observation_failure();
                self.inner.complete_invalid(request_id);
                Err(error)
            }
        }
    }

    #[napi]
    pub fn observation_failure_count(&self) -> BigInt {
        BigInt::from(self.inner.observation_failure_count.load(Ordering::Acquire))
    }
}

impl NativeNotificationHandlerHandle {
    pub(crate) fn registration(
        &self,
        mappings: Vec<NativeNotificationMapping>,
    ) -> ::napi::Result<NotificationRegistration> {
        let mappings = mappings
            .into_iter()
            .map(NativeNotificationMapping::into_core)
            .collect::<::napi::Result<Vec<_>>>()?;
        Ok(NotificationRegistration::new(self.inner.clone(), mappings))
    }
}

struct NapiNotificationHandler {
    next_request_id: AtomicU64,
    observation_failure_count: AtomicU64,
    event_loop_released: AtomicBool,
    callback: Arc<NotificationCallback>,
    pending: Arc<Mutex<HashMap<u64, NotificationCompletion>>>,
}

impl NapiNotificationHandler {
    fn new(callback: Arc<NotificationCallback>) -> Self {
        Self {
            next_request_id: AtomicU64::new(1),
            observation_failure_count: AtomicU64::new(0),
            event_loop_released: AtomicBool::new(false),
            callback,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        if self.event_loop_released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        unref_threadsafe_function(env, self.callback.raw(), "notification callback")
    }

    fn allocate_request_id(&self) -> Option<u64> {
        self.next_request_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .ok()
    }

    fn resolve(&self, request_id: u64, response: NotificationResponse) -> ::napi::Result<()> {
        let completion = take_pending(&self.pending, request_id)?;
        completion.complete(response);
        Ok(())
    }

    fn record_observation_failure(&self) {
        let _ = self.observation_failure_count.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |current| current.checked_add(1),
        );
    }

    fn complete_invalid(&self, request_id: u64) {
        if let Some(completion) = remove_pending(&self.pending, request_id) {
            completion.complete(NotificationResponse::from_hresult(HResult::from_win32(
                ERROR_INVALID_PARAMETER,
            )));
        }
    }
}

impl NotificationHandler for NapiNotificationHandler {
    fn handle(
        &self,
        event: NotificationEvent,
        completion: NotificationCompletion,
    ) -> NotificationDispatch {
        let Some(request_id) = self.allocate_request_id() else {
            self.record_observation_failure();
            return NotificationDispatch::Complete(NotificationResponse::from_hresult(
                HResult::new(E_FAIL),
            ));
        };
        lock(&self.pending).insert(request_id, completion);

        let status = self.callback.call(
            NativeNotificationRequest::from_core(request_id, event),
            ThreadsafeFunctionCallMode::NonBlocking,
        );
        if status != Status::Ok {
            self.record_observation_failure();
            let _ = remove_pending(&self.pending, request_id);
            let result = if status == Status::Closing {
                HResult::from_win32(ERROR_OPERATION_ABORTED)
            } else {
                HResult::new(E_FAIL)
            };
            return NotificationDispatch::Complete(NotificationResponse::from_hresult(result));
        }

        NotificationDispatch::pending_with(pending_retirement(&self.pending, request_id))
    }
}

pub(crate) fn notification_registration(
    handler: Option<&NativeNotificationHandlerHandle>,
    mappings: Option<Vec<NativeNotificationMapping>>,
) -> ::napi::Result<Option<NotificationRegistration>> {
    let mappings = mappings.unwrap_or_default();
    match handler {
        Some(handler) => handler.registration(mappings).map(Some),
        None if mappings.is_empty() => Ok(None),
        None => Err(::napi::Error::from_reason(
            "notification mappings require a notification handler",
        )),
    }
}

fn notification_set(values: Vec<NativeNotificationKind>) -> NotificationSet {
    values.into_iter().fold(NotificationSet::empty(), |set, kind| {
        set.with(kind.into_core())
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Notification completions are independently keyed one-shot entries.
    // Recovering this single map does not reconstruct command-phase state; the
    // CommandCoordinator remains the fail-closed owner of those invariants.
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn remove_pending(
    pending: &Mutex<HashMap<u64, NotificationCompletion>>,
    request_id: u64,
) -> Option<NotificationCompletion> {
    lock(pending).remove(&request_id)
}

fn pending_retirement(
    pending: &Arc<Mutex<HashMap<u64, NotificationCompletion>>>,
    request_id: u64,
) -> BackingRetirement {
    let pending = Arc::downgrade(pending);
    BackingRetirement::new(move || {
        if let Some(pending) = pending.upgrade() {
            let _ = remove_pending(pending.as_ref(), request_id);
        }
    })
}

fn take_pending(
    pending: &Mutex<HashMap<u64, NotificationCompletion>>,
    request_id: u64,
) -> ::napi::Result<NotificationCompletion> {
    remove_pending(pending, request_id).ok_or_else(|| {
        ::napi::Error::from_reason(format!(
            "unknown or already completed notification request id {request_id}",
        ))
    })
}

fn request_id_from_bigint(value: &BigInt) -> ::napi::Result<u64> {
    let (negative, value, lossless) = value.get_u64();
    if negative || !lossless || value == 0 {
        return Err(::napi::Error::from_reason(
            "notification request id must be a positive unsigned 64-bit bigint",
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn retiring_pending_notification_drops_completion_without_running_it() {
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let completed = Arc::new(AtomicUsize::new(0));
        let completion_count = completed.clone();
        lock(&pending).insert(
            7,
            NotificationCompletion::new(move |_| {
                completion_count.fetch_add(1, Ordering::Relaxed);
            }),
        );

        pending_retirement(&pending, 7).retire();

        assert!(!lock(&pending).contains_key(&7));
        assert_eq!(completed.load(Ordering::Relaxed), 0);
        assert!(take_pending(&pending, 7).is_err());
    }

    #[test]
    fn pending_retirement_is_safe_after_map_is_dropped() {
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let retirement = pending_retirement(&pending, 8);
        drop(pending);

        retirement.retire();
    }
}

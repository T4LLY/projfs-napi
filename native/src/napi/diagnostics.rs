use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    Arc,
};

use ::napi::{
    bindgen_prelude::BigInt,
    threadsafe_function::{ThreadsafeFunction, ThreadsafeFunctionCallMode},
    Env, Status,
};
use napi_derive::napi;

use crate::diagnostics::{
    DiagnosticEvent, DiagnosticOperation, DiagnosticSink, DiagnosticStage, SharedDiagnosticSink,
};

use super::{notification::NativeNotificationKind, unref_threadsafe_function};

// Bound admission before calling napi-rs: 3.12.4 does not reclaim its boxed
// callback data when napi_call_threadsafe_function rejects an enqueue.
const MAX_PENDING_DIAGNOSTICS: usize = 1024;

type DiagnosticCallback =
    ThreadsafeFunction<NativeDiagnosticEvent, (), NativeDiagnosticEvent, Status, false>;

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeDiagnosticStage {
    NativeCallbackEntered,
    NativeCallbackReturned,
    ProviderRuntimeEntered,
    EnumerationSessionFilled,
    BackingDispatchPending,
    BackingDispatchCompleted,
    NotificationRuntimeEntered,
    NotificationHandlerQueued,
    NotificationCompletionReceived,
    NotificationCompletionIssued,
    ProviderStartConfigured,
    ProviderStartCompleted,
}

impl NativeDiagnosticStage {
    const fn from_core(value: DiagnosticStage) -> Self {
        match value {
            DiagnosticStage::NativeCallbackEntered => Self::NativeCallbackEntered,
            DiagnosticStage::NativeCallbackReturned => Self::NativeCallbackReturned,
            DiagnosticStage::ProviderRuntimeEntered => Self::ProviderRuntimeEntered,
            DiagnosticStage::EnumerationSessionFilled => Self::EnumerationSessionFilled,
            DiagnosticStage::BackingDispatchPending => Self::BackingDispatchPending,
            DiagnosticStage::BackingDispatchCompleted => Self::BackingDispatchCompleted,
            DiagnosticStage::NotificationRuntimeEntered => Self::NotificationRuntimeEntered,
            DiagnosticStage::NotificationHandlerQueued => Self::NotificationHandlerQueued,
            DiagnosticStage::NotificationCompletionReceived => Self::NotificationCompletionReceived,
            DiagnosticStage::NotificationCompletionIssued => Self::NotificationCompletionIssued,
            DiagnosticStage::ProviderStartConfigured => Self::ProviderStartConfigured,
            DiagnosticStage::ProviderStartCompleted => Self::ProviderStartCompleted,
        }
    }
}

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeDiagnosticOperation {
    StartDirectoryEnumeration,
    EndDirectoryEnumeration,
    GetDirectoryEnumeration,
    GetPlaceholderInfo,
    GetFileData,
    QueryFileName,
    Notification,
    CancelCommand,
    StartProvider,
}

impl NativeDiagnosticOperation {
    const fn from_core(value: DiagnosticOperation) -> Self {
        match value {
            DiagnosticOperation::StartDirectoryEnumeration => Self::StartDirectoryEnumeration,
            DiagnosticOperation::EndDirectoryEnumeration => Self::EndDirectoryEnumeration,
            DiagnosticOperation::GetDirectoryEnumeration => Self::GetDirectoryEnumeration,
            DiagnosticOperation::GetPlaceholderInfo => Self::GetPlaceholderInfo,
            DiagnosticOperation::GetFileData => Self::GetFileData,
            DiagnosticOperation::QueryFileName => Self::QueryFileName,
            DiagnosticOperation::Notification => Self::Notification,
            DiagnosticOperation::CancelCommand => Self::CancelCommand,
            DiagnosticOperation::StartProvider => Self::StartProvider,
        }
    }
}

#[napi(object)]
pub struct NativeDiagnosticEvent {
    pub sequence: BigInt,
    pub stage: NativeDiagnosticStage,
    pub operation: NativeDiagnosticOperation,
    pub command_id: Option<i32>,
    pub path: Option<std::ffi::OsString>,
    pub hresult: Option<i32>,
    pub item_count: Option<u32>,
    pub callback_flags: Option<i32>,
    pub search_expression: Option<std::ffi::OsString>,
    pub matched_item_count: Option<u32>,
    pub projected_item_count: Option<u32>,
    pub buffer_full: Option<bool>,
    pub notification_kind: Option<NativeNotificationKind>,
    pub notification_mapping_count: Option<u32>,
    pub notification_mask: Option<u32>,
    pub notification_callback_registered: Option<bool>,
}

impl NativeDiagnosticEvent {
    fn from_core(sequence: u64, event: DiagnosticEvent) -> Self {
        Self {
            sequence: BigInt::from(sequence),
            stage: NativeDiagnosticStage::from_core(event.stage()),
            operation: NativeDiagnosticOperation::from_core(event.operation()),
            command_id: event.command_id(),
            path: event.path().cloned(),
            hresult: event.hresult(),
            item_count: event.item_count(),
            callback_flags: event.callback_flags(),
            search_expression: event.search_expression().cloned(),
            matched_item_count: event.matched_item_count(),
            projected_item_count: event.projected_item_count(),
            buffer_full: event.buffer_full(),
            notification_kind: event
                .notification_kind()
                .map(NativeNotificationKind::from_core),
            notification_mapping_count: event.notification_mapping_count(),
            notification_mask: event.notification_mask(),
            notification_callback_registered: event.notification_callback_registered(),
        }
    }
}

#[napi(js_name = "NativeDiagnosticHandler")]
pub struct NativeDiagnosticHandlerHandle {
    inner: Arc<NapiDiagnosticSink>,
}

#[napi]
impl NativeDiagnosticHandlerHandle {
    #[napi(constructor)]
    pub fn new(callback: Arc<DiagnosticCallback>) -> Self {
        Self {
            inner: Arc::new(NapiDiagnosticSink {
                next_sequence: AtomicU64::new(1),
                event_loop_released: AtomicBool::new(false),
                callback,
                admission: Arc::new(DiagnosticAdmission::default()),
            }),
        }
    }

    #[napi]
    pub fn dropped_event_count(&self) -> BigInt {
        BigInt::from(self.inner.admission.dropped.load(Ordering::Relaxed))
    }

    #[napi]
    pub fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        self.inner.release_event_loop(env)
    }
}

impl NativeDiagnosticHandlerHandle {
    pub(crate) fn sink(&self) -> SharedDiagnosticSink {
        self.inner.clone()
    }
}

struct NapiDiagnosticSink {
    next_sequence: AtomicU64,
    event_loop_released: AtomicBool,
    callback: Arc<DiagnosticCallback>,
    admission: Arc<DiagnosticAdmission>,
}

#[derive(Default)]
struct DiagnosticAdmission {
    pending: AtomicUsize,
    dropped: AtomicU64,
    failed: AtomicBool,
}

impl DiagnosticAdmission {
    fn record_drop(&self) {
        let _ = self
            .dropped
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(1))
            });
    }

    fn reserve(self: &Arc<Self>) -> Option<DiagnosticPermit> {
        if self.failed.load(Ordering::Acquire)
            || self
                .pending
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                    (count < MAX_PENDING_DIAGNOSTICS).then_some(count + 1)
                })
                .is_err()
        {
            self.record_drop();
            return None;
        }
        Some(DiagnosticPermit(self.clone()))
    }
}

struct DiagnosticPermit(Arc<DiagnosticAdmission>);

impl Drop for DiagnosticPermit {
    fn drop(&mut self) {
        self.0.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

impl NapiDiagnosticSink {
    fn release_event_loop(&self, env: &Env) -> ::napi::Result<()> {
        if self.event_loop_released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        unref_threadsafe_function(env, self.callback.raw(), "diagnostic callback")
    }
}

impl DiagnosticSink for NapiDiagnosticSink {
    fn record(&self, event: DiagnosticEvent) {
        let Ok(sequence) =
            self.next_sequence
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                    current.checked_add(1)
                })
        else {
            return;
        };
        let Some(permit) = self.admission.reserve() else {
            return;
        };
        let status = self.callback.call_with_return_value(
            NativeDiagnosticEvent::from_core(sequence, event),
            ThreadsafeFunctionCallMode::NonBlocking,
            move |_, _| {
                drop(permit);
                Ok(())
            },
        );
        if status != Status::Ok {
            // Stop further submissions on bridge failure. In particular, do
            // not repeatedly allocate payloads for a closing Node environment.
            self.admission.failed.store(true, Ordering::Release);
            self.admission.record_drop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_admission_drops_overflow_and_reuses_released_capacity() {
        let admission = Arc::new(DiagnosticAdmission::default());
        let mut permits = (0..MAX_PENDING_DIAGNOSTICS)
            .map(|_| admission.reserve().expect("available capacity"))
            .collect::<Vec<_>>();
        assert!(admission.reserve().is_none());
        assert_eq!(admission.dropped.load(Ordering::Relaxed), 1);
        drop(permits.pop());
        permits.push(admission.reserve().expect("released capacity"));
        assert!(admission.reserve().is_none());
        drop(permits);
        assert_eq!(admission.pending.load(Ordering::Relaxed), 0);
        admission.failed.store(true, Ordering::Release);
        assert!(admission.reserve().is_none());
        assert_eq!(admission.dropped.load(Ordering::Relaxed), 3);
    }
}

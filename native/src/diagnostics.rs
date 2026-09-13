use std::{ffi::OsString, sync::Arc};

use crate::notification::NotificationKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiagnosticStage {
    NativeCallbackEntered,
    NativeCallbackReturned,
    ProviderRuntimeEntered,
    BackingDispatchPending,
    BackingDispatchCompleted,
    NotificationRuntimeEntered,
    NotificationHandlerQueued,
    NotificationCompletionReceived,
    NotificationCompletionIssued,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiagnosticOperation {
    StartDirectoryEnumeration,
    EndDirectoryEnumeration,
    GetDirectoryEnumeration,
    GetPlaceholderInfo,
    GetFileData,
    QueryFileName,
    Notification,
    CancelCommand,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DiagnosticEvent {
    stage: DiagnosticStage,
    operation: DiagnosticOperation,
    command_id: Option<i32>,
    path: Option<OsString>,
    hresult: Option<i32>,
    item_count: Option<u32>,
    notification_kind: Option<NotificationKind>,
}

impl DiagnosticEvent {
    pub(crate) fn new(stage: DiagnosticStage, operation: DiagnosticOperation) -> Self {
        Self {
            stage,
            operation,
            command_id: None,
            path: None,
            hresult: None,
            item_count: None,
            notification_kind: None,
        }
    }

    pub(crate) fn with_command_id(mut self, command_id: i32) -> Self {
        self.command_id = Some(command_id);
        self
    }

    pub(crate) fn with_path(mut self, path: Option<OsString>) -> Self {
        self.path = path;
        self
    }

    pub(crate) const fn with_hresult(mut self, hresult: i32) -> Self {
        self.hresult = Some(hresult);
        self
    }

    pub(crate) const fn with_item_count(mut self, item_count: u32) -> Self {
        self.item_count = Some(item_count);
        self
    }

    pub(crate) const fn with_notification_kind(mut self, kind: NotificationKind) -> Self {
        self.notification_kind = Some(kind);
        self
    }

    pub(crate) const fn stage(&self) -> DiagnosticStage {
        self.stage
    }

    pub(crate) const fn operation(&self) -> DiagnosticOperation {
        self.operation
    }

    pub(crate) const fn command_id(&self) -> Option<i32> {
        self.command_id
    }

    pub(crate) fn path(&self) -> Option<&OsString> {
        self.path.as_ref()
    }

    pub(crate) const fn hresult(&self) -> Option<i32> {
        self.hresult
    }

    pub(crate) const fn item_count(&self) -> Option<u32> {
        self.item_count
    }

    pub(crate) const fn notification_kind(&self) -> Option<NotificationKind> {
        self.notification_kind
    }
}

pub(crate) trait DiagnosticSink: Send + Sync {
    fn record(&self, event: DiagnosticEvent);
}

pub(crate) type SharedDiagnosticSink = Arc<dyn DiagnosticSink>;

pub(crate) fn record(sink: &Option<SharedDiagnosticSink>, event: DiagnosticEvent) {
    if let Some(sink) = sink {
        sink.record(event);
    }
}

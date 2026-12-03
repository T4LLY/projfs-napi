use std::{
    ffi::OsString,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
};

use crate::notification::NotificationKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiagnosticStage {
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
    StartProvider,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DiagnosticEvent {
    stage: DiagnosticStage,
    operation: DiagnosticOperation,
    command_id: Option<i32>,
    path: Option<OsString>,
    hresult: Option<i32>,
    item_count: Option<u32>,
    callback_flags: Option<i32>,
    search_expression: Option<OsString>,
    matched_item_count: Option<u32>,
    projected_item_count: Option<u32>,
    buffer_full: Option<bool>,
    notification_kind: Option<NotificationKind>,
    notification_mapping_count: Option<u32>,
    notification_mask: Option<u32>,
    notification_callback_registered: Option<bool>,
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
            callback_flags: None,
            search_expression: None,
            matched_item_count: None,
            projected_item_count: None,
            buffer_full: None,
            notification_kind: None,
            notification_mapping_count: None,
            notification_mask: None,
            notification_callback_registered: None,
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

    pub(crate) const fn with_callback_flags(mut self, callback_flags: i32) -> Self {
        self.callback_flags = Some(callback_flags);
        self
    }

    pub(crate) fn with_search_expression(mut self, search_expression: Option<OsString>) -> Self {
        self.search_expression = search_expression;
        self
    }

    pub(crate) const fn with_enumeration_fill(
        mut self,
        matched_item_count: u32,
        projected_item_count: u32,
        buffer_full: bool,
    ) -> Self {
        self.matched_item_count = Some(matched_item_count);
        self.projected_item_count = Some(projected_item_count);
        self.buffer_full = Some(buffer_full);
        self
    }

    pub(crate) const fn with_notification_kind(mut self, kind: NotificationKind) -> Self {
        self.notification_kind = Some(kind);
        self
    }

    pub(crate) const fn with_notification_registration(
        mut self,
        mapping_count: u32,
        mask: Option<u32>,
        callback_registered: bool,
    ) -> Self {
        self.notification_mapping_count = Some(mapping_count);
        self.notification_mask = mask;
        self.notification_callback_registered = Some(callback_registered);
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

    pub(crate) const fn callback_flags(&self) -> Option<i32> {
        self.callback_flags
    }

    pub(crate) fn search_expression(&self) -> Option<&OsString> {
        self.search_expression.as_ref()
    }

    pub(crate) const fn matched_item_count(&self) -> Option<u32> {
        self.matched_item_count
    }

    pub(crate) const fn projected_item_count(&self) -> Option<u32> {
        self.projected_item_count
    }

    pub(crate) const fn buffer_full(&self) -> Option<bool> {
        self.buffer_full
    }

    pub(crate) const fn notification_kind(&self) -> Option<NotificationKind> {
        self.notification_kind
    }

    pub(crate) const fn notification_mapping_count(&self) -> Option<u32> {
        self.notification_mapping_count
    }

    pub(crate) const fn notification_mask(&self) -> Option<u32> {
        self.notification_mask
    }

    pub(crate) const fn notification_callback_registered(&self) -> Option<bool> {
        self.notification_callback_registered
    }
}

pub(crate) trait DiagnosticSink: Send + Sync {
    fn record(&self, event: DiagnosticEvent);
}

pub(crate) type SharedDiagnosticSink = Arc<dyn DiagnosticSink>;

pub(crate) fn record(sink: &Option<SharedDiagnosticSink>, event: DiagnosticEvent) {
    if let Some(sink) = sink {
        record_sink(sink, event);
    }
}

pub(crate) fn record_sink(sink: &SharedDiagnosticSink, event: DiagnosticEvent) {
    let _ = catch_unwind(AssertUnwindSafe(|| sink.record(event)));
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PanickingSink;

    impl DiagnosticSink for PanickingSink {
        fn record(&self, _event: DiagnosticEvent) {
            panic!("diagnostic failure");
        }
    }

    #[test]
    fn sink_panics_are_best_effort() {
        let sink: SharedDiagnosticSink = Arc::new(PanickingSink);
        record(
            &Some(sink),
            DiagnosticEvent::new(
                DiagnosticStage::ProviderRuntimeEntered,
                DiagnosticOperation::GetFileData,
            ),
        );
    }
}

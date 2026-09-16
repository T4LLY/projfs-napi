use std::sync::Arc;

use crate::{
    diagnostics::{
        DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
        record_sink,
    },
    windows::{
        NativeCallbackOperation, NativeProviderEvent, NativeProviderObserver,
        SharedNativeProviderObserver,
    },
};

pub(super) fn native_observer(
    diagnostics: &Option<SharedDiagnosticSink>,
) -> Option<SharedNativeProviderObserver> {
    diagnostics.as_ref().map(|diagnostics| {
        let observer: SharedNativeProviderObserver = Arc::new(DiagnosticNativeObserver {
            diagnostics: diagnostics.clone(),
        });
        observer
    })
}

struct DiagnosticNativeObserver {
    diagnostics: SharedDiagnosticSink,
}

impl NativeProviderObserver for DiagnosticNativeObserver {
    fn observe(&self, event: NativeProviderEvent) {
        let event = match event {
            NativeProviderEvent::CallbackEntered {
                operation,
                command_id,
                path,
            } => DiagnosticEvent::new(
                DiagnosticStage::NativeCallbackEntered,
                diagnostic_operation(operation),
            )
            .with_command_id(command_id)
            .with_path(path),
            NativeProviderEvent::CallbackReturned {
                operation,
                command_id,
                path,
                hresult,
            } => DiagnosticEvent::new(
                DiagnosticStage::NativeCallbackReturned,
                diagnostic_operation(operation),
            )
            .with_command_id(command_id)
            .with_path(path)
            .with_hresult(hresult),
            NativeProviderEvent::StartConfigured {
                path,
                notification_mapping_count,
                notification_mask,
                notification_callback_registered,
            } => DiagnosticEvent::new(
                DiagnosticStage::ProviderStartConfigured,
                DiagnosticOperation::StartProvider,
            )
            .with_path(path)
            .with_notification_registration(
                notification_mapping_count,
                notification_mask,
                notification_callback_registered,
            ),
            NativeProviderEvent::StartCompleted {
                hresult,
                notification_mapping_count,
                notification_callback_registered,
            } => DiagnosticEvent::new(
                DiagnosticStage::ProviderStartCompleted,
                DiagnosticOperation::StartProvider,
            )
            .with_hresult(hresult)
            .with_notification_registration(
                notification_mapping_count,
                None,
                notification_callback_registered,
            ),
        };
        record_sink(&self.diagnostics, event);
    }
}

const fn diagnostic_operation(operation: NativeCallbackOperation) -> DiagnosticOperation {
    match operation {
        NativeCallbackOperation::StartDirectoryEnumeration => {
            DiagnosticOperation::StartDirectoryEnumeration
        }
        NativeCallbackOperation::EndDirectoryEnumeration => {
            DiagnosticOperation::EndDirectoryEnumeration
        }
        NativeCallbackOperation::GetDirectoryEnumeration => {
            DiagnosticOperation::GetDirectoryEnumeration
        }
        NativeCallbackOperation::GetPlaceholderInfo => DiagnosticOperation::GetPlaceholderInfo,
        NativeCallbackOperation::GetFileData => DiagnosticOperation::GetFileData,
        NativeCallbackOperation::QueryFileName => DiagnosticOperation::QueryFileName,
        NativeCallbackOperation::Notification => DiagnosticOperation::Notification,
        NativeCallbackOperation::CancelCommand => DiagnosticOperation::CancelCommand,
    }
}

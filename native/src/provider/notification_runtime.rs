use std::sync::Arc;

use crate::{
    diagnostics::{
        DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
        record as record_diagnostic,
    },
    notification::{
        NotificationCompletion, NotificationDispatch, NotificationKind, NotificationMaskUpdate,
        NotificationRegistration, NotificationResponse, SharedNotificationHandler,
    },
    windows::{
        CallbackData, HResult, NativeNotification, NativeNotificationCallbacks,
        NativeNotificationMask, NativeNotificationOptions, NativeNotificationResponse,
        ERROR_INVALID_PARAMETER, ERROR_OPERATION_ABORTED,
    },
};

use super::{AsyncRegistrationError, CommandCoordinator};

pub(crate) struct ProviderNotificationRuntime {
    handler: SharedNotificationHandler,
    commands: Arc<CommandCoordinator>,
    diagnostics: Option<SharedDiagnosticSink>,
}

impl ProviderNotificationRuntime {
    pub(crate) fn into_native_options(
        registration: NotificationRegistration,
        commands: Arc<CommandCoordinator>,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> NativeNotificationOptions {
        let (handler, mappings) = registration.into_parts();
        NativeNotificationOptions::new(
            Arc::new(Self {
                handler,
                commands,
                diagnostics,
            }),
            mappings,
        )
    }

    fn registration_error(error: AsyncRegistrationError) -> NativeNotificationResponse {
        match error {
            AsyncRegistrationError::ShuttingDown | AsyncRegistrationError::Cancelled => {
                NativeNotificationResponse::new(
                    HResult::from_win32(ERROR_OPERATION_ABORTED),
                    None,
                )
            }
            AsyncRegistrationError::UnknownCommand | AsyncRegistrationError::AlreadyRegistered => {
                NativeNotificationResponse::invalid_parameter()
            }
        }
    }

    fn validate_response(
        kind: NotificationKind,
        response: NotificationResponse,
    ) -> Result<NotificationResponse, ()> {
        if response.mask_update().is_some() && !kind.supports_mask_update() {
            return Err(());
        }
        Ok(response)
    }

    fn synchronous_response(
        kind: NotificationKind,
        response: NotificationResponse,
    ) -> NativeNotificationResponse {
        match Self::validate_response(kind, response) {
            Ok(response) => NativeNotificationResponse::new(
                response.result(),
                response.mask_update().map(NotificationMaskUpdate::to_native),
            ),
            Err(()) => NativeNotificationResponse::invalid_parameter(),
        }
    }

    fn complete_pending(
        commands: &CommandCoordinator,
        diagnostics: &Option<SharedDiagnosticSink>,
        request_id: super::RequestId,
        command_id: i32,
        path: std::ffi::OsString,
        kind: NotificationKind,
        response: NotificationResponse,
    ) {
        let response = match Self::validate_response(kind, response) {
            Ok(response) => response,
            Err(()) => NotificationResponse::from_hresult(HResult::from_win32(
                ERROR_INVALID_PARAMETER,
            )),
        };
        let mask = response
            .mask_update()
            .map(NotificationMaskUpdate::to_native)
            .unwrap_or_else(NativeNotificationMask::use_existing);
        let diagnostics = diagnostics.clone();
        let _ = commands.complete_native(request_id, move |context, native_command_id| {
            let result = context.complete_notification_command(
                native_command_id,
                response.result(),
                mask,
            );
            record_diagnostic(
                &diagnostics,
                DiagnosticEvent::new(
                    DiagnosticStage::NotificationCompletionIssued,
                    DiagnosticOperation::Notification,
                )
                .with_command_id(command_id)
                .with_path(Some(path))
                .with_notification_kind(kind)
                .with_hresult(response.result().value()),
            );
            result
        });
    }
}

impl NativeNotificationCallbacks for ProviderNotificationRuntime {
    fn notification(
        &self,
        data: CallbackData<'_>,
        notification: NativeNotification,
    ) -> NativeNotificationResponse {
        let Some(event) = crate::notification::NotificationEvent::from_native(data, notification)
        else {
            return NativeNotificationResponse::invalid_parameter();
        };
        let kind = event.kind();
        let path = event.path().clone();
        let command_id = data.command_id();
        record_diagnostic(
            &self.diagnostics,
            DiagnosticEvent::new(
                DiagnosticStage::NotificationRuntimeEntered,
                DiagnosticOperation::Notification,
            )
            .with_command_id(command_id)
            .with_path(Some(path.clone()))
            .with_notification_kind(kind),
        );
        // Register before dispatch so a JavaScript completion that races the
        // callback return waits in Registered until callback_finished marks the
        // command Pending. A synchronous handler result is retired by that same
        // callback_finished path without issuing PrjCompleteCommand.
        let command = match self.commands.register_async(data) {
            Ok(command) => command,
            Err(error) => return Self::registration_error(error),
        };
        let request_id = command.request_id();
        let commands = self.commands.clone();
        let diagnostics = self.diagnostics.clone();
        let completion_path = path.clone();
        let completion = NotificationCompletion::new(move |response| {
            record_diagnostic(
                &diagnostics,
                DiagnosticEvent::new(
                    DiagnosticStage::NotificationCompletionReceived,
                    DiagnosticOperation::Notification,
                )
                .with_command_id(command_id)
                .with_path(Some(completion_path.clone()))
                .with_notification_kind(kind)
                .with_hresult(response.result().value()),
            );
            Self::complete_pending(
                &commands,
                &diagnostics,
                request_id,
                command_id,
                completion_path,
                kind,
                response,
            );
        });

        match self.handler.handle(event, completion) {
            NotificationDispatch::Complete(response) => Self::synchronous_response(kind, response),
            NotificationDispatch::Pending(retirement) => {
                self.commands
                    .replace_backing_retirement(request_id, retirement);
                record_diagnostic(
                    &self.diagnostics,
                    DiagnosticEvent::new(
                        DiagnosticStage::NotificationHandlerQueued,
                        DiagnosticOperation::Notification,
                    )
                    .with_command_id(command_id)
                    .with_path(Some(path))
                    .with_notification_kind(kind),
                );
                NativeNotificationResponse::pending()
            }
        }
    }
}

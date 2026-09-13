use std::sync::Arc;

use crate::{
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
}

impl ProviderNotificationRuntime {
    pub(crate) fn into_native_options(
        registration: NotificationRegistration,
        commands: Arc<CommandCoordinator>,
    ) -> NativeNotificationOptions {
        let (handler, mappings) = registration.into_parts();
        NativeNotificationOptions::new(
            Arc::new(Self { handler, commands }),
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
        request_id: super::RequestId,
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
        let _ = commands.complete_native(request_id, move |context, command_id| {
            context.complete_notification_command(command_id, response.result(), mask)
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
        // Register before dispatch so a JavaScript completion that races the
        // callback return waits in Registered until callback_finished marks the
        // command Pending. A synchronous handler result is retired by that same
        // callback_finished path without issuing PrjCompleteCommand.
        let command = match self.commands.register_async(data) {
            Ok(command) => command,
            Err(error) => return Self::registration_error(error),
        };
        let kind = event.kind();
        let request_id = command.request_id();
        let commands = self.commands.clone();
        let completion = NotificationCompletion::new(move |response| {
            Self::complete_pending(&commands, request_id, kind, response);
        });

        match self.handler.handle(event, completion) {
            NotificationDispatch::Complete(response) => Self::synchronous_response(kind, response),
            NotificationDispatch::Pending => NativeNotificationResponse::pending(),
        }
    }
}

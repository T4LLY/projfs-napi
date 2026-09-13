use std::{ffi::OsString, sync::Arc};

use crate::windows::{
    CallbackData, HResult, NativeNotification, NativeNotificationCallbacks,
    NativeNotificationResponse, S_OK,
};

use super::mapping::{NotificationKind, NotificationMaskUpdate};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TriggeringProcess {
    id: u32,
    image_file_name: Option<OsString>,
}

impl TriggeringProcess {
    pub(crate) const fn id(&self) -> u32 {
        self.id
    }

    pub(crate) fn image_file_name(&self) -> Option<&OsString> {
        self.image_file_name.as_ref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NotificationEvent {
    kind: NotificationKind,
    command_id: i32,
    path: OsString,
    destination_path: Option<OsString>,
    is_directory: bool,
    deleted_was_modified: Option<bool>,
    triggering_process: TriggeringProcess,
}

impl NotificationEvent {
    fn from_native(data: CallbackData<'_>, notification: NativeNotification) -> Option<Self> {
        Some(Self {
            kind: NotificationKind::from_native(notification.kind()),
            command_id: data.command_id(),
            path: data.file_path()?,
            destination_path: notification.destination_path().map(OsString::from),
            is_directory: notification.is_directory(),
            deleted_was_modified: notification.deleted_was_modified(),
            triggering_process: TriggeringProcess {
                id: data.triggering_process_id(),
                image_file_name: data.triggering_process_image_file_name(),
            },
        })
    }

    pub(crate) const fn kind(&self) -> NotificationKind {
        self.kind
    }

    pub(crate) const fn command_id(&self) -> i32 {
        self.command_id
    }

    pub(crate) fn path(&self) -> &OsString {
        &self.path
    }

    pub(crate) fn destination_path(&self) -> Option<&OsString> {
        self.destination_path.as_ref()
    }

    pub(crate) const fn is_directory(&self) -> bool {
        self.is_directory
    }

    pub(crate) const fn deleted_was_modified(&self) -> Option<bool> {
        self.deleted_was_modified
    }

    pub(crate) const fn triggering_process(&self) -> &TriggeringProcess {
        &self.triggering_process
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotificationResponse {
    result: HResult,
    mask_update: Option<NotificationMaskUpdate>,
}

impl NotificationResponse {
    pub(crate) const fn success() -> Self {
        Self {
            result: HResult::new(S_OK),
            mask_update: None,
        }
    }

    pub(crate) const fn from_hresult(result: HResult) -> Self {
        Self {
            result,
            mask_update: None,
        }
    }

    pub(crate) const fn with_mask_update(mut self, mask_update: NotificationMaskUpdate) -> Self {
        self.mask_update = Some(mask_update);
        self
    }
}

pub(crate) trait NotificationHandler: Send + Sync + 'static {
    fn handle(&self, event: NotificationEvent) -> NotificationResponse;
}

pub(crate) struct NotificationBridge {
    handler: Arc<dyn NotificationHandler>,
}

impl NotificationBridge {
    pub(crate) fn new(handler: Arc<dyn NotificationHandler>) -> Self {
        Self { handler }
    }
}

impl NativeNotificationCallbacks for NotificationBridge {
    fn notification(
        &self,
        data: CallbackData<'_>,
        notification: NativeNotification,
    ) -> NativeNotificationResponse {
        let Some(event) = NotificationEvent::from_native(data, notification) else {
            return NativeNotificationResponse::invalid_parameter();
        };
        let response = self.handler.handle(event);
        NativeNotificationResponse::new(
            response.result,
            response
                .mask_update
                .map(NotificationMaskUpdate::to_native),
        )
    }
}

use std::{ffi::OsString, sync::Arc};

use crate::backing::BackingRetirement;
use crate::windows::{CallbackData, HResult, NativeNotification};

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
    path: OsString,
    destination_path: Option<OsString>,
    is_directory: bool,
    deleted_was_modified: Option<bool>,
    triggering_process: TriggeringProcess,
}

impl NotificationEvent {
    pub(crate) fn from_native(
        data: CallbackData<'_>,
        notification: NativeNotification,
    ) -> Option<Self> {
        Some(Self {
            kind: NotificationKind::from_native(notification.kind()),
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

    pub(crate) const fn result(self) -> HResult {
        self.result
    }

    pub(crate) const fn mask_update(self) -> Option<NotificationMaskUpdate> {
        self.mask_update
    }
}

pub(crate) enum NotificationDispatch {
    Complete(NotificationResponse),
    Pending(Option<BackingRetirement>),
}

impl NotificationDispatch {
    pub(crate) fn pending_with(retirement: BackingRetirement) -> Self {
        Self::Pending(Some(retirement))
    }
}

pub(crate) struct NotificationCompletion {
    complete: Option<Box<dyn FnOnce(NotificationResponse) + Send + 'static>>,
}

impl NotificationCompletion {
    pub(crate) fn new(
        complete: impl FnOnce(NotificationResponse) + Send + 'static,
    ) -> Self {
        Self {
            complete: Some(Box::new(complete)),
        }
    }

    pub(crate) fn complete(mut self, response: NotificationResponse) {
        if let Some(complete) = self.complete.take() {
            complete(response);
        }
    }
}

pub(crate) trait NotificationHandler: Send + Sync + 'static {
    fn handle(
        &self,
        event: NotificationEvent,
        completion: NotificationCompletion,
    ) -> NotificationDispatch;
}

pub(crate) type SharedNotificationHandler = Arc<dyn NotificationHandler>;

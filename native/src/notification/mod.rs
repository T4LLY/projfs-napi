mod event;
mod mapping;

use std::sync::Arc;

use crate::windows::NativeNotificationOptions;

pub(crate) use event::{
    NotificationEvent, NotificationHandler, NotificationResponse, TriggeringProcess,
};
pub(crate) use mapping::{
    NotificationKind, NotificationMapping, NotificationMappingError, NotificationMaskUpdate,
    NotificationSelection, NotificationSet,
};

use event::NotificationBridge;
use mapping::prepare_mappings;

pub(crate) struct NotificationRegistration {
    handler: Arc<dyn NotificationHandler>,
    mappings: Vec<NotificationMapping>,
}

impl NotificationRegistration {
    pub(crate) fn new(
        handler: Arc<dyn NotificationHandler>,
        mappings: Vec<NotificationMapping>,
    ) -> Self {
        Self { handler, mappings }
    }

    pub(crate) fn into_native(self) -> NativeNotificationOptions {
        NativeNotificationOptions::new(
            Arc::new(NotificationBridge::new(self.handler)),
            prepare_mappings(&self.mappings),
        )
    }
}

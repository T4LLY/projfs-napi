mod event;
mod mapping;

use std::sync::Arc;

pub(crate) use event::{
    NotificationCompletion, NotificationDispatch, NotificationEvent, NotificationHandler,
    NotificationResponse, SharedNotificationHandler, TriggeringProcess,
};
pub(crate) use mapping::{
    NotificationKind, NotificationMapping, NotificationMappingError, NotificationMaskUpdate,
    NotificationSelection, NotificationSet,
};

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

    pub(crate) fn into_parts(
        self,
    ) -> (
        SharedNotificationHandler,
        Vec<crate::windows::NativeNotificationMapping>,
    ) {
        (self.handler, prepare_mappings(&self.mappings))
    }
}

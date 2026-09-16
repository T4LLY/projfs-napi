use std::{
    ffi::OsString,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeCallbackOperation {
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
pub(crate) enum NativeProviderEvent {
    CallbackEntered {
        operation: NativeCallbackOperation,
        command_id: i32,
        path: Option<OsString>,
    },
    CallbackReturned {
        operation: NativeCallbackOperation,
        command_id: i32,
        path: Option<OsString>,
        hresult: i32,
    },
    StartConfigured {
        path: Option<OsString>,
        notification_mapping_count: u32,
        notification_mask: Option<u32>,
        notification_callback_registered: bool,
    },
    StartCompleted {
        hresult: i32,
        notification_mapping_count: u32,
        notification_callback_registered: bool,
    },
}

pub(crate) trait NativeProviderObserver: Send + Sync + 'static {
    fn observe(&self, event: NativeProviderEvent);
}

pub(crate) type SharedNativeProviderObserver = Arc<dyn NativeProviderObserver>;

pub(super) fn observe(
    observer: &Option<SharedNativeProviderObserver>,
    event: NativeProviderEvent,
) {
    if let Some(observer) = observer {
        let _ = catch_unwind(AssertUnwindSafe(|| observer.observe(event)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PanickingObserver;

    impl NativeProviderObserver for PanickingObserver {
        fn observe(&self, _event: NativeProviderEvent) {
            panic!("observer failure");
        }
    }

    #[test]
    fn observer_panics_are_best_effort() {
        let observer: SharedNativeProviderObserver = Arc::new(PanickingObserver);
        observe(
            &Some(observer),
            NativeProviderEvent::CallbackEntered {
                operation: NativeCallbackOperation::GetFileData,
                command_id: 7,
                path: Some(OsString::from("file.bin")),
            },
        );
    }
}

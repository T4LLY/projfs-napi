use std::{
    marker::PhantomData,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc,
    },
};

use windows_sys::{
    core::{GUID, PCWSTR},
    Win32::Storage::ProjectedFileSystem::{
        PRJ_CALLBACKS, PRJ_CALLBACK_DATA, PRJ_DIR_ENTRY_BUFFER_HANDLE, PRJ_NOTIFICATION,
        PRJ_NOTIFICATION_PARAMETERS,
    },
};

use super::{
    super::error::{HResult, ERROR_INVALID_PARAMETER, ERROR_OPERATION_ABORTED, E_FAIL},
    callback_data::{CallbackData, SearchExpression},
    context::DirectoryEntryBufferHandle,
    notification::{NativeNotification, NativeNotificationCallbacks, NativeNotificationKind},
    observer::{
        observe, NativeCallbackOperation, NativeProviderEvent, SharedNativeProviderObserver,
    },
    types::GuidValue,
    wide::wide_ptr_to_os_string,
};

pub(crate) trait RequiredCallbacks: Send + Sync + 'static {
    fn start_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult;

    fn end_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
    ) -> HResult;

    fn get_directory_enumeration(
        &self,
        data: CallbackData<'_>,
        enumeration_id: GuidValue,
        search_expression: Option<SearchExpression<'_>>,
        buffer: DirectoryEntryBufferHandle,
    ) -> HResult;

    fn get_placeholder_info(&self, data: CallbackData<'_>) -> HResult;

    fn get_file_data(&self, data: CallbackData<'_>, byte_offset: u64, length: u32) -> HResult;

    fn query_file_name(&self, data: CallbackData<'_>) -> HResult;
}

pub(crate) trait CommandCallbacks: Send + Sync + 'static {
    fn callback_started(&self, command_id: i32) -> bool;

    fn callback_finished(&self, command_id: i32, result: HResult) -> HResult;

    fn cancel_command(&self, command_id: i32);
}

pub(super) struct CallbackInstance {
    callbacks: Arc<dyn RequiredCallbacks>,
    notifications: Option<Arc<dyn NativeNotificationCallbacks>>,
    commands: Arc<dyn CommandCallbacks>,
    observer: Option<SharedNativeProviderObserver>,
    stopping: AtomicBool,
}

impl CallbackInstance {
    pub(super) fn new(
        callbacks: Arc<dyn RequiredCallbacks>,
        notifications: Option<Arc<dyn NativeNotificationCallbacks>>,
        commands: Arc<dyn CommandCallbacks>,
        observer: Option<SharedNativeProviderObserver>,
    ) -> Self {
        Self {
            callbacks,
            notifications,
            commands,
            observer,
            stopping: AtomicBool::new(false),
        }
    }

    pub(super) fn begin_stop(&self) {
        self.stopping.store(true, AtomicOrdering::Release);
    }

    fn accepts_work(&self) -> bool {
        !self.stopping.load(AtomicOrdering::Acquire)
    }

    pub(super) fn has_notifications(&self) -> bool {
        self.notifications.is_some()
    }
}

pub(super) fn callback_table(instance: &CallbackInstance) -> PRJ_CALLBACKS {
    PRJ_CALLBACKS {
        StartDirectoryEnumerationCallback: Some(start_directory_enumeration_callback),
        EndDirectoryEnumerationCallback: Some(end_directory_enumeration_callback),
        GetDirectoryEnumerationCallback: Some(get_directory_enumeration_callback),
        GetPlaceholderInfoCallback: Some(get_placeholder_info_callback),
        GetFileDataCallback: Some(get_file_data_callback),
        QueryFileNameCallback: Some(query_file_name_callback),
        NotificationCallback: if instance.has_notifications() {
            Some(notification_callback)
        } else {
            None
        },
        CancelCommandCallback: Some(cancel_command_callback),
    }
}

unsafe extern "system" fn start_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::StartDirectoryEnumeration,
        |instance, data| {
            let Some(enumeration_id) = (unsafe { enumeration_id.as_ref() }) else {
                return invalid_parameter();
            };
            instance
                .callbacks
                .start_directory_enumeration(data, GuidValue::from_guid(*enumeration_id))
        },
    )
}

unsafe extern "system" fn end_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::EndDirectoryEnumeration,
        |instance, data| {
            let Some(enumeration_id) = (unsafe { enumeration_id.as_ref() }) else {
                return invalid_parameter();
            };
            instance
                .callbacks
                .end_directory_enumeration(data, GuidValue::from_guid(*enumeration_id))
        },
    )
}

unsafe extern "system" fn get_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
    search_expression: PCWSTR,
    buffer: PRJ_DIR_ENTRY_BUFFER_HANDLE,
) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::GetDirectoryEnumeration,
        |instance, data| {
            let Some(enumeration_id) = (unsafe { enumeration_id.as_ref() }) else {
                return invalid_parameter();
            };
            if buffer.is_null() {
                return invalid_parameter();
            }
            let search_expression = if search_expression.is_null() {
                None
            } else {
                Some(SearchExpression {
                    raw: search_expression,
                    marker: PhantomData,
                })
            };
            instance.callbacks.get_directory_enumeration(
                data,
                GuidValue::from_guid(*enumeration_id),
                search_expression,
                DirectoryEntryBufferHandle { raw: buffer },
            )
        },
    )
}

unsafe extern "system" fn get_placeholder_info_callback(data: *const PRJ_CALLBACK_DATA) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::GetPlaceholderInfo,
        |instance, data| instance.callbacks.get_placeholder_info(data),
    )
}

unsafe extern "system" fn get_file_data_callback(
    data: *const PRJ_CALLBACK_DATA,
    byte_offset: u64,
    length: u32,
) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::GetFileData,
        |instance, data| instance.callbacks.get_file_data(data, byte_offset, length),
    )
}

unsafe extern "system" fn query_file_name_callback(data: *const PRJ_CALLBACK_DATA) -> i32 {
    invoke_required_callback(
        data,
        NativeCallbackOperation::QueryFileName,
        |instance, data| instance.callbacks.query_file_name(data),
    )
}

unsafe extern "system" fn notification_callback(
    data: *const PRJ_CALLBACK_DATA,
    is_directory: bool,
    notification: PRJ_NOTIFICATION,
    destination_file_name: PCWSTR,
    operation_parameters: *mut PRJ_NOTIFICATION_PARAMETERS,
) -> i32 {
    invoke_notification_callback(
        data,
        NativeCallbackOperation::Notification,
        |instance, data| {
            let Some(callbacks) = instance.notifications.as_ref() else {
                return invalid_parameter();
            };
            let Some(kind) = NativeNotificationKind::from_raw(notification) else {
                return invalid_parameter();
            };
            let deleted_was_modified =
                if kind == NativeNotificationKind::FileHandleClosedFileDeleted {
                    let Some(parameters) = (unsafe { operation_parameters.as_ref() }) else {
                        return invalid_parameter();
                    };
                    Some(unsafe { parameters.FileDeletedOnHandleClose.IsFileModified })
                } else {
                    None
                };
            let notification = NativeNotification {
                kind,
                is_directory,
                destination_path: wide_ptr_to_os_string(destination_file_name),
                deleted_was_modified,
            };
            let response = callbacks.notification(data, notification);
            if let Some(mask) = response.mask_update {
                let Some(parameters) = (unsafe { operation_parameters.as_mut() }) else {
                    return invalid_parameter();
                };
                match kind {
                    NativeNotificationKind::FileOpened
                    | NativeNotificationKind::NewFileCreated
                    | NativeNotificationKind::FileOverwritten => {
                        parameters.PostCreate.NotificationMask = mask.raw();
                    }
                    NativeNotificationKind::FileRenamed => {
                        parameters.FileRenamed.NotificationMask = mask.raw();
                    }
                    _ => return invalid_parameter(),
                }
            }
            response.result
        },
    )
}

unsafe fn invoke_notification_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: NativeCallbackOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    invoke_tracked_callback(data, operation, invoke)
}

unsafe fn invoke_required_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: NativeCallbackOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    invoke_tracked_callback(data, operation, invoke)
}

unsafe fn invoke_tracked_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: NativeCallbackOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    let Some(raw_data) = (unsafe { data.as_ref() }) else {
        return invalid_parameter().value();
    };
    let instance = raw_data.InstanceContext as *const CallbackInstance;
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return invalid_parameter().value();
    };
    // Contain tracking panics as well as dispatch panics before returning to Win32.
    catch_unwind(AssertUnwindSafe(|| {
        let callback_data = CallbackData { raw: raw_data };
        observe(
            &instance.observer,
            NativeProviderEvent::CallbackEntered {
                operation,
                command_id: raw_data.CommandId,
                path: callback_data.file_path(),
            },
        );
        if !instance.accepts_work() {
            let result = HResult::from_win32(ERROR_OPERATION_ABORTED).value();
            observe(
                &instance.observer,
                NativeProviderEvent::CallbackReturned {
                    operation,
                    command_id: raw_data.CommandId,
                    path: callback_data.file_path(),
                    hresult: result,
                },
            );
            return result;
        }

        let command_id = raw_data.CommandId;
        if !instance.commands.callback_started(command_id) {
            let result = invalid_parameter().value();
            observe(
                &instance.observer,
                NativeProviderEvent::CallbackReturned {
                    operation,
                    command_id,
                    path: callback_data.file_path(),
                    hresult: result,
                },
            );
            return result;
        }

        let result = catch_unwind(AssertUnwindSafe(|| invoke(instance, callback_data)))
            .unwrap_or(HResult::new(E_FAIL));
        let returned = instance
            .commands
            .callback_finished(command_id, result)
            .value();
        observe(
            &instance.observer,
            NativeProviderEvent::CallbackReturned {
                operation,
                command_id,
                path: callback_data.file_path(),
                hresult: returned,
            },
        );
        returned
    }))
    .unwrap_or(E_FAIL)
}

unsafe extern "system" fn cancel_command_callback(data: *const PRJ_CALLBACK_DATA) {
    let Some(raw_data) = (unsafe { data.as_ref() }) else {
        return;
    };
    let instance = raw_data.InstanceContext as *const CallbackInstance;
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return;
    };
    observe(
        &instance.observer,
        NativeProviderEvent::CallbackEntered {
            operation: NativeCallbackOperation::CancelCommand,
            command_id: raw_data.CommandId,
            path: CallbackData { raw: raw_data }.file_path(),
        },
    );
    let _ = catch_unwind(AssertUnwindSafe(|| {
        instance.commands.cancel_command(raw_data.CommandId);
    }));
}

fn invalid_parameter() -> HResult {
    HResult::from_win32(ERROR_INVALID_PARAMETER)
}

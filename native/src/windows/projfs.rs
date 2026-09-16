mod callback_data;
mod callbacks;
mod context;
mod lifecycle;
mod notification;
mod observer;
mod types;
mod wide;

pub(crate) use callback_data::{CallbackData, SearchExpression};
pub(crate) use callbacks::{CommandCallbacks, RequiredCallbacks};
pub(crate) use context::{
    AlignedBuffer, DirectoryEntryBufferHandle, DirectoryEntryFill, VirtualizationContextRef,
};
pub(crate) use lifecycle::{
    StartVirtualizingOptions, VirtualizationContext, compare_file_names, file_name_matches,
    get_on_disk_file_state, mark_directory_as_placeholder, name_contains_wildcards,
    start_virtualizing,
};
pub(crate) use notification::{
    NativeNotification, NativeNotificationCallbacks, NativeNotificationKind,
    NativeNotificationMapping, NativeNotificationMask, NativeNotificationOptions,
    NativeNotificationResponse,
};
pub(crate) use observer::{
    NativeCallbackOperation, NativeProviderEvent, NativeProviderObserver,
    SharedNativeProviderObserver,
};
pub(crate) use types::{
    CachedItemMutationResult, FileBasicInfo, FileState, GuidValue, PlaceholderVersion,
    UpdateFailureCauses, UpdateFlags, VirtualizationInstanceId,
};

#[cfg(test)]
use std::{
    ffi::{OsStr, OsString},
    panic::{AssertUnwindSafe, catch_unwind},
};
#[cfg(test)]
use windows_sys::Win32::Storage::ProjectedFileSystem::{
    PRJ_EXT_INFO_TYPE_SYMLINK, PRJ_FILE_STATE_DIRTY_PLACEHOLDER, PRJ_FILE_STATE_FULL,
    PRJ_FILE_STATE_HYDRATED_PLACEHOLDER, PRJ_FILE_STATE_PLACEHOLDER, PRJ_FILE_STATE_TOMBSTONE, PRJ_UPDATE_ALLOW_DIRTY_DATA,
    PRJ_UPDATE_ALLOW_DIRTY_METADATA, PRJ_UPDATE_ALLOW_READ_ONLY, PRJ_UPDATE_ALLOW_TOMBSTONE,
    PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA, PRJ_UPDATE_FAILURE_CAUSE_NONE,
    PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY, PRJ_UPDATE_NONE,
};
#[cfg(test)]
use super::error::{
    E_FAIL, ERROR_ACCESS_DENIED, ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION, HResult,
    ProjectedFsError,
};
#[cfg(test)]
use context::{build_symlink_extended_info, classify_cached_item_mutation};
#[cfg(test)]
use notification::NotificationMappingStorage;
#[cfg(test)]
use wide::WideInput;

#[cfg(test)]
mod tests;

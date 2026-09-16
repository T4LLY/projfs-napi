mod error;
mod placeholder;
mod projfs;

pub(crate) use error::{
    E_FAIL, HResult, ProjectedFsError, Result, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND,
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_IO_PENDING,
    ERROR_OPERATION_ABORTED, S_OK,
};
pub(crate) use placeholder::{
    PlaceholderAlternateDataStream, PlaceholderAuxiliaryData, PlaceholderExtendedAttribute,
};
pub(crate) use projfs::{
    AlignedBuffer, CachedItemMutationResult, CallbackData, CommandCallbacks,
    DirectoryEntryBufferHandle, DirectoryEntryFill, FileBasicInfo, FileState, GuidValue,
    NativeCallbackOperation, NativeNotification, NativeNotificationCallbacks,
    NativeNotificationKind, NativeNotificationMapping, NativeNotificationMask,
    NativeNotificationOptions, NativeNotificationResponse, NativeProviderEvent,
    NativeProviderObserver, PlaceholderVersion, RequiredCallbacks, SearchExpression,
    SharedNativeProviderObserver, StartVirtualizingOptions, UpdateFailureCauses, UpdateFlags,
    VirtualizationContext, VirtualizationContextRef, VirtualizationInstanceId, compare_file_names,
    file_name_matches, get_on_disk_file_state, mark_directory_as_placeholder,
    name_contains_wildcards, start_virtualizing,
};

use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString, c_void},
    marker::PhantomData,
    os::windows::ffi::{OsStrExt, OsStringExt},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
};

use windows_sys::{
    core::{GUID, PCWSTR},
    Win32::Storage::ProjectedFileSystem::{
        PrjAllocateAlignedBuffer, PrjClearNegativePathCache, PrjCompleteCommand, PrjDeleteFile,
        PrjDoesNameContainWildCards, PrjFileNameCompare, PrjFileNameMatch,
        PrjFillDirEntryBuffer, PrjFillDirEntryBuffer2, PrjFreeAlignedBuffer,
        PrjGetOnDiskFileState, PrjGetVirtualizationInstanceInfo, PrjMarkDirectoryAsPlaceholder,
        PrjStartVirtualizing, PrjStopVirtualizing, PrjUpdateFileIfNeeded, PrjWriteFileData,
        PrjWritePlaceholderInfo, PrjWritePlaceholderInfo2, PRJ_CALLBACKS, PRJ_CALLBACK_DATA,
        PRJ_DIR_ENTRY_BUFFER_HANDLE, PRJ_EXTENDED_INFO, PRJ_EXTENDED_INFO_0,
        PRJ_EXTENDED_INFO_0_0, PRJ_EXT_INFO_TYPE_SYMLINK, PRJ_FILE_BASIC_INFO, PRJ_FILE_STATE,
        PRJ_FILE_STATE_DIRTY_PLACEHOLDER, PRJ_FILE_STATE_FULL,
        PRJ_FILE_STATE_HYDRATED_PLACEHOLDER, PRJ_FILE_STATE_PLACEHOLDER,
        PRJ_FILE_STATE_TOMBSTONE, PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
        PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS, PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0,
        PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_0,
        PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_1, PRJ_COMPLETE_COMMAND_TYPE_ENUMERATION,
        PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION,
        PRJ_NOTIFICATION, PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_DELETED,
        PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_MODIFIED,
        PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_NO_MODIFICATION, PRJ_NOTIFICATION_FILE_OPENED,
        PRJ_NOTIFICATION_FILE_OVERWRITTEN, PRJ_NOTIFICATION_FILE_PRE_CONVERT_TO_FULL,
        PRJ_NOTIFICATION_FILE_RENAMED, PRJ_NOTIFICATION_HARDLINK_CREATED,
        PRJ_NOTIFICATION_MAPPING, PRJ_NOTIFICATION_NEW_FILE_CREATED,
        PRJ_NOTIFICATION_PARAMETERS, PRJ_NOTIFICATION_PRE_DELETE, PRJ_NOTIFICATION_PRE_RENAME,
        PRJ_NOTIFICATION_PRE_SET_HARDLINK, PRJ_FLAG_NONE, PRJ_FLAG_USE_NEGATIVE_PATH_CACHE,
        PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_DELETED,
        PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_MODIFIED, PRJ_NOTIFY_FILE_HANDLE_CLOSED_NO_MODIFICATION,
        PRJ_NOTIFY_FILE_OPENED, PRJ_NOTIFY_FILE_OVERWRITTEN, PRJ_NOTIFY_FILE_PRE_CONVERT_TO_FULL,
        PRJ_NOTIFY_FILE_RENAMED, PRJ_NOTIFY_HARDLINK_CREATED, PRJ_NOTIFY_NEW_FILE_CREATED,
        PRJ_NOTIFY_NONE, PRJ_NOTIFY_PRE_DELETE, PRJ_NOTIFY_PRE_RENAME,
        PRJ_NOTIFY_PRE_SET_HARDLINK, PRJ_NOTIFY_SUPPRESS_NOTIFICATIONS, PRJ_NOTIFY_TYPES,
        PRJ_NOTIFY_USE_EXISTING_MASK, PRJ_PLACEHOLDER_VERSION_INFO, PRJ_STARTVIRTUALIZING_OPTIONS,
        PRJ_UPDATE_ALLOW_DIRTY_DATA, PRJ_UPDATE_ALLOW_DIRTY_METADATA, PRJ_UPDATE_ALLOW_READ_ONLY,
        PRJ_UPDATE_ALLOW_TOMBSTONE, PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA,
        PRJ_UPDATE_FAILURE_CAUSE_DIRTY_METADATA, PRJ_UPDATE_FAILURE_CAUSE_NONE,
        PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY, PRJ_UPDATE_FAILURE_CAUSE_TOMBSTONE,
        PRJ_UPDATE_FAILURE_CAUSES, PRJ_UPDATE_NONE, PRJ_UPDATE_TYPES,
        PRJ_VIRTUALIZATION_INSTANCE_INFO,
    },
};

use crate::diagnostics::{
    DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink, record as record_diagnostic,
};

use super::{
    error::{
        E_FAIL, ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION,
        ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, ERROR_IO_PENDING,
        ERROR_OPERATION_ABORTED, HResult,
        ProjectedFsError, Result,
    },
    placeholder::{PlaceholderAuxiliaryData, PlaceholderInfoBuffer},
};

#[cfg(test)]
use super::error::ERROR_ACCESS_DENIED;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GuidValue(u128);

impl GuidValue {
    #[cfg(test)]
    pub(crate) const fn from_u128(value: u128) -> Self {
        Self(value)
    }

    fn from_guid(value: GUID) -> Self {
        Self(
            ((value.data1 as u128) << 96)
                | ((value.data2 as u128) << 80)
                | ((value.data3 as u128) << 64)
                | u64::from_be_bytes(value.data4) as u128,
        )
    }

    pub(crate) const fn as_u128(self) -> u128 {
        self.0
    }

    fn to_guid(self) -> GUID {
        GUID::from_u128(self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VirtualizationInstanceId(u128);

impl VirtualizationInstanceId {
    pub(crate) const fn from_u128(value: u128) -> Self {
        Self(value)
    }

    pub(crate) const fn as_u128(self) -> u128 {
        self.0
    }

    fn to_guid(self) -> GUID {
        GUID::from_u128(self.0)
    }

    fn from_guid(value: GUID) -> Self {
        Self(GuidValue::from_guid(value).as_u128())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlaceholderVersion {
    provider_id: [u8; 128],
    content_id: [u8; 128],
}

impl PlaceholderVersion {
    pub(crate) const fn new(provider_id: [u8; 128], content_id: [u8; 128]) -> Self {
        Self {
            provider_id,
            content_id,
        }
    }

    pub(super) fn to_raw(&self) -> PRJ_PLACEHOLDER_VERSION_INFO {
        PRJ_PLACEHOLDER_VERSION_INFO {
            ProviderID: self.provider_id,
            ContentID: self.content_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileState(PRJ_FILE_STATE);

impl FileState {
    const KNOWN_MASK: PRJ_FILE_STATE = PRJ_FILE_STATE_PLACEHOLDER
        | PRJ_FILE_STATE_HYDRATED_PLACEHOLDER
        | PRJ_FILE_STATE_DIRTY_PLACEHOLDER
        | PRJ_FILE_STATE_FULL
        | PRJ_FILE_STATE_TOMBSTONE;

    fn from_raw(value: PRJ_FILE_STATE) -> Result<Self> {
        if value & !Self::KNOWN_MASK != 0 {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "PrjGetOnDiskFileState",
                detail: "returned file-state bits outside the pinned ProjectedFSLib surface",
            });
        }

        let exclusive = value & (PRJ_FILE_STATE_FULL | PRJ_FILE_STATE_TOMBSTONE);
        if exclusive != 0 && value != PRJ_FILE_STATE_FULL && value != PRJ_FILE_STATE_TOMBSTONE {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "PrjGetOnDiskFileState",
                detail: "returned FULL or TOMBSTONE combined with another file-state bit",
            });
        }

        Ok(Self(value))
    }

    pub(crate) const fn is_placeholder(self) -> bool {
        self.0 & PRJ_FILE_STATE_PLACEHOLDER != 0
    }

    pub(crate) const fn is_hydrated_placeholder(self) -> bool {
        self.0 & PRJ_FILE_STATE_HYDRATED_PLACEHOLDER != 0
    }

    pub(crate) const fn is_dirty_placeholder(self) -> bool {
        self.0 & PRJ_FILE_STATE_DIRTY_PLACEHOLDER != 0
    }

    pub(crate) const fn is_full(self) -> bool {
        self.0 & PRJ_FILE_STATE_FULL != 0
    }

    pub(crate) const fn is_tombstone(self) -> bool {
        self.0 & PRJ_FILE_STATE_TOMBSTONE != 0
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct UpdateFlags(PRJ_UPDATE_TYPES);

impl UpdateFlags {
    pub(crate) const fn new(
        allow_dirty_metadata: bool,
        allow_dirty_data: bool,
        allow_tombstone: bool,
        allow_read_only: bool,
    ) -> Self {
        let mut value = PRJ_UPDATE_NONE;
        if allow_dirty_metadata {
            value |= PRJ_UPDATE_ALLOW_DIRTY_METADATA;
        }
        if allow_dirty_data {
            value |= PRJ_UPDATE_ALLOW_DIRTY_DATA;
        }
        if allow_tombstone {
            value |= PRJ_UPDATE_ALLOW_TOMBSTONE;
        }
        if allow_read_only {
            value |= PRJ_UPDATE_ALLOW_READ_ONLY;
        }
        Self(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UpdateFailureCauses(PRJ_UPDATE_FAILURE_CAUSES);

impl UpdateFailureCauses {
    const KNOWN_MASK: PRJ_UPDATE_FAILURE_CAUSES = PRJ_UPDATE_FAILURE_CAUSE_DIRTY_METADATA
        | PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA
        | PRJ_UPDATE_FAILURE_CAUSE_TOMBSTONE
        | PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY;

    fn from_blocked_raw(
        operation: &'static str,
        value: PRJ_UPDATE_FAILURE_CAUSES,
    ) -> Result<Self> {
        if value == PRJ_UPDATE_FAILURE_CAUSE_NONE {
            return Err(ProjectedFsError::InvalidNativeState {
                operation,
                detail: "state-blocked mutation returned no failure cause",
            });
        }
        if value & !Self::KNOWN_MASK != 0 {
            return Err(ProjectedFsError::InvalidNativeState {
                operation,
                detail: "returned update-failure bits outside the pinned ProjectedFSLib surface",
            });
        }
        Ok(Self(value))
    }

    pub(crate) const fn dirty_metadata(self) -> bool {
        self.0 & PRJ_UPDATE_FAILURE_CAUSE_DIRTY_METADATA != 0
    }

    pub(crate) const fn dirty_data(self) -> bool {
        self.0 & PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA != 0
    }

    pub(crate) const fn tombstone(self) -> bool {
        self.0 & PRJ_UPDATE_FAILURE_CAUSE_TOMBSTONE != 0
    }

    pub(crate) const fn read_only(self) -> bool {
        self.0 & PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CachedItemMutationResult {
    Applied,
    Blocked(UpdateFailureCauses),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VirtualizationInstanceInfo {
    pub(crate) instance_id: VirtualizationInstanceId,
    pub(crate) write_alignment: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VirtualizationContextRef {
    raw: usize,
}

impl VirtualizationContextRef {
    pub(crate) fn complete_command(self, command_id: i32, result: HResult) -> Result<()> {
        self.complete_command_inner(command_id, result, null())
    }

    pub(crate) fn complete_notification_command(
        self,
        command_id: i32,
        result: HResult,
        mask: NativeNotificationMask,
    ) -> Result<()> {
        let extended = PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS {
            CommandType: PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION,
            Anonymous: PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0 {
                Notification: PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_0 {
                    NotificationMask: mask.raw(),
                },
            },
        };
        self.complete_command_inner(command_id, result, &extended)
    }

    pub(crate) fn complete_enumeration_command(
        self,
        command_id: i32,
        result: HResult,
        buffer: DirectoryEntryBufferHandle,
    ) -> Result<()> {
        // Build the non-Send SDK structure only at the Win32 call boundary.
        // Provider request state retains only our opaque, Copy buffer wrapper.
        let extended = PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS {
            CommandType: PRJ_COMPLETE_COMMAND_TYPE_ENUMERATION,
            Anonymous: PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0 {
                Enumeration: PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_1 {
                    DirEntryBufferHandle: buffer.raw,
                },
            },
        };
        self.complete_command_inner(command_id, result, &extended)
    }

    fn complete_command_inner(
        self,
        command_id: i32,
        result: HResult,
        extended: *const PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS,
    ) -> Result<()> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let hresult = unsafe { PrjCompleteCommand(context, command_id, result.value(), extended) };
        ProjectedFsError::from_hresult("PrjCompleteCommand", hresult)
    }

    pub(crate) fn instance_info(self) -> Result<VirtualizationInstanceInfo> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let mut raw = PRJ_VIRTUALIZATION_INSTANCE_INFO::default();
        let hresult = unsafe { PrjGetVirtualizationInstanceInfo(context, &mut raw) };
        ProjectedFsError::from_hresult("PrjGetVirtualizationInstanceInfo", hresult)?;
        Ok(VirtualizationInstanceInfo {
            instance_id: VirtualizationInstanceId::from_guid(raw.InstanceID),
            write_alignment: raw.WriteAlignment,
        })
    }

    pub(crate) fn write_placeholder_info(
        self,
        destination_path: &OsStr,
        file_basic_info: FileBasicInfo,
        version: &PlaceholderVersion,
        auxiliary: &PlaceholderAuxiliaryData,
        symlink_target: Option<&OsStr>,
    ) -> Result<()> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let destination = WideInput::from_os_str(destination_path, "destination_path")?;
        let placeholder_info = PlaceholderInfoBuffer::new(
            file_basic_info,
            version,
            auxiliary,
            destination.serialized_size_bytes(),
        )?;

        let hresult = if let Some(target) = symlink_target {
            let target = WideInput::from_os_str(target, "symlink_target")?;
            let extended_info = build_symlink_extended_info(&target);
            unsafe {
                PrjWritePlaceholderInfo2(
                    context,
                    destination.as_ptr(),
                    placeholder_info.as_ptr(),
                    placeholder_info.size(),
                    &extended_info,
                )
            }
        } else {
            unsafe {
                PrjWritePlaceholderInfo(
                    context,
                    destination.as_ptr(),
                    placeholder_info.as_ptr(),
                    placeholder_info.size(),
                )
            }
        };

        ProjectedFsError::from_hresult(
            if symlink_target.is_some() {
                "PrjWritePlaceholderInfo2"
            } else {
                "PrjWritePlaceholderInfo"
            },
            hresult,
        )
    }

    pub(crate) fn update_file_if_needed(
        self,
        destination_path: &OsStr,
        file_basic_info: FileBasicInfo,
        version: &PlaceholderVersion,
        auxiliary: &PlaceholderAuxiliaryData,
        flags: UpdateFlags,
    ) -> Result<CachedItemMutationResult> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let destination = WideInput::from_os_str(destination_path, "destination_path")?;
        let placeholder_info = PlaceholderInfoBuffer::new(
            file_basic_info,
            version,
            auxiliary,
            destination.serialized_size_bytes(),
        )?;
        let mut failure_reason = PRJ_UPDATE_FAILURE_CAUSE_NONE;
        let hresult = unsafe {
            PrjUpdateFileIfNeeded(
                context,
                destination.as_ptr(),
                placeholder_info.as_ptr(),
                placeholder_info.size(),
                flags.0,
                &mut failure_reason,
            )
        };
        classify_cached_item_mutation(
            "PrjUpdateFileIfNeeded",
            hresult,
            failure_reason,
        )
    }

    pub(crate) fn delete_file(
        self,
        destination_path: &OsStr,
        flags: UpdateFlags,
    ) -> Result<CachedItemMutationResult> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let destination = WideInput::from_os_str(destination_path, "destination_path")?;
        let mut failure_reason = PRJ_UPDATE_FAILURE_CAUSE_NONE;
        let hresult = unsafe {
            PrjDeleteFile(
                context,
                destination.as_ptr(),
                flags.0,
                &mut failure_reason,
            )
        };
        classify_cached_item_mutation("PrjDeleteFile", hresult, failure_reason)
    }

    pub(crate) fn allocate_aligned_buffer(self, length: u32) -> Result<AlignedBuffer> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let raw = unsafe { PrjAllocateAlignedBuffer(context, length as usize) };
        if raw.is_null() {
            return Err(ProjectedFsError::AllocationFailed {
                operation: "PrjAllocateAlignedBuffer",
                size: length as usize,
            });
        }
        Ok(AlignedBuffer { raw, length })
    }

    pub(crate) fn write_file_data(
        self,
        data_stream_id: GuidValue,
        buffer: &AlignedBuffer,
        byte_offset: u64,
    ) -> Result<()> {
        let context = self.raw as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        let data_stream_id = data_stream_id.to_guid();
        let hresult = unsafe {
            PrjWriteFileData(
                context,
                &data_stream_id,
                buffer.raw,
                byte_offset,
                buffer.length,
            )
        };
        ProjectedFsError::from_hresult("PrjWriteFileData", hresult)
    }
}

pub(crate) struct AlignedBuffer {
    raw: *mut c_void,
    length: u32,
}

impl AlignedBuffer {
    pub(crate) const fn len(&self) -> u32 {
        self.length
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: PrjAllocateAlignedBuffer returned an allocation of exactly
        // `length` bytes. &mut self guarantees exclusive access until Drop.
        unsafe { std::slice::from_raw_parts_mut(self.raw.cast::<u8>(), self.length as usize) }
    }
}

impl Drop for AlignedBuffer {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `raw` is owned by this wrapper and was allocated by
            // PrjAllocateAlignedBuffer. Drop runs at most once for this value.
            unsafe { PrjFreeAlignedBuffer(self.raw) };
            self.raw = null_mut();
        }
    }
}

#[cfg(test)]
impl VirtualizationContextRef {
    pub(crate) const fn for_test() -> Self {
        Self { raw: 1 }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CallbackData<'a> {
    raw: &'a PRJ_CALLBACK_DATA,
}

impl CallbackData<'_> {
    pub(crate) fn flags(self) -> i32 {
        self.raw.Flags
    }

    pub(crate) fn context(self) -> VirtualizationContextRef {
        VirtualizationContextRef {
            raw: self.raw.NamespaceVirtualizationContext as usize,
        }
    }

    pub(crate) fn command_id(self) -> i32 {
        self.raw.CommandId
    }

    pub(crate) fn data_stream_id(self) -> GuidValue {
        GuidValue::from_guid(self.raw.DataStreamId)
    }

    pub(crate) fn file_path(self) -> Option<OsString> {
        wide_ptr_to_os_string(self.raw.FilePathName)
    }

    pub(crate) fn triggering_process_id(self) -> u32 {
        self.raw.TriggeringProcessId
    }

    pub(crate) fn triggering_process_image_file_name(self) -> Option<OsString> {
        wide_ptr_to_os_string(self.raw.TriggeringProcessImageFileName)
    }
}

#[cfg(test)]
impl CallbackData<'static> {
    pub(crate) fn for_test(command_id: i32) -> Self {
        let mut raw = Box::new(PRJ_CALLBACK_DATA::default());
        raw.CommandId = command_id;
        raw.NamespaceVirtualizationContext = 1usize as PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;
        Self {
            raw: Box::leak(raw),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SearchExpression<'a> {
    raw: PCWSTR,
    marker: PhantomData<&'a u16>,
}

impl SearchExpression<'_> {
    pub(crate) fn to_os_string(self) -> Option<OsString> {
        wide_ptr_to_os_string(self.raw)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileBasicInfo {
    is_directory: bool,
    file_size: i64,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    file_attributes: u32,
}

impl FileBasicInfo {
    #[allow(clippy::too_many_arguments)]
    pub(crate) const fn new(
        is_directory: bool,
        file_size: i64,
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    ) -> Self {
        Self {
            is_directory,
            file_size,
            creation_time,
            last_access_time,
            last_write_time,
            change_time,
            file_attributes,
        }
    }

    pub(crate) fn to_raw(self) -> PRJ_FILE_BASIC_INFO {
        PRJ_FILE_BASIC_INFO {
            IsDirectory: self.is_directory,
            FileSize: self.file_size,
            CreationTime: self.creation_time,
            LastAccessTime: self.last_access_time,
            LastWriteTime: self.last_write_time,
            ChangeTime: self.change_time,
            FileAttributes: self.file_attributes,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DirectoryEntryFill {
    Added,
    InsufficientBuffer,
}

#[derive(Clone, Copy)]
pub(crate) struct DirectoryEntryBufferHandle {
    raw: PRJ_DIR_ENTRY_BUFFER_HANDLE,
}

// ProjFS explicitly supports retaining this opaque handle when an enumeration
// callback returns ERROR_IO_PENDING and requires the same handle to be supplied
// to PrjCompleteCommand. We never dereference it in Rust.
unsafe impl Send for DirectoryEntryBufferHandle {}
unsafe impl Sync for DirectoryEntryBufferHandle {}

impl DirectoryEntryBufferHandle {
    pub(crate) fn fill_entry(
        self,
        file_name: &OsStr,
        file_basic_info: FileBasicInfo,
        symlink_target: Option<&OsStr>,
    ) -> Result<DirectoryEntryFill> {
        let file_name = WideInput::from_os_str(file_name, "file_name")?;
        let raw_info = file_basic_info.to_raw();
        let (hresult, operation) = if let Some(target) = symlink_target {
            let target = WideInput::from_os_str(target, "symlink_target")?;
            let extended_info = build_symlink_extended_info(&target);
            (
                unsafe {
                    PrjFillDirEntryBuffer2(
                        self.raw,
                        file_name.as_ptr(),
                        &raw_info,
                        &extended_info,
                    )
                },
                "PrjFillDirEntryBuffer2",
            )
        } else {
            (
                unsafe { PrjFillDirEntryBuffer(file_name.as_ptr(), &raw_info, self.raw) },
                "PrjFillDirEntryBuffer",
            )
        };
        if hresult == HResult::from_win32(ERROR_INSUFFICIENT_BUFFER).value() {
            return Ok(DirectoryEntryFill::InsufficientBuffer);
        }
        ProjectedFsError::from_hresult(operation, hresult)?;
        Ok(DirectoryEntryFill::Added)
    }
}

fn build_symlink_extended_info(target: &WideInput) -> PRJ_EXTENDED_INFO {
    PRJ_EXTENDED_INFO {
        InfoType: PRJ_EXT_INFO_TYPE_SYMLINK,
        NextInfoOffset: 0,
        Anonymous: PRJ_EXTENDED_INFO_0 {
            Symlink: PRJ_EXTENDED_INFO_0_0 {
                TargetName: target.as_ptr(),
            },
        },
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct StartVirtualizingOptions {
    use_negative_path_cache: bool,
    pool_thread_count: u32,
    concurrent_thread_count: u32,
}

impl StartVirtualizingOptions {
    pub(crate) const fn new(
        use_negative_path_cache: bool,
        pool_thread_count: u32,
        concurrent_thread_count: u32,
    ) -> Self {
        Self {
            use_negative_path_cache,
            pool_thread_count,
            concurrent_thread_count,
        }
    }

    const fn is_default(self) -> bool {
        !self.use_negative_path_cache
            && self.pool_thread_count == 0
            && self.concurrent_thread_count == 0
    }
}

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeNotificationKind {
    FileOpened,
    NewFileCreated,
    FileOverwritten,
    PreDelete,
    PreRename,
    PreSetHardlink,
    FileRenamed,
    HardlinkCreated,
    FileHandleClosedNoModification,
    FileHandleClosedFileModified,
    FileHandleClosedFileDeleted,
    FilePreConvertToFull,
}

impl NativeNotificationKind {
    fn from_raw(value: PRJ_NOTIFICATION) -> Option<Self> {
        Some(match value {
            PRJ_NOTIFICATION_FILE_OPENED => Self::FileOpened,
            PRJ_NOTIFICATION_NEW_FILE_CREATED => Self::NewFileCreated,
            PRJ_NOTIFICATION_FILE_OVERWRITTEN => Self::FileOverwritten,
            PRJ_NOTIFICATION_PRE_DELETE => Self::PreDelete,
            PRJ_NOTIFICATION_PRE_RENAME => Self::PreRename,
            PRJ_NOTIFICATION_PRE_SET_HARDLINK => Self::PreSetHardlink,
            PRJ_NOTIFICATION_FILE_RENAMED => Self::FileRenamed,
            PRJ_NOTIFICATION_HARDLINK_CREATED => Self::HardlinkCreated,
            PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_NO_MODIFICATION => {
                Self::FileHandleClosedNoModification
            }
            PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_MODIFIED => {
                Self::FileHandleClosedFileModified
            }
            PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_DELETED => {
                Self::FileHandleClosedFileDeleted
            }
            PRJ_NOTIFICATION_FILE_PRE_CONVERT_TO_FULL => Self::FilePreConvertToFull,
            _ => return None,
        })
    }

    const fn notify_mask(self) -> PRJ_NOTIFY_TYPES {
        match self {
            Self::FileOpened => PRJ_NOTIFY_FILE_OPENED,
            Self::NewFileCreated => PRJ_NOTIFY_NEW_FILE_CREATED,
            Self::FileOverwritten => PRJ_NOTIFY_FILE_OVERWRITTEN,
            Self::PreDelete => PRJ_NOTIFY_PRE_DELETE,
            Self::PreRename => PRJ_NOTIFY_PRE_RENAME,
            Self::PreSetHardlink => PRJ_NOTIFY_PRE_SET_HARDLINK,
            Self::FileRenamed => PRJ_NOTIFY_FILE_RENAMED,
            Self::HardlinkCreated => PRJ_NOTIFY_HARDLINK_CREATED,
            Self::FileHandleClosedNoModification => PRJ_NOTIFY_FILE_HANDLE_CLOSED_NO_MODIFICATION,
            Self::FileHandleClosedFileModified => PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_MODIFIED,
            Self::FileHandleClosedFileDeleted => PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_DELETED,
            Self::FilePreConvertToFull => PRJ_NOTIFY_FILE_PRE_CONVERT_TO_FULL,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotificationMask(PRJ_NOTIFY_TYPES);

impl NativeNotificationMask {
    pub(crate) const fn none() -> Self {
        Self(PRJ_NOTIFY_NONE)
    }

    pub(crate) const fn suppress() -> Self {
        Self(PRJ_NOTIFY_SUPPRESS_NOTIFICATIONS)
    }

    pub(crate) const fn use_existing() -> Self {
        Self(PRJ_NOTIFY_USE_EXISTING_MASK)
    }

    pub(crate) const fn with(self, kind: NativeNotificationKind) -> Self {
        Self(self.0 | kind.notify_mask())
    }

    const fn raw(self) -> PRJ_NOTIFY_TYPES {
        self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotificationMapping {
    root: OsString,
    mask: NativeNotificationMask,
}

impl NativeNotificationMapping {
    pub(crate) fn new(root: OsString, mask: NativeNotificationMask) -> Self {
        Self { root, mask }
    }

    pub(crate) fn root(&self) -> &OsStr {
        &self.root
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotification {
    kind: NativeNotificationKind,
    is_directory: bool,
    destination_path: Option<OsString>,
    deleted_was_modified: Option<bool>,
}

impl NativeNotification {
    pub(crate) const fn kind(&self) -> NativeNotificationKind {
        self.kind
    }

    pub(crate) const fn is_directory(&self) -> bool {
        self.is_directory
    }

    pub(crate) fn destination_path(&self) -> Option<&OsStr> {
        self.destination_path.as_deref()
    }

    pub(crate) const fn deleted_was_modified(&self) -> Option<bool> {
        self.deleted_was_modified
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotificationResponse {
    result: HResult,
    mask_update: Option<NativeNotificationMask>,
}

impl NativeNotificationResponse {
    pub(crate) const fn new(
        result: HResult,
        mask_update: Option<NativeNotificationMask>,
    ) -> Self {
        Self {
            result,
            mask_update,
        }
    }

    pub(crate) fn invalid_parameter() -> Self {
        Self::new(HResult::from_win32(ERROR_INVALID_PARAMETER), None)
    }

    pub(crate) fn pending() -> Self {
        Self::new(HResult::from_win32(ERROR_IO_PENDING), None)
    }
}

pub(crate) trait NativeNotificationCallbacks: Send + Sync + 'static {
    fn notification(
        &self,
        data: CallbackData<'_>,
        notification: NativeNotification,
    ) -> NativeNotificationResponse;
}

pub(crate) struct NativeNotificationOptions {
    callbacks: Arc<dyn NativeNotificationCallbacks>,
    mappings: Vec<NativeNotificationMapping>,
}

impl NativeNotificationOptions {
    pub(crate) fn new(
        callbacks: Arc<dyn NativeNotificationCallbacks>,
        mappings: Vec<NativeNotificationMapping>,
    ) -> Self {
        Self {
            callbacks,
            mappings,
        }
    }
}

struct CallbackInstance {
    callbacks: Arc<dyn RequiredCallbacks>,
    notifications: Option<Arc<dyn NativeNotificationCallbacks>>,
    commands: Arc<dyn CommandCallbacks>,
    diagnostics: Option<SharedDiagnosticSink>,
    stopping: AtomicBool,
}

impl CallbackInstance {
    fn new(
        callbacks: Arc<dyn RequiredCallbacks>,
        notifications: Option<Arc<dyn NativeNotificationCallbacks>>,
        commands: Arc<dyn CommandCallbacks>,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> Self {
        Self {
            callbacks,
            notifications,
            commands,
            diagnostics,
            stopping: AtomicBool::new(false),
        }
    }

    fn begin_stop(&self) {
        self.stopping.store(true, AtomicOrdering::Release);
    }

    fn accepts_work(&self) -> bool {
        !self.stopping.load(AtomicOrdering::Acquire)
    }
}

struct NotificationMappingStorage {
    // ProjFS can retain both the mapping array and each NotificationRoot pointer
    // after PrjStartVirtualizing returns. Keep both allocations alive until the
    // virtualization instance has been stopped.
    _roots: Vec<WideInput>,
    mappings: Vec<PRJ_NOTIFICATION_MAPPING>,
}

impl NotificationMappingStorage {
    fn new(notification_mappings: &[NativeNotificationMapping]) -> Result<Self> {
        let roots = notification_mappings
            .iter()
            .map(|mapping| WideInput::from_os_str(mapping.root(), "notification_root"))
            .collect::<Result<Vec<_>>>()?;
        let mappings = notification_mappings
            .iter()
            .zip(roots.iter())
            .map(|(mapping, root)| PRJ_NOTIFICATION_MAPPING {
                NotificationBitMask: mapping.mask.raw(),
                NotificationRoot: root.as_ptr(),
            })
            .collect();
        Ok(Self {
            _roots: roots,
            mappings,
        })
    }

    fn count(&self) -> Result<u32> {
        u32::try_from(self.mappings.len()).map_err(|_| {
            ProjectedFsError::InvalidNativeState {
                operation: "PrjStartVirtualizing",
                detail: "notification mapping count exceeds the native u32 limit",
            }
        })
    }

    fn is_empty(&self) -> bool {
        self.mappings.is_empty()
    }

    fn as_mut_ptr(&mut self) -> *mut PRJ_NOTIFICATION_MAPPING {
        self.mappings.as_mut_ptr()
    }
}

pub(crate) struct VirtualizationContext {
    raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
    callback_instance: Option<Box<CallbackInstance>>,
    notification_mappings: Option<NotificationMappingStorage>,
}

impl VirtualizationContext {
    fn from_raw(
        raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
        callback_instance: Box<CallbackInstance>,
        notification_mappings: NotificationMappingStorage,
    ) -> Result<Self> {
        if raw.is_null() {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "PrjStartVirtualizing",
                detail: "success returned a null virtualization context",
            });
        }
        Ok(Self {
            raw,
            callback_instance: Some(callback_instance),
            notification_mappings: Some(notification_mappings),
        })
    }

    pub(crate) fn as_ref(&self) -> VirtualizationContextRef {
        VirtualizationContextRef {
            raw: self.raw as usize,
        }
    }

    pub(crate) fn clear_negative_path_cache(&self) -> Result<u32> {
        let mut total_entries = 0u32;
        let hresult = unsafe { PrjClearNegativePathCache(self.raw, &mut total_entries) };
        ProjectedFsError::from_hresult("PrjClearNegativePathCache", hresult)?;
        Ok(total_entries)
    }

    pub(crate) fn begin_stop(&self) {
        if let Some(callback_instance) = self.callback_instance.as_ref() {
            callback_instance.begin_stop();
        }
    }

    fn stop_inner(&mut self) {
        self.begin_stop();
        if !self.raw.is_null() {
            unsafe { PrjStopVirtualizing(self.raw) };
            self.raw = null_mut();
        }
        // ProjFS may retain notification mapping pointers after start, so their
        // backing allocations must outlive PrjStopVirtualizing.
        self.notification_mappings.take();
        // The instance context must remain alive until PrjStopVirtualizing has
        // made the instance unavailable for further provider callbacks.
        self.callback_instance.take();
    }

    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }
}

impl Drop for VirtualizationContext {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

pub(crate) fn start_virtualizing(
    root_path: &Path,
    callbacks: Arc<dyn RequiredCallbacks>,
    commands: Arc<dyn CommandCallbacks>,
    options: StartVirtualizingOptions,
    notifications: Option<NativeNotificationOptions>,
    diagnostics: Option<SharedDiagnosticSink>,
) -> Result<VirtualizationContext> {
    let root = WideInput::from_path(root_path, "root_path")?;
    let (notification_callbacks, notification_mappings) = match notifications {
        Some(options) => (Some(options.callbacks), options.mappings),
        None => (None, Vec::new()),
    };
    let callback_instance = Box::new(CallbackInstance::new(
        callbacks,
        notification_callbacks,
        commands,
        diagnostics,
    ));
    let instance_context = (&*callback_instance as *const CallbackInstance).cast::<c_void>();
    let raw_callbacks = PRJ_CALLBACKS {
        StartDirectoryEnumerationCallback: Some(start_directory_enumeration_callback),
        EndDirectoryEnumerationCallback: Some(end_directory_enumeration_callback),
        GetDirectoryEnumerationCallback: Some(get_directory_enumeration_callback),
        GetPlaceholderInfoCallback: Some(get_placeholder_info_callback),
        GetFileDataCallback: Some(get_file_data_callback),
        QueryFileNameCallback: Some(query_file_name_callback),
        NotificationCallback: if callback_instance.notifications.is_some() {
            Some(notification_callback)
        } else {
            None
        },
        CancelCommandCallback: Some(cancel_command_callback),
    };

    let mut notification_mapping_storage =
        NotificationMappingStorage::new(&notification_mappings)?;
    let notification_mapping_count = notification_mapping_storage.count()?;
    let notification_callback_registered = callback_instance.notifications.is_some();
    if notification_mappings.is_empty() {
        record_diagnostic(
            &callback_instance.diagnostics,
            DiagnosticEvent::new(
                DiagnosticStage::ProviderStartConfigured,
                DiagnosticOperation::StartProvider,
            )
            .with_notification_registration(
                notification_mapping_count,
                None,
                notification_callback_registered,
            ),
        );
    } else {
        for mapping in &notification_mappings {
            record_diagnostic(
                &callback_instance.diagnostics,
                DiagnosticEvent::new(
                    DiagnosticStage::ProviderStartConfigured,
                    DiagnosticOperation::StartProvider,
                )
                .with_path(Some(mapping.root.clone()))
                .with_notification_registration(
                    notification_mapping_count,
                    Some(mapping.mask.raw()),
                    notification_callback_registered,
                ),
            );
        }
    }
    let mut start_options = PRJ_STARTVIRTUALIZING_OPTIONS::default();
    start_options.Flags = if options.use_negative_path_cache {
        PRJ_FLAG_USE_NEGATIVE_PATH_CACHE
    } else {
        PRJ_FLAG_NONE
    };
    start_options.PoolThreadCount = options.pool_thread_count;
    start_options.ConcurrentThreadCount = options.concurrent_thread_count;
    start_options.NotificationMappings = if notification_mapping_storage.is_empty() {
        null_mut()
    } else {
        notification_mapping_storage.as_mut_ptr()
    };
    start_options.NotificationMappingsCount = notification_mapping_count;
    let start_options_ptr = if options.is_default() && notification_mapping_storage.is_empty() {
        null()
    } else {
        &start_options
    };

    let mut context: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT = null_mut();
    let hresult = unsafe {
        PrjStartVirtualizing(
            root.as_ptr(),
            &raw_callbacks,
            instance_context,
            start_options_ptr,
            &mut context,
        )
    };
    record_diagnostic(
        &callback_instance.diagnostics,
        DiagnosticEvent::new(
            DiagnosticStage::ProviderStartCompleted,
            DiagnosticOperation::StartProvider,
        )
        .with_hresult(hresult)
        .with_notification_registration(
            notification_mapping_count,
            None,
            notification_callback_registered,
        ),
    );
    ProjectedFsError::from_hresult("PrjStartVirtualizing", hresult)?;
    VirtualizationContext::from_raw(context, callback_instance, notification_mapping_storage)
}

pub(crate) fn mark_directory_as_placeholder(
    root_path: &Path,
    target_path: Option<&Path>,
    version: Option<&PlaceholderVersion>,
    instance_id: VirtualizationInstanceId,
) -> Result<()> {
    let root = WideInput::from_path(root_path, "root_path")?;
    let target = target_path
        .map(|path| WideInput::from_path(path, "target_path"))
        .transpose()?;
    let raw_version = version.map(PlaceholderVersion::to_raw);

    let raw_instance_id = instance_id.to_guid();
    let hresult = unsafe {
        PrjMarkDirectoryAsPlaceholder(
            root.as_ptr(),
            target.as_ref().map_or(null(), WideInput::as_ptr),
            raw_version.as_ref().map_or(null(), |value| value as *const _),
            &raw_instance_id,
        )
    };
    ProjectedFsError::from_hresult("PrjMarkDirectoryAsPlaceholder", hresult)
}

fn classify_cached_item_mutation(
    operation: &'static str,
    hresult: i32,
    failure_reason: PRJ_UPDATE_FAILURE_CAUSES,
) -> Result<CachedItemMutationResult> {
    let result = HResult::new(hresult);
    if !result.is_failure() {
        if failure_reason != PRJ_UPDATE_FAILURE_CAUSE_NONE {
            return Err(ProjectedFsError::InvalidNativeState {
                operation,
                detail: "successful mutation returned a non-zero failure cause",
            });
        }
        return Ok(CachedItemMutationResult::Applied);
    }

    if failure_reason != PRJ_UPDATE_FAILURE_CAUSE_NONE {
        // Microsoft Learn documents `failureReason` as meaningful when
        // PrjUpdateFileIfNeeded/PrjDeleteFile return
        // HRESULT_FROM_WIN32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION).
        // On real Windows, however, a provider-created placeholder carrying the
        // DOS read-only bit returned E_ACCESSDENIED while also setting
        // failureReason to PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY. The failure-cause
        // enum itself explicitly defines that bit as the read-only state blocker.
        //
        // Trust a non-zero, known failureReason written by ProjectedFSLib rather
        // than hard-coding the documented HRESULT. We deliberately do *not* map
        // E_ACCESSDENIED by itself: if failureReason remains NONE, an ACL or other
        // access-denied condition must continue to surface as a native error.
        return Ok(CachedItemMutationResult::Blocked(
            UpdateFailureCauses::from_blocked_raw(operation, failure_reason)?,
        ));
    }

    if result == HResult::from_win32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION) {
        return Err(ProjectedFsError::InvalidNativeState {
            operation,
            detail: "state-blocked mutation returned no failure cause",
        });
    }

    ProjectedFsError::from_hresult(operation, hresult)?;
    unreachable!("failure HRESULT must have returned an error");
}

pub(crate) fn get_on_disk_file_state(path: &Path) -> Result<FileState> {
    let path = WideInput::from_path(path, "path")?;
    let mut state: PRJ_FILE_STATE = 0;
    let hresult = unsafe { PrjGetOnDiskFileState(path.as_ptr(), &mut state) };
    ProjectedFsError::from_hresult("PrjGetOnDiskFileState", hresult)?;
    FileState::from_raw(state)
}

pub(crate) fn compare_file_names(left: &OsStr, right: &OsStr) -> Result<Ordering> {
    let left = WideInput::from_os_str(left, "left")?;
    let right = WideInput::from_os_str(right, "right")?;
    Ok(match unsafe { PrjFileNameCompare(left.as_ptr(), right.as_ptr()) } {
        value if value < 0 => Ordering::Less,
        0 => Ordering::Equal,
        _ => Ordering::Greater,
    })
}

pub(crate) fn file_name_matches(file_name: &OsStr, pattern: &OsStr) -> Result<bool> {
    let file_name = WideInput::from_os_str(file_name, "file_name")?;
    let pattern = WideInput::from_os_str(pattern, "pattern")?;
    Ok(unsafe { PrjFileNameMatch(file_name.as_ptr(), pattern.as_ptr()) })
}

pub(crate) fn name_contains_wildcards(file_name: &OsStr) -> Result<bool> {
    let file_name = WideInput::from_os_str(file_name, "file_name")?;
    Ok(unsafe { PrjDoesNameContainWildCards(file_name.as_ptr()) })
}

unsafe extern "system" fn start_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::StartDirectoryEnumeration, |instance, data| {
        let Some(enumeration_id) = (unsafe { enumeration_id.as_ref() }) else {
            return invalid_parameter();
        };
        instance
            .callbacks
            .start_directory_enumeration(data, GuidValue::from_guid(*enumeration_id))
    })
}

unsafe extern "system" fn end_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::EndDirectoryEnumeration, |instance, data| {
        let Some(enumeration_id) = (unsafe { enumeration_id.as_ref() }) else {
            return invalid_parameter();
        };
        instance
            .callbacks
            .end_directory_enumeration(data, GuidValue::from_guid(*enumeration_id))
    })
}

unsafe extern "system" fn get_directory_enumeration_callback(
    data: *const PRJ_CALLBACK_DATA,
    enumeration_id: *const GUID,
    search_expression: PCWSTR,
    buffer: PRJ_DIR_ENTRY_BUFFER_HANDLE,
) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::GetDirectoryEnumeration, |instance, data| {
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
    })
}

unsafe extern "system" fn get_placeholder_info_callback(data: *const PRJ_CALLBACK_DATA) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::GetPlaceholderInfo, |instance, data| {
        instance.callbacks.get_placeholder_info(data)
    })
}

unsafe extern "system" fn get_file_data_callback(
    data: *const PRJ_CALLBACK_DATA,
    byte_offset: u64,
    length: u32,
) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::GetFileData, |instance, data| {
        instance.callbacks.get_file_data(data, byte_offset, length)
    })
}

unsafe extern "system" fn query_file_name_callback(data: *const PRJ_CALLBACK_DATA) -> i32 {
    invoke_required_callback(data, DiagnosticOperation::QueryFileName, |instance, data| {
        instance.callbacks.query_file_name(data)
    })
}

unsafe extern "system" fn notification_callback(
    data: *const PRJ_CALLBACK_DATA,
    is_directory: bool,
    notification: PRJ_NOTIFICATION,
    destination_file_name: PCWSTR,
    operation_parameters: *mut PRJ_NOTIFICATION_PARAMETERS,
) -> i32 {
    invoke_notification_callback(data, DiagnosticOperation::Notification, |instance, data| {
        let Some(callbacks) = instance.notifications.as_ref() else {
            return invalid_parameter();
        };
        let Some(kind) = NativeNotificationKind::from_raw(notification) else {
            return invalid_parameter();
        };
        let deleted_was_modified = if kind == NativeNotificationKind::FileHandleClosedFileDeleted {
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
    })
}

unsafe fn invoke_notification_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: DiagnosticOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    invoke_tracked_callback(data, operation, invoke)
}

unsafe fn invoke_required_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: DiagnosticOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    invoke_tracked_callback(data, operation, invoke)
}

unsafe fn invoke_tracked_callback(
    data: *const PRJ_CALLBACK_DATA,
    operation: DiagnosticOperation,
    invoke: impl FnOnce(&CallbackInstance, CallbackData<'_>) -> HResult,
) -> i32 {
    let Some(raw_data) = (unsafe { data.as_ref() }) else {
        return invalid_parameter().value();
    };
    let instance = raw_data.InstanceContext as *const CallbackInstance;
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return invalid_parameter().value();
    };
    let callback_data = CallbackData { raw: raw_data };
    record_diagnostic(
        &instance.diagnostics,
        DiagnosticEvent::new(DiagnosticStage::NativeCallbackEntered, operation)
            .with_command_id(raw_data.CommandId)
            .with_path(callback_data.file_path()),
    );
    if !instance.accepts_work() {
        let result = HResult::from_win32(ERROR_OPERATION_ABORTED).value();
        record_diagnostic(
            &instance.diagnostics,
            DiagnosticEvent::new(DiagnosticStage::NativeCallbackReturned, operation)
                .with_command_id(raw_data.CommandId)
                .with_path(callback_data.file_path())
                .with_hresult(result),
        );
        return result;
    }

    let command_id = raw_data.CommandId;
    if !instance.commands.callback_started(command_id) {
        let result = invalid_parameter().value();
        record_diagnostic(
            &instance.diagnostics,
            DiagnosticEvent::new(DiagnosticStage::NativeCallbackReturned, operation)
                .with_command_id(command_id)
                .with_path(callback_data.file_path())
                .with_hresult(result),
        );
        return result;
    }

    let result = catch_unwind(AssertUnwindSafe(|| invoke(instance, callback_data)))
        .unwrap_or(HResult::new(E_FAIL));
    let returned = instance.commands.callback_finished(command_id, result).value();
    record_diagnostic(
        &instance.diagnostics,
        DiagnosticEvent::new(DiagnosticStage::NativeCallbackReturned, operation)
            .with_command_id(command_id)
            .with_path(callback_data.file_path())
            .with_hresult(returned),
    );
    returned
}

unsafe extern "system" fn cancel_command_callback(data: *const PRJ_CALLBACK_DATA) {
    let Some(raw_data) = (unsafe { data.as_ref() }) else {
        return;
    };
    let instance = raw_data.InstanceContext as *const CallbackInstance;
    let Some(instance) = (unsafe { instance.as_ref() }) else {
        return;
    };
    record_diagnostic(
        &instance.diagnostics,
        DiagnosticEvent::new(
            DiagnosticStage::NativeCallbackEntered,
            DiagnosticOperation::CancelCommand,
        )
        .with_command_id(raw_data.CommandId)
        .with_path(CallbackData { raw: raw_data }.file_path()),
    );
    let _ = catch_unwind(AssertUnwindSafe(|| {
        instance.commands.cancel_command(raw_data.CommandId);
    }));
}

fn invalid_parameter() -> HResult {
    HResult::from_win32(ERROR_INVALID_PARAMETER)
}

fn wide_ptr_to_os_string(value: PCWSTR) -> Option<OsString> {
    if value.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *value.add(len) != 0 {
            len += 1;
        }
        Some(OsString::from_wide(std::slice::from_raw_parts(value, len)))
    }
}

struct WideInput {
    units: Vec<u16>,
}

impl WideInput {
    fn from_path(path: &Path, field: &'static str) -> Result<Self> {
        let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
        Self::from_units(units, field)
    }

    fn from_os_str(value: &OsStr, field: &'static str) -> Result<Self> {
        Self::from_units(value.encode_wide().collect(), field)
    }

    fn from_units(mut units: Vec<u16>, field: &'static str) -> Result<Self> {
        if units.contains(&0) {
            return Err(ProjectedFsError::InteriorNul { field });
        }
        units.push(0);
        Ok(Self { units })
    }

    fn as_ptr(&self) -> *const u16 {
        self.units.as_ptr()
    }

    fn serialized_size_bytes(&self) -> usize {
        self.units.len() * std::mem::size_of::<u16>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_input_is_null_terminated() {
        let value = WideInput::from_os_str(OsStr::new("abc"), "value").expect("valid input");
        assert_eq!(value.units, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        assert_eq!(value.serialized_size_bytes(), 8);
    }

    #[test]
    fn utf16_input_rejects_interior_nul() {
        let error = match WideInput::from_os_str(OsStr::new("a\0b"), "value") {
            Ok(_) => panic!("interior NUL should be rejected"),
            Err(error) => error,
        };
        assert_eq!(error, ProjectedFsError::InteriorNul { field: "value" });
    }

    #[test]
    fn notification_mapping_storage_keeps_native_pointers_stable_when_moved() {
        let mappings = [NativeNotificationMapping::new(
            OsString::from("nested"),
            NativeNotificationMask::none().with(NativeNotificationKind::NewFileCreated),
        )];
        let storage = NotificationMappingStorage::new(&mappings)
            .expect("valid notification mapping");
        let mappings_ptr = storage.mappings.as_ptr();
        let root_ptr = storage.mappings[0].NotificationRoot;

        let storage = Box::new(storage);

        assert_eq!(storage.mappings.as_ptr(), mappings_ptr);
        assert_eq!(storage.mappings[0].NotificationRoot, root_ptr);
        assert_eq!(storage._roots[0].as_ptr(), root_ptr);
    }

    #[test]
    fn placeholder_version_preserves_all_identifier_bytes() {
        let provider_id = [0x11; 128];
        let content_id = [0x22; 128];
        let raw = PlaceholderVersion::new(provider_id, content_id).to_raw();
        assert_eq!(raw.ProviderID, provider_id);
        assert_eq!(raw.ContentID, content_id);
    }

    #[test]
    fn symlink_extended_info_points_at_full_target() {
        let target = WideInput::from_os_str(OsStr::new("..\\target"), "target").expect("target");
        let extended = build_symlink_extended_info(&target);
        assert_eq!(extended.InfoType, PRJ_EXT_INFO_TYPE_SYMLINK);
        assert_eq!(extended.NextInfoOffset, 0);
        let symlink = unsafe { extended.Anonymous.Symlink };
        assert_eq!(symlink.TargetName, target.as_ptr());
    }

    #[test]
    fn virtualization_instance_id_preserves_guid_value() {
        let value = 0x00112233_4455_6677_8899_aabbccddeeffu128;
        let id = VirtualizationInstanceId::from_u128(value);
        assert_eq!(id.as_u128(), value);
        assert_eq!(VirtualizationInstanceId::from_guid(id.to_guid()), id);
    }

    #[test]
    fn file_state_rejects_unknown_or_contradictory_bits() {
        assert!(FileState::from_raw(PRJ_FILE_STATE_PLACEHOLDER | 0x20).is_err());
        assert!(FileState::from_raw(PRJ_FILE_STATE_FULL | PRJ_FILE_STATE_PLACEHOLDER).is_err());
        assert!(
            FileState::from_raw(PRJ_FILE_STATE_TOMBSTONE | PRJ_FILE_STATE_DIRTY_PLACEHOLDER)
                .is_err()
        );
    }

    #[test]
    fn file_state_preserves_placeholder_flags() {
        let state = FileState::from_raw(
            PRJ_FILE_STATE_PLACEHOLDER
                | PRJ_FILE_STATE_HYDRATED_PLACEHOLDER
                | PRJ_FILE_STATE_DIRTY_PLACEHOLDER,
        )
        .expect("state");
        assert!(state.is_placeholder());
        assert!(state.is_hydrated_placeholder());
        assert!(state.is_dirty_placeholder());
        assert!(!state.is_full());
        assert!(!state.is_tombstone());
    }

    #[test]
    fn update_flags_are_opt_in() {
        assert_eq!(UpdateFlags::default().0, PRJ_UPDATE_NONE);
        assert_eq!(
            UpdateFlags::new(true, true, true, true).0,
            PRJ_UPDATE_ALLOW_DIRTY_METADATA
                | PRJ_UPDATE_ALLOW_DIRTY_DATA
                | PRJ_UPDATE_ALLOW_TOMBSTONE
                | PRJ_UPDATE_ALLOW_READ_ONLY
        );
    }

    #[test]
    fn state_blocked_hresult_returns_structured_causes() {
        let result = classify_cached_item_mutation(
            "PrjDeleteFile",
            HResult::from_win32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION).value(),
            PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA | PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY,
        )
        .expect("classified");
        let CachedItemMutationResult::Blocked(causes) = result else {
            panic!("expected blocked mutation");
        };
        assert!(causes.dirty_data());
        assert!(causes.read_only());
        assert!(!causes.dirty_metadata());
        assert!(!causes.tombstone());
    }

    #[test]
    fn state_blocked_hresult_requires_a_known_failure_cause() {
        assert!(
            classify_cached_item_mutation(
                "PrjUpdateFileIfNeeded",
                HResult::from_win32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION).value(),
                PRJ_UPDATE_FAILURE_CAUSE_NONE,
            )
            .is_err()
        );
    }

    #[test]
    fn reported_read_only_cause_survives_undocumented_access_denied_hresult() {
        let result = classify_cached_item_mutation(
            "PrjUpdateFileIfNeeded",
            HResult::from_win32(ERROR_ACCESS_DENIED).value(),
            PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY,
        )
        .expect("classified");
        let CachedItemMutationResult::Blocked(causes) = result else {
            panic!("expected blocked mutation");
        };
        assert!(causes.read_only());
        assert!(!causes.dirty_metadata());
        assert!(!causes.dirty_data());
        assert!(!causes.tombstone());
    }

    #[test]
    fn access_denied_without_failure_cause_remains_a_native_error() {
        assert!(
            classify_cached_item_mutation(
                "PrjUpdateFileIfNeeded",
                HResult::from_win32(ERROR_ACCESS_DENIED).value(),
                PRJ_UPDATE_FAILURE_CAUSE_NONE,
            )
            .is_err()
        );
    }

    #[test]
    fn callback_panics_are_contained_at_the_ffi_boundary() {
        let result = catch_unwind(AssertUnwindSafe(|| -> i32 { panic!("boom") })).unwrap_or(E_FAIL);
        assert_eq!(result, E_FAIL);
    }
}

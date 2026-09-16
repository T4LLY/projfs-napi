use std::{
    ffi::{OsStr, c_void},
    ptr::{null, null_mut},
};

use windows_sys::Win32::Storage::ProjectedFileSystem::{
    PrjAllocateAlignedBuffer, PrjCompleteCommand, PrjDeleteFile, PrjFillDirEntryBuffer,
    PrjFillDirEntryBuffer2, PrjFreeAlignedBuffer, PrjGetVirtualizationInstanceInfo,
    PrjUpdateFileIfNeeded, PrjWriteFileData, PrjWritePlaceholderInfo,
    PrjWritePlaceholderInfo2, PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS,
    PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0, PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_0,
    PRJ_COMPLETE_COMMAND_EXTENDED_PARAMETERS_0_1, PRJ_COMPLETE_COMMAND_TYPE_ENUMERATION,
    PRJ_COMPLETE_COMMAND_TYPE_NOTIFICATION, PRJ_DIR_ENTRY_BUFFER_HANDLE, PRJ_EXTENDED_INFO,
    PRJ_EXTENDED_INFO_0, PRJ_EXTENDED_INFO_0_0, PRJ_EXT_INFO_TYPE_SYMLINK,
    PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT, PRJ_UPDATE_FAILURE_CAUSE_NONE,
    PRJ_UPDATE_FAILURE_CAUSES, PRJ_VIRTUALIZATION_INSTANCE_INFO,
};

use super::{
    super::{
        error::{
            ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION, ERROR_INSUFFICIENT_BUFFER,
            HResult, ProjectedFsError, Result,
        },
        placeholder::{PlaceholderAuxiliaryData, PlaceholderInfoBuffer},
    },
    notification::NativeNotificationMask,
    types::{
        CachedItemMutationResult, FileBasicInfo, GuidValue, PlaceholderVersion,
        UpdateFailureCauses, UpdateFlags, VirtualizationInstanceId, VirtualizationInstanceInfo,
    },
    wide::WideInput,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VirtualizationContextRef {
    pub(super) raw: usize,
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
                flags.raw(),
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
                flags.raw(),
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


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DirectoryEntryFill {
    Added,
    InsufficientBuffer,
}

#[derive(Clone, Copy)]
pub(crate) struct DirectoryEntryBufferHandle {
    pub(super) raw: PRJ_DIR_ENTRY_BUFFER_HANDLE,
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

pub(super) fn build_symlink_extended_info(target: &WideInput) -> PRJ_EXTENDED_INFO {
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


pub(super) fn classify_cached_item_mutation(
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

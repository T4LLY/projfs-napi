use std::{
    ffi::{OsStr, OsString},
    sync::Arc,
};

use windows_sys::Win32::Storage::ProjectedFileSystem::{
    PRJ_NOTIFICATION, PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_DELETED,
    PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_FILE_MODIFIED,
    PRJ_NOTIFICATION_FILE_HANDLE_CLOSED_NO_MODIFICATION, PRJ_NOTIFICATION_FILE_OPENED,
    PRJ_NOTIFICATION_FILE_OVERWRITTEN, PRJ_NOTIFICATION_FILE_PRE_CONVERT_TO_FULL,
    PRJ_NOTIFICATION_FILE_RENAMED, PRJ_NOTIFICATION_HARDLINK_CREATED,
    PRJ_NOTIFICATION_MAPPING, PRJ_NOTIFICATION_NEW_FILE_CREATED, PRJ_NOTIFICATION_PRE_DELETE,
    PRJ_NOTIFICATION_PRE_RENAME, PRJ_NOTIFICATION_PRE_SET_HARDLINK,
    PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_DELETED, PRJ_NOTIFY_FILE_HANDLE_CLOSED_FILE_MODIFIED,
    PRJ_NOTIFY_FILE_HANDLE_CLOSED_NO_MODIFICATION, PRJ_NOTIFY_FILE_OPENED,
    PRJ_NOTIFY_FILE_OVERWRITTEN, PRJ_NOTIFY_FILE_PRE_CONVERT_TO_FULL,
    PRJ_NOTIFY_FILE_RENAMED, PRJ_NOTIFY_HARDLINK_CREATED, PRJ_NOTIFY_NEW_FILE_CREATED,
    PRJ_NOTIFY_NONE, PRJ_NOTIFY_PRE_DELETE, PRJ_NOTIFY_PRE_RENAME, PRJ_NOTIFY_PRE_SET_HARDLINK,
    PRJ_NOTIFY_SUPPRESS_NOTIFICATIONS, PRJ_NOTIFY_TYPES, PRJ_NOTIFY_USE_EXISTING_MASK,
};

use super::{
    super::error::{ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, HResult, ProjectedFsError, Result},
    callback_data::CallbackData,
    wide::WideInput,
};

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
    pub(super) fn from_raw(value: PRJ_NOTIFICATION) -> Option<Self> {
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

    pub(super) const fn raw(self) -> PRJ_NOTIFY_TYPES {
        self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NativeNotificationMapping {
    pub(super) root: OsString,
    pub(super) mask: NativeNotificationMask,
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
    pub(super) kind: NativeNotificationKind,
    pub(super) is_directory: bool,
    pub(super) destination_path: Option<OsString>,
    pub(super) deleted_was_modified: Option<bool>,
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
    pub(super) result: HResult,
    pub(super) mask_update: Option<NativeNotificationMask>,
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
    pub(super) callbacks: Arc<dyn NativeNotificationCallbacks>,
    pub(super) mappings: Vec<NativeNotificationMapping>,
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


pub(super) struct NotificationMappingStorage {
    // ProjFS can retain both the mapping array and each NotificationRoot pointer
    // after PrjStartVirtualizing returns. Keep both allocations alive until the
    // virtualization instance has been stopped.
    pub(super) _roots: Vec<WideInput>,
    pub(super) mappings: Vec<PRJ_NOTIFICATION_MAPPING>,
}

impl NotificationMappingStorage {
    pub(super) fn new(notification_mappings: &[NativeNotificationMapping]) -> Result<Self> {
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

    pub(super) fn count(&self) -> Result<u32> {
        u32::try_from(self.mappings.len()).map_err(|_| {
            ProjectedFsError::InvalidNativeState {
                operation: "PrjStartVirtualizing",
                detail: "notification mapping count exceeds the native u32 limit",
            }
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.mappings.is_empty()
    }

    pub(super) fn as_mut_ptr(&mut self) -> *mut PRJ_NOTIFICATION_MAPPING {
        self.mappings.as_mut_ptr()
    }
}

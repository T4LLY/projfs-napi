use windows_sys::{
    core::GUID,
    Win32::Storage::ProjectedFileSystem::{
        PRJ_FILE_BASIC_INFO, PRJ_FILE_STATE, PRJ_FILE_STATE_DIRTY_PLACEHOLDER, PRJ_FILE_STATE_FULL,
        PRJ_FILE_STATE_HYDRATED_PLACEHOLDER, PRJ_FILE_STATE_PLACEHOLDER, PRJ_FILE_STATE_TOMBSTONE,
        PRJ_PLACEHOLDER_VERSION_INFO, PRJ_UPDATE_ALLOW_DIRTY_DATA, PRJ_UPDATE_ALLOW_DIRTY_METADATA,
        PRJ_UPDATE_ALLOW_READ_ONLY, PRJ_UPDATE_ALLOW_TOMBSTONE, PRJ_UPDATE_FAILURE_CAUSES,
        PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA, PRJ_UPDATE_FAILURE_CAUSE_DIRTY_METADATA,
        PRJ_UPDATE_FAILURE_CAUSE_NONE, PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY,
        PRJ_UPDATE_FAILURE_CAUSE_TOMBSTONE, PRJ_UPDATE_NONE, PRJ_UPDATE_TYPES,
    },
};

use super::super::error::{ProjectedFsError, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GuidValue(u128);

impl GuidValue {
    #[cfg(test)]
    pub(crate) const fn from_u128(value: u128) -> Self {
        Self(value)
    }

    pub(super) fn from_guid(value: GUID) -> Self {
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

    pub(super) fn to_guid(self) -> GUID {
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

    pub(super) fn to_guid(self) -> GUID {
        GUID::from_u128(self.0)
    }

    pub(super) fn from_guid(value: GUID) -> Self {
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

    pub(crate) fn from_raw(raw: &PRJ_PLACEHOLDER_VERSION_INFO) -> Self {
        Self::new(raw.ProviderID, raw.ContentID)
    }

    pub(crate) fn content_id(&self) -> &[u8; 128] {
        &self.content_id
    }

    pub(crate) fn same_content(&self, other: &Self) -> bool {
        self.content_id == other.content_id
    }

    pub(in crate::windows) fn to_raw(&self) -> PRJ_PLACEHOLDER_VERSION_INFO {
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

    pub(super) fn from_raw(value: PRJ_FILE_STATE) -> Result<Self> {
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

    pub(super) const fn raw(self) -> PRJ_UPDATE_TYPES {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UpdateFailureCauses(PRJ_UPDATE_FAILURE_CAUSES);

impl UpdateFailureCauses {
    const KNOWN_MASK: PRJ_UPDATE_FAILURE_CAUSES = PRJ_UPDATE_FAILURE_CAUSE_DIRTY_METADATA
        | PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA
        | PRJ_UPDATE_FAILURE_CAUSE_TOMBSTONE
        | PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY;

    pub(super) fn from_blocked_raw(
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

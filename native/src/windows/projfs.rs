use std::{
    cmp::Ordering,
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::{
    core::GUID,
    Win32::Storage::ProjectedFileSystem::{
        PrjClearNegativePathCache, PrjDoesNameContainWildCards, PrjFileNameCompare,
        PrjFileNameMatch, PrjGetOnDiskFileState, PrjGetVirtualizationInstanceInfo,
        PrjMarkDirectoryAsPlaceholder, PrjStartVirtualizing, PrjStopVirtualizing, PRJ_CALLBACKS,
        PRJ_FILE_STATE, PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT, PRJ_PLACEHOLDER_VERSION_INFO,
        PRJ_STARTVIRTUALIZING_OPTIONS, PRJ_VIRTUALIZATION_INSTANCE_INFO,
    },
};

use super::error::{ProjectedFsError, Result};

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
        Self(
            ((value.data1 as u128) << 96)
                | ((value.data2 as u128) << 80)
                | ((value.data3 as u128) << 64)
                | u64::from_be_bytes(value.data4) as u128,
        )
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

    fn to_raw(&self) -> PRJ_PLACEHOLDER_VERSION_INFO {
        PRJ_PLACEHOLDER_VERSION_INFO {
            ProviderID: self.provider_id,
            ContentID: self.content_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileState(PRJ_FILE_STATE);

impl FileState {
    pub(crate) const fn bits(self) -> PRJ_FILE_STATE {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct VirtualizationInstanceInfo {
    pub(crate) instance_id: VirtualizationInstanceId,
    pub(crate) write_alignment: u32,
}

pub(crate) struct VirtualizationContext {
    raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
}

impl VirtualizationContext {
    fn from_raw(raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT) -> Result<Self> {
        if raw.is_null() {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "PrjStartVirtualizing",
                detail: "success returned a null virtualization context",
            });
        }
        Ok(Self { raw })
    }

    pub(crate) fn raw(&self) -> PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT {
        self.raw
    }

    pub(crate) fn clear_negative_path_cache(&self) -> Result<u32> {
        let mut total_entries = 0u32;
        let hresult = unsafe { PrjClearNegativePathCache(self.raw, &mut total_entries) };
        ProjectedFsError::from_hresult("PrjClearNegativePathCache", hresult)?;
        Ok(total_entries)
    }

    pub(crate) fn instance_info(&self) -> Result<VirtualizationInstanceInfo> {
        let mut raw = PRJ_VIRTUALIZATION_INSTANCE_INFO::default();
        let hresult = unsafe { PrjGetVirtualizationInstanceInfo(self.raw, &mut raw) };
        ProjectedFsError::from_hresult("PrjGetVirtualizationInstanceInfo", hresult)?;
        Ok(VirtualizationInstanceInfo {
            instance_id: VirtualizationInstanceId::from_guid(raw.InstanceID),
            write_alignment: raw.WriteAlignment,
        })
    }

    pub(crate) fn stop(self) {
        unsafe { PrjStopVirtualizing(self.raw) };
    }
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

pub(crate) fn get_on_disk_file_state(path: &Path) -> Result<FileState> {
    let path = WideInput::from_path(path, "path")?;
    let mut state: PRJ_FILE_STATE = 0;
    let hresult = unsafe { PrjGetOnDiskFileState(path.as_ptr(), &mut state) };
    ProjectedFsError::from_hresult("PrjGetOnDiskFileState", hresult)?;
    Ok(FileState(state))
}

pub(crate) fn compare_file_names(left: &str, right: &str) -> Result<Ordering> {
    let left = WideInput::from_str(left, "left")?;
    let right = WideInput::from_str(right, "right")?;
    Ok(match unsafe { PrjFileNameCompare(left.as_ptr(), right.as_ptr()) } {
        value if value < 0 => Ordering::Less,
        0 => Ordering::Equal,
        _ => Ordering::Greater,
    })
}

pub(crate) fn file_name_matches(file_name: &str, pattern: &str) -> Result<bool> {
    let file_name = WideInput::from_str(file_name, "file_name")?;
    let pattern = WideInput::from_str(pattern, "pattern")?;
    Ok(unsafe { PrjFileNameMatch(file_name.as_ptr(), pattern.as_ptr()) })
}

pub(crate) fn name_contains_wildcards(file_name: &str) -> Result<bool> {
    let file_name = WideInput::from_str(file_name, "file_name")?;
    Ok(unsafe { PrjDoesNameContainWildCards(file_name.as_ptr()) })
}

// Callback ownership is added in the provider-lifecycle phase. Keeping this
// function private to the Windows adapter prevents PRJ_CALLBACKS and raw
// instance-context pointers from becoming provider-core types.
unsafe fn start_virtualizing(
    root_path: &Path,
    callbacks: &PRJ_CALLBACKS,
    instance_context: *const c_void,
    options: Option<&PRJ_STARTVIRTUALIZING_OPTIONS>,
) -> Result<VirtualizationContext> {
    let root = WideInput::from_path(root_path, "root_path")?;
    let mut context: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT = null_mut();
    let hresult = PrjStartVirtualizing(
        root.as_ptr(),
        callbacks,
        instance_context,
        options.map_or(null(), |value| value as *const _),
        &mut context,
    );
    ProjectedFsError::from_hresult("PrjStartVirtualizing", hresult)?;
    VirtualizationContext::from_raw(context)
}

struct WideInput {
    units: Vec<u16>,
}

impl WideInput {
    fn from_path(path: &Path, field: &'static str) -> Result<Self> {
        let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
        Self::from_units(units, field)
    }

    fn from_str(value: &str, field: &'static str) -> Result<Self> {
        Self::from_units(value.encode_utf16().collect(), field)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_input_is_null_terminated() {
        let value = WideInput::from_str("abc", "value").expect("valid input");
        assert_eq!(value.units, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);
    }

    #[test]
    fn utf16_input_rejects_interior_nul() {
        let error = WideInput::from_str("a\0b", "value").expect_err("interior NUL");
        assert_eq!(error, ProjectedFsError::InteriorNul { field: "value" });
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
    fn virtualization_instance_id_preserves_guid_value() {
        let value = 0x00112233_4455_6677_8899_aabbccddeeffu128;
        let id = VirtualizationInstanceId::from_u128(value);
        assert_eq!(id.as_u128(), value);
        assert_eq!(VirtualizationInstanceId::from_guid(id.to_guid()), id);
    }

    #[test]
    fn raw_start_function_stays_inside_windows_adapter() {
        let _ = start_virtualizing;
    }
}

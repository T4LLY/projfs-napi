use std::{ffi::OsString, marker::PhantomData};

use windows_sys::{core::PCWSTR, Win32::Storage::ProjectedFileSystem::PRJ_CALLBACK_DATA};
#[cfg(test)]
use windows_sys::Win32::Storage::ProjectedFileSystem::PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT;

use super::{
    context::VirtualizationContextRef,
    types::{GuidValue, PlaceholderVersion},
    wide::wide_ptr_to_os_string,
};

#[derive(Clone, Copy)]
pub(crate) struct CallbackData<'a> {
    pub(super) raw: &'a PRJ_CALLBACK_DATA,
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

    pub(crate) fn placeholder_version(self) -> Option<PlaceholderVersion> {
        // The callback owns this pointer. Copy both IDs while it is valid;
        // deferred hydration must never retain the borrowed Win32 buffer.
        unsafe { self.raw.VersionInfo.as_ref() }.map(PlaceholderVersion::from_raw)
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
    pub(super) raw: PCWSTR,
    pub(super) marker: PhantomData<&'a u16>,
}

impl SearchExpression<'_> {
    pub(crate) fn to_os_string(self) -> Option<OsString> {
        wide_ptr_to_os_string(self.raw)
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use crate::windows::PlaceholderVersion;

    #[test]
    fn get_file_data_version_is_copied_from_callback_memory() {
        let mut raw = PRJ_CALLBACK_DATA::default();
        let expected = PlaceholderVersion::new([0x13; 128], [0x29; 128]);
        let version = expected.to_raw();
        raw.VersionInfo = &version as *const _ as _;
        let value = CallbackData { raw: &raw }.placeholder_version();
        assert_eq!(value, Some(expected));
        raw.VersionInfo = std::ptr::null_mut();
        assert_eq!(CallbackData { raw: &raw }.placeholder_version(), None);
    }
}

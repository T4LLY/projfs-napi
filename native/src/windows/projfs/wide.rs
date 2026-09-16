use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

use windows_sys::core::PCWSTR;

use super::super::error::{ProjectedFsError, Result};

pub(super) fn wide_ptr_to_os_string(value: PCWSTR) -> Option<OsString> {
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

pub(super) struct WideInput {
    pub(super) units: Vec<u16>,
}

impl WideInput {
    pub(super) fn from_path(path: &Path, field: &'static str) -> Result<Self> {
        let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
        Self::from_units(units, field)
    }

    pub(super) fn from_os_str(value: &OsStr, field: &'static str) -> Result<Self> {
        Self::from_units(value.encode_wide().collect(), field)
    }

    fn from_units(mut units: Vec<u16>, field: &'static str) -> Result<Self> {
        if units.contains(&0) {
            return Err(ProjectedFsError::InteriorNul { field });
        }
        units.push(0);
        Ok(Self { units })
    }

    pub(super) fn as_ptr(&self) -> *const u16 {
        self.units.as_ptr()
    }

    pub(super) fn serialized_size_bytes(&self) -> usize {
        self.units.len() * std::mem::size_of::<u16>()
    }
}

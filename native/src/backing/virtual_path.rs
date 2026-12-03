use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStrExt,
    path::{Component, Path},
};

pub(super) fn parse_virtual_path(path: &OsStr, allow_root: bool) -> Result<Vec<OsString>, String> {
    if path.is_empty() {
        return if allow_root {
            Ok(Vec::new())
        } else {
            Err("the virtualization root is not an entry".to_string())
        };
    }

    // Path::components normalizes interior dot components. Validate the raw
    // UTF-16 input first, without lossy conversion of Windows file names.
    let units: Vec<u16> = path.encode_wide().collect();
    if units.contains(&0) {
        return Err("projected paths must not contain NUL characters".to_string());
    }
    for component in units.split(|unit| *unit == u16::from(b'\\') || *unit == u16::from(b'/')) {
        if component == [u16::from(b'.')] {
            return Err("current-directory components are not allowed".to_string());
        }
        if component == [u16::from(b'.'), u16::from(b'.')] {
            return Err("parent traversal is not allowed".to_string());
        }
    }

    let mut components = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(name) => components.push(name.to_os_string()),
            Component::CurDir => {
                return Err("current-directory components are not allowed".to_string())
            }
            Component::ParentDir => return Err("parent traversal is not allowed".to_string()),
            Component::RootDir | Component::Prefix(_) => {
                return Err(
                    "projected paths must be relative to the virtualization root".to_string(),
                )
            }
        }
    }

    if components.is_empty() && !allow_root {
        return Err("the virtualization root is not an entry".to_string());
    }
    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_paths_reject_nul_and_dot_components_before_normalization() {
        let invalid_paths = ["bad\0name", "parent\\.\\child", "parent/./child"];
        for invalid in invalid_paths {
            assert!(parse_virtual_path(OsStr::new(invalid), false).is_err());
            assert!(parse_virtual_path(OsStr::new(invalid), true).is_err());
        }
        assert!(parse_virtual_path(OsStr::new("parent/../child"), false).is_err());
        assert!(parse_virtual_path(OsStr::new(""), true).unwrap().is_empty());
        assert!(parse_virtual_path(OsStr::new(""), false).is_err());
        assert_eq!(
            parse_virtual_path(OsStr::new("parent/child"), false).unwrap(),
            vec![OsString::from("parent"), OsString::from("child")]
        );
    }
}

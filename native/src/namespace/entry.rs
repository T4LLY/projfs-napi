use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::OsStrExt,
};

use crate::windows::FileBasicInfo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EntryKind {
    File,
    Directory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EntryMetadata {
    kind: EntryKind,
    file_size: u64,
    creation_time: i64,
    last_access_time: i64,
    last_write_time: i64,
    change_time: i64,
    file_attributes: u32,
}

impl EntryMetadata {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kind: EntryKind,
        file_size: u64,
        creation_time: i64,
        last_access_time: i64,
        last_write_time: i64,
        change_time: i64,
        file_attributes: u32,
    ) -> Result<Self, NamespaceEntryError> {
        if kind == EntryKind::Directory && file_size != 0 {
            return Err(NamespaceEntryError::DirectoryHasNonZeroSize);
        }
        if file_size > i64::MAX as u64 {
            return Err(NamespaceEntryError::FileSizeOutOfRange);
        }

        Ok(Self {
            kind,
            file_size,
            creation_time,
            last_access_time,
            last_write_time,
            change_time,
            file_attributes,
        })
    }

    pub(crate) const fn kind(self) -> EntryKind {
        self.kind
    }

    pub(crate) const fn file_size(self) -> u64 {
        self.file_size
    }

    pub(crate) fn to_file_basic_info(self) -> FileBasicInfo {
        FileBasicInfo::new(
            self.kind == EntryKind::Directory,
            self.file_size as i64,
            self.creation_time,
            self.last_access_time,
            self.last_write_time,
            self.change_time,
            self.file_attributes,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum EntryExtendedInfo {
    Symlink { target: OsString },
}

impl EntryExtendedInfo {
    pub(crate) fn symlink(target: impl Into<OsString>) -> Result<Self, NamespaceEntryError> {
        let target = target.into();
        validate_symlink_target(&target)?;
        Ok(Self::Symlink { target })
    }

    pub(crate) fn symlink_target(&self) -> &OsStr {
        match self {
            Self::Symlink { target } => target,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NamespaceEntry {
    name: OsString,
    metadata: EntryMetadata,
    extended_info: Option<EntryExtendedInfo>,
}

impl NamespaceEntry {
    pub(crate) fn new(
        name: impl Into<OsString>,
        metadata: EntryMetadata,
    ) -> Result<Self, NamespaceEntryError> {
        Self::with_extended_info(name, metadata, None)
    }

    pub(crate) fn symlink(
        name: impl Into<OsString>,
        metadata: EntryMetadata,
        target: impl Into<OsString>,
    ) -> Result<Self, NamespaceEntryError> {
        Self::with_extended_info(name, metadata, Some(EntryExtendedInfo::symlink(target)?))
    }

    fn with_extended_info(
        name: impl Into<OsString>,
        metadata: EntryMetadata,
        extended_info: Option<EntryExtendedInfo>,
    ) -> Result<Self, NamespaceEntryError> {
        let name = name.into();
        validate_entry_name(&name)?;
        Ok(Self {
            name,
            metadata,
            extended_info,
        })
    }

    pub(crate) fn name(&self) -> &OsStr {
        &self.name
    }

    pub(crate) const fn metadata(&self) -> EntryMetadata {
        self.metadata
    }

    pub(crate) fn extended_info(&self) -> Option<&EntryExtendedInfo> {
        self.extended_info.as_ref()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NamespaceEntryError {
    EmptyName,
    RelativeName,
    PathSeparator,
    InteriorNul,
    SymlinkTargetInteriorNul,
    DirectoryHasNonZeroSize,
    FileSizeOutOfRange,
}

fn validate_entry_name(name: &OsStr) -> Result<(), NamespaceEntryError> {
    if name.is_empty() {
        return Err(NamespaceEntryError::EmptyName);
    }
    if name == OsStr::new(".") || name == OsStr::new("..") {
        return Err(NamespaceEntryError::RelativeName);
    }

    // ProjFS directory enumeration accepts a child name, not a relative path.
    // Inspect Windows UTF-16 code units directly so unpaired surrogates are not
    // narrowed through UTF-8 merely to validate the provider-core value.
    for unit in name.encode_wide() {
        match unit {
            0 => return Err(NamespaceEntryError::InteriorNul),
            value if value == b'\\' as u16 || value == b'/' as u16 => {
                return Err(NamespaceEntryError::PathSeparator);
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_symlink_target(target: &OsStr) -> Result<(), NamespaceEntryError> {
    // Symlink targets may legitimately be relative or absolute paths and may
    // contain separators. The native boundary only requires that the target can
    // be represented as one NUL-terminated Windows string.
    if target.encode_wide().any(|unit| unit == 0) {
        return Err(NamespaceEntryError::SymlinkTargetInteriorNul);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(kind: EntryKind, file_size: u64) -> EntryMetadata {
        EntryMetadata::new(kind, file_size, 1, 2, 3, 4, 0x20).expect("metadata")
    }

    #[test]
    fn directory_size_must_be_zero() {
        assert_eq!(
            EntryMetadata::new(EntryKind::Directory, 1, 0, 0, 0, 0, 0),
            Err(NamespaceEntryError::DirectoryHasNonZeroSize)
        );
    }

    #[test]
    fn file_size_must_fit_projfs_signed_field() {
        assert_eq!(
            EntryMetadata::new(EntryKind::File, i64::MAX as u64 + 1, 0, 0, 0, 0, 0),
            Err(NamespaceEntryError::FileSizeOutOfRange)
        );
    }

    #[test]
    fn enumeration_entry_is_a_name_not_a_path() {
        assert_eq!(
            NamespaceEntry::new("nested\\file.txt", metadata(EntryKind::File, 10)),
            Err(NamespaceEntryError::PathSeparator)
        );
        assert_eq!(
            NamespaceEntry::new("..", metadata(EntryKind::Directory, 0)),
            Err(NamespaceEntryError::RelativeName)
        );
    }

    #[test]
    fn metadata_maps_without_losing_projfs_fields() {
        let metadata = EntryMetadata::new(EntryKind::File, 42, 1, 2, 3, 4, 0x21).expect("metadata");
        let raw = metadata.to_file_basic_info();
        assert!(!raw.is_directory());
        assert_eq!(raw.file_size(), 42);
        assert_eq!(raw.file_attributes(), 0x21);
    }

    #[test]
    fn symlink_is_extended_info_not_a_third_file_kind() {
        let entry = NamespaceEntry::symlink(
            "link",
            metadata(EntryKind::Directory, 0),
            "..\\target",
        )
        .expect("symlink");
        assert_eq!(entry.metadata().kind(), EntryKind::Directory);
        assert_eq!(
            entry.extended_info().map(EntryExtendedInfo::symlink_target),
            Some(OsStr::new("..\\target"))
        );
    }

    #[test]
    fn symlink_target_preserves_path_syntax_but_rejects_nul() {
        assert!(EntryExtendedInfo::symlink("C:\\target\\file").is_ok());
        assert_eq!(
            EntryExtendedInfo::symlink("bad\0target"),
            Err(NamespaceEntryError::SymlinkTargetInteriorNul)
        );
    }
}

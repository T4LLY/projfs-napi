use std::ffi::OsStr;

use crate::windows::{
    PlaceholderAuxiliaryData, PlaceholderVersion, ProjectedFsError, VirtualizationContextRef,
};

use super::entry::{EntryExtendedInfo, EntryMetadata};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlaceholderInfo {
    metadata: EntryMetadata,
    version: PlaceholderVersion,
    auxiliary_data: PlaceholderAuxiliaryData,
    extended_info: Option<EntryExtendedInfo>,
}

impl PlaceholderInfo {
    pub(crate) fn new(metadata: EntryMetadata, version: PlaceholderVersion) -> Self {
        Self {
            metadata,
            version,
            auxiliary_data: PlaceholderAuxiliaryData::default(),
            extended_info: None,
        }
    }

    pub(crate) fn symlink(
        metadata: EntryMetadata,
        version: PlaceholderVersion,
        target: impl Into<std::ffi::OsString>,
    ) -> Result<Self, super::entry::NamespaceEntryError> {
        Ok(Self {
            metadata,
            version,
            auxiliary_data: PlaceholderAuxiliaryData::default(),
            extended_info: Some(EntryExtendedInfo::symlink(target)?),
        })
    }

    pub(crate) fn with_auxiliary_data(mut self, auxiliary_data: PlaceholderAuxiliaryData) -> Self {
        self.auxiliary_data = auxiliary_data;
        self
    }

    pub(crate) fn write(
        &self,
        context: VirtualizationContextRef,
        destination_path: &OsStr,
    ) -> Result<(), ProjectedFsError> {
        context.write_placeholder_info(
            destination_path,
            self.metadata.to_file_basic_info(),
            &self.version,
            &self.auxiliary_data,
            self.extended_info
                .as_ref()
                .map(EntryExtendedInfo::symlink_target),
        )
    }

    pub(crate) const fn metadata(&self) -> EntryMetadata {
        self.metadata
    }

    pub(crate) fn version(&self) -> &PlaceholderVersion {
        &self.version
    }

    pub(crate) fn auxiliary_data(&self) -> &PlaceholderAuxiliaryData {
        &self.auxiliary_data
    }

    pub(crate) fn extended_info(&self) -> Option<&EntryExtendedInfo> {
        self.extended_info.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::namespace::entry::{EntryKind, NamespaceEntryError};

    fn metadata() -> EntryMetadata {
        EntryMetadata::new(EntryKind::File, 42, 1, 2, 3, 4, 0x20).expect("metadata")
    }

    fn version() -> PlaceholderVersion {
        PlaceholderVersion::new([0x11; 128], [0x22; 128])
    }

    #[test]
    fn regular_placeholder_has_no_extended_info() {
        let placeholder = PlaceholderInfo::new(metadata(), version());
        assert_eq!(placeholder.metadata().file_size(), 42);
        assert!(placeholder.extended_info().is_none());
        assert_eq!(placeholder.version(), &version());
    }

    #[test]
    fn symlink_placeholder_uses_same_basic_metadata_and_version() {
        let placeholder = PlaceholderInfo::symlink(metadata(), version(), "..\\target")
            .expect("symlink placeholder");
        assert_eq!(placeholder.metadata(), metadata());
        assert_eq!(placeholder.version(), &version());
        assert_eq!(
            placeholder
                .extended_info()
                .map(EntryExtendedInfo::symlink_target),
            Some(OsStr::new("..\\target"))
        );
    }

    #[test]
    fn invalid_symlink_target_is_rejected_before_windows_call() {
        assert_eq!(
            PlaceholderInfo::symlink(metadata(), version(), "bad\0target"),
            Err(NamespaceEntryError::SymlinkTargetInteriorNul)
        );
    }
}

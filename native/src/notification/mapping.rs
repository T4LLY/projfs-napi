use std::path::{Component, Path, PathBuf};

use crate::windows::{NativeNotificationKind, NativeNotificationMapping, NativeNotificationMask};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct NotificationSet(u32);

impl NotificationSet {
    pub(crate) const fn empty() -> Self {
        Self(0)
    }

    pub(crate) const fn with(mut self, kind: NotificationKind) -> Self {
        self.0 |= kind.bit();
        self
    }

    pub(crate) const fn contains(self, kind: NotificationKind) -> bool {
        self.0 & kind.bit() != 0
    }

    pub(crate) fn to_native(self) -> NativeNotificationMask {
        let mut native = NativeNotificationMask::none();
        for kind in NotificationKind::ALL {
            if self.contains(kind) {
                native = native.with(kind.to_native());
            }
        }
        native
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationKind {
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

impl NotificationKind {
    pub(crate) const ALL: [Self; 12] = [
        Self::FileOpened,
        Self::NewFileCreated,
        Self::FileOverwritten,
        Self::PreDelete,
        Self::PreRename,
        Self::PreSetHardlink,
        Self::FileRenamed,
        Self::HardlinkCreated,
        Self::FileHandleClosedNoModification,
        Self::FileHandleClosedFileModified,
        Self::FileHandleClosedFileDeleted,
        Self::FilePreConvertToFull,
    ];

    const fn bit(self) -> u32 {
        match self {
            Self::FileOpened => 1 << 0,
            Self::NewFileCreated => 1 << 1,
            Self::FileOverwritten => 1 << 2,
            Self::PreDelete => 1 << 3,
            Self::PreRename => 1 << 4,
            Self::PreSetHardlink => 1 << 5,
            Self::FileRenamed => 1 << 6,
            Self::HardlinkCreated => 1 << 7,
            Self::FileHandleClosedNoModification => 1 << 8,
            Self::FileHandleClosedFileModified => 1 << 9,
            Self::FileHandleClosedFileDeleted => 1 << 10,
            Self::FilePreConvertToFull => 1 << 11,
        }
    }

    pub(crate) const fn to_native(self) -> NativeNotificationKind {
        match self {
            Self::FileOpened => NativeNotificationKind::FileOpened,
            Self::NewFileCreated => NativeNotificationKind::NewFileCreated,
            Self::FileOverwritten => NativeNotificationKind::FileOverwritten,
            Self::PreDelete => NativeNotificationKind::PreDelete,
            Self::PreRename => NativeNotificationKind::PreRename,
            Self::PreSetHardlink => NativeNotificationKind::PreSetHardlink,
            Self::FileRenamed => NativeNotificationKind::FileRenamed,
            Self::HardlinkCreated => NativeNotificationKind::HardlinkCreated,
            Self::FileHandleClosedNoModification => {
                NativeNotificationKind::FileHandleClosedNoModification
            }
            Self::FileHandleClosedFileModified => {
                NativeNotificationKind::FileHandleClosedFileModified
            }
            Self::FileHandleClosedFileDeleted => {
                NativeNotificationKind::FileHandleClosedFileDeleted
            }
            Self::FilePreConvertToFull => NativeNotificationKind::FilePreConvertToFull,
        }
    }

    pub(crate) const fn supports_mask_update(self) -> bool {
        matches!(
            self,
            Self::FileOpened | Self::NewFileCreated | Self::FileOverwritten | Self::FileRenamed
        )
    }

    pub(crate) const fn from_native(value: NativeNotificationKind) -> Self {
        match value {
            NativeNotificationKind::FileOpened => Self::FileOpened,
            NativeNotificationKind::NewFileCreated => Self::NewFileCreated,
            NativeNotificationKind::FileOverwritten => Self::FileOverwritten,
            NativeNotificationKind::PreDelete => Self::PreDelete,
            NativeNotificationKind::PreRename => Self::PreRename,
            NativeNotificationKind::PreSetHardlink => Self::PreSetHardlink,
            NativeNotificationKind::FileRenamed => Self::FileRenamed,
            NativeNotificationKind::HardlinkCreated => Self::HardlinkCreated,
            NativeNotificationKind::FileHandleClosedNoModification => {
                Self::FileHandleClosedNoModification
            }
            NativeNotificationKind::FileHandleClosedFileModified => {
                Self::FileHandleClosedFileModified
            }
            NativeNotificationKind::FileHandleClosedFileDeleted => {
                Self::FileHandleClosedFileDeleted
            }
            NativeNotificationKind::FilePreConvertToFull => Self::FilePreConvertToFull,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationSelection {
    Events(NotificationSet),
    Suppress,
}

impl NotificationSelection {
    fn to_native(self) -> NativeNotificationMask {
        match self {
            Self::Events(events) => events.to_native(),
            Self::Suppress => NativeNotificationMask::suppress(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationMaskUpdate {
    UseExisting,
    Events(NotificationSet),
    Suppress,
}

impl NotificationMaskUpdate {
    pub(crate) fn to_native(self) -> NativeNotificationMask {
        match self {
            Self::UseExisting => NativeNotificationMask::use_existing(),
            Self::Events(events) => events.to_native(),
            Self::Suppress => NativeNotificationMask::suppress(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct NotificationMapping {
    root: PathBuf,
    selection: NotificationSelection,
}

impl NotificationMapping {
    pub(crate) fn new(
        root: impl Into<PathBuf>,
        selection: NotificationSelection,
    ) -> Result<Self, NotificationMappingError> {
        let root = root.into();
        validate_relative_root(&root)?;
        Ok(Self { root, selection })
    }

    fn depth(&self) -> usize {
        self.root.components().count()
    }

    fn to_native(&self) -> NativeNotificationMapping {
        NativeNotificationMapping::new(
            self.root.as_os_str().to_os_string(),
            self.selection.to_native(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NotificationMappingError {
    AbsoluteRoot,
    ParentTraversal,
}

pub(crate) fn prepare_mappings(
    mappings: &[NotificationMapping],
) -> Vec<NativeNotificationMapping> {
    let mut mappings = mappings.to_vec();
    // IMPORTANT: Microsoft Learn is internally inconsistent about overlapping
    // PRJ_NOTIFICATION_MAPPING order. The PRJ_NOTIFICATION_MAPPING prose says
    // mappings must be supplied in descending depth, but the official File
    // System Operation Notifications sample on the same documentation set uses
    // root -> child -> grandchild order. Windows integration testing also shows
    // PrjStartVirtualizing rejecting the deepest-first form with E_INVALIDARG.
    // Keep shallow-to-deep ordering to match the accepted runtime behavior and
    // the official sample; do not change this back from the prose alone unless
    // Microsoft resolves the discrepancy or runtime behavior changes. Stable
    // sorting preserves caller order for unrelated roots at the same depth.
    // https://learn.microsoft.com/windows/win32/projfs/file-system-operation-notifications
    mappings.sort_by_key(NotificationMapping::depth);
    mappings
        .iter()
        .map(NotificationMapping::to_native)
        .collect()
}

fn validate_relative_root(root: &Path) -> Result<(), NotificationMappingError> {
    if root.is_absolute() {
        return Err(NotificationMappingError::AbsoluteRoot);
    }

    for component in root.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                return Err(NotificationMappingError::AbsoluteRoot);
            }
            Component::ParentDir => return Err(NotificationMappingError::ParentTraversal),
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    #[test]
    fn notification_set_tracks_each_supported_event_independently() {
        let events = NotificationSet::empty()
            .with(NotificationKind::PreDelete)
            .with(NotificationKind::FileRenamed);
        assert!(events.contains(NotificationKind::PreDelete));
        assert!(events.contains(NotificationKind::FileRenamed));
        assert!(!events.contains(NotificationKind::FileOpened));
    }

    #[test]
    fn shallower_notification_roots_are_prepared_first() {
        let shallow = NotificationMapping::new(
            PathBuf::from("foo"),
            NotificationSelection::Events(NotificationSet::empty()),
        )
        .expect("shallow mapping");
        let deep = NotificationMapping::new(
            PathBuf::from("foo").join("bar"),
            NotificationSelection::Suppress,
        )
        .expect("deep mapping");

        let prepared = prepare_mappings(&[deep, shallow]);
        let expected_deep = Path::new("foo").join("bar");
        assert_eq!(prepared[0].root(), OsStr::new("foo"));
        assert_eq!(prepared[1].root(), expected_deep.as_os_str());
    }

    #[test]
    fn mappings_at_the_same_depth_keep_caller_order() {
        let first = NotificationMapping::new(
            "first",
            NotificationSelection::Events(NotificationSet::empty()),
        )
        .expect("first mapping");
        let second = NotificationMapping::new(
            "second",
            NotificationSelection::Suppress,
        )
        .expect("second mapping");

        let prepared = prepare_mappings(&[first, second]);
        assert_eq!(prepared[0].root(), OsStr::new("first"));
        assert_eq!(prepared[1].root(), OsStr::new("second"));
    }

    #[test]
    fn empty_mapping_root_is_preserved_for_virtualization_root_notifications() {
        let root = NotificationMapping::new(
            PathBuf::new(),
            NotificationSelection::Events(NotificationSet::empty()),
        )
        .expect("root mapping");

        let prepared = prepare_mappings(&[root]);
        assert_eq!(prepared[0].root(), OsStr::new(""));
    }

    #[test]
    fn only_sdk_mask_bearing_notifications_support_mask_updates() {
        for kind in NotificationKind::ALL {
            let expected = matches!(
                kind,
                NotificationKind::FileOpened
                    | NotificationKind::NewFileCreated
                    | NotificationKind::FileOverwritten
                    | NotificationKind::FileRenamed
            );
            assert_eq!(kind.supports_mask_update(), expected, "{kind:?}");
        }
    }

    #[test]
    fn mapping_root_cannot_escape_the_virtualization_root() {
        assert_eq!(
            NotificationMapping::new(
                PathBuf::from("..").join("outside"),
                NotificationSelection::Suppress,
            ),
            Err(NotificationMappingError::ParentTraversal)
        );
    }
}

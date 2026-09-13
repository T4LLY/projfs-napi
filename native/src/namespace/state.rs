use std::{ffi::OsStr, path::Path};

use crate::windows::{
    CachedItemMutationResult, FileState, ProjectedFsError, UpdateFailureCauses, UpdateFlags,
    VirtualizationContextRef, get_on_disk_file_state,
};

use super::PlaceholderInfo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OnDiskState {
    placeholder: bool,
    hydrated_placeholder: bool,
    dirty_placeholder: bool,
    full: bool,
    tombstone: bool,
}

impl OnDiskState {
    fn from_native(state: FileState) -> Self {
        Self {
            placeholder: state.is_placeholder(),
            hydrated_placeholder: state.is_hydrated_placeholder(),
            dirty_placeholder: state.is_dirty_placeholder(),
            full: state.is_full(),
            tombstone: state.is_tombstone(),
        }
    }

    pub(crate) const fn is_placeholder(self) -> bool {
        self.placeholder
    }

    pub(crate) const fn is_hydrated_placeholder(self) -> bool {
        self.hydrated_placeholder
    }

    pub(crate) const fn is_dirty_placeholder(self) -> bool {
        self.dirty_placeholder
    }

    pub(crate) const fn is_full(self) -> bool {
        self.full
    }

    pub(crate) const fn is_tombstone(self) -> bool {
        self.tombstone
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct UpdatePolicy {
    allow_dirty_metadata: bool,
    allow_dirty_data: bool,
    allow_tombstone: bool,
    allow_read_only: bool,
}

impl UpdatePolicy {
    pub(crate) const fn new() -> Self {
        Self {
            allow_dirty_metadata: false,
            allow_dirty_data: false,
            allow_tombstone: false,
            allow_read_only: false,
        }
    }

    pub(crate) const fn with_dirty_metadata(mut self, allow: bool) -> Self {
        self.allow_dirty_metadata = allow;
        self
    }

    pub(crate) const fn with_dirty_data(mut self, allow: bool) -> Self {
        self.allow_dirty_data = allow;
        self
    }

    pub(crate) const fn with_tombstone(mut self, allow: bool) -> Self {
        self.allow_tombstone = allow;
        self
    }

    pub(crate) const fn with_read_only(mut self, allow: bool) -> Self {
        self.allow_read_only = allow;
        self
    }

    fn to_native(self) -> UpdateFlags {
        UpdateFlags::new(
            self.allow_dirty_metadata,
            self.allow_dirty_data,
            self.allow_tombstone,
            self.allow_read_only,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MutationBlockers {
    dirty_metadata: bool,
    dirty_data: bool,
    tombstone: bool,
    read_only: bool,
}

impl MutationBlockers {
    fn from_native(causes: UpdateFailureCauses) -> Self {
        Self {
            dirty_metadata: causes.dirty_metadata(),
            dirty_data: causes.dirty_data(),
            tombstone: causes.tombstone(),
            read_only: causes.read_only(),
        }
    }

    pub(crate) const fn dirty_metadata(self) -> bool {
        self.dirty_metadata
    }

    pub(crate) const fn dirty_data(self) -> bool {
        self.dirty_data
    }

    pub(crate) const fn tombstone(self) -> bool {
        self.tombstone
    }

    pub(crate) const fn read_only(self) -> bool {
        self.read_only
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StateMutationResult {
    Applied,
    Blocked(MutationBlockers),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum StateError {
    ExtendedInfoCannotBeUpdated,
    Native(ProjectedFsError),
}

impl From<ProjectedFsError> for StateError {
    fn from(value: ProjectedFsError) -> Self {
        Self::Native(value)
    }
}

pub(crate) fn inspect_on_disk(path: &Path) -> Result<OnDiskState, StateError> {
    Ok(OnDiskState::from_native(get_on_disk_file_state(path)?))
}

pub(crate) fn update_cached_item(
    context: VirtualizationContextRef,
    destination_path: &OsStr,
    placeholder: &PlaceholderInfo,
    policy: UpdatePolicy,
) -> Result<StateMutationResult, StateError> {
    validate_updatable_placeholder(placeholder)?;

    let result = context.update_file_if_needed(
        destination_path,
        placeholder.metadata().to_file_basic_info(),
        placeholder.version(),
        placeholder.auxiliary_data(),
        policy.to_native(),
    )?;
    Ok(map_mutation_result(result))
}

pub(crate) fn delete_cached_item(
    context: VirtualizationContextRef,
    destination_path: &OsStr,
    policy: UpdatePolicy,
) -> Result<StateMutationResult, StateError> {
    Ok(map_mutation_result(
        context.delete_file(destination_path, policy.to_native())?,
    ))
}

fn validate_updatable_placeholder(placeholder: &PlaceholderInfo) -> Result<(), StateError> {
    if placeholder.extended_info().is_some() {
        // The pinned ProjectedFSLib exposes extended information only on
        // placeholder creation/enumeration. PrjUpdateFileIfNeeded has no
        // extended-info parameter, so silently dropping a symlink target would
        // make the generic package claim an update it cannot actually perform.
        return Err(StateError::ExtendedInfoCannotBeUpdated);
    }
    Ok(())
}

fn map_mutation_result(result: CachedItemMutationResult) -> StateMutationResult {
    match result {
        CachedItemMutationResult::Applied => StateMutationResult::Applied,
        CachedItemMutationResult::Blocked(causes) => {
            StateMutationResult::Blocked(MutationBlockers::from_native(causes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        namespace::{EntryKind, EntryMetadata},
        windows::PlaceholderVersion,
    };

    fn metadata() -> EntryMetadata {
        EntryMetadata::new(EntryKind::File, 42, 1, 2, 3, 4, 0x20).expect("metadata")
    }

    fn version() -> PlaceholderVersion {
        PlaceholderVersion::new([0x11; 128], [0x22; 128])
    }

    #[test]
    fn mutation_policy_is_non_destructive_by_default() {
        assert_eq!(UpdatePolicy::new(), UpdatePolicy::default());
        assert_eq!(UpdatePolicy::new().to_native(), UpdateFlags::default());
    }

    #[test]
    fn mutation_policy_allows_each_destructive_case_independently() {
        let policy = UpdatePolicy::new()
            .with_dirty_metadata(true)
            .with_dirty_data(true)
            .with_tombstone(true)
            .with_read_only(true);
        assert_eq!(
            policy.to_native(),
            UpdateFlags::new(true, true, true, true)
        );
    }

    #[test]
    fn symlink_extended_info_is_not_silently_dropped_on_update() {
        let placeholder =
            PlaceholderInfo::symlink(metadata(), version(), "..\\target").expect("symlink");
        assert_eq!(
            validate_updatable_placeholder(&placeholder),
            Err(StateError::ExtendedInfoCannotBeUpdated)
        );
    }
}

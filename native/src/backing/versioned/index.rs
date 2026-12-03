use std::{
    cmp::Ordering,
    collections::HashSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::Arc,
};

use im::HashMap;

use crate::windows::compare_file_names;

use super::{parse_virtual_path, VersionedEntry, VersionedFileSnapshot};
use crate::{
    backing::{BackingError, BackingErrorKind},
    namespace::EntryKind,
    windows::PlaceholderVersion,
};

pub(super) fn resolve_path(
    children: &HashMap<PathBuf, Arc<Vec<Arc<VersionedEntry>>>>,
    path: &OsStr,
) -> Result<Option<Arc<VersionedEntry>>, String> {
    let components = parse_virtual_path(path, false)
        .map_err(|detail| format!("invalid versioned projected path {:?}: {detail}", path))?;
    resolve_components(children, &components)
}

pub(super) fn resolve_components(
    children: &HashMap<PathBuf, Arc<Vec<Arc<VersionedEntry>>>>,
    components: &[OsString],
) -> Result<Option<Arc<VersionedEntry>>, String> {
    let mut parent = PathBuf::new();
    let mut found = None;
    for component in components {
        let Some(items) = children.get(&parent) else {
            return Ok(None);
        };
        let mut comparison_error = None;
        let result = items.binary_search_by(|entry| {
            compare_file_names(entry.name.as_os_str(), component.as_os_str()).unwrap_or_else(
                |error| {
                    comparison_error.get_or_insert(error);
                    Ordering::Equal
                },
            )
        });
        if let Some(error) = comparison_error {
            return Err(format!(
                "failed to compare projected path component: {error}"
            ));
        }
        let Ok(index) = result else { return Ok(None) };
        let entry = items[index].clone();
        parent = entry.path.clone();
        found = Some(entry);
    }
    Ok(found)
}

pub(super) fn normalize_declared_path(path: &Path) -> Result<PathBuf, String> {
    let components = parse_virtual_path(path.as_os_str(), false)
        .map_err(|detail| format!("invalid versioned delta path {}: {detail}", path.display()))?;
    Ok(components.iter().collect())
}

pub(super) fn parent_path(path: &Path) -> PathBuf {
    path.parent().map(Path::to_path_buf).unwrap_or_default()
}

pub(super) fn path_depth(path: &Path) -> usize {
    path.components().count()
}

pub(super) fn update_parent_children_batch(
    children: &mut HashMap<PathBuf, Arc<Vec<Arc<VersionedEntry>>>>,
    parent: &Path,
    changes: Vec<(PathBuf, Option<Arc<VersionedEntry>>)>,
) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }

    let mut changed_paths = HashSet::with_capacity(changes.len());
    let mut replacements = Vec::new();
    for (path, replacement) in changes {
        changed_paths.insert(path);
        if let Some(entry) = replacement {
            replacements.push(entry);
        }
    }

    let mut next = children
        .get(parent)
        .map(|items| items.as_ref().clone())
        .unwrap_or_default();
    next.retain(|entry| !changed_paths.contains(&entry.path));
    if !replacements.is_empty() {
        next.extend(replacements);
        sort_children(&mut next)?;
    }

    if next.is_empty() {
        children.remove(parent);
    } else {
        children.insert(parent.to_path_buf(), Arc::new(next));
    }
    Ok(())
}

pub(super) fn sort_children(entries: &mut [Arc<VersionedEntry>]) -> Result<(), String> {
    let mut comparison_error = None;
    entries.sort_by(|left, right| {
        compare_file_names(left.name.as_os_str(), right.name.as_os_str()).unwrap_or_else(|error| {
            comparison_error.get_or_insert(error);
            Ordering::Equal
        })
    });
    if let Some(error) = comparison_error {
        return Err(format!("failed to compare projected file names: {error}"));
    }
    for pair in entries.windows(2) {
        if compare_file_names(pair[0].name.as_os_str(), pair[1].name.as_os_str())
            .map_err(|error| format!("failed to compare projected file names: {error}"))?
            == Ordering::Equal
        {
            return Err(format!(
                "duplicate projected sibling name: {:?}",
                pair[1].name
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_unique_paths(paths: &mut [PathBuf]) -> Result<(), String> {
    let mut comparison_error = None;
    paths.sort_by(|left, right| compare_paths(left, right, &mut comparison_error));
    if let Some(error) = comparison_error {
        return Err(format!("failed to compare versioned delta paths: {error}"));
    }
    for pair in paths.windows(2) {
        if compare_paths(&pair[0], &pair[1], &mut None) == Ordering::Equal {
            return Err(format!(
                "duplicate versioned file delta path: {}",
                pair[1].display()
            ));
        }
    }
    Ok(())
}

fn compare_paths(left: &Path, right: &Path, error: &mut Option<String>) -> Ordering {
    let mut left_components = left.iter();
    let mut right_components = right.iter();
    loop {
        match (left_components.next(), right_components.next()) {
            (Some(left), Some(right)) => match compare_file_names(left, right) {
                Ok(Ordering::Equal) => continue,
                Ok(ordering) => return ordering,
                Err(cause) => {
                    error.get_or_insert_with(|| cause.to_string());
                    return Ordering::Equal;
                }
            },
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
}

pub(super) fn resolve_hydration_entry(
    snapshot: &VersionedFileSnapshot,
    path: &OsStr,
    version: Option<&PlaceholderVersion>,
) -> Result<Option<Arc<VersionedEntry>>, BackingError> {
    let by_path = snapshot.resolve_request(path)?;
    let Some(version) = version else {
        return Ok(by_path);
    };
    if by_path
        .as_ref()
        .is_some_and(|entry| entry.placeholder.version().same_content(version))
    {
        return Ok(by_path);
    }

    // ProjFS may report the old name after a rename. If it was reused,
    // the immutable ContentID identifies the correct current source.
    // Only mismatches take this O(entries) fallback.
    let mut matching = snapshot.entries.values().filter(|entry| {
        entry.placeholder.metadata().kind() == EntryKind::File
            && entry.placeholder.extended_info().is_none()
            && entry.placeholder.version().same_content(version)
    });
    let candidate = matching.next().cloned();
    if let Some(entry) = &candidate {
        // Refuse conflicting physical sources for the same claimed identity.
        if matching.any(|other| {
            other.source_path != entry.source_path
                || other.placeholder.metadata().file_size()
                    != entry.placeholder.metadata().file_size()
        }) {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                "ambiguous projected ContentID for hydration",
            ));
        }
    }
    Ok(candidate)
}

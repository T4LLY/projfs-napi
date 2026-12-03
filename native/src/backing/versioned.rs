use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use im::HashMap;

mod delta;
mod index;
use index::{
    parent_path, path_depth, resolve_components, resolve_hydration_entry, resolve_path,
    sort_children,
};

use crate::{
    namespace::{EntryKind, NamespaceEntry, PlaceholderInfo},
    windows::PlaceholderVersion,
};

use super::{
    file::{io, parse_virtual_path, source_validation, NativeFileEntry},
    BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingSource,
    DirectoryEnumerationRequest, FileData, FileReadRequest, PlaceholderRequest,
};

#[derive(Clone, Debug)]
pub(crate) struct NativeVersionedFileChange {
    path: PathBuf,
    entry: Option<NativeFileEntry>,
}

impl NativeVersionedFileChange {
    pub(crate) fn new(path: impl Into<PathBuf>, entry: Option<NativeFileEntry>) -> Self {
        Self {
            path: path.into(),
            entry,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct NativeVersionedFileDelta {
    pub(crate) base_generation: String,
    pub(crate) generation: String,
    pub(crate) changes: Vec<NativeVersionedFileChange>,
}

pub(crate) struct NativeVersionedFileBacking {
    snapshot: RwLock<Arc<VersionedFileSnapshot>>,
}

impl NativeVersionedFileBacking {
    pub(crate) fn build(
        generation: String,
        entries: impl IntoIterator<Item = NativeFileEntry>,
    ) -> Result<Self, String> {
        let _snapshot_build = crate::perf_trace::perf_span!("versioned-snapshot-build").entered();
        let snapshot = VersionedFileSnapshot::build(generation, entries)?;
        Ok(Self {
            snapshot: RwLock::new(Arc::new(snapshot)),
        })
    }

    pub(crate) fn generation(&self) -> String {
        read_lock(&self.snapshot).generation.to_string()
    }

    pub(crate) fn apply_delta(&self, delta: NativeVersionedFileDelta) -> Result<(), String> {
        let current = read_lock(&self.snapshot).clone();
        let next = Arc::new(current.apply_delta(delta)?);
        self.publish_delta(&current, next)
    }

    fn publish_delta(
        &self,
        current: &Arc<VersionedFileSnapshot>,
        next: Arc<VersionedFileSnapshot>,
    ) -> Result<(), String> {
        let mut slot = write_lock(&self.snapshot);
        if !Arc::ptr_eq(&slot, current) {
            return Err("versioned file backing changed while applying delta".to_owned());
        }
        *slot = next;
        Ok(())
    }

    fn current(&self) -> Arc<VersionedFileSnapshot> {
        read_lock(&self.snapshot).clone()
    }
}

impl BackingSource for NativeVersionedFileBacking {
    fn pin_hydration(&self) -> Option<Arc<dyn BackingSource>> {
        self.pin_hydration_for_version(None)
    }

    fn pin_hydration_for_version(
        &self,
        version: Option<PlaceholderVersion>,
    ) -> Option<Arc<dyn BackingSource>> {
        Some(Arc::new(PinnedVersionedFileBacking {
            snapshot: self.current(),
            requested_version: version,
        }))
    }

    fn max_file_read_length(&self) -> u32 {
        io::max_file_read_length()
    }

    fn get_placeholder(
        &self,
        request: PlaceholderRequest,
        _completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        self.current().dispatch_placeholder(request)
    }

    fn enumerate_directory(
        &self,
        request: DirectoryEnumerationRequest,
        _completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        self.current().dispatch_directory(request)
    }

    fn read_file(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        self.current().dispatch_read(request, completion)
    }
}

/// Keeps generation mappings alive, not the caller-owned physical source files.
struct PinnedVersionedFileBacking {
    snapshot: Arc<VersionedFileSnapshot>,
    requested_version: Option<PlaceholderVersion>,
}

impl BackingSource for PinnedVersionedFileBacking {
    fn max_file_read_length(&self) -> u32 {
        io::max_file_read_length()
    }

    fn get_placeholder(
        &self,
        request: PlaceholderRequest,
        _completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        self.snapshot
            .dispatch_placeholder_for_version(request, self.requested_version.as_ref())
    }

    fn enumerate_directory(
        &self,
        request: DirectoryEnumerationRequest,
        _completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        self.snapshot.dispatch_directory(request)
    }

    fn read_file(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        self.snapshot.dispatch_read_for_version(
            request,
            completion,
            self.requested_version.as_ref(),
        )
    }
}

impl VersionedFileSnapshot {
    fn dispatch_placeholder(
        &self,
        request: PlaceholderRequest,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        self.dispatch_placeholder_for_version(request, None)
    }

    fn dispatch_placeholder_for_version(
        &self,
        request: PlaceholderRequest,
        version: Option<&PlaceholderVersion>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        match resolve_hydration_entry(self, request.path(), version) {
            Ok(entry) => BackingDispatch::complete(entry.map(|entry| entry.placeholder.clone())),
            Err(error) => BackingDispatch::fail(error),
        }
    }

    fn dispatch_directory(
        &self,
        request: DirectoryEnumerationRequest,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        BackingDispatch::Complete(self.namespace_children(request.path()))
    }

    fn dispatch_read(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        self.dispatch_read_for_version(request, completion, None)
    }

    fn dispatch_read_for_version(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
        version: Option<&PlaceholderVersion>,
    ) -> BackingDispatch<FileData> {
        let entry = match resolve_hydration_entry(self, request.path(), version) {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                return BackingDispatch::fail(BackingError::new(
                    BackingErrorKind::NotFound,
                    format!("projected file not found: {:?}", request.path()),
                ));
            }
            Err(error) => return BackingDispatch::fail(error),
        };

        io::dispatch_read(
            entry.source_path.clone(),
            entry.placeholder.metadata().file_size(),
            request,
            completion,
        )
    }
}

#[derive(Clone)]
struct VersionedEntry {
    path: PathBuf,
    name: OsString,
    placeholder: PlaceholderInfo,
    source_path: Option<PathBuf>,
}

#[derive(Clone)]
struct VersionedFileSnapshot {
    generation: Arc<str>,
    entries: HashMap<PathBuf, Arc<VersionedEntry>>,
    children: HashMap<PathBuf, Arc<Vec<Arc<VersionedEntry>>>>,
}

impl VersionedFileSnapshot {
    // Explicit span drops end perf-trace spans; without the feature the span is a unit type.
    #[cfg_attr(not(feature = "perf-trace"), allow(clippy::drop_non_drop))]
    fn build(
        generation: String,
        entries: impl IntoIterator<Item = NativeFileEntry>,
    ) -> Result<Self, String> {
        validate_generation(&generation, None)?;
        let mut pending = Vec::new();
        let mut parse_error = None;
        let parse_span = crate::perf_trace::perf_span!("parse").entered();
        for input in entries {
            match parse_entry_unvalidated(input) {
                Ok(entry) => pending.push(entry),
                Err(error) => {
                    parse_error = Some(error);
                    break;
                }
            }
        }
        drop(parse_span);
        source_validation::validate_immutable_sources(pending.iter().map(|entry| {
            (
                entry.path.as_path(),
                &entry.placeholder,
                entry.source_path.as_ref(),
            )
        }))
        .map_err(|error| error.to_string())?;
        if let Some(error) = parse_error {
            return Err(error);
        }
        let depth_sort_span = crate::perf_trace::perf_span!("depth-sort").entered();
        pending.sort_by_key(|entry| path_depth(&entry.path));
        drop(depth_sort_span);

        let mut indexed: HashMap<PathBuf, Arc<VersionedEntry>> = HashMap::new();
        let mut children: HashMap<PathBuf, Arc<Vec<Arc<VersionedEntry>>>> = HashMap::new();
        let mut cursor = 0;
        while cursor < pending.len() {
            let depth = path_depth(&pending[cursor].path);
            let end = pending[cursor..]
                .iter()
                .position(|entry| path_depth(&entry.path) != depth)
                .map(|offset| cursor + offset)
                .unwrap_or(pending.len());
            let mut additions =
                std::collections::HashMap::<PathBuf, Vec<Arc<VersionedEntry>>>::new();

            let parent_resolution_span = crate::perf_trace::perf_span!(
                "parent-resolution",
                depth = depth,
                entry_count = end - cursor,
            )
            .entered();
            for mut entry in pending[cursor..end].iter().cloned() {
                let declared_parent = parent_path(&entry.path);
                let parent = if declared_parent.as_os_str().is_empty() {
                    PathBuf::new()
                } else {
                    resolve_path(&children, declared_parent.as_os_str())?
                        .ok_or_else(|| {
                            format!(
                                "versioned projected parent is missing: {}",
                                declared_parent.display(),
                            )
                        })?
                        .path
                        .clone()
                };
                if !parent.as_os_str().is_empty() {
                    let parent_entry = indexed.get(&parent).ok_or_else(|| {
                        format!(
                            "versioned projected parent is missing: {}",
                            parent.display()
                        )
                    })?;
                    if parent_entry.placeholder.metadata().kind() != EntryKind::Directory
                        || parent_entry.placeholder.extended_info().is_some()
                    {
                        return Err(format!(
                            "versioned projected parent is not an ordinary directory: {}",
                            parent.display(),
                        ));
                    }
                }
                entry.path = parent.join(&entry.name);
                let entry = Arc::new(entry);
                additions.entry(parent).or_default().push(entry.clone());
                if indexed.insert(entry.path.clone(), entry).is_some() {
                    return Err("duplicate versioned projected path".to_owned());
                }
            }
            drop(parent_resolution_span);

            let children_sort_span = crate::perf_trace::perf_span!(
                "children-sort",
                depth = depth,
                parent_count = additions.len(),
            )
            .entered();
            for (parent, mut entries) in additions {
                sort_children(&mut entries)?;
                children.insert(parent, Arc::new(entries));
            }
            drop(children_sort_span);
            cursor = end;
        }

        Ok(Self {
            generation: Arc::from(generation),
            entries: indexed,
            children,
        })
    }

    fn resolve_request(&self, path: &OsStr) -> Result<Option<Arc<VersionedEntry>>, BackingError> {
        let components = parse_virtual_path(path, true).map_err(|detail| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("invalid projected path {:?}: {detail}", path),
            )
        })?;
        if components.is_empty() {
            return Ok(None);
        }

        resolve_components(&self.children, &components).map_err(|error| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("failed to resolve projected path: {error}"),
            )
        })
    }

    fn namespace_children(&self, path: &OsStr) -> Result<Vec<NamespaceEntry>, BackingError> {
        let parent = if path.is_empty() {
            PathBuf::new()
        } else {
            let entry = self.resolve_request(path)?.ok_or_else(|| {
                BackingError::new(
                    BackingErrorKind::NotFound,
                    format!("projected directory not found: {:?}", path),
                )
            })?;
            if entry.placeholder.metadata().kind() != EntryKind::Directory
                || entry.placeholder.extended_info().is_some()
            {
                return Err(BackingError::new(
                    BackingErrorKind::InvalidData,
                    format!("projected path is not an enumerable directory: {:?}", path),
                ));
            }
            entry.path.clone()
        };
        let entries = self
            .children
            .get(&parent)
            .map(Arc::as_ref)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        entries.iter().map(|entry| namespace_entry(entry)).collect()
    }
}

fn parse_entry(input: NativeFileEntry) -> Result<VersionedEntry, String> {
    let entry = parse_entry_unvalidated(input)?;
    source_validation::validate_immutable_source(
        &entry.path,
        &entry.placeholder,
        entry.source_path.as_ref(),
    )
    .map_err(|error| error.to_string())?;
    Ok(entry)
}

fn parse_entry_unvalidated(input: NativeFileEntry) -> Result<VersionedEntry, String> {
    let (path, placeholder, source_path) = input.into_parts();
    let components = parse_virtual_path(path.as_os_str(), false).map_err(|detail| {
        format!(
            "invalid versioned projected path {}: {detail}",
            path.display()
        )
    })?;
    let name = components.last().expect("non-root projected path").clone();
    let source_path = source_validation::freeze_source_path(&path, &placeholder, source_path)
        .map_err(|error| error.to_string())?;
    Ok(VersionedEntry {
        path: components.iter().collect(),
        name,
        placeholder,
        source_path,
    })
}

fn namespace_entry(entry: &VersionedEntry) -> Result<NamespaceEntry, BackingError> {
    let metadata = entry.placeholder.metadata();
    let value = match entry.placeholder.extended_info() {
        Some(extended) => NamespaceEntry::symlink(
            entry.name.clone(),
            metadata,
            extended.symlink_target().to_os_string(),
        ),
        None => NamespaceEntry::new(entry.name.clone(), metadata),
    };
    value.map_err(|error| {
        BackingError::new(
            BackingErrorKind::InvalidData,
            format!("versioned namespace entry became invalid: {error:?}"),
        )
    })
}

fn validate_generation(generation: &str, previous: Option<&str>) -> Result<(), String> {
    if generation.trim().is_empty() {
        return Err("versioned file backing generation is required".to_owned());
    }
    if previous.is_some_and(|previous| previous == generation) {
        return Err("versioned file backing generation must advance".to_owned());
    }
    Ok(())
}

fn read_lock<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write_lock<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests;

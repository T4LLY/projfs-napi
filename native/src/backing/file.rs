use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    fmt,
    fs::File,
    os::windows::fs::FileExt,
    path::{Component, Path, PathBuf},
};

use crate::{
    namespace::{EntryKind, NamespaceEntry, PlaceholderInfo},
    windows::compare_file_names,
};

use super::{
    BackingCompletion, BackingDispatch, BackingError, BackingErrorKind, BackingSource,
    DirectoryEnumerationRequest, FileData, FileReadRequest, PlaceholderRequest,
};

/// One static projected namespace item used by [`NativeFileBacking`].
///
/// `path` is relative to the virtualization root. A regular projected file has
/// a `source_path`; directories and symbolic links do not. The source path is
/// intentionally independent from the projected path so CAS/blob layouts do
/// not need to mirror the projected namespace.
#[derive(Clone, Debug)]
pub(crate) struct NativeFileEntry {
    path: PathBuf,
    placeholder: PlaceholderInfo,
    source_path: Option<PathBuf>,
}

impl NativeFileEntry {
    pub(crate) fn new(
        path: impl Into<PathBuf>,
        placeholder: PlaceholderInfo,
        source_path: Option<PathBuf>,
    ) -> Self {
        Self {
            path: path.into(),
            placeholder,
            source_path,
        }
    }
}

/// N-API-independent, static local-file backing implementation.
///
/// Namespace lookups use ProjectedFSLib name comparison instead of Rust string
/// equality so lookups have the same case/order semantics as the provider.
pub(crate) struct NativeFileBacking {
    entries: Vec<IndexedEntry>,
    roots: Vec<usize>,
}

struct IndexedEntry {
    name: OsString,
    placeholder: PlaceholderInfo,
    source_path: Option<PathBuf>,
    children: Vec<usize>,
}

impl NativeFileBacking {
    pub(crate) fn build(
        entries: impl IntoIterator<Item = NativeFileEntry>,
    ) -> Result<Self, NativeFileBackingBuildError> {
        let mut pending = entries
            .into_iter()
            .map(ParsedEntry::parse)
            .collect::<Result<Vec<_>, _>>()?;

        // Parents must be installed before descendants. Entries at each depth
        // are appended first and their sibling lists are then sorted once with
        // PrjFileNameCompare. That gives parent/runtime lookup a stable binary-
        // searchable index without paying sorted-Vec insertion costs.
        pending.sort_by_key(|entry| entry.components.len());

        let mut backing = Self {
            entries: Vec::with_capacity(pending.len()),
            roots: Vec::new(),
        };

        let mut build_paths = Vec::with_capacity(pending.len());
        let mut pending = pending.into_iter().peekable();
        while let Some(entry) = pending.next() {
            let depth = entry.components.len();
            let mut touched_parents = Vec::new();
            backing.insert_unsorted(entry, &mut build_paths, &mut touched_parents)?;

            while pending
                .peek()
                .is_some_and(|next| next.components.len() == depth)
            {
                let next = pending.next().expect("peeked depth group entry");
                backing.insert_unsorted(next, &mut build_paths, &mut touched_parents)?;
            }

            backing.finalize_depth(&mut touched_parents, &build_paths)?;
        }

        Ok(backing)
    }

    fn insert_unsorted(
        &mut self,
        entry: ParsedEntry,
        build_paths: &mut Vec<PathBuf>,
        touched_parents: &mut Vec<Option<usize>>,
    ) -> Result<(), NativeFileBackingBuildError> {
        entry.validate_source()?;

        let (parent_components, name) = entry
            .components
            .split_last()
            .map(|(name, parent)| (parent, name))
            .expect("parsed native file entry always has a name");

        let parent_index = if parent_components.is_empty() {
            None
        } else {
            Some(
                self.resolve_components_build(parent_components, &entry.virtual_path)?
                    .ok_or_else(|| NativeFileBackingBuildError::MissingParent {
                        path: entry.virtual_path.clone(),
                    })?,
            )
        };

        if let Some(parent_index) = parent_index {
            let parent = &self.entries[parent_index];
            if parent.placeholder.metadata().kind() != EntryKind::Directory
                || parent.placeholder.extended_info().is_some()
            {
                return Err(NativeFileBackingBuildError::ParentNotDirectory {
                    path: entry.virtual_path,
                });
            }
        }

        let index = self.entries.len();
        build_paths.push(entry.virtual_path);
        self.entries.push(IndexedEntry {
            name: name.clone(),
            placeholder: entry.placeholder,
            source_path: entry.source_path,
            children: Vec::new(),
        });
        match parent_index {
            Some(parent_index) => self.entries[parent_index].children.push(index),
            None => self.roots.push(index),
        }
        touched_parents.push(parent_index);

        Ok(())
    }

    fn finalize_depth(
        &mut self,
        touched_parents: &mut Vec<Option<usize>>,
        build_paths: &[PathBuf],
    ) -> Result<(), NativeFileBackingBuildError> {
        touched_parents.sort_unstable();
        touched_parents.dedup();

        for parent_index in touched_parents.drain(..) {
            let mut children = match parent_index {
                Some(index) => std::mem::take(&mut self.entries[index].children),
                None => std::mem::take(&mut self.roots),
            };
            self.sort_and_validate_children(&mut children, build_paths)?;
            match parent_index {
                Some(index) => self.entries[index].children = children,
                None => self.roots = children,
            }
        }

        Ok(())
    }

    fn sort_and_validate_children(
        &self,
        children: &mut [usize],
        build_paths: &[PathBuf],
    ) -> Result<(), NativeFileBackingBuildError> {
        let mut comparison_error = None;
        children.sort_by(|left, right| {
            match compare_file_names(
                self.entries[*left].name.as_os_str(),
                self.entries[*right].name.as_os_str(),
            ) {
                Ok(ordering) => ordering,
                Err(error) => {
                    comparison_error.get_or_insert_with(|| (error, *left));
                    Ordering::Equal
                }
            }
        });

        if let Some((error, index)) = comparison_error {
            return Err(NativeFileBackingBuildError::InvalidPath {
                path: build_paths[index].clone(),
                detail: error.to_string(),
            });
        }

        for pair in children.windows(2) {
            let comparison = compare_file_names(
                self.entries[pair[0]].name.as_os_str(),
                self.entries[pair[1]].name.as_os_str(),
            )
            .map_err(|error| NativeFileBackingBuildError::InvalidPath {
                path: build_paths[pair[1]].clone(),
                detail: error.to_string(),
            })?;
            if comparison == Ordering::Equal {
                return Err(NativeFileBackingBuildError::DuplicatePath {
                    path: build_paths[pair[1]].clone(),
                });
            }
        }

        Ok(())
    }

    fn resolve_components_build(
        &self,
        components: &[OsString],
        input_path: &Path,
    ) -> Result<Option<usize>, NativeFileBackingBuildError> {
        let mut children = self.roots.as_slice();
        let mut found = None;

        for component in components {
            let Some(index) = self.find_child_build(children, component, input_path)? else {
                return Ok(None);
            };
            found = Some(index);
            children = self.entries[index].children.as_slice();
        }

        Ok(found)
    }

    fn find_child_build(
        &self,
        children: &[usize],
        name: &OsStr,
        input_path: &Path,
    ) -> Result<Option<usize>, NativeFileBackingBuildError> {
        let mut comparison_error = None;
        let found = children.binary_search_by(|index| {
            match compare_file_names(self.entries[*index].name.as_os_str(), name) {
                Ok(ordering) => ordering,
                Err(error) => {
                    comparison_error.get_or_insert(error);
                    Ordering::Equal
                }
            }
        });

        if let Some(error) = comparison_error {
            return Err(NativeFileBackingBuildError::InvalidPath {
                path: input_path.to_path_buf(),
                detail: error.to_string(),
            });
        }

        Ok(found.ok().map(|position| children[position]))
    }

    fn resolve_request(&self, path: &OsStr) -> Result<Option<&IndexedEntry>, BackingError> {
        let components = parse_virtual_path(path, true).map_err(|detail| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("invalid projected path {:?}: {detail}", path),
            )
        })?;
        if components.is_empty() {
            return Ok(None);
        }

        let mut children = self.roots.as_slice();
        let mut found = None;
        for component in components {
            let Some(index) = self.find_child_runtime(children, &component)? else {
                return Ok(None);
            };
            found = Some(index);
            children = self.entries[index].children.as_slice();
        }

        Ok(found.map(|index| &self.entries[index]))
    }

    fn children_for_request(&self, path: &OsStr) -> Result<&[usize], BackingError> {
        let components = parse_virtual_path(path, true).map_err(|detail| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("invalid projected directory path {:?}: {detail}", path),
            )
        })?;
        if components.is_empty() {
            return Ok(self.roots.as_slice());
        }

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

        Ok(entry.children.as_slice())
    }

    fn find_child_runtime(
        &self,
        children: &[usize],
        name: &OsStr,
    ) -> Result<Option<usize>, BackingError> {
        let mut comparison_error = None;
        let found = children.binary_search_by(|index| {
            match compare_file_names(self.entries[*index].name.as_os_str(), name) {
                Ok(ordering) => ordering,
                Err(error) => {
                    comparison_error.get_or_insert(error);
                    Ordering::Equal
                }
            }
        });

        if let Some(error) = comparison_error {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!("failed to compare projected path component: {error}"),
            ));
        }

        Ok(found.ok().map(|position| children[position]))
    }

    fn namespace_entry(&self, index: usize) -> Result<NamespaceEntry, BackingError> {
        let entry = &self.entries[index];
        let metadata = entry.placeholder.metadata();
        let result = match entry.placeholder.extended_info() {
            Some(extended) => NamespaceEntry::symlink(
                entry.name.clone(),
                metadata,
                extended.symlink_target().to_os_string(),
            ),
            None => NamespaceEntry::new(entry.name.clone(), metadata),
        };
        result.map_err(|error| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("indexed namespace entry became invalid: {error:?}"),
            )
        })
    }

    fn read_source(
        &self,
        entry: &IndexedEntry,
        request: &FileReadRequest,
    ) -> Result<FileData, BackingError> {
        let source_path = entry.source_path.as_ref().ok_or_else(|| {
            BackingError::new(
                BackingErrorKind::InvalidData,
                format!("projected path is not backed by file data: {:?}", request.path()),
            )
        })?;
        let projected_size = entry.placeholder.metadata().file_size();
        let end = request
            .byte_offset()
            .checked_add(request.length() as u64)
            .ok_or_else(|| {
                BackingError::new(
                    BackingErrorKind::InvalidData,
                    "file read range overflows u64",
                )
            })?;
        if end > projected_size {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!(
                    "file read range {:#x}..{:#x} exceeds projected size {}",
                    request.byte_offset(),
                    end,
                    projected_size
                ),
            ));
        }
        if request.length() == 0 {
            return Ok(FileData::new(Vec::new()));
        }

        let file = File::open(source_path).map_err(|error| io_error(source_path, error))?;
        let metadata = file
            .metadata()
            .map_err(|error| io_error(source_path, error))?;
        if !metadata.is_file() {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!("backing source is not a regular file: {}", source_path.display()),
            ));
        }
        if metadata.len() != projected_size {
            return Err(BackingError::new(
                BackingErrorKind::InvalidData,
                format!(
                    "backing source size changed for {}: expected {}, got {}",
                    source_path.display(),
                    projected_size,
                    metadata.len()
                ),
            ));
        }

        let mut bytes = vec![0_u8; request.length() as usize];
        let mut filled = 0usize;
        while filled < bytes.len() {
            let offset = request.byte_offset() + filled as u64;
            let read = file
                .seek_read(&mut bytes[filled..], offset)
                .map_err(|error| io_error(source_path, error))?;
            if read == 0 {
                return Err(BackingError::new(
                    BackingErrorKind::InvalidData,
                    format!(
                        "backing source returned an early EOF at offset {}: {}",
                        offset,
                        source_path.display()
                    ),
                ));
            }
            filled += read;
        }

        Ok(FileData::new(bytes))
    }
}

impl BackingSource for NativeFileBacking {
    fn get_placeholder(
        &self,
        request: PlaceholderRequest,
        _completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>> {
        match self.resolve_request(request.path()) {
            Ok(entry) => BackingDispatch::complete(entry.map(|entry| entry.placeholder.clone())),
            Err(error) => BackingDispatch::fail(error),
        }
    }

    fn enumerate_directory(
        &self,
        request: DirectoryEnumerationRequest,
        _completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>> {
        let result = self.children_for_request(request.path()).and_then(|children| {
            children
                .iter()
                .map(|index| self.namespace_entry(*index))
                .collect()
        });
        BackingDispatch::Complete(result)
    }

    fn read_file(
        &self,
        request: FileReadRequest,
        _completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData> {
        let result = self
            .resolve_request(request.path())
            .and_then(|entry| {
                entry.ok_or_else(|| {
                    BackingError::new(
                        BackingErrorKind::NotFound,
                        format!("projected file not found: {:?}", request.path()),
                    )
                })
            })
            .and_then(|entry| self.read_source(entry, &request));
        BackingDispatch::Complete(result)
    }
}

struct ParsedEntry {
    virtual_path: PathBuf,
    components: Vec<OsString>,
    placeholder: PlaceholderInfo,
    source_path: Option<PathBuf>,
}

impl ParsedEntry {
    fn parse(entry: NativeFileEntry) -> Result<Self, NativeFileBackingBuildError> {
        let components = parse_virtual_path(entry.path.as_os_str(), false).map_err(|detail| {
            NativeFileBackingBuildError::InvalidPath {
                path: entry.path.clone(),
                detail,
            }
        })?;
        Ok(Self {
            virtual_path: entry.path,
            components,
            placeholder: entry.placeholder,
            source_path: entry.source_path,
        })
    }

    fn validate_source(&self) -> Result<(), NativeFileBackingBuildError> {
        let is_symlink = self.placeholder.extended_info().is_some();
        let is_file = self.placeholder.metadata().kind() == EntryKind::File;

        match (is_file, is_symlink, self.source_path.as_ref()) {
            (true, false, Some(source_path)) => {
                let file = File::open(source_path).map_err(|error| {
                    NativeFileBackingBuildError::SourceUnavailable {
                        path: self.virtual_path.clone(),
                        source_path: source_path.clone(),
                        detail: error.to_string(),
                    }
                })?;
                let metadata = file.metadata().map_err(|error| {
                    NativeFileBackingBuildError::SourceUnavailable {
                        path: self.virtual_path.clone(),
                        source_path: source_path.clone(),
                        detail: error.to_string(),
                    }
                })?;
                if !metadata.is_file() {
                    return Err(NativeFileBackingBuildError::SourceNotRegularFile {
                        path: self.virtual_path.clone(),
                        source_path: source_path.clone(),
                    });
                }
                let expected = self.placeholder.metadata().file_size();
                if metadata.len() != expected {
                    return Err(NativeFileBackingBuildError::SourceSizeMismatch {
                        path: self.virtual_path.clone(),
                        source_path: source_path.clone(),
                        expected,
                        actual: metadata.len(),
                    });
                }
                Ok(())
            }
            (true, false, None) => Err(NativeFileBackingBuildError::MissingSource {
                path: self.virtual_path.clone(),
            }),
            (_, _, Some(source_path)) => Err(NativeFileBackingBuildError::UnexpectedSource {
                path: self.virtual_path.clone(),
                source_path: source_path.clone(),
            }),
            (_, _, None) => Ok(()),
        }
    }
}

fn parse_virtual_path(path: &OsStr, allow_root: bool) -> Result<Vec<OsString>, String> {
    if path.is_empty() {
        return if allow_root {
            Ok(Vec::new())
        } else {
            Err("the virtualization root is not an entry".to_string())
        };
    }

    let mut components = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(name) => components.push(name.to_os_string()),
            Component::CurDir => return Err("current-directory components are not allowed".to_string()),
            Component::ParentDir => return Err("parent traversal is not allowed".to_string()),
            Component::RootDir | Component::Prefix(_) => {
                return Err("projected paths must be relative to the virtualization root".to_string())
            }
        }
    }

    if components.is_empty() && !allow_root {
        return Err("the virtualization root is not an entry".to_string());
    }
    Ok(components)
}

fn io_error(path: &Path, error: std::io::Error) -> BackingError {
    let kind = match error.kind() {
        std::io::ErrorKind::NotFound => BackingErrorKind::NotFound,
        std::io::ErrorKind::PermissionDenied => BackingErrorKind::AccessDenied,
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof => {
            BackingErrorKind::InvalidData
        }
        _ => BackingErrorKind::Other,
    };
    BackingError::new(kind, format!("backing file {}: {error}", path.display()))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum NativeFileBackingBuildError {
    InvalidPath {
        path: PathBuf,
        detail: String,
    },
    DuplicatePath {
        path: PathBuf,
    },
    MissingParent {
        path: PathBuf,
    },
    ParentNotDirectory {
        path: PathBuf,
    },
    MissingSource {
        path: PathBuf,
    },
    UnexpectedSource {
        path: PathBuf,
        source_path: PathBuf,
    },
    SourceUnavailable {
        path: PathBuf,
        source_path: PathBuf,
        detail: String,
    },
    SourceNotRegularFile {
        path: PathBuf,
        source_path: PathBuf,
    },
    SourceSizeMismatch {
        path: PathBuf,
        source_path: PathBuf,
        expected: u64,
        actual: u64,
    },
}

impl fmt::Display for NativeFileBackingBuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path, detail } => {
                write!(formatter, "invalid projected path {}: {detail}", path.display())
            }
            Self::DuplicatePath { path } => {
                write!(formatter, "duplicate projected path: {}", path.display())
            }
            Self::MissingParent { path } => {
                write!(formatter, "projected parent is missing: {}", path.display())
            }
            Self::ParentNotDirectory { path } => write!(
                formatter,
                "projected parent is not an ordinary directory: {}",
                path.display()
            ),
            Self::MissingSource { path } => {
                write!(formatter, "projected file is missing a local source: {}", path.display())
            }
            Self::UnexpectedSource { path, source_path } => write!(
                formatter,
                "projected directory or symlink {} cannot use local source {}",
                path.display(),
                source_path.display()
            ),
            Self::SourceUnavailable {
                path,
                source_path,
                detail,
            } => write!(
                formatter,
                "local source {} for {} is unavailable: {detail}",
                source_path.display(),
                path.display()
            ),
            Self::SourceNotRegularFile { path, source_path } => write!(
                formatter,
                "local source {} for {} is not a regular file",
                source_path.display(),
                path.display()
            ),
            Self::SourceSizeMismatch {
                path,
                source_path,
                expected,
                actual,
            } => write!(
                formatter,
                "local source {} for {} has size {actual}, expected {expected}",
                source_path.display(),
                path.display()
            ),
        }
    }
}

impl std::error::Error for NativeFileBackingBuildError {}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::{
        namespace::{EntryMetadata, PlaceholderInfo},
        windows::PlaceholderVersion,
    };

    use super::*;

    fn version(byte: u8) -> PlaceholderVersion {
        PlaceholderVersion::new([byte; 128], [byte.wrapping_add(1); 128])
    }

    fn metadata(kind: EntryKind, size: u64) -> EntryMetadata {
        EntryMetadata::new(kind, size, 0, 0, 0, 0, 0).expect("metadata")
    }

    fn directory(path: &str) -> NativeFileEntry {
        NativeFileEntry::new(
            path,
            PlaceholderInfo::new(metadata(EntryKind::Directory, 0), version(1)),
            None,
        )
    }

    fn file_entry(path: &str, source_path: PathBuf, size: u64) -> NativeFileEntry {
        NativeFileEntry::new(
            path,
            PlaceholderInfo::new(metadata(EntryKind::File, size), version(2)),
            Some(source_path),
        )
    }

    fn temp_file(bytes: &[u8]) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "projfs-native-file-backing-{}-{nonce}.bin",
            std::process::id()
        ));
        fs::write(&path, bytes).expect("write temp file");
        path
    }

    fn completion<T: Send + 'static>() -> BackingCompletion<T> {
        BackingCompletion::new(|_| panic!("native file backing must complete inline"))
    }

    #[test]
    fn index_supports_arbitrary_local_source_paths() {
        let source = temp_file(b"0123456789");
        let backing = NativeFileBacking::build([
            directory("src"),
            file_entry("src\\a.bin", source.clone(), 10),
        ])
        .expect("backing");

        let dispatch = backing.read_file(
            FileReadRequest::new("SRC\\A.BIN", 3, 4),
            completion(),
        );
        let BackingDispatch::Complete(Ok(data)) = dispatch else {
            panic!("inline file data");
        };
        assert_eq!(data.as_slice(), b"3456");

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn directory_enumeration_comes_from_projected_index() {
        let source = temp_file(b"abc");
        let backing = NativeFileBacking::build([
            directory("src"),
            directory("src\\nested"),
            file_entry("src\\file.bin", source.clone(), 3),
        ])
        .expect("backing");

        let dispatch = backing.enumerate_directory(
            DirectoryEnumerationRequest::new("SRC"),
            completion(),
        );
        let BackingDispatch::Complete(Ok(entries)) = dispatch else {
            panic!("inline directory entries");
        };
        let names = entries
            .iter()
            .map(|entry| entry.name().to_os_string())
            .collect::<Vec<_>>();
        assert!(names.contains(&OsString::from("nested")));
        assert!(names.contains(&OsString::from("file.bin")));

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn child_indexes_are_sorted_by_projfs_name_order() {
        let backing = NativeFileBacking::build([
            directory("zeta"),
            directory("Alpha"),
            directory("middle"),
            directory("beta"),
        ])
        .expect("backing");

        for pair in backing.roots.windows(2) {
            let ordering = compare_file_names(
                backing.entries[pair[0]].name.as_os_str(),
                backing.entries[pair[1]].name.as_os_str(),
            )
            .expect("ProjFS comparison");
            assert_ne!(ordering, Ordering::Greater);
        }
    }

    #[test]
    fn large_flat_index_resolves_case_insensitive_names() {
        let entries = (0..4096)
            .map(|index| directory(&format!("entry-{index:04}")))
            .collect::<Vec<_>>();
        let backing = NativeFileBacking::build(entries).expect("backing");

        let dispatch = backing.get_placeholder(
            PlaceholderRequest::new("ENTRY-4095"),
            completion(),
        );
        let BackingDispatch::Complete(Ok(Some(_))) = dispatch else {
            panic!("case-insensitive lookup in large sibling set");
        };
    }

    #[test]
    fn case_insensitive_duplicate_paths_are_rejected() {
        let result = NativeFileBacking::build([directory("Src"), directory("src")]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::DuplicatePath { .. })
        ));
    }

    #[test]
    fn missing_parent_is_rejected() {
        let result = NativeFileBacking::build([directory("missing\\child")]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::MissingParent { .. })
        ));
    }

    #[test]
    fn regular_file_requires_matching_source_size() {
        let source = temp_file(b"abc");
        let result = NativeFileBacking::build([file_entry("file.bin", source.clone(), 4)]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::SourceSizeMismatch { .. })
        ));
        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn backing_file_size_drift_fails_closed() {
        let source = temp_file(b"abcdef");
        let backing = NativeFileBacking::build([file_entry("file.bin", source.clone(), 6)])
            .expect("backing");
        fs::write(&source, b"abc").expect("truncate source");

        let dispatch = backing.read_file(
            FileReadRequest::new("file.bin", 0, 3),
            completion(),
        );
        let BackingDispatch::Complete(Err(error)) = dispatch else {
            panic!("size drift error");
        };
        assert_eq!(error.kind(), BackingErrorKind::InvalidData);

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn symlink_is_namespace_only_and_does_not_require_file_data() {
        let symlink = NativeFileEntry::new(
            "link",
            PlaceholderInfo::symlink(
                metadata(EntryKind::File, 0),
                version(3),
                "target.bin",
            )
            .expect("symlink placeholder"),
            None,
        );
        let backing = NativeFileBacking::build([symlink]).expect("backing");

        let dispatch = backing.get_placeholder(
            PlaceholderRequest::new("LINK"),
            completion(),
        );
        assert!(matches!(dispatch, BackingDispatch::Complete(Ok(Some(_)))));
    }
}

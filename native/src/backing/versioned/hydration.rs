use std::{
    ffi::{OsStr, OsString},
    sync::{Arc, OnceLock},
};

use super::{index::resolve_hydration_entry, io, VersionedEntry, VersionedFileSnapshot};
use crate::{
    backing::{
        BackingCompletion, BackingDispatch, BackingError, BackingSource,
        DirectoryEnumerationRequest, FileData, FileReadRequest, PlaceholderRequest,
    },
    namespace::{NamespaceEntry, PlaceholderInfo},
    windows::PlaceholderVersion,
};

pub(super) type Resolution = Result<Option<Arc<VersionedEntry>>, BackingError>;

/// Keeps generation mappings alive, not the caller-owned physical source files.
pub(super) struct PinnedVersionedFileBacking {
    pub(super) snapshot: Arc<VersionedFileSnapshot>,
    pub(super) requested_version: Option<PlaceholderVersion>,
    pub(super) resolution: OnceLock<(OsString, Resolution)>,
}

impl PinnedVersionedFileBacking {
    fn resolve(&self, path: &OsStr) -> Resolution {
        let resolve =
            || resolve_hydration_entry(&self.snapshot, path, self.requested_version.as_ref());
        let (cached_path, result) = self
            .resolution
            .get_or_init(|| (path.to_os_string(), resolve()));
        if cached_path.as_os_str() == path {
            result.clone()
        } else {
            // The provider uses one path per command. Preserve the behavior of
            // the generic BackingSource interface for other paths as well.
            resolve()
        }
    }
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
        VersionedFileSnapshot::dispatch_resolved_placeholder(self.resolve(request.path()))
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
        VersionedFileSnapshot::dispatch_resolved_read(
            self.resolve(request.path()),
            request,
            completion,
        )
    }
}

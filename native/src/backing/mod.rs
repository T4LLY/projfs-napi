use std::{ffi::OsString, fmt, sync::Arc};

use crate::namespace::{NamespaceEntry, PlaceholderInfo};

mod file;
mod versioned;

pub(crate) use file::{NativeFileBacking, NativeFileEntry};
pub(crate) use versioned::{NativeVersionedFileBacking, NativeVersionedFileChange, NativeVersionedFileDelta};

pub(crate) type BackingResult<T> = Result<T, BackingError>;

/// Provider-core contract implemented by every namespace/content source.
///
/// Requests are owned so an implementation may retain them after the native
/// callback returns `ERROR_IO_PENDING`. The contract deliberately contains no
/// N-API, JavaScript, Win32 callback, or ProjectedFSLib buffer types.
pub(crate) trait BackingSource: Send + Sync + 'static {
    /// Select a command-scoped view before hydration metadata is requested.
    /// None preserves the existing backing for sources without generation pins.
    fn pin_hydration(&self) -> Option<Arc<dyn BackingSource>> {
        None
    }

    /// Prefer the identity of an existing on-disk placeholder when ProjFS
    /// hydrates a renamed item using its original, now possibly reused path.
    /// Other backing types retain their previous pinning behavior.
    fn pin_hydration_for_version(
        &self,
        _version: Option<crate::windows::PlaceholderVersion>,
    ) -> Option<Arc<dyn BackingSource>> {
        self.pin_hydration()
    }

    /// Maximum ranged file-read transfer this backing wants the hydration
    /// runtime to request at once. This is a source-specific tuning boundary,
    /// not a public API guarantee. The runtime may raise it to satisfy the
    /// ProjectedFSLib write-alignment requirement.
    fn max_file_read_length(&self) -> u32 {
        u32::MAX
    }

    fn get_placeholder(
        &self,
        request: PlaceholderRequest,
        completion: BackingCompletion<Option<PlaceholderInfo>>,
    ) -> BackingDispatch<Option<PlaceholderInfo>>;

    fn enumerate_directory(
        &self,
        request: DirectoryEnumerationRequest,
        completion: BackingCompletion<Vec<NamespaceEntry>>,
    ) -> BackingDispatch<Vec<NamespaceEntry>>;

    fn read_file(
        &self,
        request: FileReadRequest,
        completion: BackingCompletion<FileData>,
    ) -> BackingDispatch<FileData>;
}

/// Result of dispatching one backing operation.
///
/// Native implementations can complete inline. Host-backed implementations can
/// return `Pending` and later consume the supplied `BackingCompletion` exactly
/// once. Provider command ownership remains outside this abstraction.
pub(crate) enum BackingDispatch<T> {
    Complete(BackingResult<T>),
    Pending(Option<BackingRetirement>),
}

impl<T> fmt::Debug for BackingDispatch<T>
where
    T: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Complete(result) => formatter.debug_tuple("Complete").field(result).finish(),
            Self::Pending(retirement) => formatter
                .debug_tuple("Pending")
                .field(&retirement.is_some())
                .finish(),
        }
    }
}

impl<T> BackingDispatch<T> {
    pub(crate) fn complete(value: T) -> Self {
        Self::Complete(Ok(value))
    }

    pub(crate) fn fail(error: BackingError) -> Self {
        Self::Complete(Err(error))
    }

    #[cfg(test)]
    pub(crate) const fn pending() -> Self {
        Self::Pending(None)
    }

    pub(crate) fn pending_with(retirement: BackingRetirement) -> Self {
        Self::Pending(Some(retirement))
    }
}

/// One-shot cleanup owned by provider command lifetime for a deferred backing request.
///
/// It deliberately carries no cancellation semantics into [`BackingSource`]. The
/// provider core decides when a command is retired; the backing adapter only
/// supplies the operation-specific cleanup needed to release its pending state.
pub(crate) struct BackingRetirement {
    retire: Option<Box<dyn FnOnce() + Send + 'static>>,
}

impl BackingRetirement {
    pub(crate) fn new(retire: impl FnOnce() + Send + 'static) -> Self {
        Self {
            retire: Some(Box::new(retire)),
        }
    }

    pub(crate) fn retire(mut self) {
        if let Some(retire) = self.retire.take() {
            retire();
        }
    }
}

impl fmt::Debug for BackingRetirement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackingRetirement")
            .field("available", &self.retire.is_some())
            .finish()
    }
}

/// One-shot continuation supplied to a backing implementation for deferred
/// completion. Consuming `self` makes double completion impossible through the
/// safe core-facing API.
pub(crate) struct BackingCompletion<T> {
    complete: Option<Box<dyn FnOnce(BackingResult<T>) + Send + 'static>>,
}

impl<T> BackingCompletion<T> {
    pub(crate) fn new(
        complete: impl FnOnce(BackingResult<T>) + Send + 'static,
    ) -> Self {
        Self {
            complete: Some(Box::new(complete)),
        }
    }

    pub(crate) fn complete(mut self, result: BackingResult<T>) {
        let complete = self
            .complete
            .take()
            .expect("backing completion consumed more than once");
        complete(result);
    }
}

impl<T> fmt::Debug for BackingCompletion<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackingCompletion")
            .field("available", &self.complete.is_some())
            .finish()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlaceholderRequest {
    path: OsString,
}

impl PlaceholderRequest {
    pub(crate) fn new(path: impl Into<OsString>) -> Self {
        Self { path: path.into() }
    }

    pub(crate) fn path(&self) -> &std::ffi::OsStr {
        &self.path
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DirectoryEnumerationRequest {
    path: OsString,
}

impl DirectoryEnumerationRequest {
    pub(crate) fn new(path: impl Into<OsString>) -> Self {
        Self { path: path.into() }
    }

    pub(crate) fn path(&self) -> &std::ffi::OsStr {
        &self.path
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FileReadAdmission {
    New,
    Continuation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileReadRequest {
    path: OsString,
    byte_offset: u64,
    length: u32,
    admission: FileReadAdmission,
}

impl FileReadRequest {
    pub(crate) fn new(path: impl Into<OsString>, byte_offset: u64, length: u32) -> Self {
        Self {
            path: path.into(),
            byte_offset,
            length,
            admission: FileReadAdmission::New,
        }
    }

    pub(crate) fn with_admission(mut self, admission: FileReadAdmission) -> Self {
        self.admission = admission;
        self
    }

    pub(crate) fn path(&self) -> &std::ffi::OsStr {
        &self.path
    }

    pub(crate) const fn byte_offset(&self) -> u64 {
        self.byte_offset
    }

    pub(crate) const fn length(&self) -> u32 {
        self.length
    }

    pub(crate) const fn admission(&self) -> FileReadAdmission {
        self.admission
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileData {
    bytes: Vec<u8>,
}

impl FileData {
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    pub(crate) fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackingErrorKind {
    NotFound,
    AccessDenied,
    InvalidData,
    Cancelled,
    Unavailable,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BackingError {
    kind: BackingErrorKind,
    message: String,
}

impl BackingError {
    pub(crate) fn new(kind: BackingErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) const fn kind(&self) -> BackingErrorKind {
        self.kind
    }
}

impl fmt::Display for BackingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for BackingError {}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Default)]
    struct PendingBacking {
        read_completion: Mutex<Option<BackingCompletion<FileData>>>,
    }

    impl PendingBacking {
        fn finish_read(&self, result: BackingResult<FileData>) {
            self.read_completion
                .lock()
                .expect("pending backing mutex")
                .take()
                .expect("pending read completion")
                .complete(result);
        }
    }

    impl BackingSource for PendingBacking {
        fn get_placeholder(
            &self,
            _request: PlaceholderRequest,
            _completion: BackingCompletion<Option<PlaceholderInfo>>,
        ) -> BackingDispatch<Option<PlaceholderInfo>> {
            BackingDispatch::complete(None)
        }

        fn enumerate_directory(
            &self,
            _request: DirectoryEnumerationRequest,
            _completion: BackingCompletion<Vec<NamespaceEntry>>,
        ) -> BackingDispatch<Vec<NamespaceEntry>> {
            BackingDispatch::complete(Vec::new())
        }

        fn read_file(
            &self,
            _request: FileReadRequest,
            completion: BackingCompletion<FileData>,
        ) -> BackingDispatch<FileData> {
            *self
                .read_completion
                .lock()
                .expect("pending backing mutex") = Some(completion);
            BackingDispatch::pending()
        }
    }

    #[test]
    fn requests_are_owned_for_deferred_backing_work() {
        let request = FileReadRequest::new("dir\\file.bin", 4096, 512);
        assert_eq!(request.path(), std::ffi::OsStr::new("dir\\file.bin"));
        assert_eq!(request.byte_offset(), 4096);
        assert_eq!(request.length(), 512);
        assert_eq!(request.admission(), FileReadAdmission::New);

        let continuation = request.with_admission(FileReadAdmission::Continuation);
        assert_eq!(continuation.admission(), FileReadAdmission::Continuation);
    }

    #[test]
    fn deferred_completion_is_core_owned_and_one_shot() {
        let observed = Arc::new(Mutex::new(None));
        let sink = Arc::clone(&observed);
        let completion = BackingCompletion::new(move |result: BackingResult<FileData>| {
            *sink.lock().expect("completion mutex") = Some(result);
        });

        let backing = PendingBacking::default();
        let source: &dyn BackingSource = &backing;
        let dispatch = source.read_file(FileReadRequest::new("file.bin", 0, 3), completion);
        assert!(matches!(dispatch, BackingDispatch::Pending(None)));
        assert!(observed.lock().expect("completion mutex").is_none());

        backing.finish_read(Ok(FileData::new(vec![1, 2, 3])));

        let result = observed
            .lock()
            .expect("completion mutex")
            .take()
            .expect("completion result")
            .expect("file data");
        assert_eq!(result.as_slice(), &[1, 2, 3]);
    }

    #[test]
    fn backing_errors_remain_domain_values() {
        let error = BackingError::new(BackingErrorKind::Unavailable, "source unavailable");
        assert_eq!(error.kind(), BackingErrorKind::Unavailable);
        assert_eq!(error.to_string(), "source unavailable");
    }
}

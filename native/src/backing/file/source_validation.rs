use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    os::windows::fs::{FileTypeExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
};

use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

use crate::namespace::{EntryKind, PlaceholderInfo};

use super::NativeFileBackingBuildError;

const SOURCE_VALIDATION_MAX_WORKERS: usize = 8;
type SourceObservations = Vec<Result<SourceObservation, String>>;

/// Freeze a regular file's source path before metadata validation and storage.
/// Do not canonicalize: the immutable-source policy must still see and reject
/// a final-component file symlink rather than silently following it.
pub(in crate::backing) fn freeze_source_path(
    virtual_path: &Path,
    placeholder: &PlaceholderInfo,
    source_path: Option<PathBuf>,
) -> Result<Option<PathBuf>, NativeFileBackingBuildError> {
    let Some(source_path) = source_path else {
        return Ok(None);
    };
    if placeholder.metadata().kind() != EntryKind::File
        || placeholder.extended_info().is_some()
        || source_path.is_absolute()
    {
        return Ok(Some(source_path));
    }
    std::path::absolute(&source_path)
        .map(Some)
        .map_err(|error| NativeFileBackingBuildError::SourceUnavailable {
            path: virtual_path.to_path_buf(),
            source_path,
            detail: error.to_string(),
        })
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SourceValidationPolicy {
    Regular,
    Immutable,
}

pub(super) fn validate_sources<'a>(
    entries: impl IntoIterator<Item = (&'a Path, &'a PlaceholderInfo, Option<&'a PathBuf>)>,
) -> Result<(), NativeFileBackingBuildError> {
    validate_sources_with_policy(entries, SourceValidationPolicy::Regular)
}

pub(in crate::backing) fn validate_immutable_sources<'a>(
    entries: impl IntoIterator<Item = (&'a Path, &'a PlaceholderInfo, Option<&'a PathBuf>)>,
) -> Result<(), NativeFileBackingBuildError> {
    validate_sources_with_policy(entries, SourceValidationPolicy::Immutable)
}

fn validate_sources_with_policy<'a>(
    entries: impl IntoIterator<Item = (&'a Path, &'a PlaceholderInfo, Option<&'a PathBuf>)>,
    policy: SourceValidationPolicy,
) -> Result<(), NativeFileBackingBuildError> {
    validate_sources_with_observer(entries, policy, observe_sources)
}

fn validate_sources_with_observer<'a>(
    entries: impl IntoIterator<Item = (&'a Path, &'a PlaceholderInfo, Option<&'a PathBuf>)>,
    policy: SourceValidationPolicy,
    observe: impl FnOnce(&[PathBuf], SourceValidationPolicy) -> SourceObservations,
) -> Result<(), NativeFileBackingBuildError> {
    let _source_validation = crate::perf_trace::perf_span!("source-validation").entered();
    enum Validation {
        None,
        Error(NativeFileBackingBuildError),
        File {
            virtual_path: PathBuf,
            source_path: PathBuf,
            expected: u64,
            source_index: usize,
        },
    }

    let mut source_indexes = HashMap::<PathBuf, usize>::new();
    let mut source_paths = Vec::<PathBuf>::new();
    let mut validations = Vec::new();

    for (virtual_path, placeholder, source_path) in entries {
        let is_symlink = placeholder.extended_info().is_some();
        let is_file = placeholder.metadata().kind() == EntryKind::File;
        let validation = match (is_file, is_symlink, source_path) {
            (true, false, Some(source_path)) => {
                let source_index =
                    *source_indexes
                        .entry(source_path.clone())
                        .or_insert_with(|| {
                            let index = source_paths.len();
                            source_paths.push(source_path.clone());
                            index
                        });
                Validation::File {
                    virtual_path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    expected: placeholder.metadata().file_size(),
                    source_index,
                }
            }
            (true, false, None) => Validation::Error(NativeFileBackingBuildError::MissingSource {
                path: virtual_path.to_path_buf(),
            }),
            (_, _, Some(source_path)) => {
                Validation::Error(NativeFileBackingBuildError::UnexpectedSource {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                })
            }
            (_, _, None) => Validation::None,
        };
        validations.push(validation);
    }

    let observations = observe(&source_paths, policy);
    for validation in validations {
        match validation {
            Validation::None => {}
            Validation::Error(error) => return Err(error),
            Validation::File {
                virtual_path,
                source_path,
                expected,
                source_index,
            } => {
                let observation = &observations[source_index];
                let metadata = observation.as_ref().map_err(|detail| {
                    NativeFileBackingBuildError::SourceUnavailable {
                        path: virtual_path.clone(),
                        source_path: source_path.clone(),
                        detail: detail.clone(),
                    }
                })?;
                if !metadata.is_regular_file(policy) {
                    return Err(NativeFileBackingBuildError::SourceNotRegularFile {
                        path: virtual_path,
                        source_path,
                    });
                }
                if metadata.len != expected {
                    return Err(NativeFileBackingBuildError::SourceSizeMismatch {
                        path: virtual_path,
                        source_path,
                        expected,
                        actual: metadata.len,
                    });
                }
                if policy == SourceValidationPolicy::Immutable && !metadata.is_read_only {
                    return Err(NativeFileBackingBuildError::SourceWritable {
                        path: virtual_path,
                        source_path,
                    });
                }
            }
        }
    }

    Ok(())
}

#[derive(Clone, Copy)]
struct SourceObservation {
    is_file: bool,
    is_symlink_file: bool,
    is_read_only: bool,
    len: u64,
}

impl SourceObservation {
    fn is_regular_file(self, policy: SourceValidationPolicy) -> bool {
        self.is_file && (policy != SourceValidationPolicy::Immutable || !self.is_symlink_file)
    }
}

fn observe_sources(source_paths: &[PathBuf], policy: SourceValidationPolicy) -> SourceObservations {
    if source_paths.is_empty() {
        return Vec::new();
    }

    let workers = thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(SOURCE_VALIDATION_MAX_WORKERS)
        .min(source_paths.len());
    if workers <= 1 {
        return source_paths
            .iter()
            .map(|path| observe_source(path, policy))
            .collect();
    }

    let chunk_size = source_paths.len().div_ceil(workers);
    #[cfg(feature = "perf-trace")]
    let source_validation_span = tracing::Span::current();
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for chunk in source_paths.chunks(chunk_size) {
            #[cfg(feature = "perf-trace")]
            let worker_parent = source_validation_span.clone();
            handles.push(scope.spawn(move || {
                #[cfg(feature = "perf-trace")]
                let _worker_span = crate::perf_trace::perf_span!(
                    parent: &worker_parent,
                    "source-validation-worker"
                )
                .entered();
                chunk
                    .iter()
                    .map(|path| observe_source(path, policy))
                    .collect::<Vec<_>>()
            }));
        }

        let mut observations = Vec::with_capacity(source_paths.len());
        for handle in handles {
            observations.extend(handle.join().expect("source validation worker panicked"));
        }
        observations
    })
}

fn open_source_metadata(
    source_path: &Path,
    policy: SourceValidationPolicy,
) -> std::io::Result<File> {
    // Construction only needs a stable handle for metadata. Requesting
    // dwDesiredAccess=0 avoids file-data read access. Immutable versioned
    // sources open the final component itself so file symlinks are rejected
    // rather than followed as if they were immutable blobs.
    let mut options = OpenOptions::new();
    options.access_mode(0);
    if policy == SourceValidationPolicy::Immutable {
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(source_path)
}

fn observe_source(
    source_path: &Path,
    policy: SourceValidationPolicy,
) -> Result<SourceObservation, String> {
    let file = {
        let _source_open = crate::perf_trace::perf_span!("source-open").entered();
        open_source_metadata(source_path, policy).map_err(|error| error.to_string())?
    };
    let metadata = {
        let _source_metadata = crate::perf_trace::perf_span!("source-metadata").entered();
        file.metadata().map_err(|error| error.to_string())?
    };
    let file_type = metadata.file_type();
    Ok(SourceObservation {
        is_file: metadata.is_file(),
        is_symlink_file: file_type.is_symlink_file(),
        is_read_only: metadata.permissions().readonly(),
        len: metadata.len(),
    })
}

pub(super) fn validate_source(
    virtual_path: &Path,
    placeholder: &PlaceholderInfo,
    source_path: Option<&PathBuf>,
) -> Result<(), NativeFileBackingBuildError> {
    validate_sources(std::iter::once((virtual_path, placeholder, source_path)))
}

#[cfg(test)]
mod tests;

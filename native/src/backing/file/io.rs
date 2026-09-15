use std::{
    fs::File,
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
};

use crate::namespace::{EntryKind, PlaceholderInfo};

use super::super::{BackingError, BackingErrorKind, FileData, FileReadRequest};
use super::NativeFileBackingBuildError;

pub(super) fn read_source(
    source_path: Option<&PathBuf>,
    projected_size: u64,
    request: &FileReadRequest,
) -> Result<FileData, BackingError> {
    let source_path = source_path.ok_or_else(|| {
        BackingError::new(
            BackingErrorKind::InvalidData,
            format!(
                "projected path is not backed by file data: {:?}",
                request.path()
            ),
        )
    })?;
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
            format!(
                "backing source is not a regular file: {}",
                source_path.display()
            ),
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

pub(super) fn validate_source(
    virtual_path: &Path,
    placeholder: &PlaceholderInfo,
    source_path: Option<&PathBuf>,
) -> Result<(), NativeFileBackingBuildError> {
    let is_symlink = placeholder.extended_info().is_some();
    let is_file = placeholder.metadata().kind() == EntryKind::File;

    match (is_file, is_symlink, source_path) {
        (true, false, Some(source_path)) => {
            let file = File::open(source_path).map_err(|error| {
                NativeFileBackingBuildError::SourceUnavailable {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    detail: error.to_string(),
                }
            })?;
            let metadata = file.metadata().map_err(|error| {
                NativeFileBackingBuildError::SourceUnavailable {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    detail: error.to_string(),
                }
            })?;
            if !metadata.is_file() {
                return Err(NativeFileBackingBuildError::SourceNotRegularFile {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                });
            }
            let expected = placeholder.metadata().file_size();
            if metadata.len() != expected {
                return Err(NativeFileBackingBuildError::SourceSizeMismatch {
                    path: virtual_path.to_path_buf(),
                    source_path: source_path.clone(),
                    expected,
                    actual: metadata.len(),
                });
            }
            Ok(())
        }
        (true, false, None) => Err(NativeFileBackingBuildError::MissingSource {
            path: virtual_path.to_path_buf(),
        }),
        (_, _, Some(source_path)) => Err(NativeFileBackingBuildError::UnexpectedSource {
            path: virtual_path.to_path_buf(),
            source_path: source_path.clone(),
        }),
        (_, _, None) => Ok(()),
    }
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

use std::ffi::OsString;

use ::napi::bindgen_prelude::{BigInt, Buffer};
use napi_derive::napi;

use crate::{
    backing::{BackingError, BackingErrorKind, FileData},
    namespace::{
        EntryKind, EntryMetadata, MutationBlockers, NamespaceEntry, OnDiskState, PlaceholderInfo,
        StateMutationResult, UpdatePolicy,
    },
    provider::ProviderStartOptions,
    windows::{
        PlaceholderAlternateDataStream, PlaceholderAuxiliaryData, PlaceholderExtendedAttribute,
        PlaceholderVersion,
    },
};

#[napi(object)]
pub struct NativeProviderStartOptions {
    pub use_negative_path_cache: bool,
    pub pool_thread_count: u32,
    pub concurrent_thread_count: u32,
}

impl NativeProviderStartOptions {
    pub(crate) const fn into_core(self) -> ProviderStartOptions {
        ProviderStartOptions::new(
            self.use_negative_path_cache,
            self.pool_thread_count,
            self.concurrent_thread_count,
        )
    }
}

#[napi(object)]
pub struct NativeVirtualizationInstanceInfo {
    pub instance_id: Buffer,
    pub write_alignment: u32,
}

#[napi(object)]
pub struct NativeOnDiskState {
    pub placeholder: bool,
    pub hydrated_placeholder: bool,
    pub dirty_placeholder: bool,
    pub full: bool,
    pub tombstone: bool,
}

impl NativeOnDiskState {
    pub(crate) const fn from_core(state: OnDiskState) -> Self {
        Self {
            placeholder: state.is_placeholder(),
            hydrated_placeholder: state.is_hydrated_placeholder(),
            dirty_placeholder: state.is_dirty_placeholder(),
            full: state.is_full(),
            tombstone: state.is_tombstone(),
        }
    }
}

#[napi(object)]
pub struct NativeUpdatePolicy {
    pub allow_dirty_metadata: bool,
    pub allow_dirty_data: bool,
    pub allow_tombstone: bool,
    pub allow_read_only: bool,
}

impl NativeUpdatePolicy {
    pub(crate) const fn into_core(self) -> UpdatePolicy {
        UpdatePolicy::new()
            .with_dirty_metadata(self.allow_dirty_metadata)
            .with_dirty_data(self.allow_dirty_data)
            .with_tombstone(self.allow_tombstone)
            .with_read_only(self.allow_read_only)
    }
}

#[napi(object)]
pub struct NativeMutationBlockers {
    pub dirty_metadata: bool,
    pub dirty_data: bool,
    pub tombstone: bool,
    pub read_only: bool,
}

impl NativeMutationBlockers {
    const fn from_core(blockers: MutationBlockers) -> Self {
        Self {
            dirty_metadata: blockers.dirty_metadata(),
            dirty_data: blockers.dirty_data(),
            tombstone: blockers.tombstone(),
            read_only: blockers.read_only(),
        }
    }
}

#[napi(object)]
pub struct NativeCachedItemMutationResult {
    pub applied: bool,
    pub blockers: Option<NativeMutationBlockers>,
}

impl NativeCachedItemMutationResult {
    pub(crate) const fn from_core(result: StateMutationResult) -> Self {
        match result {
            StateMutationResult::Applied => Self {
                applied: true,
                blockers: None,
            },
            StateMutationResult::Blocked(blockers) => Self {
                applied: false,
                blockers: Some(NativeMutationBlockers::from_core(blockers)),
            },
        }
    }
}

#[napi(object)]
pub struct NativePlaceholderRequest {
    pub request_id: BigInt,
    pub path: OsString,
}

#[napi(object)]
pub struct NativeDirectoryEnumerationRequest {
    pub request_id: BigInt,
    pub path: OsString,
}

#[napi(object)]
pub struct NativeFileReadRequest {
    pub request_id: BigInt,
    pub path: OsString,
    pub byte_offset: BigInt,
    pub length: u32,
}

#[napi(object)]
pub struct NativeEntryMetadata {
    pub is_directory: bool,
    pub file_size: BigInt,
    pub creation_time: BigInt,
    pub last_access_time: BigInt,
    pub last_write_time: BigInt,
    pub change_time: BigInt,
    pub file_attributes: u32,
}

#[napi(object)]
pub struct NativeExtendedAttribute {
    pub name: String,
    pub value: Buffer,
    pub required: bool,
}

#[napi(object)]
pub struct NativeAlternateDataStream {
    pub name: OsString,
    pub size: BigInt,
    pub allocation_size: BigInt,
}

#[napi(object)]
pub struct NativePlaceholderInfo {
    pub metadata: NativeEntryMetadata,
    pub provider_id: Buffer,
    pub content_id: Buffer,
    pub extended_attributes: Option<Vec<NativeExtendedAttribute>>,
    pub security_descriptor: Option<Buffer>,
    pub alternate_data_streams: Option<Vec<NativeAlternateDataStream>>,
    pub symlink_target: Option<OsString>,
}

#[napi(object)]
pub struct NativeNamespaceEntry {
    pub name: OsString,
    pub metadata: NativeEntryMetadata,
    pub symlink_target: Option<OsString>,
}

#[napi(string_enum)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeBackingErrorKind {
    NotFound,
    AccessDenied,
    InvalidData,
    Cancelled,
    Unavailable,
    Other,
}

#[napi(object)]
pub struct NativeBackingError {
    pub kind: NativeBackingErrorKind,
    pub message: String,
}

impl NativeEntryMetadata {
    fn into_core(self) -> Result<EntryMetadata, BackingError> {
        let file_size = bigint_u64(&self.file_size, "fileSize")?;
        let creation_time = bigint_i64(&self.creation_time, "creationTime")?;
        let last_access_time = bigint_i64(&self.last_access_time, "lastAccessTime")?;
        let last_write_time = bigint_i64(&self.last_write_time, "lastWriteTime")?;
        let change_time = bigint_i64(&self.change_time, "changeTime")?;
        let kind = if self.is_directory {
            EntryKind::Directory
        } else {
            EntryKind::File
        };

        EntryMetadata::new(
            kind,
            file_size,
            creation_time,
            last_access_time,
            last_write_time,
            change_time,
            self.file_attributes,
        )
        .map_err(|error| invalid_data(format!("invalid entry metadata: {error:?}")))
    }
}

impl NativePlaceholderInfo {
    pub(crate) fn into_core(self) -> Result<PlaceholderInfo, BackingError> {
        let metadata = self.metadata.into_core()?;
        let version = PlaceholderVersion::new(
            exact_version_id(self.provider_id, "providerId")?,
            exact_version_id(self.content_id, "contentId")?,
        );
        let extended_attributes = self
            .extended_attributes
            .unwrap_or_default()
            .into_iter()
            .map(|attribute| {
                PlaceholderExtendedAttribute::new(
                    attribute.name,
                    attribute.value.to_vec(),
                    attribute.required,
                )
                .map_err(|error| invalid_data(format!("invalid extended attribute: {error:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let alternate_data_streams = self
            .alternate_data_streams
            .unwrap_or_default()
            .into_iter()
            .map(|stream| {
                let size = bigint_u64(&stream.size, "alternateDataStreams.size")?;
                let allocation_size = bigint_u64(
                    &stream.allocation_size,
                    "alternateDataStreams.allocationSize",
                )?;
                PlaceholderAlternateDataStream::new(stream.name, size, allocation_size).map_err(
                    |error| invalid_data(format!("invalid alternate data stream: {error:?}")),
                )
            })
            .collect::<Result<Vec<_>, BackingError>>()?;
        let auxiliary_data = PlaceholderAuxiliaryData::new(
            extended_attributes,
            self.security_descriptor.map(|value| value.to_vec()),
            alternate_data_streams,
        )
        .map_err(|error| invalid_data(format!("invalid placeholder variable data: {error:?}")))?;

        let placeholder = match self.symlink_target {
            Some(target) => PlaceholderInfo::symlink(metadata, version, target)
                .map_err(|error| invalid_data(format!("invalid symlink target: {error:?}")))?,
            None => PlaceholderInfo::new(metadata, version),
        };
        Ok(placeholder.with_auxiliary_data(auxiliary_data))
    }
}

impl NativeNamespaceEntry {
    pub(crate) fn into_core(self) -> Result<NamespaceEntry, BackingError> {
        let metadata = self.metadata.into_core()?;
        match self.symlink_target {
            Some(target) => NamespaceEntry::symlink(self.name, metadata, target)
                .map_err(|error| invalid_data(format!("invalid namespace entry: {error:?}"))),
            None => NamespaceEntry::new(self.name, metadata)
                .map_err(|error| invalid_data(format!("invalid namespace entry: {error:?}"))),
        }
    }
}

impl NativeBackingError {
    pub(crate) fn into_core(self) -> BackingError {
        BackingError::new(self.kind.into_core(), self.message)
    }
}

impl NativeBackingErrorKind {
    const fn into_core(self) -> BackingErrorKind {
        match self {
            Self::NotFound => BackingErrorKind::NotFound,
            Self::AccessDenied => BackingErrorKind::AccessDenied,
            Self::InvalidData => BackingErrorKind::InvalidData,
            Self::Cancelled => BackingErrorKind::Cancelled,
            Self::Unavailable => BackingErrorKind::Unavailable,
            Self::Other => BackingErrorKind::Other,
        }
    }
}

pub(crate) fn file_data_from_buffer(buffer: Buffer) -> FileData {
    FileData::new(buffer.to_vec())
}

fn exact_version_id(buffer: Buffer, field: &str) -> Result<[u8; 128], BackingError> {
    buffer.as_ref().try_into().map_err(|_| {
        invalid_data(format!(
            "{field} must contain exactly 128 bytes, got {}",
            buffer.len()
        ))
    })
}

fn bigint_u64(value: &BigInt, field: &str) -> Result<u64, BackingError> {
    let (negative, value, lossless) = value.get_u64();
    if negative || !lossless {
        return Err(invalid_data(format!(
            "{field} must be an unsigned 64-bit integer"
        )));
    }
    Ok(value)
}

fn bigint_i64(value: &BigInt, field: &str) -> Result<i64, BackingError> {
    let (value, lossless) = value.get_i64();
    if !lossless {
        return Err(invalid_data(format!(
            "{field} must be a signed 64-bit integer"
        )));
    }
    Ok(value)
}

fn invalid_data(message: impl Into<String>) -> BackingError {
    BackingError::new(BackingErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bigint(value: u64) -> BigInt {
        BigInt::from(value)
    }

    fn signed_bigint(value: i64) -> BigInt {
        BigInt::from(value)
    }

    fn metadata(is_directory: bool, file_size: u64) -> NativeEntryMetadata {
        NativeEntryMetadata {
            is_directory,
            file_size: bigint(file_size),
            creation_time: signed_bigint(1),
            last_access_time: signed_bigint(2),
            last_write_time: signed_bigint(3),
            change_time: signed_bigint(4),
            file_attributes: 0x20,
        }
    }

    #[test]
    fn placeholder_ids_are_never_truncated() {
        let result = NativePlaceholderInfo {
            metadata: metadata(false, 1),
            provider_id: Buffer::from(vec![1; 127]),
            content_id: Buffer::from(vec![2; 128]),
            extended_attributes: None,
            security_descriptor: None,
            alternate_data_streams: None,
            symlink_target: None,
        }
        .into_core();

        let error = result.expect_err("short provider id must fail");
        assert_eq!(error.kind(), BackingErrorKind::InvalidData);
        assert!(error.to_string().contains("exactly 128 bytes"));
    }

    #[test]
    fn namespace_conversion_reuses_core_validation() {
        let result = NativeNamespaceEntry {
            name: OsString::from("nested\\file.txt"),
            metadata: metadata(false, 1),
            symlink_target: None,
        }
        .into_core();

        let error = result.expect_err("enumeration values are child names, not paths");
        assert_eq!(error.kind(), BackingErrorKind::InvalidData);
    }

    #[test]
    fn backing_error_kind_is_preserved() {
        let error = NativeBackingError {
            kind: NativeBackingErrorKind::AccessDenied,
            message: "denied".to_owned(),
        }
        .into_core();

        assert_eq!(error.kind(), BackingErrorKind::AccessDenied);
        assert_eq!(error.to_string(), "denied");
    }
}

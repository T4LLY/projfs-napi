use std::{
    ffi::{OsStr, OsString},
    mem::size_of,
    os::windows::ffi::OsStrExt,
};

use super::{PlaceholderVariableDataError, align_up};

pub(super) const FILE_STREAM_INFORMATION_HEADER_SIZE: usize = 24;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlaceholderAlternateDataStream {
    name: OsString,
    size: i64,
    allocation_size: i64,
}

impl PlaceholderAlternateDataStream {
    pub(crate) fn new(
        name: impl Into<OsString>,
        size: u64,
        allocation_size: u64,
    ) -> std::result::Result<Self, PlaceholderVariableDataError> {
        let name = name.into();
        validate_stream_name(&name)?;
        let size = i64::try_from(size)
            .map_err(|_| PlaceholderVariableDataError::StreamSizeOutOfRange)?;
        let allocation_size = i64::try_from(allocation_size)
            .map_err(|_| PlaceholderVariableDataError::StreamAllocationSizeOutOfRange)?;
        Ok(Self {
            name,
            size,
            allocation_size,
        })
    }
}

fn validate_stream_name(name: &OsStr) -> std::result::Result<(), PlaceholderVariableDataError> {
    if name.is_empty() {
        return Err(PlaceholderVariableDataError::StreamNameEmpty);
    }
    for unit in name.encode_wide() {
        match unit {
            0 => return Err(PlaceholderVariableDataError::StreamNameInteriorNul),
            value if value == b':' as u16 || value == b'\\' as u16 || value == b'/' as u16 => {
                return Err(PlaceholderVariableDataError::StreamNameContainsSeparator);
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn encoded_stream_size(
    streams: &[PlaceholderAlternateDataStream],
) -> std::result::Result<usize, PlaceholderVariableDataError> {
    let mut total = 0usize;
    for (index, stream) in streams.iter().enumerate() {
        let name_units = full_stream_name(&stream.name).len();
        let entry_size = FILE_STREAM_INFORMATION_HEADER_SIZE
            .checked_add(
                name_units
                    .checked_mul(size_of::<u16>())
                    .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?,
            )
            .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
        let entry_size = if index + 1 == streams.len() {
            entry_size
        } else {
            align_up(entry_size, 8).ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?
        };
        total = total
            .checked_add(entry_size)
            .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
    }
    Ok(total)
}

pub(super) fn encode_alternate_data_streams(streams: &[PlaceholderAlternateDataStream]) -> Vec<u8> {
    let size = encoded_stream_size(streams).expect("validated placeholder stream size");
    let mut output = vec![0u8; size];
    let mut cursor = 0usize;
    for (index, stream) in streams.iter().enumerate() {
        let name = full_stream_name(&stream.name);
        let name_size = name.len() * size_of::<u16>();
        let raw_size = FILE_STREAM_INFORMATION_HEADER_SIZE + name_size;
        let entry_size = if index + 1 == streams.len() {
            raw_size
        } else {
            align_up(raw_size, 8).expect("validated stream alignment")
        };
        let next = if index + 1 == streams.len() {
            0
        } else {
            entry_size as u32
        };
        output[cursor..cursor + 4].copy_from_slice(&next.to_le_bytes());
        output[cursor + 4..cursor + 8].copy_from_slice(&(name_size as u32).to_le_bytes());
        output[cursor + 8..cursor + 16].copy_from_slice(&stream.size.to_le_bytes());
        output[cursor + 16..cursor + 24].copy_from_slice(&stream.allocation_size.to_le_bytes());
        let mut name_cursor = cursor + FILE_STREAM_INFORMATION_HEADER_SIZE;
        for unit in name {
            output[name_cursor..name_cursor + 2].copy_from_slice(&unit.to_le_bytes());
            name_cursor += 2;
        }
        cursor += entry_size;
    }
    output
}

fn full_stream_name(name: &OsStr) -> Vec<u16> {
    let mut output = Vec::with_capacity(name.encode_wide().count() + 7);
    output.push(b':' as u16);
    output.extend(name.encode_wide());
    output.extend(":$DATA".encode_utf16());
    output
}

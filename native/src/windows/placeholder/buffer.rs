use std::{
    alloc::{alloc_zeroed, dealloc, Layout},
    mem::{align_of, offset_of, size_of},
    ptr::{copy_nonoverlapping, write, NonNull},
};

use windows_sys::Win32::Storage::ProjectedFileSystem::PRJ_PLACEHOLDER_INFO;

use super::{
    align_up,
    extended_attributes::{encode_extended_attributes, encoded_ea_size},
    streams::{encode_alternate_data_streams, encoded_stream_size},
    PlaceholderAlternateDataStream, PlaceholderAuxiliaryData, PlaceholderExtendedAttribute,
    PlaceholderVariableDataError,
};
use crate::windows::{FileBasicInfo, PlaceholderVersion, ProjectedFsError, Result};

pub(super) const VARIABLE_DATA_OFFSET: usize = offset_of!(PRJ_PLACEHOLDER_INFO, VariableData);

pub(crate) struct PlaceholderInfoBuffer {
    allocation: NonNull<u8>,
    layout: Layout,
    size: u32,
}

impl PlaceholderInfoBuffer {
    pub(crate) fn new(
        file_basic_info: FileBasicInfo,
        version: &PlaceholderVersion,
        auxiliary: &PlaceholderAuxiliaryData,
        serialized_destination_size_bytes: usize,
    ) -> Result<Self> {
        let ea = encode_extended_attributes(&auxiliary.extended_attributes);
        let streams = encode_alternate_data_streams(&auxiliary.alternate_data_streams);
        let descriptor = auxiliary.security_descriptor.as_deref();

        let mut cursor = VARIABLE_DATA_OFFSET;
        let ea_offset = reserve_region(&mut cursor, 4, ea.len());
        // The tested Windows runtime serializes the NUL-terminated destination
        // path immediately before placeholder data when handing security
        // metadata to prjflt.sys. The descriptor's effective message address
        // must be 4-byte aligned or the driver returns ERROR_NOACCESS.
        let security_offset = reserve_region_with_prefix_alignment(
            &mut cursor,
            serialized_destination_size_bytes,
            4,
            descriptor.map_or(0, <[u8]>::len),
        );
        let streams_offset = reserve_region(&mut cursor, 8, streams.len());
        let allocation_size = cursor.max(size_of::<PRJ_PLACEHOLDER_INFO>());
        let size =
            u32::try_from(allocation_size).map_err(|_| ProjectedFsError::AllocationFailed {
                operation: "PRJ_PLACEHOLDER_INFO",
                size: allocation_size,
            })?;

        let layout = Layout::from_size_align(allocation_size, align_of::<PRJ_PLACEHOLDER_INFO>())
            .expect("PRJ_PLACEHOLDER_INFO layout is valid");
        let allocation = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(
            ProjectedFsError::AllocationFailed {
                operation: "PRJ_PLACEHOLDER_INFO",
                size: allocation_size,
            },
        )?;

        // SAFETY: `allocation` is aligned for PRJ_PLACEHOLDER_INFO and large
        // enough for the fixed structure plus every variable-data region.
        unsafe {
            write(
                allocation.as_ptr().cast::<PRJ_PLACEHOLDER_INFO>(),
                PRJ_PLACEHOLDER_INFO::default(),
            );
            let raw = &mut *allocation.as_ptr().cast::<PRJ_PLACEHOLDER_INFO>();
            raw.FileBasicInfo = file_basic_info.to_raw();
            raw.VersionInfo = version.to_raw();

            if let Some(offset) = ea_offset {
                raw.EaInformation.EaBufferSize = ea.len() as u32;
                raw.EaInformation.OffsetToFirstEa = offset as u32;
                copy_nonoverlapping(ea.as_ptr(), allocation.as_ptr().add(offset), ea.len());
            }
            if let (Some(offset), Some(descriptor)) = (security_offset, descriptor) {
                raw.SecurityInformation.SecurityBufferSize = descriptor.len() as u32;
                raw.SecurityInformation.OffsetToSecurityDescriptor = offset as u32;
                copy_nonoverlapping(
                    descriptor.as_ptr(),
                    allocation.as_ptr().add(offset),
                    descriptor.len(),
                );
            }
            if let Some(offset) = streams_offset {
                raw.StreamsInformation.StreamsInfoBufferSize = streams.len() as u32;
                raw.StreamsInformation.OffsetToFirstStreamInfo = offset as u32;
                copy_nonoverlapping(
                    streams.as_ptr(),
                    allocation.as_ptr().add(offset),
                    streams.len(),
                );
            }
        }

        Ok(Self {
            allocation,
            layout,
            size,
        })
    }

    pub(crate) fn as_ptr(&self) -> *const PRJ_PLACEHOLDER_INFO {
        self.allocation.as_ptr().cast::<PRJ_PLACEHOLDER_INFO>()
    }

    pub(crate) const fn size(&self) -> u32 {
        self.size
    }
}

impl Drop for PlaceholderInfoBuffer {
    fn drop(&mut self) {
        // SAFETY: the allocation was created with this exact layout and is
        // owned exclusively by this buffer.
        unsafe { dealloc(self.allocation.as_ptr(), self.layout) };
    }
}

pub(super) fn validate_total_size(
    extended_attributes: &[PlaceholderExtendedAttribute],
    security_descriptor: Option<&[u8]>,
    streams: &[PlaceholderAlternateDataStream],
) -> std::result::Result<(), PlaceholderVariableDataError> {
    let ea_size = encoded_ea_size(extended_attributes)?;
    let stream_size = encoded_stream_size(streams)?;
    let mut cursor = VARIABLE_DATA_OFFSET;
    cursor = checked_reserve(cursor, 4, ea_size)?;
    cursor = checked_reserve(cursor, 4, security_descriptor.map_or(0, <[u8]>::len))?;
    cursor = checked_reserve(cursor, 8, stream_size)?;
    let cursor = cursor.max(size_of::<PRJ_PLACEHOLDER_INFO>());
    if cursor > u32::MAX as usize {
        return Err(PlaceholderVariableDataError::TotalSizeOutOfRange);
    }
    Ok(())
}

fn reserve_region(cursor: &mut usize, alignment: usize, size: usize) -> Option<usize> {
    if size == 0 {
        return None;
    }
    let offset = align_up(*cursor, alignment).expect("validated placeholder region alignment");
    *cursor = offset
        .checked_add(size)
        .expect("validated placeholder region size");
    Some(offset)
}

fn reserve_region_with_prefix_alignment(
    cursor: &mut usize,
    prefix_size: usize,
    alignment: usize,
    size: usize,
) -> Option<usize> {
    if size == 0 {
        return None;
    }
    let combined = prefix_size
        .checked_add(*cursor)
        .expect("validated placeholder prefix size");
    let aligned = align_up(combined, alignment).expect("validated placeholder region alignment");
    let offset = aligned
        .checked_sub(prefix_size)
        .expect("aligned placeholder offset cannot precede the buffer");
    *cursor = offset
        .checked_add(size)
        .expect("validated placeholder region size");
    Some(offset)
}

fn checked_reserve(
    cursor: usize,
    alignment: usize,
    size: usize,
) -> std::result::Result<usize, PlaceholderVariableDataError> {
    if size == 0 {
        return Ok(cursor);
    }
    let offset =
        align_up(cursor, alignment).ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
    offset
        .checked_add(size)
        .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)
}

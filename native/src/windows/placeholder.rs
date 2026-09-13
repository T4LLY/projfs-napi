use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    ffi::{OsStr, OsString},
    mem::{align_of, offset_of, size_of},
    os::windows::ffi::OsStrExt,
    ptr::{NonNull, copy_nonoverlapping, write},
};

use windows_sys::Win32::Storage::ProjectedFileSystem::PRJ_PLACEHOLDER_INFO;

use super::{FileBasicInfo, PlaceholderVersion, ProjectedFsError, Result};

const FILE_NEED_EA: u8 = 0x80;
const SECURITY_DESCRIPTOR_REVISION: u8 = 1;
const SE_SELF_RELATIVE: u16 = 0x8000;
const SECURITY_DESCRIPTOR_RELATIVE_SIZE: usize = 20;
const ACL_HEADER_SIZE: usize = 8;
const ACE_HEADER_SIZE: usize = 4;
const SID_HEADER_SIZE: usize = 8;
const SID_MAX_SUB_AUTHORITIES: usize = 15;
const FILE_FULL_EA_INFORMATION_HEADER_SIZE: usize = 8;
const FILE_STREAM_INFORMATION_HEADER_SIZE: usize = 24;
const VARIABLE_DATA_OFFSET: usize = offset_of!(PRJ_PLACEHOLDER_INFO, VariableData);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlaceholderExtendedAttribute {
    name: Vec<u8>,
    value: Vec<u8>,
    required: bool,
}

impl PlaceholderExtendedAttribute {
    pub(crate) fn new(
        name: impl Into<String>,
        value: Vec<u8>,
        required: bool,
    ) -> std::result::Result<Self, PlaceholderVariableDataError> {
        let name = name.into();
        let name = name.into_bytes();
        validate_ea_name(&name)?;
        if value.len() > u16::MAX as usize {
            return Err(PlaceholderVariableDataError::ExtendedAttributeValueTooLong);
        }
        Ok(Self {
            name,
            value,
            required,
        })
    }
}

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

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PlaceholderAuxiliaryData {
    extended_attributes: Vec<PlaceholderExtendedAttribute>,
    security_descriptor: Option<Vec<u8>>,
    alternate_data_streams: Vec<PlaceholderAlternateDataStream>,
}

impl PlaceholderAuxiliaryData {
    pub(crate) fn new(
        extended_attributes: Vec<PlaceholderExtendedAttribute>,
        security_descriptor: Option<Vec<u8>>,
        alternate_data_streams: Vec<PlaceholderAlternateDataStream>,
    ) -> std::result::Result<Self, PlaceholderVariableDataError> {
        if let Some(descriptor) = security_descriptor.as_deref() {
            validate_security_descriptor(descriptor)?;
        }
        validate_total_size(
            &extended_attributes,
            security_descriptor.as_deref(),
            &alternate_data_streams,
        )?;
        Ok(Self {
            extended_attributes,
            security_descriptor,
            alternate_data_streams,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlaceholderVariableDataError {
    ExtendedAttributeNameEmpty,
    ExtendedAttributeNameTooLong,
    ExtendedAttributeNameNotAscii,
    ExtendedAttributeNameInvalidCharacter,
    ExtendedAttributeValueTooLong,
    SecurityDescriptorTooShort,
    SecurityDescriptorInvalidRevision,
    SecurityDescriptorNotSelfRelative,
    SecurityDescriptorOffsetOutOfRange,
    SecurityDescriptorInvalidSid,
    SecurityDescriptorInvalidAcl,
    StreamNameEmpty,
    StreamNameContainsSeparator,
    StreamNameInteriorNul,
    StreamSizeOutOfRange,
    StreamAllocationSizeOutOfRange,
    TotalSizeOutOfRange,
}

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
    ) -> Result<Self> {
        let ea = encode_extended_attributes(&auxiliary.extended_attributes);
        let streams = encode_alternate_data_streams(&auxiliary.alternate_data_streams);
        let descriptor = auxiliary.security_descriptor.as_deref();

        let mut cursor = VARIABLE_DATA_OFFSET;
        let ea_offset = reserve_region(&mut cursor, 4, ea.len());
        let security_offset = reserve_region(&mut cursor, 4, descriptor.map_or(0, <[u8]>::len));
        let streams_offset = reserve_region(&mut cursor, 8, streams.len());
        let allocation_size = cursor.max(size_of::<PRJ_PLACEHOLDER_INFO>());
        let size = u32::try_from(allocation_size).map_err(|_| ProjectedFsError::AllocationFailed {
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

fn validate_ea_name(name: &[u8]) -> std::result::Result<(), PlaceholderVariableDataError> {
    if name.is_empty() {
        return Err(PlaceholderVariableDataError::ExtendedAttributeNameEmpty);
    }
    if name.len() >= u8::MAX as usize {
        return Err(PlaceholderVariableDataError::ExtendedAttributeNameTooLong);
    }
    if !name.is_ascii() {
        return Err(PlaceholderVariableDataError::ExtendedAttributeNameNotAscii);
    }
    const INVALID: &[u8] = b"\\/:*?\"<>|,+=[];";
    if name
        .iter()
        .any(|byte| *byte < 0x20 || INVALID.contains(byte))
    {
        return Err(PlaceholderVariableDataError::ExtendedAttributeNameInvalidCharacter);
    }
    Ok(())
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

fn validate_security_descriptor(
    descriptor: &[u8],
) -> std::result::Result<(), PlaceholderVariableDataError> {
    if descriptor.len() < SECURITY_DESCRIPTOR_RELATIVE_SIZE {
        return Err(PlaceholderVariableDataError::SecurityDescriptorTooShort);
    }
    if descriptor[0] != SECURITY_DESCRIPTOR_REVISION {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidRevision);
    }
    let control = read_u16(descriptor, 2);
    if control & SE_SELF_RELATIVE == 0 {
        return Err(PlaceholderVariableDataError::SecurityDescriptorNotSelfRelative);
    }

    for offset_field in [4usize, 8] {
        let offset = read_u32(descriptor, offset_field) as usize;
        if offset != 0 {
            validate_relative_offset(descriptor, offset)?;
            validate_sid(descriptor, offset)?;
        }
    }
    for offset_field in [12usize, 16] {
        let offset = read_u32(descriptor, offset_field) as usize;
        if offset != 0 {
            validate_relative_offset(descriptor, offset)?;
            validate_acl(descriptor, offset)?;
        }
    }
    Ok(())
}

fn validate_relative_offset(
    descriptor: &[u8],
    offset: usize,
) -> std::result::Result<(), PlaceholderVariableDataError> {
    if offset < SECURITY_DESCRIPTOR_RELATIVE_SIZE || offset >= descriptor.len() {
        return Err(PlaceholderVariableDataError::SecurityDescriptorOffsetOutOfRange);
    }
    Ok(())
}

fn validate_sid(
    descriptor: &[u8],
    offset: usize,
) -> std::result::Result<(), PlaceholderVariableDataError> {
    let Some(header_end) = offset.checked_add(SID_HEADER_SIZE) else {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidSid);
    };
    if header_end > descriptor.len() || descriptor[offset] != 1 {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidSid);
    }
    let sub_authority_count = descriptor[offset + 1] as usize;
    if sub_authority_count > SID_MAX_SUB_AUTHORITIES {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidSid);
    }
    let sid_size = SID_HEADER_SIZE + sub_authority_count * size_of::<u32>();
    if offset
        .checked_add(sid_size)
        .is_none_or(|end| end > descriptor.len())
    {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidSid);
    }
    Ok(())
}

fn validate_acl(
    descriptor: &[u8],
    offset: usize,
) -> std::result::Result<(), PlaceholderVariableDataError> {
    let Some(header_end) = offset.checked_add(ACL_HEADER_SIZE) else {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    };
    if header_end > descriptor.len() {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    }
    let acl_size = read_u16(descriptor, offset + 2) as usize;
    let ace_count = read_u16(descriptor, offset + 4) as usize;
    if acl_size < ACL_HEADER_SIZE {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    }
    let Some(acl_end) = offset.checked_add(acl_size) else {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    };
    if acl_end > descriptor.len() {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    }

    let mut cursor = offset + ACL_HEADER_SIZE;
    for _ in 0..ace_count {
        if cursor
            .checked_add(ACE_HEADER_SIZE)
            .is_none_or(|end| end > acl_end)
        {
            return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
        }
        let ace_size = read_u16(descriptor, cursor + 2) as usize;
        if ace_size < ACE_HEADER_SIZE {
            return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
        }
        cursor = cursor
            .checked_add(ace_size)
            .filter(|end| *end <= acl_end)
            .ok_or(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl)?;
    }
    if cursor > acl_end {
        return Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
    }
    Ok(())
}

fn validate_total_size(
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

fn encoded_ea_size(
    attributes: &[PlaceholderExtendedAttribute],
) -> std::result::Result<usize, PlaceholderVariableDataError> {
    let mut total = 0usize;
    for (index, attribute) in attributes.iter().enumerate() {
        let entry_size = FILE_FULL_EA_INFORMATION_HEADER_SIZE
            .checked_add(attribute.name.len())
            .and_then(|value| value.checked_add(1))
            .and_then(|value| value.checked_add(attribute.value.len()))
            .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
        let entry_size = if index + 1 == attributes.len() {
            entry_size
        } else {
            align_up(entry_size, 4).ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?
        };
        total = total
            .checked_add(entry_size)
            .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
    }
    Ok(total)
}

fn encoded_stream_size(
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

fn encode_extended_attributes(attributes: &[PlaceholderExtendedAttribute]) -> Vec<u8> {
    let size = encoded_ea_size(attributes).expect("validated placeholder EA size");
    let mut output = vec![0u8; size];
    let mut cursor = 0usize;
    for (index, attribute) in attributes.iter().enumerate() {
        let raw_size = FILE_FULL_EA_INFORMATION_HEADER_SIZE
            + attribute.name.len()
            + 1
            + attribute.value.len();
        let entry_size = if index + 1 == attributes.len() {
            raw_size
        } else {
            align_up(raw_size, 4).expect("validated EA alignment")
        };
        let next = if index + 1 == attributes.len() {
            0
        } else {
            entry_size as u32
        };
        output[cursor..cursor + 4].copy_from_slice(&next.to_le_bytes());
        output[cursor + 4] = if attribute.required { FILE_NEED_EA } else { 0 };
        output[cursor + 5] = attribute.name.len() as u8;
        output[cursor + 6..cursor + 8]
            .copy_from_slice(&(attribute.value.len() as u16).to_le_bytes());
        let name_start = cursor + FILE_FULL_EA_INFORMATION_HEADER_SIZE;
        output[name_start..name_start + attribute.name.len()].copy_from_slice(&attribute.name);
        let value_start = name_start + attribute.name.len() + 1;
        output[value_start..value_start + attribute.value.len()]
            .copy_from_slice(&attribute.value);
        cursor += entry_size;
    }
    output
}

fn encode_alternate_data_streams(streams: &[PlaceholderAlternateDataStream]) -> Vec<u8> {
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

fn checked_reserve(
    cursor: usize,
    alignment: usize,
    size: usize,
) -> std::result::Result<usize, PlaceholderVariableDataError> {
    if size == 0 {
        return Ok(cursor);
    }
    let offset = align_up(cursor, alignment)
        .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)?;
    offset
        .checked_add(size)
        .ok_or(PlaceholderVariableDataError::TotalSizeOutOfRange)
}

fn align_up(value: usize, alignment: usize) -> Option<usize> {
    debug_assert!(alignment.is_power_of_two());
    value
        .checked_add(alignment - 1)
        .map(|value| value & !(alignment - 1))
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_auxiliary_data_keeps_optional_sections_zeroed() {
        let buffer = PlaceholderInfoBuffer::new(
            FileBasicInfo::new(false, 42, 1, 2, 3, 4, 0x20),
            &PlaceholderVersion::new([0x11; 128], [0x22; 128]),
            &PlaceholderAuxiliaryData::default(),
        )
        .expect("placeholder buffer");
        // SAFETY: the buffer owns a fully initialized PRJ_PLACEHOLDER_INFO for
        // the duration of this assertion.
        let raw = unsafe { &*buffer.as_ptr() };
        assert_eq!(buffer.size() as usize, size_of::<PRJ_PLACEHOLDER_INFO>());
        assert_eq!(raw.EaInformation.EaBufferSize, 0);
        assert_eq!(raw.EaInformation.OffsetToFirstEa, 0);
        assert_eq!(raw.SecurityInformation.SecurityBufferSize, 0);
        assert_eq!(raw.SecurityInformation.OffsetToSecurityDescriptor, 0);
        assert_eq!(raw.StreamsInformation.StreamsInfoBufferSize, 0);
        assert_eq!(raw.StreamsInformation.OffsetToFirstStreamInfo, 0);
        assert_eq!(raw.VersionInfo.ProviderID, [0x11; 128]);
        assert_eq!(raw.VersionInfo.ContentID, [0x22; 128]);
    }

    #[test]
    fn placeholder_buffer_uses_variable_data_offsets_and_required_alignment() {
        let descriptor = {
            let mut value = vec![0u8; SECURITY_DESCRIPTOR_RELATIVE_SIZE];
            value[0] = SECURITY_DESCRIPTOR_REVISION;
            value[2..4].copy_from_slice(&SE_SELF_RELATIVE.to_le_bytes());
            value
        };
        let auxiliary = PlaceholderAuxiliaryData::new(
            vec![PlaceholderExtendedAttribute::new("A", vec![1, 2], true).expect("EA")],
            Some(descriptor.clone()),
            vec![PlaceholderAlternateDataStream::new("meta", 3, 8).expect("stream")],
        )
        .expect("auxiliary data");
        let buffer = PlaceholderInfoBuffer::new(
            FileBasicInfo::new(false, 42, 1, 2, 3, 4, 0x20),
            &PlaceholderVersion::new([0x11; 128], [0x22; 128]),
            &auxiliary,
        )
        .expect("placeholder buffer");
        // SAFETY: the buffer owns a fully initialized PRJ_PLACEHOLDER_INFO and
        // all offsets below were produced by the same buffer builder.
        let raw = unsafe { &*buffer.as_ptr() };
        let ea_offset = raw.EaInformation.OffsetToFirstEa as usize;
        let security_offset = raw.SecurityInformation.OffsetToSecurityDescriptor as usize;
        let streams_offset = raw.StreamsInformation.OffsetToFirstStreamInfo as usize;
        assert_eq!(ea_offset, VARIABLE_DATA_OFFSET);
        assert_eq!(ea_offset % 4, 0);
        assert_eq!(security_offset % 4, 0);
        assert_eq!(streams_offset % 8, 0);
        assert_eq!(raw.EaInformation.EaBufferSize as usize, 12);
        assert_eq!(raw.SecurityInformation.SecurityBufferSize as usize, descriptor.len());
        assert!(buffer.size() as usize >= streams_offset + FILE_STREAM_INFORMATION_HEADER_SIZE);
    }

    #[test]
    fn extended_attributes_use_longword_alignment_and_file_need_ea() {
        let attributes = vec![
            PlaceholderExtendedAttribute::new("A", vec![1, 2], true).expect("EA"),
            PlaceholderExtendedAttribute::new("B", vec![3], false).expect("EA"),
        ];
        let encoded = encode_extended_attributes(&attributes);
        assert_eq!(read_u32(&encoded, 0), 12);
        assert_eq!(encoded[4], FILE_NEED_EA);
        assert_eq!(encoded[5], 1);
        assert_eq!(read_u16(&encoded, 6), 2);
        assert_eq!(&encoded[8..12], &[b'A', 0, 1, 2]);
        assert_eq!(read_u32(&encoded, 12), 0);
    }

    #[test]
    fn alternate_streams_use_full_stream_names_and_eight_byte_alignment() {
        let streams = vec![
            PlaceholderAlternateDataStream::new("meta", 3, 8).expect("stream"),
            PlaceholderAlternateDataStream::new("thumb", 5, 8).expect("stream"),
        ];
        let encoded = encode_alternate_data_streams(&streams);
        let next = read_u32(&encoded, 0) as usize;
        assert_eq!(next % 8, 0);
        assert_eq!(read_u32(&encoded, next), 0);
        let first_name_size = read_u32(&encoded, 4) as usize;
        let first_name = &encoded[24..24 + first_name_size];
        let units = first_name
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        assert_eq!(String::from_utf16(&units).expect("UTF-16"), ":meta:$DATA");
    }

    #[test]
    fn ea_names_follow_file_full_ea_information_rules() {
        assert_eq!(
            PlaceholderExtendedAttribute::new("bad:name", vec![], false),
            Err(PlaceholderVariableDataError::ExtendedAttributeNameInvalidCharacter)
        );
        assert_eq!(
            PlaceholderExtendedAttribute::new("é", vec![], false),
            Err(PlaceholderVariableDataError::ExtendedAttributeNameNotAscii)
        );
    }

    #[test]
    fn stream_names_are_unqualified_public_values() {
        assert_eq!(
            PlaceholderAlternateDataStream::new(":meta:$DATA", 1, 1),
            Err(PlaceholderVariableDataError::StreamNameContainsSeparator)
        );
        assert_eq!(
            PlaceholderAlternateDataStream::new("dir\\meta", 1, 1),
            Err(PlaceholderVariableDataError::StreamNameContainsSeparator)
        );
    }

    #[test]
    fn security_descriptor_requires_self_relative_offsets() {
        let mut descriptor = vec![0u8; SECURITY_DESCRIPTOR_RELATIVE_SIZE];
        descriptor[0] = SECURITY_DESCRIPTOR_REVISION;
        descriptor[2..4].copy_from_slice(&SE_SELF_RELATIVE.to_le_bytes());
        assert!(validate_security_descriptor(&descriptor).is_ok());

        descriptor[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            validate_security_descriptor(&descriptor),
            Err(PlaceholderVariableDataError::SecurityDescriptorOffsetOutOfRange)
        );
    }
}

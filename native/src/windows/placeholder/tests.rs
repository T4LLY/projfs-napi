use std::mem::size_of;

use windows_sys::Win32::Storage::ProjectedFileSystem::PRJ_PLACEHOLDER_INFO;

use super::*;
use super::{
    buffer::VARIABLE_DATA_OFFSET,
    extended_attributes::{encode_extended_attributes, FILE_NEED_EA},
    security::{
        validate_security_descriptor, SECURITY_DESCRIPTOR_RELATIVE_SIZE,
        SECURITY_DESCRIPTOR_REVISION, SE_SELF_RELATIVE,
    },
    streams::{encode_alternate_data_streams, FILE_STREAM_INFORMATION_HEADER_SIZE},
};
use crate::windows::{FileBasicInfo, PlaceholderVersion};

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

fn relative_security_descriptor() -> Vec<u8> {
    let mut descriptor = vec![0u8; SECURITY_DESCRIPTOR_RELATIVE_SIZE];
    descriptor[0] = SECURITY_DESCRIPTOR_REVISION;
    descriptor[2..4].copy_from_slice(&SE_SELF_RELATIVE.to_le_bytes());
    descriptor
}

fn descriptor_with_sid(field_offset: usize, offset: usize) -> Vec<u8> {
    let mut descriptor = vec![0u8; offset + 8];
    descriptor[..SECURITY_DESCRIPTOR_RELATIVE_SIZE]
        .copy_from_slice(&relative_security_descriptor());
    descriptor[field_offset..field_offset + 4].copy_from_slice(&(offset as u32).to_le_bytes());
    descriptor[offset] = 1;
    descriptor[offset + 1] = 0;
    descriptor
}

fn descriptor_with_acl(field_offset: usize, offset: usize, revision: u8) -> Vec<u8> {
    let mut descriptor = vec![0u8; offset + 8];
    descriptor[..SECURITY_DESCRIPTOR_RELATIVE_SIZE]
        .copy_from_slice(&relative_security_descriptor());
    let present = if field_offset == 12 {
        0x0010u16
    } else {
        0x0004u16
    };
    descriptor[2..4].copy_from_slice(&(SE_SELF_RELATIVE | present).to_le_bytes());
    descriptor[field_offset..field_offset + 4].copy_from_slice(&(offset as u32).to_le_bytes());
    descriptor[offset] = revision;
    descriptor[offset + 2..offset + 4].copy_from_slice(&8u16.to_le_bytes());
    descriptor
}

#[test]
fn empty_auxiliary_data_keeps_optional_sections_zeroed() {
    let buffer = PlaceholderInfoBuffer::new(
        FileBasicInfo::new(false, 42, 1, 2, 3, 4, 0x20),
        &PlaceholderVersion::new([0x11; 128], [0x22; 128]),
        &PlaceholderAuxiliaryData::default(),
        0,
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
        0,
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
    assert_eq!(
        raw.SecurityInformation.SecurityBufferSize as usize,
        descriptor.len()
    );
    assert!(buffer.size() as usize >= streams_offset + FILE_STREAM_INFORMATION_HEADER_SIZE);
}

#[test]
fn security_descriptor_alignment_accounts_for_serialized_destination_prefix() {
    let descriptor = {
        let mut value = vec![0u8; SECURITY_DESCRIPTOR_RELATIVE_SIZE];
        value[0] = SECURITY_DESCRIPTOR_REVISION;
        value[2..4].copy_from_slice(&SE_SELF_RELATIVE.to_le_bytes());
        value
    };
    let auxiliary =
        PlaceholderAuxiliaryData::new(vec![], Some(descriptor), vec![]).expect("auxiliary data");

    for (serialized_destination_size_bytes, expected_offset) in [(44usize, 336usize), (46, 338)] {
        let buffer = PlaceholderInfoBuffer::new(
            FileBasicInfo::new(false, 0, 1, 2, 3, 4, 0x20),
            &PlaceholderVersion::new([0x11; 128], [0x22; 128]),
            &auxiliary,
            serialized_destination_size_bytes,
        )
        .expect("placeholder buffer");
        // SAFETY: the buffer owns the initialized structure for this assertion.
        let raw = unsafe { &*buffer.as_ptr() };
        let offset = raw.SecurityInformation.OffsetToSecurityDescriptor as usize;
        assert_eq!(offset, expected_offset);
        assert_eq!((serialized_destination_size_bytes + offset) % 4, 0);
    }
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

#[test]
fn security_descriptor_rejects_unaligned_relative_references() {
    let cases = [
        (4usize, descriptor_with_sid(4, 21)),
        (8usize, descriptor_with_sid(8, 21)),
        (12usize, descriptor_with_acl(12, 21, 2)),
        (16usize, descriptor_with_acl(16, 21, 2)),
    ];

    let results = cases
        .iter()
        .map(|(_, descriptor)| validate_security_descriptor(descriptor))
        .collect::<Vec<_>>();
    assert_eq!(
        results,
        vec![Err(PlaceholderVariableDataError::SecurityDescriptorOffsetOutOfRange); cases.len()],
        "all relative reference fields must be DWORD-aligned: {:?}",
        cases.iter().map(|(field, _)| field).collect::<Vec<_>>(),
    );
}

#[test]
fn security_descriptor_accepts_supported_acl_revisions_and_rejects_others() {
    for revision in [2u8, 3, 4] {
        let descriptor = descriptor_with_acl(16, 20, revision);
        assert_eq!(validate_security_descriptor(&descriptor), Ok(()));
    }

    let invalid_revisions = [0u8, 1, 5, 255];
    let results = invalid_revisions
        .iter()
        .map(|&revision| validate_security_descriptor(&descriptor_with_acl(16, 20, revision)))
        .collect::<Vec<_>>();
    assert_eq!(
        results,
        vec![
            Err(PlaceholderVariableDataError::SecurityDescriptorInvalidAcl);
            invalid_revisions.len()
        ],
        "invalid ACL revisions must be rejected: {invalid_revisions:?}",
    );
}

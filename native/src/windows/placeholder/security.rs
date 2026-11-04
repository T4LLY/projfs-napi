use std::mem::size_of;

use super::PlaceholderVariableDataError;

pub(super) const SECURITY_DESCRIPTOR_REVISION: u8 = 1;
pub(super) const SE_SELF_RELATIVE: u16 = 0x8000;
pub(super) const SECURITY_DESCRIPTOR_RELATIVE_SIZE: usize = 20;
const ACL_HEADER_SIZE: usize = 8;
const ACL_REVISION_MIN: u8 = 2;
const ACL_REVISION_MAX: u8 = 4;
const ACE_HEADER_SIZE: usize = 4;
const SID_HEADER_SIZE: usize = 8;
const SID_MAX_SUB_AUTHORITIES: usize = 15;

pub(super) fn validate_security_descriptor(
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
    if offset < SECURITY_DESCRIPTOR_RELATIVE_SIZE
        || offset >= descriptor.len()
        || !offset.is_multiple_of(size_of::<u32>())
    {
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
    if !(ACL_REVISION_MIN..=ACL_REVISION_MAX).contains(&descriptor[offset]) {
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

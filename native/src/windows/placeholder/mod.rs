mod buffer;
mod extended_attributes;
mod security;
mod streams;

pub(crate) use buffer::PlaceholderInfoBuffer;
pub(crate) use extended_attributes::PlaceholderExtendedAttribute;
pub(crate) use streams::PlaceholderAlternateDataStream;

use buffer::validate_total_size;
use security::validate_security_descriptor;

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

fn align_up(value: usize, alignment: usize) -> Option<usize> {
    debug_assert!(alignment.is_power_of_two());
    value
        .checked_add(alignment - 1)
        .map(|value| value & !(alignment - 1))
}

#[cfg(test)]
mod tests;

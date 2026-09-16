use super::{PlaceholderVariableDataError, align_up};

pub(super) const FILE_NEED_EA: u8 = 0x80;
const FILE_FULL_EA_INFORMATION_HEADER_SIZE: usize = 8;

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

pub(super) fn encoded_ea_size(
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

pub(super) fn encode_extended_attributes(attributes: &[PlaceholderExtendedAttribute]) -> Vec<u8> {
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

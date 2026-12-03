use std::fmt;

pub(crate) const S_OK: i32 = 0;
pub(crate) const E_FAIL: i32 = 0x8000_4005u32 as i32;
pub(crate) const ERROR_FILE_NOT_FOUND: u32 = 2;
pub(crate) const ERROR_ACCESS_DENIED: u32 = 5;
pub(crate) const ERROR_INVALID_PARAMETER: u32 = 87;
pub(crate) const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub(crate) const ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION: u32 = 385;
pub(crate) const ERROR_OPERATION_ABORTED: u32 = 995;
pub(crate) const ERROR_IO_PENDING: u32 = 997;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HResult(i32);

impl HResult {
    pub(crate) const fn new(value: i32) -> Self {
        Self(value)
    }

    pub(crate) const fn from_win32(code: u32) -> Self {
        if code == 0 {
            Self(S_OK)
        } else {
            Self(((code & 0xffff) | 0x8007_0000) as i32)
        }
    }

    pub(crate) const fn value(self) -> i32 {
        self.0
    }

    pub(crate) const fn is_failure(self) -> bool {
        self.0 < 0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectedFsError {
    HResult {
        operation: &'static str,
        hresult: HResult,
    },
    InteriorNul {
        field: &'static str,
    },
    InvalidNativeState {
        operation: &'static str,
        detail: &'static str,
    },
    AllocationFailed {
        operation: &'static str,
        size: usize,
    },
}

impl ProjectedFsError {
    pub(crate) fn from_hresult(
        operation: &'static str,
        value: i32,
    ) -> std::result::Result<(), Self> {
        let hresult = HResult::new(value);
        if hresult.is_failure() {
            Err(Self::HResult { operation, hresult })
        } else {
            Ok(())
        }
    }

    pub(crate) const fn hresult(&self) -> Option<HResult> {
        match self {
            Self::HResult { hresult, .. } => Some(*hresult),
            Self::InteriorNul { .. }
            | Self::InvalidNativeState { .. }
            | Self::AllocationFailed { .. } => None,
        }
    }
}

impl fmt::Display for ProjectedFsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HResult { operation, hresult } => write!(
                formatter,
                "{operation} failed with HRESULT 0x{:08x}",
                hresult.value() as u32
            ),
            Self::InteriorNul { field } => {
                write!(formatter, "{field} contains an interior NUL character")
            }
            Self::InvalidNativeState { operation, detail } => {
                write!(
                    formatter,
                    "{operation} returned invalid native state: {detail}"
                )
            }
            Self::AllocationFailed { operation, size } => {
                write!(formatter, "{operation} could not allocate {size} bytes")
            }
        }
    }
}

impl std::error::Error for ProjectedFsError {}

pub(crate) type Result<T> = std::result::Result<T, ProjectedFsError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_success_maps_to_s_ok() {
        assert_eq!(HResult::from_win32(0), HResult::new(S_OK));
    }

    #[test]
    fn win32_error_maps_to_hresult_facility_win32() {
        assert_eq!(
            HResult::from_win32(ERROR_FILE_NOT_FOUND).value() as u32,
            0x8007_0002
        );
        assert!(HResult::from_win32(ERROR_FILE_NOT_FOUND).is_failure());
    }

    #[test]
    fn native_hresult_errors_keep_operation_context() {
        let error = ProjectedFsError::from_hresult("PrjExample", -1).expect_err("failure");
        assert_eq!(
            error.to_string(),
            "PrjExample failed with HRESULT 0xffffffff"
        );
    }
}

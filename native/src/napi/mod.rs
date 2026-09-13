use napi_derive::napi;

#[napi]
pub fn native_api_version() -> u32 {
    crate::NATIVE_API_VERSION
}

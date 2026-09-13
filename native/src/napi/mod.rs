use napi_derive::napi;

#[cfg(windows)]
mod callback_backing;
#[cfg(windows)]
mod file_backing;
#[cfg(windows)]
mod notification;
#[cfg(windows)]
mod provider;
#[cfg(windows)]
mod state;
#[cfg(windows)]
mod types;

#[napi]
pub fn native_api_version() -> u32 {
    crate::NATIVE_API_VERSION
}

use napi_derive::napi;

#[cfg(windows)]
mod callback_backing;
#[cfg(windows)]
mod types;

#[cfg(windows)]
pub(crate) use callback_backing::NativeCallbackBackingHandle;

#[napi]
pub fn native_api_version() -> u32 {
    crate::NATIVE_API_VERSION
}

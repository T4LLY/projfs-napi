use std::{ffi::OsString, path::PathBuf};

use ::napi::{bindgen_prelude::Object, Env};
use napi_derive::napi;

use crate::namespace::{inspect_on_disk, StateError};

use super::{executor::reserve_native_operation, types::NativeOnDiskState};

#[napi]
pub fn get_on_disk_file_state<'env>(
    env: &'env Env,
    path: OsString,
) -> ::napi::Result<Object<'env>> {
    let admission = reserve_native_operation()?;
    let (deferred, promise) = env.create_deferred::<NativeOnDiskState, _>()?;
    let path = PathBuf::from(path);

    admission.submit(move || match inspect_on_disk(&path) {
        Ok(state) => deferred.resolve(move |_| Ok(NativeOnDiskState::from_core(state))),
        Err(error) => deferred.reject(state_error(error)),
    })?;

    Ok(promise)
}

pub(crate) fn state_error(error: StateError) -> ::napi::Error {
    match error {
        StateError::Native(error) => ::napi::Error::from_reason(error.to_string()),
        StateError::ExtendedInfoCannotBeUpdated => ::napi::Error::from_reason(
            "extended placeholder information cannot be updated in place",
        ),
    }
}

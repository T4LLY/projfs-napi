use std::{ffi::OsString, path::PathBuf, sync::Arc};

use napi_derive::napi;

use crate::{
    backing::BackingSource,
    provider::{CommandCoordinator, ProviderLifecycle, ProviderRuntime},
};

use super::types::NativeProviderStartOptions;

#[napi(js_name = "NativeProvider")]
pub struct NativeProviderHandle {
    lifecycle: Option<ProviderLifecycle>,
}

#[napi]
impl NativeProviderHandle {
    #[napi]
    pub fn clear_negative_path_cache(&self) -> ::napi::Result<u32> {
        self.lifecycle
            .as_ref()
            .ok_or_else(|| ::napi::Error::from_reason("ProjFS provider is already closed"))?
            .clear_negative_path_cache()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))
    }

    #[napi]
    pub fn close(&mut self) {
        if let Some(mut lifecycle) = self.lifecycle.take() {
            lifecycle.close();
        }
    }
}

pub(crate) fn start_provider(
    root: OsString,
    backing: Arc<dyn BackingSource>,
    options: NativeProviderStartOptions,
) -> ::napi::Result<NativeProviderHandle> {
    let commands = Arc::new(CommandCoordinator::default());
    let runtime = Arc::new(ProviderRuntime::new(backing, commands.clone()));
    let root = PathBuf::from(root);
    let lifecycle = ProviderLifecycle::start(&root, runtime, commands, options.into_core())
        .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
    Ok(NativeProviderHandle {
        lifecycle: Some(lifecycle),
    })
}

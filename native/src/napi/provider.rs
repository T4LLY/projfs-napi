use std::{ffi::OsString, path::PathBuf, sync::Arc};

use napi_derive::napi;

use crate::{
    backing::BackingSource,
    provider::{CommandCoordinator, ProviderLifecycle, ProviderRuntime},
};

#[napi(js_name = "NativeProvider")]
pub struct NativeProviderHandle {
    lifecycle: Option<ProviderLifecycle>,
}

#[napi]
impl NativeProviderHandle {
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
) -> ::napi::Result<NativeProviderHandle> {
    let commands = Arc::new(CommandCoordinator::default());
    let runtime = Arc::new(ProviderRuntime::new(backing, commands.clone()));
    let root = PathBuf::from(root);
    let lifecycle = ProviderLifecycle::start(&root, runtime, commands)
        .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
    Ok(NativeProviderHandle {
        lifecycle: Some(lifecycle),
    })
}

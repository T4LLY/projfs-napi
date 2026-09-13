use std::{ffi::OsString, path::PathBuf, sync::Arc};

use napi_derive::napi;

use crate::backing::{NativeFileBacking, NativeFileEntry};

use super::{
    provider::{start_provider, NativeProviderHandle},
    types::{NativePlaceholderInfo, NativeProviderStartOptions},
};

#[napi(object)]
pub struct NativeFileBackingEntry {
    pub path: OsString,
    pub placeholder: NativePlaceholderInfo,
    pub source_path: Option<OsString>,
}

#[napi(js_name = "NativeFileBacking")]
pub struct NativeFileBackingHandle {
    inner: Arc<NativeFileBacking>,
}

#[napi]
impl NativeFileBackingHandle {
    #[napi(constructor)]
    pub fn new(entries: Vec<NativeFileBackingEntry>) -> ::napi::Result<Self> {
        let entries = entries
            .into_iter()
            .map(|entry| {
                Ok(NativeFileEntry::new(
                    PathBuf::from(entry.path),
                    entry
                        .placeholder
                        .into_core()
                        .map_err(|error| ::napi::Error::from_reason(error.to_string()))?,
                    entry.source_path.map(PathBuf::from),
                ))
            })
            .collect::<::napi::Result<Vec<_>>>()?;
        let inner = NativeFileBacking::build(entries)
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    #[napi]
    pub fn start_provider(
        &self,
        root: OsString,
        options: NativeProviderStartOptions,
    ) -> ::napi::Result<NativeProviderHandle> {
        start_provider(root, self.inner.clone(), options)
    }
}

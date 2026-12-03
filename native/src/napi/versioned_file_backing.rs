use std::{ffi::OsString, path::PathBuf, sync::Arc};

use napi_derive::napi;

use crate::backing::{
    NativeFileEntry, NativeVersionedFileBacking, NativeVersionedFileChange,
    NativeVersionedFileDelta,
};

use super::{
    diagnostics::NativeDiagnosticHandlerHandle,
    notification::{
        notification_registration, NativeNotificationHandlerHandle, NativeNotificationMapping,
    },
    provider::{start_provider, NativeProviderHandle},
    types::{NativePlaceholderInfo, NativeProviderStartOptions},
};

#[napi(object)]
pub struct NativeVersionedFileBackingEntry {
    pub path: OsString,
    pub placeholder: NativePlaceholderInfo,
    pub source_path: Option<OsString>,
}

#[napi(object)]
pub struct NativeVersionedFileBackingChange {
    pub path: OsString,
    pub entry: Option<NativeVersionedFileBackingEntry>,
}

#[napi(object)]
pub struct NativeVersionedFileBackingDelta {
    pub base_generation: String,
    pub generation: String,
    pub changes: Vec<NativeVersionedFileBackingChange>,
}

#[napi(js_name = "NativeVersionedFileBacking")]
pub struct NativeVersionedFileBackingHandle {
    inner: Arc<NativeVersionedFileBacking>,
}

#[napi]
impl NativeVersionedFileBackingHandle {
    #[napi(constructor)]
    pub fn new(
        generation: String,
        entries: Vec<NativeVersionedFileBackingEntry>,
    ) -> ::napi::Result<Self> {
        let _backing_construction =
            crate::perf_trace::perf_span!("backing-construction", entry_count = entries.len(),)
                .entered();
        let entries = {
            let _core_entry_conversion =
                crate::perf_trace::perf_span!("core-entry-conversion").entered();
            entries
                .into_iter()
                .map(into_core_entry)
                .collect::<::napi::Result<Vec<_>>>()?
        };
        let inner = NativeVersionedFileBacking::build(generation, entries)
            .map_err(::napi::Error::from_reason)?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    #[napi(getter)]
    pub fn generation(&self) -> String {
        self.inner.generation()
    }

    #[napi]
    pub fn apply_delta(&self, delta: NativeVersionedFileBackingDelta) -> ::napi::Result<()> {
        let changes = delta
            .changes
            .into_iter()
            .map(|change| {
                Ok(NativeVersionedFileChange::new(
                    PathBuf::from(change.path),
                    change.entry.map(into_core_entry).transpose()?,
                ))
            })
            .collect::<::napi::Result<Vec<_>>>()?;
        self.inner
            .apply_delta(NativeVersionedFileDelta {
                base_generation: delta.base_generation,
                generation: delta.generation,
                changes,
            })
            .map_err(::napi::Error::from_reason)
    }

    #[napi]
    pub fn start_provider(
        &self,
        root: OsString,
        options: NativeProviderStartOptions,
        notification_handler: Option<&NativeNotificationHandlerHandle>,
        notification_mappings: Option<Vec<NativeNotificationMapping>>,
        diagnostic_handler: Option<&NativeDiagnosticHandlerHandle>,
    ) -> ::napi::Result<NativeProviderHandle> {
        let notifications = notification_registration(notification_handler, notification_mappings)?;
        let diagnostics = diagnostic_handler.map(NativeDiagnosticHandlerHandle::sink);
        start_provider(
            root,
            self.inner.clone(),
            options,
            notifications,
            diagnostics,
        )
    }
}

fn into_core_entry(entry: NativeVersionedFileBackingEntry) -> ::napi::Result<NativeFileEntry> {
    Ok(NativeFileEntry::new(
        PathBuf::from(entry.path),
        entry
            .placeholder
            .into_core()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?,
        entry.source_path.map(PathBuf::from),
    ))
}

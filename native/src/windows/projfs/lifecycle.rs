use std::{
    cmp::Ordering,
    ffi::{OsStr, c_void},
    path::Path,
    ptr::{null, null_mut},
    sync::Arc,
};

use windows_sys::Win32::Storage::ProjectedFileSystem::{
    PrjClearNegativePathCache, PrjDoesNameContainWildCards, PrjFileNameCompare, PrjFileNameMatch,
    PrjGetOnDiskFileState, PrjMarkDirectoryAsPlaceholder, PrjStartVirtualizing,
    PrjStopVirtualizing, PRJ_FILE_STATE, PRJ_FLAG_NONE, PRJ_FLAG_USE_NEGATIVE_PATH_CACHE,
    PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT, PRJ_STARTVIRTUALIZING_OPTIONS,
};

use crate::diagnostics::{
    DiagnosticEvent, DiagnosticOperation, DiagnosticStage, SharedDiagnosticSink,
    record as record_diagnostic,
};

use super::{
    super::error::{ProjectedFsError, Result},
    callbacks::{callback_table, CallbackInstance, CommandCallbacks, RequiredCallbacks},
    context::VirtualizationContextRef,
    notification::{NativeNotificationOptions, NotificationMappingStorage},
    types::{FileState, PlaceholderVersion, VirtualizationInstanceId},
    wide::WideInput,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct StartVirtualizingOptions {
    use_negative_path_cache: bool,
    pool_thread_count: u32,
    concurrent_thread_count: u32,
}

impl StartVirtualizingOptions {
    pub(crate) const fn new(
        use_negative_path_cache: bool,
        pool_thread_count: u32,
        concurrent_thread_count: u32,
    ) -> Self {
        Self {
            use_negative_path_cache,
            pool_thread_count,
            concurrent_thread_count,
        }
    }

    const fn is_default(self) -> bool {
        !self.use_negative_path_cache
            && self.pool_thread_count == 0
            && self.concurrent_thread_count == 0
    }
}


pub(crate) struct VirtualizationContext {
    raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
    callback_instance: Option<Box<CallbackInstance>>,
    notification_mappings: Option<NotificationMappingStorage>,
}

impl VirtualizationContext {
    fn from_raw(
        raw: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT,
        callback_instance: Box<CallbackInstance>,
        notification_mappings: NotificationMappingStorage,
    ) -> Result<Self> {
        if raw.is_null() {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "PrjStartVirtualizing",
                detail: "success returned a null virtualization context",
            });
        }
        Ok(Self {
            raw,
            callback_instance: Some(callback_instance),
            notification_mappings: Some(notification_mappings),
        })
    }

    pub(crate) fn as_ref(&self) -> VirtualizationContextRef {
        VirtualizationContextRef {
            raw: self.raw as usize,
        }
    }

    pub(crate) fn clear_negative_path_cache(&self) -> Result<u32> {
        let mut total_entries = 0u32;
        let hresult = unsafe { PrjClearNegativePathCache(self.raw, &mut total_entries) };
        ProjectedFsError::from_hresult("PrjClearNegativePathCache", hresult)?;
        Ok(total_entries)
    }

    pub(crate) fn begin_stop(&self) {
        if let Some(callback_instance) = self.callback_instance.as_ref() {
            callback_instance.begin_stop();
        }
    }

    fn stop_inner(&mut self) {
        self.begin_stop();
        if !self.raw.is_null() {
            unsafe { PrjStopVirtualizing(self.raw) };
            self.raw = null_mut();
        }
        // ProjFS may retain notification mapping pointers after start, so their
        // backing allocations must outlive PrjStopVirtualizing.
        self.notification_mappings.take();
        // The instance context must remain alive until PrjStopVirtualizing has
        // made the instance unavailable for further provider callbacks.
        self.callback_instance.take();
    }

    pub(crate) fn stop(mut self) {
        self.stop_inner();
    }
}

impl Drop for VirtualizationContext {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

pub(crate) fn start_virtualizing(
    root_path: &Path,
    callbacks: Arc<dyn RequiredCallbacks>,
    commands: Arc<dyn CommandCallbacks>,
    options: StartVirtualizingOptions,
    notifications: Option<NativeNotificationOptions>,
    diagnostics: Option<SharedDiagnosticSink>,
) -> Result<VirtualizationContext> {
    let root = WideInput::from_path(root_path, "root_path")?;
    let (notification_callbacks, notification_mappings) = match notifications {
        Some(options) => (Some(options.callbacks), options.mappings),
        None => (None, Vec::new()),
    };
    let callback_instance = Box::new(CallbackInstance::new(
        callbacks,
        notification_callbacks,
        commands,
        diagnostics,
    ));
    let instance_context = (&*callback_instance as *const CallbackInstance).cast::<c_void>();
    let raw_callbacks = callback_table(&callback_instance);

    let mut notification_mapping_storage =
        NotificationMappingStorage::new(&notification_mappings)?;
    let notification_mapping_count = notification_mapping_storage.count()?;
    let notification_callback_registered = callback_instance.has_notifications();
    if notification_mappings.is_empty() {
        record_diagnostic(
            callback_instance.diagnostics(),
            DiagnosticEvent::new(
                DiagnosticStage::ProviderStartConfigured,
                DiagnosticOperation::StartProvider,
            )
            .with_notification_registration(
                notification_mapping_count,
                None,
                notification_callback_registered,
            ),
        );
    } else {
        for mapping in &notification_mappings {
            record_diagnostic(
                callback_instance.diagnostics(),
                DiagnosticEvent::new(
                    DiagnosticStage::ProviderStartConfigured,
                    DiagnosticOperation::StartProvider,
                )
                .with_path(Some(mapping.root.clone()))
                .with_notification_registration(
                    notification_mapping_count,
                    Some(mapping.mask.raw()),
                    notification_callback_registered,
                ),
            );
        }
    }
    let mut start_options = PRJ_STARTVIRTUALIZING_OPTIONS::default();
    start_options.Flags = if options.use_negative_path_cache {
        PRJ_FLAG_USE_NEGATIVE_PATH_CACHE
    } else {
        PRJ_FLAG_NONE
    };
    start_options.PoolThreadCount = options.pool_thread_count;
    start_options.ConcurrentThreadCount = options.concurrent_thread_count;
    start_options.NotificationMappings = if notification_mapping_storage.is_empty() {
        null_mut()
    } else {
        notification_mapping_storage.as_mut_ptr()
    };
    start_options.NotificationMappingsCount = notification_mapping_count;
    let start_options_ptr = if options.is_default() && notification_mapping_storage.is_empty() {
        null()
    } else {
        &start_options
    };

    let mut context: PRJ_NAMESPACE_VIRTUALIZATION_CONTEXT = null_mut();
    let hresult = unsafe {
        PrjStartVirtualizing(
            root.as_ptr(),
            &raw_callbacks,
            instance_context,
            start_options_ptr,
            &mut context,
        )
    };
    record_diagnostic(
        callback_instance.diagnostics(),
        DiagnosticEvent::new(
            DiagnosticStage::ProviderStartCompleted,
            DiagnosticOperation::StartProvider,
        )
        .with_hresult(hresult)
        .with_notification_registration(
            notification_mapping_count,
            None,
            notification_callback_registered,
        ),
    );
    ProjectedFsError::from_hresult("PrjStartVirtualizing", hresult)?;
    VirtualizationContext::from_raw(context, callback_instance, notification_mapping_storage)
}

pub(crate) fn mark_directory_as_placeholder(
    root_path: &Path,
    target_path: Option<&Path>,
    version: Option<&PlaceholderVersion>,
    instance_id: VirtualizationInstanceId,
) -> Result<()> {
    let root = WideInput::from_path(root_path, "root_path")?;
    let target = target_path
        .map(|path| WideInput::from_path(path, "target_path"))
        .transpose()?;
    let raw_version = version.map(PlaceholderVersion::to_raw);

    let raw_instance_id = instance_id.to_guid();
    let hresult = unsafe {
        PrjMarkDirectoryAsPlaceholder(
            root.as_ptr(),
            target.as_ref().map_or(null(), WideInput::as_ptr),
            raw_version.as_ref().map_or(null(), |value| value as *const _),
            &raw_instance_id,
        )
    };
    ProjectedFsError::from_hresult("PrjMarkDirectoryAsPlaceholder", hresult)
}


pub(crate) fn get_on_disk_file_state(path: &Path) -> Result<FileState> {
    let path = WideInput::from_path(path, "path")?;
    let mut state: PRJ_FILE_STATE = 0;
    let hresult = unsafe { PrjGetOnDiskFileState(path.as_ptr(), &mut state) };
    ProjectedFsError::from_hresult("PrjGetOnDiskFileState", hresult)?;
    FileState::from_raw(state)
}

pub(crate) fn compare_file_names(left: &OsStr, right: &OsStr) -> Result<Ordering> {
    let left = WideInput::from_os_str(left, "left")?;
    let right = WideInput::from_os_str(right, "right")?;
    Ok(match unsafe { PrjFileNameCompare(left.as_ptr(), right.as_ptr()) } {
        value if value < 0 => Ordering::Less,
        0 => Ordering::Equal,
        _ => Ordering::Greater,
    })
}

pub(crate) fn file_name_matches(file_name: &OsStr, pattern: &OsStr) -> Result<bool> {
    let file_name = WideInput::from_os_str(file_name, "file_name")?;
    let pattern = WideInput::from_os_str(pattern, "pattern")?;
    Ok(unsafe { PrjFileNameMatch(file_name.as_ptr(), pattern.as_ptr()) })
}

pub(crate) fn name_contains_wildcards(file_name: &OsStr) -> Result<bool> {
    let file_name = WideInput::from_os_str(file_name, "file_name")?;
    Ok(unsafe { PrjDoesNameContainWildCards(file_name.as_ptr()) })
}

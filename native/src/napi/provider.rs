use std::{ffi::OsString, path::PathBuf, sync::Arc};

use ::napi::{
    bindgen_prelude::{Buffer, Object},
    Env,
};
use napi_derive::napi;

use crate::{
    backing::BackingSource,
    diagnostics::SharedDiagnosticSink,
    namespace::{delete_cached_item, update_cached_item},
    notification::NotificationRegistration,
    provider::{CommandCoordinator, ProviderLifecycle, ProviderRuntime},
    windows::{
        mark_directory_as_placeholder as mark_directory_placeholder, PlaceholderVersion,
        VirtualizationInstanceId,
    },
};

use super::{
    executor::reserve_native_operation,
    state::state_error,
    types::{
        NativeCachedItemMutationResult, NativePlaceholderInfo, NativeProviderStartOptions,
        NativeUpdatePolicy, NativeVirtualizationInstanceInfo,
    },
};

#[napi]
pub fn mark_directory_as_placeholder(
    root: OsString,
    target_path: Option<OsString>,
    provider_id: Option<Buffer>,
    content_id: Option<Buffer>,
    instance_id: Buffer,
) -> ::napi::Result<()> {
    let version = match (provider_id, content_id) {
        (None, None) => None,
        (Some(provider_id), Some(content_id)) => Some(PlaceholderVersion::new(
            exact_bytes::<128>(provider_id, "providerId")?,
            exact_bytes::<128>(content_id, "contentId")?,
        )),
        _ => {
            return Err(::napi::Error::from_reason(
                "providerId and contentId must be supplied together",
            ));
        }
    };
    let instance_id = VirtualizationInstanceId::from_u128(u128::from_be_bytes(exact_bytes::<16>(
        instance_id,
        "instanceId",
    )?));
    let root = PathBuf::from(root);
    let target = target_path.map(PathBuf::from);

    mark_directory_placeholder(&root, target.as_deref(), version.as_ref(), instance_id)
        .map_err(|error| ::napi::Error::from_reason(error.to_string()))
}

fn exact_bytes<const N: usize>(buffer: Buffer, field: &str) -> ::napi::Result<[u8; N]> {
    buffer.as_ref().try_into().map_err(|_| {
        ::napi::Error::from_reason(format!(
            "{field} must contain exactly {N} bytes, got {}",
            buffer.len()
        ))
    })
}

fn resolve_unit(_: Env) -> ::napi::Result<()> {
    Ok(())
}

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
    pub fn get_instance_info(&self) -> ::napi::Result<NativeVirtualizationInstanceInfo> {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .ok_or_else(|| ::napi::Error::from_reason("ProjFS provider is already closed"))?;
        let context = lifecycle
            .context()
            .ok_or_else(|| ::napi::Error::from_reason("ProjFS provider is already closed"))?;
        let info = context
            .instance_info()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
        Ok(NativeVirtualizationInstanceInfo {
            instance_id: Buffer::from(info.instance_id.as_u128().to_be_bytes().to_vec()),
            write_alignment: info.write_alignment,
        })
    }

    #[napi]
    pub fn update_cached_item<'env>(
        &self,
        env: &'env Env,
        path: OsString,
        placeholder: NativePlaceholderInfo,
        policy: NativeUpdatePolicy,
    ) -> ::napi::Result<Object<'env>> {
        let placeholder = placeholder
            .into_core()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
        let lifecycle = self
            .lifecycle
            .as_ref()
            .ok_or_else(|| ::napi::Error::from_reason("ProjFS provider is already closed"))?;
        let admission = reserve_native_operation()?;
        let lease = lifecycle
            .context_lease()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
        let (deferred, promise) = env.create_deferred::<NativeCachedItemMutationResult, _>()?;
        let policy = policy.into_core();

        admission.submit(move || {
            let result =
                update_cached_item(lease.context(), path.as_os_str(), &placeholder, policy);
            drop(lease);
            match result {
                Ok(result) => {
                    deferred.resolve(move |_| Ok(NativeCachedItemMutationResult::from_core(result)))
                }
                Err(error) => deferred.reject(state_error(error)),
            }
        })?;

        Ok(promise)
    }

    #[napi]
    pub fn delete_cached_item<'env>(
        &self,
        env: &'env Env,
        path: OsString,
        policy: NativeUpdatePolicy,
    ) -> ::napi::Result<Object<'env>> {
        let lifecycle = self
            .lifecycle
            .as_ref()
            .ok_or_else(|| ::napi::Error::from_reason("ProjFS provider is already closed"))?;
        let admission = reserve_native_operation()?;
        let lease = lifecycle
            .context_lease()
            .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
        let (deferred, promise) = env.create_deferred::<NativeCachedItemMutationResult, _>()?;
        let policy = policy.into_core();

        admission.submit(move || {
            let result = delete_cached_item(lease.context(), path.as_os_str(), policy);
            drop(lease);
            match result {
                Ok(result) => {
                    deferred.resolve(move |_| Ok(NativeCachedItemMutationResult::from_core(result)))
                }
                Err(error) => deferred.reject(state_error(error)),
            }
        })?;

        Ok(promise)
    }

    #[napi]
    pub fn drain_operations<'env>(&mut self, env: &'env Env) -> ::napi::Result<Object<'env>> {
        let (deferred, promise) = env.create_deferred::<(), _>()?;
        if let Some(lifecycle) = self.lifecycle.as_mut() {
            let drain = lifecycle.begin_operation_drain();
            // Complete on the final lease release instead of occupying a
            // worker that may be needed by one of the operations being drained.
            drain.on_idle(move || deferred.resolve(resolve_unit));
        } else {
            deferred.resolve(resolve_unit);
        }
        Ok(promise)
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
    notifications: Option<NotificationRegistration>,
    diagnostics: Option<SharedDiagnosticSink>,
) -> ::napi::Result<NativeProviderHandle> {
    let _provider_start = crate::perf_trace::perf_span!("provider-start").entered();
    let commands = Arc::new(CommandCoordinator::default());
    let runtime = Arc::new(ProviderRuntime::new(
        backing,
        commands.clone(),
        diagnostics.clone(),
    ));
    let root = PathBuf::from(root);
    let lifecycle = match notifications {
        Some(notifications) => ProviderLifecycle::start_with_notifications(
            &root,
            runtime,
            commands,
            options.into_core(),
            notifications,
            diagnostics.clone(),
        ),
        None => ProviderLifecycle::start(
            &root,
            runtime,
            commands,
            options.into_core(),
            diagnostics.clone(),
        ),
    }
    .map_err(|error| ::napi::Error::from_reason(error.to_string()))?;
    Ok(NativeProviderHandle {
        lifecycle: Some(lifecycle),
    })
}

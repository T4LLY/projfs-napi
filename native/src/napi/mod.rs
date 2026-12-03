use napi_derive::napi;

#[cfg(windows)]
mod callback_backing;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod executor;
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
#[cfg(windows)]
mod versioned_file_backing;

#[cfg(feature = "perf-trace")]
#[napi(module_exports)]
fn initialize_performance_trace(env: &::napi::Env) {
    crate::perf_trace::initialize(env);
}

#[cfg(windows)]
pub(crate) fn unref_threadsafe_function(
    env: &::napi::Env,
    raw: ::napi::sys::napi_threadsafe_function,
    label: &str,
) -> ::napi::Result<()> {
    let status = unsafe { ::napi::sys::napi_unref_threadsafe_function(env.raw(), raw) };
    if status == ::napi::sys::Status::napi_ok {
        Ok(())
    } else {
        Err(::napi::Error::from_reason(format!(
            "failed to release {label} event-loop reference: {:?}",
            ::napi::Status::from(status),
        )))
    }
}

#[napi]
pub fn native_api_version() -> u32 {
    crate::NATIVE_API_VERSION
}

#[napi]
pub fn native_package_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

#[cfg(all(test, windows))]
mod tests {
    use super::{native_api_version, provider, state};

    #[test]
    fn napi_export_roots_are_reachable_in_unit_test_builds() {
        // napi-rs registers these functions/classes as JavaScript exports in a
        // cdylib build. The Rust unit-test harness does not retain those export
        // roots automatically, so reference them here to keep dead-code
        // analysis aligned with the production addon surface.
        let _ = native_api_version();
        assert_eq!(super::native_package_version(), env!("CARGO_PKG_VERSION"));
        let _ = provider::mark_directory_as_placeholder;
        let _ = state::get_on_disk_file_state;
        let _ = provider::NativeProviderHandle::get_instance_info;
        // Keep the optional module initializer reachable without invoking it
        // with a fake Node-API environment.
        #[cfg(feature = "perf-trace")]
        let _ = super::initialize_performance_trace;
    }
}

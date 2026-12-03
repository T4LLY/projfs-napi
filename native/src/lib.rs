mod napi;
mod perf_trace;

#[cfg(windows)]
mod executor;

#[cfg(windows)]
mod backing;

#[cfg(windows)]
mod diagnostics;

#[cfg(windows)]
mod namespace;

#[cfg(windows)]
mod notification;

#[cfg(windows)]
mod provider;

#[cfg(windows)]
mod windows;

pub(crate) const NATIVE_API_VERSION: u32 = 16;

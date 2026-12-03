#[cfg(feature = "perf-trace")]
use std::{
    fs::File,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

#[cfg(feature = "perf-trace")]
use tracing_chrome::FlushGuard;
#[cfg(feature = "perf-trace")]
use tracing_subscriber::prelude::*;

#[cfg(not(feature = "perf-trace"))]
pub(crate) struct DisabledSpan;

#[cfg(not(feature = "perf-trace"))]
impl DisabledSpan {
    pub(crate) const fn entered(self) -> Self {
        self
    }
}

#[cfg(feature = "perf-trace")]
macro_rules! perf_span {
    (parent: $parent:expr, $name:literal $(, $($fields:tt)*)?) => {
        tracing::info_span!(target: "projfs::perf", parent: $parent, $name $(, $($fields)*)?)
    };
    ($name:literal $(, $($fields:tt)*)?) => {
        tracing::info_span!(target: "projfs::perf", $name $(, $($fields)*)?)
    };
}

#[cfg(not(feature = "perf-trace"))]
macro_rules! perf_span {
    (parent: $parent:expr, $name:literal $(, $($fields:tt)*)?) => {
        crate::perf_trace::DisabledSpan
    };
    ($name:literal $(, $($fields:tt)*)?) => {
        crate::perf_trace::DisabledSpan
    };
}

pub(crate) use perf_span;

#[cfg(feature = "perf-trace")]
#[derive(Default)]
struct TraceState {
    live_environments: usize,
    guard: Option<FlushGuard>,
    subscriber_installed: bool,
}

#[cfg(feature = "perf-trace")]
static TRACE_STATE: OnceLock<Mutex<TraceState>> = OnceLock::new();

#[cfg(feature = "perf-trace")]
fn trace_state() -> &'static Mutex<TraceState> {
    TRACE_STATE.get_or_init(|| Mutex::new(TraceState::default()))
}

#[cfg(feature = "perf-trace")]
fn lock_trace_state() -> std::sync::MutexGuard<'static, TraceState> {
    trace_state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(feature = "perf-trace")]
fn trace_file_path() -> PathBuf {
    let epoch_micros = SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_micros();
    PathBuf::from(format!("trace-{epoch_micros}.json"))
}

#[cfg(feature = "perf-trace")]
fn install_trace_subscriber() -> Option<FlushGuard> {
    std::panic::catch_unwind(install_trace_subscriber_inner)
        .ok()
        .flatten()
}

#[cfg(feature = "perf-trace")]
fn install_trace_subscriber_inner() -> Option<FlushGuard> {
    let file = File::create(trace_file_path()).ok()?;
    let (layer, guard) = tracing_chrome::ChromeLayerBuilder::new()
        .writer(file)
        .include_args(true)
        .build();
    let subscriber = tracing_subscriber::registry().with(layer);

    if tracing::subscriber::set_global_default(subscriber).is_ok() {
        Some(guard)
    } else {
        drop(guard);
        None
    }
}

#[cfg(feature = "perf-trace")]
pub(crate) fn initialize(env: &::napi::Env) {
    if env
        .add_env_cleanup_hook((), |_| release_environment())
        .is_err()
    {
        return;
    }

    let mut state = lock_trace_state();
    state.live_environments = state.live_environments.saturating_add(1);
    if state.subscriber_installed {
        return;
    }

    if let Some(guard) = install_trace_subscriber() {
        state.guard = Some(guard);
        state.subscriber_installed = true;
    }
}

#[cfg(feature = "perf-trace")]
fn release_environment() {
    let guard = {
        let mut state = lock_trace_state();
        state.live_environments = state.live_environments.saturating_sub(1);
        if state.live_environments == 0 {
            state.guard.take()
        } else {
            None
        }
    };

    drop(guard);
}

#[cfg(all(test, not(feature = "perf-trace")))]
#[test]
fn disabled_span_does_not_evaluate_fields() {
    let evaluated = false;
    let _span = perf_span!(
        "disabled-test",
        field = {
            evaluated = true;
            1
        }
    )
    .entered();
    let _child = perf_span!(
        parent: {
            evaluated = true;
            ()
        },
        "disabled-child"
    )
    .entered();
    assert!(!evaluated);
}

#[cfg(all(test, feature = "perf-trace"))]
#[test]
fn chrome_layer_writes_complete_perf_trace() {
    let suffix = SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "projfs-perf-trace-test-{}-{suffix}.json",
        std::process::id()
    ));
    let file = File::create(&path).expect("create temporary trace file");
    let (layer, guard) = tracing_chrome::ChromeLayerBuilder::new()
        .writer(file)
        .include_args(true)
        .build();
    let subscriber = tracing_subscriber::registry().with(layer);

    tracing::subscriber::with_default(subscriber, || {
        let parent = perf_span!("enabled-parent");
        let _parent_guard = parent.enter();
        let _span = perf_span!(parent: &parent, "enabled-test", field = 1_u64).entered();
    });

    drop(guard);

    let trace = std::fs::read_to_string(&path).expect("read completed trace file");
    let _ = std::fs::remove_file(path);
    assert!(trace.starts_with('['));
    assert!(trace.ends_with(']'));
    assert!(trace.contains("\"name\":\"enabled-parent\""));
    assert!(trace.contains("\"name\":\"enabled-test\""));
}

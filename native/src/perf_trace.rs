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

#[cfg(all(test, not(feature = "perf-trace")))]
#[test]
fn disabled_span_does_not_evaluate_fields() {
    let evaluated = false;
    let _span = perf_span!("disabled-test", field = {
        evaluated = true;
        1
    })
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
fn enabled_span_does_not_require_a_subscriber() {
    let parent = perf_span!("enabled-parent");
    let _parent_guard = parent.enter();
    let _span = perf_span!(parent: &parent, "enabled-test", field = 1_u64).entered();
}

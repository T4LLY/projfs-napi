use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex},
};

use crate::{
    diagnostics::SharedDiagnosticSink,
    notification::NotificationRegistration,
    windows::{
        start_virtualizing, ProjectedFsError, RequiredCallbacks, Result, StartVirtualizingOptions,
        VirtualizationContext, VirtualizationContextRef,
    },
};

use super::{
    diagnostic_observer::native_observer, notification_runtime::ProviderNotificationRuntime,
    requests::CommandCoordinator,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ProviderStartOptions {
    use_negative_path_cache: bool,
    pool_thread_count: u32,
    concurrent_thread_count: u32,
}

impl ProviderStartOptions {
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

    const fn into_native(self) -> StartVirtualizingOptions {
        StartVirtualizingOptions::new(
            self.use_negative_path_cache,
            self.pool_thread_count,
            self.concurrent_thread_count,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleState {
    Running,
    Stopping,
    Stopped,
}

struct OperationState {
    accepting: bool,
    active: usize,
    idle_callbacks: Vec<Box<dyn FnOnce() + Send>>,
}

struct OperationTracker {
    state: Mutex<OperationState>,
    idle: Condvar,
}

impl Default for OperationTracker {
    fn default() -> Self {
        Self {
            state: Mutex::new(OperationState {
                accepting: true,
                active: 0,
                idle_callbacks: Vec::new(),
            }),
            idle: Condvar::new(),
        }
    }
}

impl OperationTracker {
    // Poison recovery is intentional for this tracker. Its guarded state is
    // scalar values and idle callbacks; no callback runs under the lock;
    // it has no secondary index or command-phase graph to reconstruct. This is
    // different from CommandCoordinator, whose poisoned registry fails closed.
    fn acquire(
        self: &Arc<Self>,
        context: VirtualizationContextRef,
    ) -> Result<ProviderContextLease> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.accepting {
            return Err(ProjectedFsError::InvalidNativeState {
                operation: "provider operation",
                detail: "provider is stopping",
            });
        }
        state.active = state
            .active
            .checked_add(1)
            .ok_or(ProjectedFsError::InvalidNativeState {
                operation: "provider operation",
                detail: "active operation count overflowed",
            })?;
        Ok(ProviderContextLease {
            context,
            tracker: self.clone(),
        })
    }

    fn stop_accepting(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.accepting = false;
    }

    fn on_idle(&self, callback: impl FnOnce() + Send + 'static) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        debug_assert!(!state.accepting, "drain must stop admission first");
        if state.active == 0 {
            drop(state);
            callback();
        } else {
            state.idle_callbacks.push(Box::new(callback));
        }
    }

    fn wait_for_idle(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while state.active != 0 {
            state = self
                .idle
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn release(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        debug_assert!(state.active > 0, "provider operation lease underflow");
        state.active -= 1;
        if state.active == 0 {
            let callbacks = std::mem::take(&mut state.idle_callbacks);
            self.idle.notify_all();
            drop(state);
            for callback in callbacks {
                // A failing completion must not prevent other drain waiters
                // from being notified, or unwind through a lease destructor.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
            }
        }
    }
}

pub(crate) struct ProviderContextLease {
    context: VirtualizationContextRef,
    tracker: Arc<OperationTracker>,
}

impl ProviderContextLease {
    pub(crate) const fn context(&self) -> VirtualizationContextRef {
        self.context
    }
}

impl Drop for ProviderContextLease {
    fn drop(&mut self) {
        self.tracker.release();
    }
}

pub(crate) struct ProviderOperationDrain {
    tracker: Arc<OperationTracker>,
}

impl ProviderOperationDrain {
    pub(crate) fn on_idle(self, callback: impl FnOnce() + Send + 'static) {
        self.tracker.on_idle(callback);
    }
}

pub(crate) struct ProviderLifecycle {
    state: LifecycleState,
    context: Option<VirtualizationContext>,
    commands: Arc<CommandCoordinator>,
    operations: Arc<OperationTracker>,
}

impl ProviderLifecycle {
    pub(crate) fn start(
        root_path: &Path,
        callbacks: Arc<dyn RequiredCallbacks>,
        commands: Arc<CommandCoordinator>,
        options: ProviderStartOptions,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> Result<Self> {
        let context = start_virtualizing(
            root_path,
            callbacks,
            commands.clone(),
            options.into_native(),
            None,
            native_observer(&diagnostics),
        )?;
        Ok(Self {
            state: LifecycleState::Running,
            context: Some(context),
            commands,
            operations: Arc::new(OperationTracker::default()),
        })
    }

    pub(crate) fn start_with_notifications(
        root_path: &Path,
        callbacks: Arc<dyn RequiredCallbacks>,
        commands: Arc<CommandCoordinator>,
        options: ProviderStartOptions,
        notifications: NotificationRegistration,
        diagnostics: Option<SharedDiagnosticSink>,
    ) -> Result<Self> {
        let context = start_virtualizing(
            root_path,
            callbacks,
            commands.clone(),
            options.into_native(),
            Some(ProviderNotificationRuntime::into_native_options(
                notifications,
                commands.clone(),
                diagnostics.clone(),
            )),
            native_observer(&diagnostics),
        )?;
        Ok(Self {
            state: LifecycleState::Running,
            context: Some(context),
            commands,
            operations: Arc::new(OperationTracker::default()),
        })
    }

    pub(crate) fn context(&self) -> Option<VirtualizationContextRef> {
        self.context.as_ref().map(VirtualizationContext::as_ref)
    }

    pub(crate) fn context_lease(&self) -> Result<ProviderContextLease> {
        let context = self.context().ok_or(ProjectedFsError::InvalidNativeState {
            operation: "provider operation",
            detail: "provider is not running",
        })?;
        self.operations.acquire(context)
    }

    pub(crate) fn begin_operation_drain(&mut self) -> ProviderOperationDrain {
        if self.state == LifecycleState::Running {
            self.state = LifecycleState::Stopping;
            self.operations.stop_accepting();
        }
        ProviderOperationDrain {
            tracker: self.operations.clone(),
        }
    }

    pub(crate) fn clear_negative_path_cache(&self) -> Result<u32> {
        let context =
            self.context
                .as_ref()
                .ok_or(crate::windows::ProjectedFsError::InvalidNativeState {
                    operation: "PrjClearNegativePathCache",
                    detail: "provider is not running",
                })?;
        context.clear_negative_path_cache()
    }

    pub(crate) fn close(&mut self) {
        if self.state == LifecycleState::Stopped {
            return;
        }

        if self.state == LifecycleState::Running {
            self.state = LifecycleState::Stopping;
            self.operations.stop_accepting();
        }
        // Public operations acquire a lease before moving to their dedicated
        // native thread. Let already-started operations finish before
        // invalidating the virtualization context.
        self.operations.wait_for_idle();
        if let Some(context) = self.context.as_ref() {
            context.begin_stop();
        }
        // No callback completion may start after this point. Any completion
        // already in progress is allowed to finish while the context is valid.
        self.commands.begin_shutdown();
        if let Some(context) = self.context.take() {
            context.stop();
        }
        self.commands.finish_shutdown();
        self.state = LifecycleState::Stopped;
    }
}

impl Drop for ProviderLifecycle {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            mpsc::{self, TryRecvError},
            Arc,
        },
        time::Duration,
    };

    use super::*;
    use crate::windows::CommandCallbacks;

    #[test]
    fn operation_drain_rejects_new_leases_and_waits_for_existing_work() {
        let tracker = Arc::new(OperationTracker::default());
        let lease = tracker
            .acquire(VirtualizationContextRef::for_test())
            .expect("initial lease");
        let second_lease = tracker
            .acquire(VirtualizationContextRef::for_test())
            .expect("second lease");
        tracker.stop_accepting();

        assert!(matches!(
            tracker.acquire(VirtualizationContextRef::for_test()),
            Err(ProjectedFsError::InvalidNativeState {
                operation: "provider operation",
                detail: "provider is stopping",
            })
        ));

        let (done_tx, done_rx) = mpsc::channel();
        let drain = ProviderOperationDrain {
            tracker: tracker.clone(),
        };
        let callback_tracker = tracker.clone();
        drain.on_idle(move || {
            assert!(callback_tracker.state.try_lock().is_ok());
            done_tx.send(()).expect("announce idle");
        });
        assert_eq!(done_rx.try_recv(), Err(TryRecvError::Empty));
        drop(lease);
        assert_eq!(done_rx.try_recv(), Err(TryRecvError::Empty));
        drop(second_lease);
        done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("drain unblocks after final lease");
        let (idle_tx, idle_rx) = mpsc::channel();
        ProviderOperationDrain { tracker }.on_idle(move || {
            idle_tx.send(()).expect("already idle");
        });
        idle_rx.try_recv().expect("immediate idle completion");
    }

    #[test]
    fn lifecycle_transitions_running_to_stopping_to_stopped_once() {
        let commands = Arc::new(CommandCoordinator::default());
        let mut lifecycle = ProviderLifecycle {
            state: LifecycleState::Running,
            context: None,
            commands: commands.clone(),
            operations: Arc::new(OperationTracker::default()),
        };

        assert_eq!(lifecycle.state, LifecycleState::Running);
        lifecycle.begin_operation_drain().on_idle(|| {});
        assert_eq!(lifecycle.state, LifecycleState::Stopping);

        lifecycle.close();
        assert_eq!(lifecycle.state, LifecycleState::Stopped);
        assert!(!CommandCallbacks::callback_started(commands.as_ref(), 99));

        lifecycle.close();
        assert_eq!(lifecycle.state, LifecycleState::Stopped);
    }
}

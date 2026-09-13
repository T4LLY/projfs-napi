use std::{path::Path, sync::Arc};

use crate::{
    notification::NotificationRegistration,
    windows::{
        RequiredCallbacks, Result, StartVirtualizingOptions, VirtualizationContext,
        VirtualizationContextRef, start_virtualizing,
    },
};

use super::requests::CommandCoordinator;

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

pub(crate) struct ProviderLifecycle {
    state: LifecycleState,
    context: Option<VirtualizationContext>,
    commands: Arc<CommandCoordinator>,
}

impl ProviderLifecycle {
    pub(crate) fn start(
        root_path: &Path,
        callbacks: Arc<dyn RequiredCallbacks>,
        commands: Arc<CommandCoordinator>,
        options: ProviderStartOptions,
    ) -> Result<Self> {
        let context = start_virtualizing(
            root_path,
            callbacks,
            commands.clone(),
            options.into_native(),
            None,
        )?;
        Ok(Self {
            state: LifecycleState::Running,
            context: Some(context),
            commands,
        })
    }

    pub(crate) fn start_with_notifications(
        root_path: &Path,
        callbacks: Arc<dyn RequiredCallbacks>,
        commands: Arc<CommandCoordinator>,
        options: ProviderStartOptions,
        notifications: NotificationRegistration,
    ) -> Result<Self> {
        let context = start_virtualizing(
            root_path,
            callbacks,
            commands.clone(),
            options.into_native(),
            Some(notifications.into_native()),
        )?;
        Ok(Self {
            state: LifecycleState::Running,
            context: Some(context),
            commands,
        })
    }

    pub(crate) fn state(&self) -> LifecycleState {
        self.state
    }

    pub(crate) fn context(&self) -> Option<VirtualizationContextRef> {
        self.context.as_ref().map(VirtualizationContext::as_ref)
    }

    pub(crate) fn commands(&self) -> &Arc<CommandCoordinator> {
        &self.commands
    }

    pub(crate) fn clear_negative_path_cache(&self) -> Result<u32> {
        let context = self.context.as_ref().ok_or(
            crate::windows::ProjectedFsError::InvalidNativeState {
                operation: "PrjClearNegativePathCache",
                detail: "provider is not running",
            },
        )?;
        context.clear_negative_path_cache()
    }

    pub(crate) fn close(&mut self) {
        if self.state == LifecycleState::Stopped {
            return;
        }

        self.state = LifecycleState::Stopping;
        if let Some(context) = self.context.as_ref() {
            context.begin_stop();
        }
        // No completion may start after this point. Any completion already in
        // progress is allowed to finish while the native context is still valid.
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

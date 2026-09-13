use std::{path::Path, sync::Arc};

use crate::{
    notification::NotificationRegistration,
    windows::{
        RequiredCallbacks, Result, VirtualizationContext, VirtualizationContextRef,
        start_virtualizing,
    },
};

use super::requests::CommandCoordinator;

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
    ) -> Result<Self> {
        let context = start_virtualizing(root_path, callbacks, commands.clone(), None)?;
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
        notifications: NotificationRegistration,
    ) -> Result<Self> {
        let context = start_virtualizing(
            root_path,
            callbacks,
            commands.clone(),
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

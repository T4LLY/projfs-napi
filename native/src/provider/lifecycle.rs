use std::{path::Path, sync::Arc};

use crate::windows::{
    RequiredCallbacks, Result, VirtualizationContext, VirtualizationContextRef, start_virtualizing,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleState {
    Running,
    Stopping,
    Stopped,
}

pub(crate) struct ProviderLifecycle {
    state: LifecycleState,
    context: Option<VirtualizationContext>,
}

impl ProviderLifecycle {
    pub(crate) fn start(root_path: &Path, callbacks: Arc<dyn RequiredCallbacks>) -> Result<Self> {
        let context = start_virtualizing(root_path, callbacks)?;
        Ok(Self {
            state: LifecycleState::Running,
            context: Some(context),
        })
    }

    pub(crate) fn state(&self) -> LifecycleState {
        self.state
    }

    pub(crate) fn context(&self) -> Option<VirtualizationContextRef> {
        self.context.as_ref().map(VirtualizationContext::as_ref)
    }

    pub(crate) fn close(&mut self) {
        if self.state == LifecycleState::Stopped {
            return;
        }

        self.state = LifecycleState::Stopping;
        if let Some(context) = self.context.take() {
            context.stop();
        }
        self.state = LifecycleState::Stopped;
    }
}

impl Drop for ProviderLifecycle {
    fn drop(&mut self) {
        self.close();
    }
}

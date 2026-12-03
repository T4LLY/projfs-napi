use crate::{
    backing::BackingRetirement, provider::cancellation::CancellationToken,
    windows::VirtualizationContextRef,
};

use super::{AsyncRegistrationError, RequestId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommandState {
    Invoked,
    Registered {
        request_id: RequestId,
        context: VirtualizationContextRef,
    },
    Pending {
        request_id: RequestId,
        context: VirtualizationContextRef,
    },
    NativeAccess {
        request_id: RequestId,
        context: VirtualizationContextRef,
    },
    Completing {
        request_id: RequestId,
        context: VirtualizationContextRef,
    },
}

pub(super) enum Claim<T> {
    Wait,
    Acquired(T),
    Unavailable,
}

pub(super) enum NativeAccessFinish {
    Pending,
    Retire,
    Invalid,
}

pub(super) enum PendingTransition {
    Pending,
    Retire,
    Invalid,
}

#[derive(Debug)]
pub(super) struct CommandRecord {
    state: CommandState,
    cancellation: CancellationToken,
    backing_retirement: Option<BackingRetirement>,
    backing_stage: usize,
}

impl CommandRecord {
    pub(super) fn invoked() -> Self {
        Self {
            state: CommandState::Invoked,
            cancellation: CancellationToken::default(),
            backing_retirement: None,
            backing_stage: 0,
        }
    }

    pub(super) fn request_id(&self) -> Option<RequestId> {
        match self.state {
            CommandState::Invoked => None,
            CommandState::Registered { request_id, .. }
            | CommandState::Pending { request_id, .. }
            | CommandState::NativeAccess { request_id, .. }
            | CommandState::Completing { request_id, .. } => Some(request_id),
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        matches!(self.state, CommandState::Pending { .. })
    }

    pub(super) fn is_native_in_flight(&self) -> bool {
        matches!(
            self.state,
            CommandState::NativeAccess { .. } | CommandState::Completing { .. }
        )
    }

    pub(super) fn register(
        &mut self,
        request_id: RequestId,
        context: VirtualizationContextRef,
    ) -> Result<CancellationToken, AsyncRegistrationError> {
        if self.cancellation.is_cancelled() {
            return Err(AsyncRegistrationError::Cancelled);
        }
        if self.state != CommandState::Invoked {
            return Err(AsyncRegistrationError::AlreadyRegistered);
        }

        self.state = CommandState::Registered {
            request_id,
            context,
        };
        Ok(self.cancellation.clone())
    }

    fn can_dispatch_backing(&self, shutting_down: bool) -> bool {
        !shutting_down && !self.cancellation.is_cancelled() && !self.is_native_in_flight()
    }

    pub(super) fn can_replace_backing_retirement(&self, shutting_down: bool, stage: usize) -> bool {
        self.can_dispatch_backing(shutting_down) && self.backing_stage == stage
    }

    pub(super) fn begin_backing_stage(&mut self, shutting_down: bool, stage: usize) -> bool {
        if !self.can_dispatch_backing(shutting_down) || stage <= self.backing_stage {
            return false;
        }
        self.backing_stage = stage;
        // The continuation can advance only after its preceding operation
        // completed. Its adapter-side work is already gone, so discard the
        // stale cleanup handle without invoking it.
        self.backing_retirement.take();
        true
    }

    pub(super) fn replace_backing_retirement(
        &mut self,
        retirement: Option<BackingRetirement>,
    ) -> Option<BackingRetirement> {
        std::mem::replace(&mut self.backing_retirement, retirement)
    }

    pub(super) fn cancel(&mut self) -> Option<BackingRetirement> {
        self.cancellation.cancel();
        self.backing_retirement.take()
    }

    pub(super) fn claim_native_access(
        &mut self,
        request_id: RequestId,
        shutting_down: bool,
    ) -> Claim<VirtualizationContextRef> {
        if shutting_down || self.cancellation.is_cancelled() {
            return Claim::Unavailable;
        }

        match self.state {
            CommandState::Registered {
                request_id: registered,
                ..
            } if registered == request_id => Claim::Wait,
            CommandState::Pending {
                request_id: pending,
                context,
            } if pending == request_id => {
                self.state = CommandState::NativeAccess {
                    request_id,
                    context,
                };
                // The backing completion that led here already removed its
                // adapter-side pending entry. Do not carry that stale
                // retirement handle into the next hydration stage.
                self.backing_retirement.take();
                Claim::Acquired(context)
            }
            _ => Claim::Unavailable,
        }
    }

    pub(super) fn finish_native_access(
        &mut self,
        request_id: RequestId,
        shutting_down: bool,
    ) -> NativeAccessFinish {
        let context = match self.state {
            CommandState::NativeAccess {
                request_id: active,
                context,
            } if active == request_id => context,
            _ => return NativeAccessFinish::Invalid,
        };

        if shutting_down || self.cancellation.is_cancelled() {
            return NativeAccessFinish::Retire;
        }

        self.state = CommandState::Pending {
            request_id,
            context,
        };
        NativeAccessFinish::Pending
    }

    pub(super) fn claim_completion(
        &mut self,
        request_id: RequestId,
        shutting_down: bool,
    ) -> Claim<VirtualizationContextRef> {
        if shutting_down || self.cancellation.is_cancelled() {
            return Claim::Unavailable;
        }

        match self.state {
            CommandState::Registered {
                request_id: registered,
                ..
            } if registered == request_id => Claim::Wait,
            CommandState::Pending {
                request_id: pending,
                context,
            } if pending == request_id => {
                self.state = CommandState::Completing {
                    request_id,
                    context,
                };
                self.backing_retirement.take();
                Claim::Acquired(context)
            }
            _ => Claim::Unavailable,
        }
    }

    pub(super) fn owns_completion(&self, request_id: RequestId) -> bool {
        matches!(
            self.state,
            CommandState::Completing {
                request_id: active,
                ..
            } if active == request_id
        )
    }

    pub(super) fn transition_to_pending(&mut self, shutting_down: bool) -> PendingTransition {
        if shutting_down || self.cancellation.is_cancelled() {
            return PendingTransition::Retire;
        }

        match self.state {
            CommandState::Registered {
                request_id,
                context,
            } => {
                self.state = CommandState::Pending {
                    request_id,
                    context,
                };
                PendingTransition::Pending
            }
            _ => PendingTransition::Invalid,
        }
    }
}

use std::{
    collections::{HashMap, HashSet},
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    sync::{Condvar, Mutex, MutexGuard},
};

use crate::{
    backing::BackingRetirement,
    windows::{
        CallbackData, CommandCallbacks, HResult, Result, VirtualizationContextRef,
        ERROR_INVALID_PARAMETER, ERROR_IO_PENDING,
    },
};

use super::cancellation::CancellationToken;

mod command;

use command::{Claim, CommandRecord, NativeAccessFinish, PendingTransition};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RequestId(u64);

#[derive(Clone, Debug)]
pub(crate) struct AsyncCommand {
    request_id: RequestId,
    cancellation: CancellationToken,
}

impl AsyncCommand {
    pub(crate) const fn request_id(&self) -> RequestId {
        self.request_id
    }

    pub(crate) fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AsyncRegistrationError {
    ShuttingDown,
    UnknownCommand,
    AlreadyRegistered,
    Cancelled,
}

#[derive(Default)]
struct RegistryState {
    shutting_down: bool,
    next_request_id: u64,
    commands: HashMap<i32, CommandRecord>,
    request_to_command: HashMap<RequestId, i32>,
    early_cancellations: HashSet<i32>,
}

impl RegistryState {
    fn remove_command(&mut self, command_id: i32) -> Option<CommandRecord> {
        let record = self.commands.remove(&command_id)?;
        if let Some(request_id) = record.request_id() {
            let mapped_command_id = self.request_to_command.remove(&request_id);
            debug_assert_eq!(mapped_command_id, Some(command_id));
        }
        Some(record)
    }
}

pub(crate) struct CommandCoordinator {
    state: Mutex<RegistryState>,
    changed: Condvar,
}

impl Default for CommandCoordinator {
    fn default() -> Self {
        Self {
            state: Mutex::new(RegistryState {
                next_request_id: 1,
                ..RegistryState::default()
            }),
            changed: Condvar::new(),
        }
    }
}

impl CommandCoordinator {
    pub(crate) fn register_async(
        &self,
        data: CallbackData<'_>,
    ) -> std::result::Result<AsyncCommand, AsyncRegistrationError> {
        let mut state = self.lock();
        if state.shutting_down {
            return Err(AsyncRegistrationError::ShuttingDown);
        }

        let command_id = data.command_id();
        let request_id = RequestId(state.next_request_id);
        let cancellation = state
            .commands
            .get_mut(&command_id)
            .ok_or(AsyncRegistrationError::UnknownCommand)?
            .register(request_id, data.context())?;

        state.next_request_id = state.next_request_id.wrapping_add(1).max(1);
        state.request_to_command.insert(request_id, command_id);

        Ok(AsyncCommand {
            request_id,
            cancellation,
        })
    }

    /// Reserve the next hydration stage before dispatch, since a backing may
    /// complete on another thread before its dispatch call returns.
    pub(crate) fn begin_backing_stage(&self, request_id: RequestId, stage: usize) -> bool {
        let mut state = self.lock();
        let Some(command_id) = state.request_to_command.get(&request_id).copied() else {
            return false;
        };
        let shutting_down = state.shutting_down;
        state
            .commands
            .get_mut(&command_id)
            .is_some_and(|record| record.begin_backing_stage(shutting_down, stage))
    }

    pub(crate) fn replace_backing_retirement(
        &self,
        request_id: RequestId,
        retirement: Option<BackingRetirement>,
    ) {
        self.replace_backing_retirement_for_stage(request_id, 0, retirement);
    }

    pub(crate) fn replace_backing_retirement_for_stage(
        &self,
        request_id: RequestId,
        stage: usize,
        retirement: Option<BackingRetirement>,
    ) {
        let mut retirement = retirement;
        let previous = {
            let mut state = self.lock();
            let Some(command_id) = state.request_to_command.get(&request_id).copied() else {
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                return;
            };
            let shutting_down = state.shutting_down;
            let Some(record) = state.commands.get_mut(&command_id) else {
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                return;
            };
            if !record.can_replace_backing_retirement(shutting_down, stage) {
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                return;
            }
            record.replace_backing_retirement(retirement.take())
        };

        if let Some(previous) = previous {
            previous.retire();
        }
    }

    /// Temporarily claim a still-pending command for a native operation that
    /// must happen before the final `PrjCompleteCommand` (for example one
    /// streamed `PrjWriteFileData` chunk). Cancellation and shutdown cannot
    /// remove the command or stop the virtualization context while `access` is
    /// running. The returned boolean is false when cancellation/shutdown won
    /// during the native access, in which case the caller must stop processing
    /// without issuing a final completion.
    pub(crate) fn with_pending_native<T>(
        &self,
        request_id: RequestId,
        access: impl FnOnce(VirtualizationContextRef) -> T,
    ) -> Option<(T, bool)> {
        let claim = self.claim_native_access(request_id)?;
        match catch_unwind(AssertUnwindSafe(|| access(claim.context))) {
            Ok(result) => {
                let remains_pending = self.finish_native_access(claim);
                Some((result, remains_pending))
            }
            Err(payload) => {
                self.abandon_claim(claim.request_id, claim.command_id);
                resume_unwind(payload)
            }
        }
    }

    pub(crate) fn complete(&self, request_id: RequestId, result: HResult) -> Result<bool> {
        self.complete_native(request_id, |context, command_id| {
            context.complete_command(command_id, result)
        })
    }

    /// Claim the one native completion before touching callback-scoped Win32
    /// state. If cancellation or shutdown already retired the command, the
    /// closure is not invoked and therefore cannot use a stale context/buffer.
    pub(crate) fn complete_native(
        &self,
        request_id: RequestId,
        complete: impl FnOnce(VirtualizationContextRef, i32) -> Result<()>,
    ) -> Result<bool> {
        let Some(claim) = self.claim_completion(request_id) else {
            return Ok(false);
        };

        match catch_unwind(AssertUnwindSafe(|| {
            complete(claim.context, claim.command_id)
        })) {
            Ok(native_result) => {
                self.finish_completion(claim);
                native_result.map(|()| true)
            }
            Err(payload) => {
                self.abandon_claim(claim.request_id, claim.command_id);
                resume_unwind(payload)
            }
        }
    }

    pub(crate) fn begin_shutdown(&self) {
        let retirements = {
            let mut state = self.lock();
            state.shutting_down = true;

            let mut retirements = Vec::new();
            let pending: Vec<i32> = state
                .commands
                .iter_mut()
                .filter_map(|(&command_id, record)| {
                    if let Some(retirement) = record.cancel() {
                        retirements.push(retirement);
                    }
                    record.is_pending().then_some(command_id)
                })
                .collect();
            for command_id in pending {
                state.remove_command(command_id);
            }
            self.changed.notify_all();
            retirements
        };

        for retirement in retirements {
            retirement.retire();
        }

        let mut state = self.lock();
        while state
            .commands
            .values()
            .any(CommandRecord::is_native_in_flight)
        {
            state = self.wait(state);
        }
    }

    pub(crate) fn finish_shutdown(&self) {
        let retirements = {
            let mut state = self.lock();
            let retirements = state
                .commands
                .values_mut()
                .filter_map(CommandRecord::cancel)
                .collect::<Vec<_>>();
            state.commands.clear();
            state.request_to_command.clear();
            state.early_cancellations.clear();
            self.changed.notify_all();
            retirements
        };

        for retirement in retirements {
            retirement.retire();
        }
    }

    fn claim_native_access(&self, request_id: RequestId) -> Option<NativeAccessClaim> {
        let mut state = self.lock();
        loop {
            let command_id = *state.request_to_command.get(&request_id)?;
            let shutting_down = state.shutting_down;
            let claim = state
                .commands
                .get_mut(&command_id)?
                .claim_native_access(request_id, shutting_down);

            match claim {
                Claim::Wait => state = self.wait(state),
                Claim::Acquired(context) => {
                    return Some(NativeAccessClaim {
                        request_id,
                        command_id,
                        context,
                    });
                }
                Claim::Unavailable => return None,
            }
        }
    }

    fn finish_native_access(&self, claim: NativeAccessClaim) -> bool {
        let mut state = self.lock();
        let shutting_down = state.shutting_down;
        let outcome = match state.commands.get_mut(&claim.command_id) {
            Some(record) => record.finish_native_access(claim.request_id, shutting_down),
            None => return false,
        };

        match outcome {
            NativeAccessFinish::Pending => {
                self.changed.notify_all();
                true
            }
            NativeAccessFinish::Retire => {
                state.remove_command(claim.command_id);
                self.changed.notify_all();
                false
            }
            NativeAccessFinish::Invalid => false,
        }
    }

    fn abandon_claim(&self, request_id: RequestId, command_id: i32) {
        let retirement = {
            let mut state = self.lock();
            if state.request_to_command.get(&request_id).copied() != Some(command_id)
                || !state.commands.get(&command_id).is_some_and(|record| {
                    record.request_id() == Some(request_id) && record.is_native_in_flight()
                })
            {
                return;
            }

            let Some(mut record) = state.remove_command(command_id) else {
                return;
            };
            let retirement = record.cancel();
            self.changed.notify_all();
            retirement
        };

        if let Some(retirement) = retirement {
            retirement.retire();
        }
    }

    fn claim_completion(&self, request_id: RequestId) -> Option<CompletionClaim> {
        let mut state = self.lock();
        loop {
            let command_id = *state.request_to_command.get(&request_id)?;
            let shutting_down = state.shutting_down;
            let claim = state
                .commands
                .get_mut(&command_id)?
                .claim_completion(request_id, shutting_down);

            match claim {
                Claim::Wait => state = self.wait(state),
                Claim::Acquired(context) => {
                    return Some(CompletionClaim {
                        request_id,
                        command_id,
                        context,
                    });
                }
                Claim::Unavailable => return None,
            }
        }
    }

    fn finish_completion(&self, claim: CompletionClaim) {
        let mut state = self.lock();
        if state
            .commands
            .get(&claim.command_id)
            .is_some_and(|record| record.owns_completion(claim.request_id))
        {
            state.remove_command(claim.command_id);
        }
        self.changed.notify_all();
    }

    fn cancel_command_inner(&self, command_id: i32) {
        let retirement = {
            let mut state = self.lock();
            let Some(record) = state.commands.get_mut(&command_id) else {
                if !state.shutting_down {
                    state.early_cancellations.insert(command_id);
                }
                return;
            };
            let retirement = record.cancel();
            let remove_pending = record.is_pending();

            if remove_pending {
                state.remove_command(command_id);
            }
            // NativeAccess owns a short-lived call such as PrjWriteFileData;
            // its release path observes cancellation and retires the command.
            // Completing already owns the one allowed PrjCompleteCommand call.
            // Cancellation is still recorded for cooperative work, but cannot
            // invalidate either native call while it is in flight.
            self.changed.notify_all();
            retirement
        };

        if let Some(retirement) = retirement {
            retirement.retire();
        }
    }

    fn callback_finished_inner(&self, command_id: i32, result: HResult) -> HResult {
        let mut state = self.lock();
        let pending = HResult::from_win32(ERROR_IO_PENDING);
        let invalid = HResult::from_win32(ERROR_INVALID_PARAMETER);

        if result != pending {
            let retirement = state
                .remove_command(command_id)
                .and_then(|mut record| record.cancel());
            self.changed.notify_all();
            drop(state);
            if let Some(retirement) = retirement {
                retirement.retire();
            }
            return result;
        }

        let shutting_down = state.shutting_down;
        let Some(record) = state.commands.get_mut(&command_id) else {
            return invalid;
        };
        let transition = record.transition_to_pending(shutting_down);

        match transition {
            PendingTransition::Pending => {
                self.changed.notify_all();
                pending
            }
            PendingTransition::Retire => {
                let retirement = state
                    .remove_command(command_id)
                    .and_then(|mut record| record.cancel());
                self.changed.notify_all();
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                // The cancel callback means the originating I/O is already over;
                // keeping ERROR_IO_PENDING avoids issuing a second completion.
                pending
            }
            PendingTransition::Invalid => {
                let retirement = state
                    .remove_command(command_id)
                    .and_then(|mut record| record.cancel());
                self.changed.notify_all();
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                invalid
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, RegistryState> {
        // Intentionally fail closed on poison. RegistryState maintains
        // cross-index and phase invariants between `commands`,
        // `request_to_command`, cancellation, retirement, and native-access
        // ownership. After a panic there is no local reconstruction that can
        // prove those structures still agree, so recovering the poisoned guard
        // could permit a duplicate completion or stale virtualization-context
        // access. The Windows FFI trampoline contains this panic as E_FAIL.
        self.state.lock().expect("command registry mutex poisoned")
    }

    fn wait<'a>(&self, state: MutexGuard<'a, RegistryState>) -> MutexGuard<'a, RegistryState> {
        self.changed
            .wait(state)
            .expect("command registry mutex poisoned while waiting")
    }
}

impl CommandCallbacks for CommandCoordinator {
    fn callback_started(&self, command_id: i32) -> bool {
        let mut state = self.lock();
        if state.shutting_down || state.commands.contains_key(&command_id) {
            return false;
        }
        let cancelled_before_entry = state.early_cancellations.remove(&command_id);
        let mut record = CommandRecord::invoked();
        if cancelled_before_entry {
            let _ = record.cancel();
        }
        state.commands.insert(command_id, record);
        true
    }

    fn callback_finished(&self, command_id: i32, result: HResult) -> HResult {
        self.callback_finished_inner(command_id, result)
    }

    fn cancel_command(&self, command_id: i32) {
        self.cancel_command_inner(command_id);
    }
}

#[derive(Clone, Copy)]
struct NativeAccessClaim {
    request_id: RequestId,
    command_id: i32,
    context: VirtualizationContextRef,
}

#[derive(Clone, Copy)]
struct CompletionClaim {
    request_id: RequestId,
    command_id: i32,
    context: VirtualizationContextRef,
}

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Mutex, MutexGuard},
};

use crate::{
    backing::BackingRetirement,
    windows::{
        CallbackData, CommandCallbacks, ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, HResult, Result,
        VirtualizationContextRef,
    },
};

use super::cancellation::CancellationToken;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommandPhase {
    Invoked,
    Registered,
    Pending,
    NativeAccess,
    Completing,
}

#[derive(Debug)]
struct CommandRecord {
    phase: CommandPhase,
    request_id: Option<RequestId>,
    context: Option<VirtualizationContextRef>,
    cancellation: CancellationToken,
    backing_retirement: Option<BackingRetirement>,
}

impl CommandRecord {
    fn invoked() -> Self {
        Self {
            phase: CommandPhase::Invoked,
            request_id: None,
            context: None,
            cancellation: CancellationToken::default(),
            backing_retirement: None,
        }
    }
}

#[derive(Default)]
struct RegistryState {
    shutting_down: bool,
    next_request_id: u64,
    commands: HashMap<i32, CommandRecord>,
    request_to_command: HashMap<RequestId, i32>,
    early_cancellations: HashSet<i32>,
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
        let cancelled = state
            .commands
            .get(&command_id)
            .ok_or(AsyncRegistrationError::UnknownCommand)?
            .cancellation
            .is_cancelled();
        if cancelled {
            return Err(AsyncRegistrationError::Cancelled);
        }
        if state
            .commands
            .get(&command_id)
            .is_some_and(|record| record.phase != CommandPhase::Invoked)
        {
            return Err(AsyncRegistrationError::AlreadyRegistered);
        }

        let request_id = RequestId(state.next_request_id);
        state.next_request_id = state.next_request_id.wrapping_add(1).max(1);

        let record = state
            .commands
            .get_mut(&command_id)
            .expect("command existence checked above");
        record.phase = CommandPhase::Registered;
        record.request_id = Some(request_id);
        record.context = Some(data.context());
        let cancellation = record.cancellation.clone();
        state.request_to_command.insert(request_id, command_id);

        Ok(AsyncCommand {
            request_id,
            cancellation,
        })
    }

    pub(crate) fn replace_backing_retirement(
        &self,
        request_id: RequestId,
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
            if shutting_down
                || record.cancellation.is_cancelled()
                || matches!(record.phase, CommandPhase::NativeAccess | CommandPhase::Completing)
            {
                drop(state);
                if let Some(retirement) = retirement {
                    retirement.retire();
                }
                return;
            }
            std::mem::replace(&mut record.backing_retirement, retirement.take())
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
        let result = access(claim.context);
        let remains_pending = self.finish_native_access(claim);
        Some((result, remains_pending))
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

        let native_result = complete(claim.context, claim.command_id);
        self.finish_completion(claim);
        native_result.map(|()| true)
    }

    pub(crate) fn begin_shutdown(&self) {
        let retirements = {
            let mut state = self.lock();
            state.shutting_down = true;

            let mut retirements = Vec::new();
            let pending: Vec<(i32, Option<RequestId>)> = state
                .commands
                .iter_mut()
                .filter_map(|(&command_id, record)| {
                    record.cancellation.cancel();
                    if let Some(retirement) = record.backing_retirement.take() {
                        retirements.push(retirement);
                    }
                    (record.phase == CommandPhase::Pending)
                        .then_some((command_id, record.request_id))
                })
                .collect();
            for (command_id, request_id) in pending {
                state.commands.remove(&command_id);
                if let Some(request_id) = request_id {
                    state.request_to_command.remove(&request_id);
                }
            }
            self.changed.notify_all();
            retirements
        };

        for retirement in retirements {
            retirement.retire();
        }

        let mut state = self.lock();
        while state.commands.values().any(|record| {
            matches!(record.phase, CommandPhase::NativeAccess | CommandPhase::Completing)
        }) {
            state = self.wait(state);
        }
    }

    pub(crate) fn finish_shutdown(&self) {
        let retirements = {
            let mut state = self.lock();
            let retirements = state
                .commands
                .values_mut()
                .filter_map(|record| {
                    record.cancellation.cancel();
                    record.backing_retirement.take()
                })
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
            let record = state.commands.get(&command_id)?;

            if record.cancellation.is_cancelled() || state.shutting_down {
                return None;
            }

            match record.phase {
                CommandPhase::Registered => {
                    state = self.wait(state);
                }
                CommandPhase::Pending => {
                    let record = state
                        .commands
                        .get_mut(&command_id)
                        .expect("request index points to command");
                    record.phase = CommandPhase::NativeAccess;
                    // The backing completion that led here already removed its
                    // adapter-side pending entry. Do not carry that stale
                    // retirement handle into the next hydration stage.
                    record.backing_retirement.take();
                    let context = record.context.expect("async registration stores context");
                    return Some(NativeAccessClaim {
                        request_id,
                        command_id,
                        context,
                    });
                }
                CommandPhase::NativeAccess | CommandPhase::Completing | CommandPhase::Invoked => {
                    return None;
                }
            }
        }
    }

    fn finish_native_access(&self, claim: NativeAccessClaim) -> bool {
        let mut state = self.lock();
        let shutting_down = state.shutting_down;
        let Some(record) = state.commands.get_mut(&claim.command_id) else {
            return false;
        };
        if record.phase != CommandPhase::NativeAccess
            || record.request_id != Some(claim.request_id)
        {
            return false;
        }

        if shutting_down || record.cancellation.is_cancelled() {
            state.commands.remove(&claim.command_id);
            state.request_to_command.remove(&claim.request_id);
            self.changed.notify_all();
            return false;
        }

        record.phase = CommandPhase::Pending;
        self.changed.notify_all();
        true
    }

    fn claim_completion(&self, request_id: RequestId) -> Option<CompletionClaim> {
        let mut state = self.lock();
        loop {
            let command_id = *state.request_to_command.get(&request_id)?;
            let record = state.commands.get(&command_id)?;

            if record.cancellation.is_cancelled() || state.shutting_down {
                return None;
            }

            match record.phase {
                CommandPhase::Registered => {
                    state = self.wait(state);
                }
                CommandPhase::Pending => {
                    let record = state
                        .commands
                        .get_mut(&command_id)
                        .expect("request index points to command");
                    record.phase = CommandPhase::Completing;
                    record.backing_retirement.take();
                    let context = record.context.expect("async registration stores context");
                    return Some(CompletionClaim {
                        request_id,
                        command_id,
                        context,
                    });
                }
                CommandPhase::NativeAccess | CommandPhase::Completing | CommandPhase::Invoked => {
                    return None;
                }
            }
        }
    }

    fn finish_completion(&self, claim: CompletionClaim) {
        let mut state = self.lock();
        if state
            .commands
            .get(&claim.command_id)
            .is_some_and(|record| {
                record.phase == CommandPhase::Completing
                    && record.request_id == Some(claim.request_id)
            })
        {
            state.commands.remove(&claim.command_id);
            state.request_to_command.remove(&claim.request_id);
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
            record.cancellation.cancel();
            let retirement = record.backing_retirement.take();

            if record.phase == CommandPhase::Pending {
                let request_id = record.request_id;
                state.commands.remove(&command_id);
                if let Some(request_id) = request_id {
                    state.request_to_command.remove(&request_id);
                }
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
            if let Some(record) = state.commands.remove(&command_id) {
                record.cancellation.cancel();
                if let Some(request_id) = record.request_id {
                    state.request_to_command.remove(&request_id);
                }
            }
            self.changed.notify_all();
            return result;
        }

        let shutting_down = state.shutting_down;
        let Some(record) = state.commands.get_mut(&command_id) else {
            return invalid;
        };
        if record.cancellation.is_cancelled() || shutting_down {
            let request_id = record.request_id;
            state.commands.remove(&command_id);
            if let Some(request_id) = request_id {
                state.request_to_command.remove(&request_id);
            }
            self.changed.notify_all();
            // The cancel callback means the originating I/O is already over;
            // keeping ERROR_IO_PENDING avoids issuing a second completion.
            return pending;
        }
        if record.phase != CommandPhase::Registered {
            state.commands.remove(&command_id);
            self.changed.notify_all();
            return invalid;
        }

        record.phase = CommandPhase::Pending;
        self.changed.notify_all();
        pending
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
        let record = CommandRecord::invoked();
        if cancelled_before_entry {
            record.cancellation.cancel();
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

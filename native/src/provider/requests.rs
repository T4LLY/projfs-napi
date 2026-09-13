use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Mutex, MutexGuard},
};

use crate::windows::{
    CallbackData, CommandCallbacks, DirectoryEntryBufferHandle, ERROR_INVALID_PARAMETER,
    ERROR_IO_PENDING, HResult, Result, VirtualizationContextRef,
};

use super::cancellation::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RequestId(u64);

impl RequestId {
    pub(crate) const fn value(self) -> u64 {
        self.0
    }
}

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
    Completing,
}

#[derive(Clone, Debug)]
struct CommandRecord {
    phase: CommandPhase,
    request_id: Option<RequestId>,
    context: Option<VirtualizationContextRef>,
    cancellation: CancellationToken,
}

impl CommandRecord {
    fn invoked() -> Self {
        Self {
            phase: CommandPhase::Invoked,
            request_id: None,
            context: None,
            cancellation: CancellationToken::default(),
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

    pub(crate) fn complete(&self, request_id: RequestId, result: HResult) -> Result<bool> {
        self.complete_native(request_id, |context, command_id| {
            context.complete_command(command_id, result)
        })
    }

    pub(crate) fn complete_enumeration(
        &self,
        request_id: RequestId,
        result: HResult,
        buffer: DirectoryEntryBufferHandle,
    ) -> Result<bool> {
        self.complete_native(request_id, |context, command_id| {
            context.complete_enumeration_command(command_id, result, buffer)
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
        let mut state = self.lock();
        state.shutting_down = true;

        let pending: Vec<(i32, Option<RequestId>)> = state
            .commands
            .iter_mut()
            .filter_map(|(&command_id, record)| {
                record.cancellation.cancel();
                (record.phase == CommandPhase::Pending).then_some((command_id, record.request_id))
            })
            .collect();
        for (command_id, request_id) in pending {
            state.commands.remove(&command_id);
            if let Some(request_id) = request_id {
                state.request_to_command.remove(&request_id);
            }
        }
        self.changed.notify_all();

        while state
            .commands
            .values()
            .any(|record| record.phase == CommandPhase::Completing)
        {
            state = self.wait(state);
        }
    }

    pub(crate) fn finish_shutdown(&self) {
        let mut state = self.lock();
        for record in state.commands.values() {
            record.cancellation.cancel();
        }
        state.commands.clear();
        state.request_to_command.clear();
        state.early_cancellations.clear();
        self.changed.notify_all();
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
                    let context = record.context.expect("async registration stores context");
                    return Some(CompletionClaim {
                        request_id,
                        command_id,
                        context,
                    });
                }
                CommandPhase::Completing | CommandPhase::Invoked => return None,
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
        let mut state = self.lock();
        let Some(record) = state.commands.get_mut(&command_id) else {
            if !state.shutting_down {
                state.early_cancellations.insert(command_id);
            }
            return;
        };
        record.cancellation.cancel();

        if record.phase == CommandPhase::Pending {
            let request_id = record.request_id;
            state.commands.remove(&command_id);
            if let Some(request_id) = request_id {
                state.request_to_command.remove(&request_id);
            }
        }
        // A Completing command already owns the one allowed PrjCompleteCommand
        // call. Cancellation is still recorded for cooperative work, but it
        // cannot steal completion ownership.
        self.changed.notify_all();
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
struct CompletionClaim {
    request_id: RequestId,
    command_id: i32,
    context: VirtualizationContextRef,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started(coordinator: &CommandCoordinator, command_id: i32) {
        assert!(CommandCallbacks::callback_started(coordinator, command_id));
    }

    fn fake_data(command_id: i32) -> CallbackData<'static> {
        CallbackData::for_test(command_id)
    }

    #[test]
    fn cancellation_before_async_registration_is_not_lost() {
        let coordinator = CommandCoordinator::default();
        CommandCallbacks::cancel_command(&coordinator, 11);
        started(&coordinator, 11);
        assert!(matches!(
            coordinator.register_async(fake_data(11)),
            Err(AsyncRegistrationError::Cancelled)
        ));
        assert_eq!(
            CommandCallbacks::callback_finished(
                &coordinator,
                11,
                HResult::from_win32(ERROR_IO_PENDING),
            ),
            HResult::from_win32(ERROR_IO_PENDING)
        );
    }

    #[test]
    fn registered_command_is_retired_when_callback_returns_synchronously() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 16);
        let command = coordinator.register_async(fake_data(16)).expect("register");
        let success = HResult::new(0);

        assert_eq!(
            CommandCallbacks::callback_finished(&coordinator, 16, success),
            success
        );
        assert!(coordinator.claim_completion(command.request_id()).is_none());
    }

    #[test]
    fn cancellation_after_pending_prevents_completion_claim() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 21);
        let command = coordinator.register_async(fake_data(21)).expect("register");
        assert_eq!(
            CommandCallbacks::callback_finished(
                &coordinator,
                21,
                HResult::from_win32(ERROR_IO_PENDING),
            ),
            HResult::from_win32(ERROR_IO_PENDING)
        );
        CommandCallbacks::cancel_command(&coordinator, 21);
        assert!(command.cancellation().is_cancelled());
        assert!(coordinator.claim_completion(command.request_id()).is_none());
    }

    #[test]
    fn completion_claim_is_exactly_once() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 31);
        let command = coordinator.register_async(fake_data(31)).expect("register");
        CommandCallbacks::callback_finished(
            &coordinator,
            31,
            HResult::from_win32(ERROR_IO_PENDING),
        );

        let claim = coordinator
            .claim_completion(command.request_id())
            .expect("first completion owns command");
        assert!(coordinator.claim_completion(command.request_id()).is_none());
        CommandCallbacks::cancel_command(&coordinator, 31);
        coordinator.finish_completion(claim);
        assert!(coordinator.claim_completion(command.request_id()).is_none());
    }


    #[test]
    fn duplicate_async_registration_cannot_create_a_second_owner() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 18);
        let command = coordinator.register_async(fake_data(18)).expect("register");

        assert!(matches!(
            coordinator.register_async(fake_data(18)),
            Err(AsyncRegistrationError::AlreadyRegistered)
        ));
        assert_eq!(
            CommandCallbacks::callback_finished(
                &coordinator,
                18,
                HResult::from_win32(ERROR_IO_PENDING),
            ),
            HResult::from_win32(ERROR_IO_PENDING)
        );
        assert!(coordinator.claim_completion(command.request_id()).is_some());
    }

    #[test]
    fn pending_result_without_async_registration_is_rejected_and_retired() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 19);

        assert_eq!(
            CommandCallbacks::callback_finished(
                &coordinator,
                19,
                HResult::from_win32(ERROR_IO_PENDING),
            ),
            HResult::from_win32(ERROR_INVALID_PARAMETER)
        );
        assert!(matches!(
            coordinator.register_async(fake_data(19)),
            Err(AsyncRegistrationError::UnknownCommand)
        ));
    }

    #[test]
    fn shutdown_waits_for_completion_that_already_owns_the_command() {
        use std::{
            sync::{Arc, mpsc},
            thread,
            time::Duration,
        };

        let coordinator = Arc::new(CommandCoordinator::default());
        started(&coordinator, 51);
        let command = coordinator.register_async(fake_data(51)).expect("register");
        CommandCallbacks::callback_finished(
            coordinator.as_ref(),
            51,
            HResult::from_win32(ERROR_IO_PENDING),
        );
        let claim = coordinator
            .claim_completion(command.request_id())
            .expect("completion owns command");

        let (entered_tx, entered_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let shutdown = coordinator.clone();
        let thread = thread::spawn(move || {
            entered_tx.send(()).expect("announce shutdown");
            shutdown.begin_shutdown();
            done_tx.send(()).expect("announce completion");
        });

        entered_rx.recv().expect("shutdown thread started");
        assert!(done_rx.recv_timeout(Duration::from_millis(20)).is_err());
        coordinator.finish_completion(claim);
        done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("shutdown unblocks after completion finishes");
        thread.join().expect("shutdown thread");
        coordinator.finish_shutdown();
    }

    #[test]
    fn shutdown_cancels_pending_commands() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 41);
        let command = coordinator.register_async(fake_data(41)).expect("register");
        CommandCallbacks::callback_finished(
            &coordinator,
            41,
            HResult::from_win32(ERROR_IO_PENDING),
        );

        coordinator.begin_shutdown();
        assert!(command.cancellation().is_cancelled());
        assert!(coordinator.claim_completion(command.request_id()).is_none());
        coordinator.finish_shutdown();
        assert!(!CommandCallbacks::callback_started(&coordinator, 42));
    }
}

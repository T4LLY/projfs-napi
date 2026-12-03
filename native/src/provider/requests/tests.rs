use super::*;

fn started(coordinator: &CommandCoordinator, command_id: i32) {
    assert!(CommandCallbacks::callback_started(coordinator, command_id));
}

fn fake_data(command_id: i32) -> CallbackData<'static> {
    CallbackData::for_test(command_id)
}

fn assert_registry_indexes_consistent(coordinator: &CommandCoordinator) {
    let state = coordinator.lock();
    for (&request_id, &command_id) in &state.request_to_command {
        let record = state
            .commands
            .get(&command_id)
            .expect("request index points to a live command");
        assert_eq!(record.request_id(), Some(request_id));
    }
    for (&command_id, record) in &state.commands {
        if let Some(request_id) = record.request_id() {
            assert_eq!(state.request_to_command.get(&request_id), Some(&command_id));
        }
    }
}

fn registered_pending(coordinator: &CommandCoordinator, command_id: i32) -> AsyncCommand {
    started(coordinator, command_id);
    let command = coordinator
        .register_async(fake_data(command_id))
        .expect("register");
    assert_eq!(
        CommandCallbacks::callback_finished(
            coordinator,
            command_id,
            HResult::from_win32(ERROR_IO_PENDING),
        ),
        HResult::from_win32(ERROR_IO_PENDING),
    );
    command
}

fn assert_panic_claim_abandoned(
    coordinator: &CommandCoordinator,
    command: &AsyncCommand,
    command_id: i32,
) {
    let state = coordinator.lock();
    assert!(
        !state.commands.contains_key(&command_id),
        "panic retained an in-flight claim: {:?}",
        state.commands.get(&command_id),
    );
    assert!(!state.request_to_command.contains_key(&command.request_id()));
    for (&request_id, &indexed_command_id) in &state.request_to_command {
        let record = state
            .commands
            .get(&indexed_command_id)
            .expect("request index points to a live command");
        assert_eq!(record.request_id(), Some(request_id));
    }
    for (&indexed_command_id, record) in &state.commands {
        if let Some(request_id) = record.request_id() {
            assert_eq!(
                state.request_to_command.get(&request_id),
                Some(&indexed_command_id)
            );
        }
    }
    drop(state);
    assert!(command.cancellation().is_cancelled());
}

fn assert_panic_payload(panic: Box<dyn std::any::Any + Send>, expected: &'static str) {
    assert_eq!(panic.downcast_ref::<&'static str>(), Some(&expected));
}

fn wait_until_shutting_down(coordinator: &CommandCoordinator) {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if coordinator.lock().shutting_down {
            return;
        }
        assert!(Instant::now() < deadline, "shutdown did not begin in time");
        thread::yield_now();
    }
}

#[test]
fn poisoned_command_registry_fails_closed() {
    use std::{
        panic::{catch_unwind, AssertUnwindSafe},
        sync::Arc,
        thread,
    };

    let coordinator = Arc::new(CommandCoordinator::default());
    let poisoned = coordinator.clone();
    let panic = thread::spawn(move || {
        let _guard = poisoned.state.lock().expect("lock before poisoning");
        panic!("poison command registry");
    })
    .join();
    assert!(panic.is_err());

    let attempted_recovery = catch_unwind(AssertUnwindSafe(|| {
        CommandCallbacks::callback_started(coordinator.as_ref(), 7)
    }));
    assert!(attempted_recovery.is_err());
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
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    for result in [
        HResult::new(0),
        HResult::from_win32(ERROR_INVALID_PARAMETER),
    ] {
        let coordinator = Arc::new(CommandCoordinator::default());
        started(&coordinator, 16);
        let command = coordinator.register_async(fake_data(16)).expect("register");
        let retired = Arc::new(AtomicUsize::new(0));
        let retired_sink = retired.clone();
        let registry = coordinator.clone();
        coordinator.replace_backing_retirement(
            command.request_id(),
            Some(BackingRetirement::new(move || {
                assert!(registry.state.try_lock().is_ok());
                retired_sink.fetch_add(1, Ordering::SeqCst);
            })),
        );

        assert_eq!(
            CommandCallbacks::callback_finished(&*coordinator, 16, result),
            result
        );
        assert!(command.cancellation().is_cancelled());
        assert!(coordinator.claim_completion(command.request_id()).is_none());
        assert_registry_indexes_consistent(&coordinator);
        assert_eq!(retired.load(Ordering::SeqCst), 1);
        coordinator.begin_shutdown();
        coordinator.finish_shutdown();
        assert_eq!(retired.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn shutdown_clears_early_cancellations_and_ignores_late_unknown_ids() {
    let coordinator = CommandCoordinator::default();
    CommandCallbacks::cancel_command(&coordinator, 17);
    assert!(coordinator.lock().early_cancellations.contains(&17));
    coordinator.begin_shutdown();
    CommandCallbacks::cancel_command(&coordinator, 18);
    coordinator.finish_shutdown();
    CommandCallbacks::cancel_command(&coordinator, 19);
    assert!(coordinator.lock().early_cancellations.is_empty());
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
fn cancellation_retires_attached_backing_work() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 22);
    let command = coordinator.register_async(fake_data(22)).expect("register");
    let retired = Arc::new(AtomicUsize::new(0));
    let retired_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            retired_sink.fetch_add(1, Ordering::SeqCst);
        })),
    );
    CommandCallbacks::callback_finished(&coordinator, 22, HResult::from_win32(ERROR_IO_PENDING));

    CommandCallbacks::cancel_command(&coordinator, 22);

    assert_eq!(retired.load(Ordering::SeqCst), 1);
    assert!(coordinator.claim_completion(command.request_id()).is_none());
}

#[test]
fn replacing_backing_retirement_retires_previous_stage() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 24);
    let command = coordinator.register_async(fake_data(24)).expect("register");
    let retired = Arc::new(AtomicUsize::new(0));

    let first_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            first_sink.fetch_add(1, Ordering::SeqCst);
        })),
    );
    let second_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            second_sink.fetch_add(10, Ordering::SeqCst);
        })),
    );

    assert_eq!(retired.load(Ordering::SeqCst), 1);
    CommandCallbacks::callback_finished(&coordinator, 24, HResult::from_win32(ERROR_IO_PENDING));
    CommandCallbacks::cancel_command(&coordinator, 24);
    assert_eq!(retired.load(Ordering::SeqCst), 11);
}

#[test]
fn late_chunk_retirement_cannot_replace_a_newer_stage() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 72);
    let request = command.request_id();
    let retired = Arc::new(AtomicUsize::new(0));
    assert!(coordinator.begin_backing_stage(request, 1));
    // The worker completes the first chunk before dispatch returns its
    // retirement handle, then advances and attaches the second handle.
    assert_eq!(
        coordinator.with_pending_native(request, |_| ()),
        Some(((), true))
    );
    assert!(coordinator.begin_backing_stage(request, 2));
    let second = retired.clone();
    coordinator.replace_backing_retirement_for_stage(
        request,
        2,
        Some(BackingRetirement::new(move || {
            second.fetch_add(10, Ordering::SeqCst);
        })),
    );
    let first = retired.clone();
    coordinator.replace_backing_retirement_for_stage(
        request,
        1,
        Some(BackingRetirement::new(move || {
            first.fetch_add(1, Ordering::SeqCst);
        })),
    );
    assert_eq!(retired.load(Ordering::SeqCst), 1);
    CommandCallbacks::cancel_command(&coordinator, 72);
    assert_eq!(retired.load(Ordering::SeqCst), 11);
    assert!(!coordinator.begin_backing_stage(request, 3));
}

#[test]
fn late_metadata_retirement_cannot_replace_first_chunk() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 73);
    let command = coordinator.register_async(fake_data(73)).expect("register");
    let request = command.request_id();
    let retired = Arc::new(AtomicUsize::new(0));
    // Metadata may finish while the original callback is still registered.
    assert!(coordinator.begin_backing_stage(request, 1));
    let chunk = retired.clone();
    coordinator.replace_backing_retirement_for_stage(
        request,
        1,
        Some(BackingRetirement::new(move || {
            chunk.fetch_add(10, Ordering::SeqCst);
        })),
    );
    let metadata = retired.clone();
    coordinator.replace_backing_retirement(
        request,
        Some(BackingRetirement::new(move || {
            metadata.fetch_add(1, Ordering::SeqCst);
        })),
    );
    assert_eq!(retired.load(Ordering::SeqCst), 1);
    CommandCallbacks::callback_finished(&coordinator, 73, HResult::from_win32(ERROR_IO_PENDING));
    CommandCallbacks::cancel_command(&coordinator, 73);
    assert_eq!(retired.load(Ordering::SeqCst), 11);
}

#[test]
fn retirement_attached_after_cancellation_runs_immediately() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 23);
    let command = coordinator.register_async(fake_data(23)).expect("register");
    CommandCallbacks::cancel_command(&coordinator, 23);

    let retired = Arc::new(AtomicUsize::new(0));
    let retired_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            retired_sink.fetch_add(1, Ordering::SeqCst);
        })),
    );

    assert_eq!(retired.load(Ordering::SeqCst), 1);
}

#[test]
fn completion_claim_is_exactly_once() {
    let coordinator = CommandCoordinator::default();
    started(&coordinator, 31);
    let command = coordinator.register_async(fake_data(31)).expect("register");
    CommandCallbacks::callback_finished(&coordinator, 31, HResult::from_win32(ERROR_IO_PENDING));

    let claim = coordinator
        .claim_completion(command.request_id())
        .expect("first completion owns command");
    assert!(coordinator.claim_completion(command.request_id()).is_none());
    CommandCallbacks::cancel_command(&coordinator, 31);
    coordinator.finish_completion(claim);
    assert!(coordinator.claim_completion(command.request_id()).is_none());
}

#[test]
fn cancellation_during_native_access_retires_without_final_completion() {
    let coordinator = CommandCoordinator::default();
    started(&coordinator, 32);
    let command = coordinator.register_async(fake_data(32)).expect("register");
    CommandCallbacks::callback_finished(&coordinator, 32, HResult::from_win32(ERROR_IO_PENDING));

    let outcome = coordinator
        .with_pending_native(command.request_id(), |_context| {
            CommandCallbacks::cancel_command(&coordinator, 32);
            7_u32
        })
        .expect("native access owns pending command");

    assert_eq!(outcome, (7, false));
    assert!(command.cancellation().is_cancelled());
    assert!(coordinator.claim_completion(command.request_id()).is_none());
}

#[test]
fn shutdown_waits_for_in_flight_native_access() {
    use std::{
        sync::{mpsc, Arc},
        thread,
        time::Duration,
    };

    let coordinator = Arc::new(CommandCoordinator::default());
    started(coordinator.as_ref(), 33);
    let command = coordinator.register_async(fake_data(33)).expect("register");
    CommandCallbacks::callback_finished(
        coordinator.as_ref(),
        33,
        HResult::from_win32(ERROR_IO_PENDING),
    );

    let (access_entered_tx, access_entered_rx) = mpsc::channel();
    let (release_access_tx, release_access_rx) = mpsc::channel();
    let access_coordinator = coordinator.clone();
    let request_id = command.request_id();
    let access_thread = thread::spawn(move || {
        access_coordinator
            .with_pending_native(request_id, |_context| {
                access_entered_tx.send(()).expect("announce native access");
                release_access_rx.recv().expect("release native access");
            })
            .expect("native access owns pending command")
    });

    access_entered_rx.recv().expect("native access started");
    let (shutdown_done_tx, shutdown_done_rx) = mpsc::channel();
    let shutdown_coordinator = coordinator.clone();
    let shutdown_thread = thread::spawn(move || {
        shutdown_coordinator.begin_shutdown();
        shutdown_done_tx.send(()).expect("announce shutdown");
    });

    assert!(shutdown_done_rx
        .recv_timeout(Duration::from_millis(20))
        .is_err());
    release_access_tx.send(()).expect("release access");
    assert_eq!(access_thread.join().expect("access thread"), ((), false));
    shutdown_done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("shutdown waits only until native access exits");
    shutdown_thread.join().expect("shutdown thread");
    coordinator.finish_shutdown();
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
fn invalid_pending_transition_retires_both_registry_indexes() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 20);
    let command = coordinator.register_async(fake_data(20)).expect("register");
    let retired = Arc::new(AtomicUsize::new(0));
    let retired_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            retired_sink.fetch_add(1, Ordering::SeqCst);
        })),
    );
    let pending = HResult::from_win32(ERROR_IO_PENDING);

    assert_eq!(
        CommandCallbacks::callback_finished(&coordinator, 20, pending),
        pending
    );
    assert_registry_indexes_consistent(&coordinator);

    assert_eq!(
        CommandCallbacks::callback_finished(&coordinator, 20, pending),
        HResult::from_win32(ERROR_INVALID_PARAMETER)
    );
    assert_eq!(retired.load(Ordering::SeqCst), 1);
    assert_registry_indexes_consistent(&coordinator);

    let state = coordinator.lock();
    assert!(!state.commands.contains_key(&20));
    assert!(!state.request_to_command.contains_key(&command.request_id()));
}

#[test]
fn shutdown_waits_for_completion_that_already_owns_the_command() {
    use std::{
        sync::{mpsc, Arc},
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
fn shutdown_retires_attached_backing_work() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let coordinator = CommandCoordinator::default();
    started(&coordinator, 40);
    let command = coordinator.register_async(fake_data(40)).expect("register");
    let retired = Arc::new(AtomicUsize::new(0));
    let retired_sink = retired.clone();
    coordinator.replace_backing_retirement(
        command.request_id(),
        Some(BackingRetirement::new(move || {
            retired_sink.fetch_add(1, Ordering::SeqCst);
        })),
    );
    CommandCallbacks::callback_finished(&coordinator, 40, HResult::from_win32(ERROR_IO_PENDING));

    coordinator.begin_shutdown();

    assert_eq!(retired.load(Ordering::SeqCst), 1);
    coordinator.finish_shutdown();
}

#[test]
fn shutdown_cancels_pending_commands() {
    let coordinator = CommandCoordinator::default();
    started(&coordinator, 41);
    let command = coordinator.register_async(fake_data(41)).expect("register");
    CommandCallbacks::callback_finished(&coordinator, 41, HResult::from_win32(ERROR_IO_PENDING));

    coordinator.begin_shutdown();
    assert!(command.cancellation().is_cancelled());
    assert!(coordinator.claim_completion(command.request_id()).is_none());
    coordinator.finish_shutdown();
    assert!(!CommandCallbacks::callback_started(&coordinator, 42));
}

#[test]
fn panic_in_native_access_abandons_claim_before_resuming() {
    use std::{
        cell::Cell,
        panic::{catch_unwind, panic_any, AssertUnwindSafe},
    };

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 61);
    let panic = catch_unwind(AssertUnwindSafe(|| {
        coordinator.with_pending_native(command.request_id(), |_context| {
            panic_any("native-access-panic");
        })
    }))
    .expect_err("native-access panic must resume");

    assert_panic_payload(panic, "native-access-panic");
    assert_panic_claim_abandoned(&coordinator, &command, 61);
    let completion_calls = Cell::new(0);
    assert!(!coordinator
        .complete_native(command.request_id(), |_context, _command_id| {
            completion_calls.set(completion_calls.get() + 1);
            Ok(())
        })
        .expect("abandoned command must not complete"));
    assert_eq!(completion_calls.get(), 0);
    coordinator.begin_shutdown();
}

#[test]
fn panic_in_completion_abandons_claim_before_resuming() {
    use std::{
        cell::Cell,
        panic::{catch_unwind, panic_any, AssertUnwindSafe},
    };

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 62);
    let completion_calls = Cell::new(0);
    let panic = catch_unwind(AssertUnwindSafe(|| {
        coordinator.complete_native(command.request_id(), |_context, _command_id| {
            completion_calls.set(completion_calls.get() + 1);
            panic_any("completion-panic");
        })
    }))
    .expect_err("completion panic must resume");

    assert_panic_payload(panic, "completion-panic");
    assert_eq!(completion_calls.get(), 1);
    assert_panic_claim_abandoned(&coordinator, &command, 62);
    assert!(!coordinator
        .complete_native(command.request_id(), |_context, _command_id| {
            completion_calls.set(completion_calls.get() + 1);
            Ok(())
        })
        .expect("retired command does not invoke completion"),);
    assert_eq!(completion_calls.get(), 1);
    coordinator.begin_shutdown();
}

#[test]
fn cancellation_during_native_access_panic_still_abandons_claim() {
    use std::panic::{catch_unwind, panic_any, AssertUnwindSafe};

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 63);
    let panic = catch_unwind(AssertUnwindSafe(|| {
        coordinator.with_pending_native(command.request_id(), |_context| {
            CommandCallbacks::cancel_command(&coordinator, 63);
            panic_any("cancelled-native-access-panic");
        })
    }))
    .expect_err("cancelled native-access panic must resume");

    assert_panic_payload(panic, "cancelled-native-access-panic");
    assert_panic_claim_abandoned(&coordinator, &command, 63);
    coordinator.begin_shutdown();
}

#[test]
fn shutdown_waiting_on_panicking_native_access_is_unblocked() {
    use std::{
        panic::{catch_unwind, panic_any, AssertUnwindSafe},
        sync::{mpsc, Arc},
        thread,
        time::Duration,
    };

    let coordinator = Arc::new(CommandCoordinator::default());
    let command = registered_pending(coordinator.as_ref(), 64);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (panic_tx, panic_rx) = mpsc::channel();
    let access_coordinator = coordinator.clone();
    let request_id = command.request_id();
    let access_thread = thread::spawn(move || {
        let panic = catch_unwind(AssertUnwindSafe(|| {
            access_coordinator.with_pending_native(request_id, |_context| {
                entered_tx.send(()).expect("announce native access");
                panic_rx.recv().expect("release native access");
                panic_any("waiting-native-access-panic");
            })
        }))
        .expect_err("native-access panic must resume");
        assert_panic_payload(panic, "waiting-native-access-panic");
    });
    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("native access entered");

    let (shutdown_done_tx, shutdown_done_rx) = mpsc::channel();
    let shutdown_coordinator = coordinator.clone();
    let shutdown_thread = thread::spawn(move || {
        shutdown_coordinator.begin_shutdown();
        shutdown_done_tx.send(()).expect("announce shutdown");
    });
    wait_until_shutting_down(coordinator.as_ref());
    assert!(shutdown_done_rx.try_recv().is_err());

    panic_tx.send(()).expect("release panic");
    access_thread.join().expect("access thread");
    shutdown_done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("panic cleanup unblocks waiting shutdown");
    shutdown_thread.join().expect("shutdown thread");
    assert_panic_claim_abandoned(coordinator.as_ref(), &command, 64);
    coordinator.finish_shutdown();
}

#[test]
fn shutdown_waiting_on_panicking_completion_is_unblocked() {
    use std::{
        panic::{catch_unwind, panic_any, AssertUnwindSafe},
        sync::{mpsc, Arc},
        thread,
        time::Duration,
    };

    let coordinator = Arc::new(CommandCoordinator::default());
    let command = registered_pending(coordinator.as_ref(), 65);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (panic_tx, panic_rx) = mpsc::channel();
    let completion_coordinator = coordinator.clone();
    let request_id = command.request_id();
    let completion_thread = thread::spawn(move || {
        let panic = catch_unwind(AssertUnwindSafe(|| {
            completion_coordinator.complete_native(request_id, |_context, _command_id| {
                entered_tx.send(()).expect("announce completion");
                panic_rx.recv().expect("release completion");
                panic_any("waiting-completion-panic");
            })
        }))
        .expect_err("completion panic must resume");
        assert_panic_payload(panic, "waiting-completion-panic");
    });
    entered_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("completion entered");

    let (shutdown_done_tx, shutdown_done_rx) = mpsc::channel();
    let shutdown_coordinator = coordinator.clone();
    let shutdown_thread = thread::spawn(move || {
        shutdown_coordinator.begin_shutdown();
        shutdown_done_tx.send(()).expect("announce shutdown");
    });
    wait_until_shutting_down(coordinator.as_ref());
    assert!(shutdown_done_rx.try_recv().is_err());

    panic_tx.send(()).expect("release panic");
    completion_thread.join().expect("completion thread");
    shutdown_done_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("panic cleanup unblocks waiting shutdown");
    shutdown_thread.join().expect("shutdown thread");
    assert_panic_claim_abandoned(coordinator.as_ref(), &command, 65);
    coordinator.finish_shutdown();
}

#[test]
fn successful_native_access_remains_pending_and_completes_exactly_once() {
    use std::cell::Cell;

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 66);
    let access_calls = Cell::new(0);
    assert_eq!(
        coordinator.with_pending_native(command.request_id(), |_context| {
            access_calls.set(access_calls.get() + 1);
            String::from("native-access-value")
        }),
        Some((String::from("native-access-value"), true)),
    );
    assert_eq!(access_calls.get(), 1);
    {
        let state = coordinator.lock();
        let record = state
            .commands
            .get(&66)
            .expect("successful access stays pending");
        assert!(record.is_pending());
        assert!(!record.is_native_in_flight());
        assert_eq!(record.request_id(), Some(command.request_id()));
        assert_eq!(
            state.request_to_command.get(&command.request_id()),
            Some(&66)
        );
    }
    assert!(!command.cancellation().is_cancelled());

    let completion_calls = Cell::new(0);
    assert_eq!(
        coordinator.complete_native(command.request_id(), |_context, command_id| {
            assert_eq!(command_id, 66);
            completion_calls.set(completion_calls.get() + 1);
            Ok(())
        }),
        Ok(true),
    );
    {
        let state = coordinator.lock();
        assert!(!state.commands.contains_key(&66));
        assert!(!state.request_to_command.contains_key(&command.request_id()));
    }
    assert_eq!(
        coordinator.complete_native(command.request_id(), |_context, _command_id| {
            completion_calls.set(completion_calls.get() + 1);
            Ok(())
        }),
        Ok(false),
    );
    assert_eq!(completion_calls.get(), 1);
    assert!(!command.cancellation().is_cancelled());
    coordinator.begin_shutdown();
}

#[test]
fn completion_returned_error_is_preserved_and_retires_normally() {
    use crate::windows::ProjectedFsError;
    use std::cell::Cell;

    let coordinator = CommandCoordinator::default();
    let command = registered_pending(&coordinator, 67);
    let expected = ProjectedFsError::HResult {
        operation: "C12 injected completion error",
        hresult: HResult::from_win32(ERROR_INVALID_PARAMETER),
    };
    let completion_calls = Cell::new(0);
    assert_eq!(
        coordinator.complete_native(command.request_id(), |_context, command_id| {
            assert_eq!(command_id, 67);
            completion_calls.set(completion_calls.get() + 1);
            Err(expected.clone())
        }),
        Err(expected),
    );
    {
        let state = coordinator.lock();
        assert!(!state.commands.contains_key(&67));
        assert!(!state.request_to_command.contains_key(&command.request_id()));
        assert!(!state
            .commands
            .values()
            .any(CommandRecord::is_native_in_flight));
    }
    assert_eq!(
        coordinator.complete_native(command.request_id(), |_context, _command_id| {
            completion_calls.set(completion_calls.get() + 1);
            Ok(())
        }),
        Ok(false),
    );
    assert_eq!(completion_calls.get(), 1);
    assert!(!command.cancellation().is_cancelled());
    coordinator.begin_shutdown();
}
impl CommandCoordinator {
    pub(crate) fn poison_registry_for_test(&self) {
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = self.state.lock().expect("test registry initially healthy");
            panic!("C11 injected registry poison");
        }));
        assert!(panic.is_err());
        assert!(self.state.is_poisoned());
    }
}

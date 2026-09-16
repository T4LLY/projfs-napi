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

    #[test]
    fn poisoned_command_registry_fails_closed() {
        use std::{
            panic::{AssertUnwindSafe, catch_unwind},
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
    fn cancellation_retires_attached_backing_work() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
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
        CommandCallbacks::callback_finished(
            &coordinator,
            22,
            HResult::from_win32(ERROR_IO_PENDING),
        );

        CommandCallbacks::cancel_command(&coordinator, 22);

        assert_eq!(retired.load(Ordering::SeqCst), 1);
        assert!(coordinator.claim_completion(command.request_id()).is_none());
    }

    #[test]
    fn replacing_backing_retirement_retires_previous_stage() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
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
        CommandCallbacks::callback_finished(
            &coordinator,
            24,
            HResult::from_win32(ERROR_IO_PENDING),
        );
        CommandCallbacks::cancel_command(&coordinator, 24);
        assert_eq!(retired.load(Ordering::SeqCst), 11);
    }

    #[test]
    fn retirement_attached_after_cancellation_runs_immediately() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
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
    fn cancellation_during_native_access_retires_without_final_completion() {
        let coordinator = CommandCoordinator::default();
        started(&coordinator, 32);
        let command = coordinator.register_async(fake_data(32)).expect("register");
        CommandCallbacks::callback_finished(
            &coordinator,
            32,
            HResult::from_win32(ERROR_IO_PENDING),
        );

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
            sync::{Arc, mpsc},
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
            Arc,
            atomic::{AtomicUsize, Ordering},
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
    fn shutdown_retires_attached_backing_work() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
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
        CommandCallbacks::callback_finished(
            &coordinator,
            40,
            HResult::from_win32(ERROR_IO_PENDING),
        );

        coordinator.begin_shutdown();

        assert_eq!(retired.load(Ordering::SeqCst), 1);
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

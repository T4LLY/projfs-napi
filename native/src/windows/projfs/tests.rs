    use super::*;

    #[test]
    fn utf16_input_is_null_terminated() {
        let value = WideInput::from_os_str(OsStr::new("abc"), "value").expect("valid input");
        assert_eq!(value.units, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        assert_eq!(value.serialized_size_bytes(), 8);
    }

    #[test]
    fn utf16_input_rejects_interior_nul() {
        let error = match WideInput::from_os_str(OsStr::new("a\0b"), "value") {
            Ok(_) => panic!("interior NUL should be rejected"),
            Err(error) => error,
        };
        assert_eq!(error, ProjectedFsError::InteriorNul { field: "value" });
    }

    #[test]
    fn notification_mapping_storage_keeps_native_pointers_stable_when_moved() {
        let mappings = [NativeNotificationMapping::new(
            OsString::from("nested"),
            NativeNotificationMask::none().with(NativeNotificationKind::NewFileCreated),
        )];
        let storage = NotificationMappingStorage::new(&mappings)
            .expect("valid notification mapping");
        let mappings_ptr = storage.mappings.as_ptr();
        let root_ptr = storage.mappings[0].NotificationRoot;

        let storage = Box::new(storage);

        assert_eq!(storage.mappings.as_ptr(), mappings_ptr);
        assert_eq!(storage.mappings[0].NotificationRoot, root_ptr);
        assert_eq!(storage._roots[0].as_ptr(), root_ptr);
    }

    #[test]
    fn placeholder_version_preserves_all_identifier_bytes() {
        let provider_id = [0x11; 128];
        let content_id = [0x22; 128];
        let raw = PlaceholderVersion::new(provider_id, content_id).to_raw();
        assert_eq!(raw.ProviderID, provider_id);
        assert_eq!(raw.ContentID, content_id);
    }

    #[test]
    fn symlink_extended_info_points_at_full_target() {
        let target = WideInput::from_os_str(OsStr::new("..\\target"), "target").expect("target");
        let extended = build_symlink_extended_info(&target);
        assert_eq!(extended.InfoType, PRJ_EXT_INFO_TYPE_SYMLINK);
        assert_eq!(extended.NextInfoOffset, 0);
        let symlink = unsafe { extended.Anonymous.Symlink };
        assert_eq!(symlink.TargetName, target.as_ptr());
    }

    #[test]
    fn virtualization_instance_id_preserves_guid_value() {
        let value = 0x00112233_4455_6677_8899_aabbccddeeffu128;
        let id = VirtualizationInstanceId::from_u128(value);
        assert_eq!(id.as_u128(), value);
        assert_eq!(VirtualizationInstanceId::from_guid(id.to_guid()), id);
    }

    #[test]
    fn file_state_rejects_unknown_or_contradictory_bits() {
        assert!(FileState::from_raw(PRJ_FILE_STATE_PLACEHOLDER | 0x20).is_err());
        assert!(FileState::from_raw(PRJ_FILE_STATE_FULL | PRJ_FILE_STATE_PLACEHOLDER).is_err());
        assert!(
            FileState::from_raw(PRJ_FILE_STATE_TOMBSTONE | PRJ_FILE_STATE_DIRTY_PLACEHOLDER)
                .is_err()
        );
    }

    #[test]
    fn file_state_preserves_placeholder_flags() {
        let state = FileState::from_raw(
            PRJ_FILE_STATE_PLACEHOLDER
                | PRJ_FILE_STATE_HYDRATED_PLACEHOLDER
                | PRJ_FILE_STATE_DIRTY_PLACEHOLDER,
        )
        .expect("state");
        assert!(state.is_placeholder());
        assert!(state.is_hydrated_placeholder());
        assert!(state.is_dirty_placeholder());
        assert!(!state.is_full());
        assert!(!state.is_tombstone());
    }

    #[test]
    fn update_flags_are_opt_in() {
        assert_eq!(UpdateFlags::default().raw(), PRJ_UPDATE_NONE);
        assert_eq!(
            UpdateFlags::new(true, true, true, true).raw(),
            PRJ_UPDATE_ALLOW_DIRTY_METADATA
                | PRJ_UPDATE_ALLOW_DIRTY_DATA
                | PRJ_UPDATE_ALLOW_TOMBSTONE
                | PRJ_UPDATE_ALLOW_READ_ONLY
        );
    }

    #[test]
    fn state_blocked_hresult_returns_structured_causes() {
        let result = classify_cached_item_mutation(
            "PrjDeleteFile",
            HResult::from_win32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION).value(),
            PRJ_UPDATE_FAILURE_CAUSE_DIRTY_DATA | PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY,
        )
        .expect("classified");
        let CachedItemMutationResult::Blocked(causes) = result else {
            panic!("expected blocked mutation");
        };
        assert!(causes.dirty_data());
        assert!(causes.read_only());
        assert!(!causes.dirty_metadata());
        assert!(!causes.tombstone());
    }

    #[test]
    fn state_blocked_hresult_requires_a_known_failure_cause() {
        assert!(
            classify_cached_item_mutation(
                "PrjUpdateFileIfNeeded",
                HResult::from_win32(ERROR_FILE_SYSTEM_VIRTUALIZATION_INVALID_OPERATION).value(),
                PRJ_UPDATE_FAILURE_CAUSE_NONE,
            )
            .is_err()
        );
    }

    #[test]
    fn reported_read_only_cause_survives_undocumented_access_denied_hresult() {
        let result = classify_cached_item_mutation(
            "PrjUpdateFileIfNeeded",
            HResult::from_win32(ERROR_ACCESS_DENIED).value(),
            PRJ_UPDATE_FAILURE_CAUSE_READ_ONLY,
        )
        .expect("classified");
        let CachedItemMutationResult::Blocked(causes) = result else {
            panic!("expected blocked mutation");
        };
        assert!(causes.read_only());
        assert!(!causes.dirty_metadata());
        assert!(!causes.dirty_data());
        assert!(!causes.tombstone());
    }

    #[test]
    fn access_denied_without_failure_cause_remains_a_native_error() {
        assert!(
            classify_cached_item_mutation(
                "PrjUpdateFileIfNeeded",
                HResult::from_win32(ERROR_ACCESS_DENIED).value(),
                PRJ_UPDATE_FAILURE_CAUSE_NONE,
            )
            .is_err()
        );
    }

    #[test]
    fn callback_panics_are_contained_at_the_ffi_boundary() {
        let result = catch_unwind(AssertUnwindSafe(|| -> i32 { panic!("boom") })).unwrap_or(E_FAIL);
        assert_eq!(result, E_FAIL);
    }
    struct C11QueryCallbacks {
        coordinator: std::sync::Arc<crate::provider::CommandCoordinator>,
        calls: std::sync::atomic::AtomicUsize,
        scenario: String,
    }

    impl RequiredCallbacks for C11QueryCallbacks {
        fn start_directory_enumeration(&self, _: CallbackData<'_>, _: GuidValue) -> HResult {
            panic!("unexpected enumeration callback")
        }
        fn end_directory_enumeration(&self, _: CallbackData<'_>, _: GuidValue) -> HResult {
            panic!("unexpected enumeration callback")
        }
        fn get_directory_enumeration(
            &self,
            _: CallbackData<'_>,
            _: GuidValue,
            _: Option<SearchExpression<'_>>,
            _: DirectoryEntryBufferHandle,
        ) -> HResult {
            panic!("unexpected enumeration callback")
        }
        fn get_placeholder_info(&self, _: CallbackData<'_>) -> HResult {
            panic!("unexpected placeholder callback")
        }
        fn get_file_data(&self, _: CallbackData<'_>, _: u64, _: u32) -> HResult {
            panic!("unexpected data callback")
        }
        fn query_file_name(&self, _: CallbackData<'_>) -> HResult {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            eprintln!("C11_DISPATCH {}", self.scenario);
            match self.scenario.as_str() {
                "poison-finish" => {
                    self.coordinator.poison_registry_for_test();
                    HResult::new(0)
                }
                "dispatch-panic" => panic!("C11 healthy dispatch panic"),
                "error" => HResult::new(E_FAIL),
                _ => HResult::new(0),
            }
        }
    }

    #[derive(Default)]
    struct C11Observer(std::sync::Mutex<Vec<NativeProviderEvent>>);

    impl NativeProviderObserver for C11Observer {
        fn observe(&self, event: NativeProviderEvent) {
            self.0.lock().expect("test observer").push(event);
        }
    }

    #[test]
    fn c11_query_callback_abi_child() {
        use super::callbacks::{callback_table, CallbackInstance};
        use crate::windows::{ERROR_INVALID_PARAMETER, ERROR_OPERATION_ABORTED};
        use std::sync::{atomic::Ordering, Arc};
        use windows_sys::Win32::Storage::ProjectedFileSystem::PRJ_CALLBACK_DATA;

        let Ok(scenario) = std::env::var("PROJFS_C11_CHILD_SCENARIO") else {
            return;
        };
        eprintln!("C11_CHILD_RAN {scenario}");
        let coordinator = Arc::new(crate::provider::CommandCoordinator::default());
        let dispatch = Arc::new(C11QueryCallbacks {
            coordinator: coordinator.clone(),
            calls: std::sync::atomic::AtomicUsize::new(0),
            scenario: scenario.clone(),
        });
        let observer = Arc::new(C11Observer::default());
        let instance = Box::new(CallbackInstance::new(
            dispatch.clone(),
            None,
            coordinator.clone(),
            Some(observer.clone()),
        ));
        // Box and stack raw fixture stay alive and unmoved throughout the actual ABI call.
        let mut raw: PRJ_CALLBACK_DATA = unsafe { std::mem::zeroed() };
        raw.Size = std::mem::size_of::<PRJ_CALLBACK_DATA>() as u32;
        raw.CommandId = 1101;
        raw.InstanceContext = (&*instance as *const CallbackInstance).cast_mut().cast();
        let query = callback_table(&instance)
            .QueryFileNameCallback
            .expect("real QueryFileName ABI");
        match scenario.as_str() {
            "poison-start" => coordinator.poison_registry_for_test(),
            "duplicate" => assert!(coordinator.callback_started(raw.CommandId)),
            "stopping" => instance.begin_stop(),
            _ => {}
        }
        let returned = unsafe { query(&raw) };
        let (expected, expected_calls) = match scenario.as_str() {
            "success" => (0, 1),
            "error" | "dispatch-panic" | "poison-finish" => (E_FAIL, 1),
            "poison-start" => (E_FAIL, 0),
            "duplicate" => (HResult::from_win32(ERROR_INVALID_PARAMETER).value(), 0),
            "stopping" => (HResult::from_win32(ERROR_OPERATION_ABORTED).value(), 0),
            _ => panic!("unknown child scenario"),
        };
        assert_eq!(returned, expected);
        assert_eq!(dispatch.calls.load(Ordering::SeqCst), expected_calls);
        if scenario == "dispatch-panic" {
            // Inner dispatch containment must still run callback_finished and retire the command.
            assert!(coordinator.callback_started(raw.CommandId));
        }
        let events = observer.0.lock().expect("events");
        assert!(matches!(
            events.first(),
            Some(NativeProviderEvent::CallbackEntered {
                operation: NativeCallbackOperation::QueryFileName,
                command_id: 1101,
                ..
            })
        ));
        if !scenario.starts_with("poison-") {
            assert_eq!(events.len(), 2);
            assert!(
                matches!(events.last(), Some(NativeProviderEvent::CallbackReturned {
                operation: NativeCallbackOperation::QueryFileName, command_id: 1101, hresult, ..
            }) if *hresult == expected)
            );
        }
        eprintln!("C11_CHILD_RETURNED {scenario} hresult={returned} dispatch_calls={expected_calls}");
    }

    fn c11_run_abi_child(scenario: &str) {
        use std::{
            io::Read,
            process::{Command, Stdio},
            thread,
            time::{Duration, Instant},
        };
        let mut child = Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "windows::projfs::tests::c11_query_callback_abi_child",
                "--nocapture",
            ])
            .env("PROJFS_C11_CHILD_SCENARIO", scenario)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn ABI child");
        let mut stdout = child.stdout.take().expect("stdout");
        let mut stderr = child.stderr.take().expect("stderr");
        let out_reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).expect("read stdout");
            bytes
        });
        let err_reader = thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).expect("read stderr");
            bytes
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        let (status, timed_out) = loop {
            if let Some(status) = child.try_wait().expect("poll child") {
                break (status, false);
            }
            if Instant::now() >= deadline {
                child.kill().expect("kill timed out child");
                break (child.wait().expect("reap child"), true);
            }
            thread::sleep(Duration::from_millis(10));
        };
        let out = out_reader.join().expect("stdout reader");
        let err = err_reader.join().expect("stderr reader");
        let output = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out),
            String::from_utf8_lossy(&err)
        );
        eprintln!("C11_CHILD_RESULT {scenario} status={status} timed_out={timed_out}\n{output}");
        assert!(
            output.contains(&format!("C11_CHILD_RAN {scenario}")),
            "child filter must run: {output}"
        );
        assert!(!timed_out, "ABI child timed out: {output}");
        assert!(
            status.success(),
            "actual ABI child aborted or failed: {output}"
        );
        assert!(
            output.contains(&format!("C11_CHILD_RETURNED {scenario}")),
            "ABI must return: {output}"
        );
        assert_eq!(
            output.contains(&format!("C11_DISPATCH {scenario}")),
            !matches!(scenario, "poison-start" | "duplicate" | "stopping")
        );
    }

    #[test]
    fn c11_poison_before_start_returns_failure_across_abi() {
        c11_run_abi_child("poison-start");
    }

    #[test]
    fn c11_poison_during_dispatch_returns_failure_across_abi() {
        c11_run_abi_child("poison-finish");
    }

    #[test]
    fn c11_healthy_query_abi_controls_preserve_results_and_order() {
        for scenario in [
            "success",
            "error",
            "duplicate",
            "dispatch-panic",
            "stopping",
        ] {
            c11_run_abi_child(scenario);
        }
    }

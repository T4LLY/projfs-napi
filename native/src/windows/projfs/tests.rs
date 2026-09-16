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

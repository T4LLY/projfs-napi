    use std::{
        fs,
        sync::mpsc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use crate::{
        namespace::{EntryMetadata, PlaceholderInfo},
        windows::PlaceholderVersion,
    };

    use super::*;

    fn version(byte: u8) -> PlaceholderVersion {
        PlaceholderVersion::new([byte; 128], [byte.wrapping_add(1); 128])
    }

    fn metadata(kind: EntryKind, size: u64) -> EntryMetadata {
        EntryMetadata::new(kind, size, 0, 0, 0, 0, 0).expect("metadata")
    }

    fn directory(path: &str) -> NativeFileEntry {
        NativeFileEntry::new(
            path,
            PlaceholderInfo::new(metadata(EntryKind::Directory, 0), version(1)),
            None,
        )
    }

    fn file_entry(path: &str, source_path: PathBuf, size: u64) -> NativeFileEntry {
        NativeFileEntry::new(
            path,
            PlaceholderInfo::new(metadata(EntryKind::File, size), version(2)),
            Some(source_path),
        )
    }

    fn temp_file(bytes: &[u8]) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "projfs-native-file-backing-{}-{nonce}.bin",
            std::process::id()
        ));
        fs::write(&path, bytes).expect("write temp file");
        path
    }

    fn inline_completion<T: Send + 'static>() -> BackingCompletion<T> {
        BackingCompletion::new(|_| panic!("operation must complete inline"))
    }

    fn deferred_completion<T: Send + 'static>() -> (
        BackingCompletion<T>,
        mpsc::Receiver<Result<T, BackingError>>,
    ) {
        let (tx, rx) = mpsc::channel();
        (
            BackingCompletion::new(move |result| {
                tx.send(result).expect("deliver deferred backing result");
            }),
            rx,
        )
    }

    #[test]
    fn index_supports_arbitrary_local_source_paths() {
        let source = temp_file(b"0123456789");
        let backing = NativeFileBacking::build([
            directory("src"),
            file_entry("src\\a.bin", source.clone(), 10),
        ])
        .expect("backing");

        let (completion, result) = deferred_completion();
        let dispatch = backing.read_file(
            FileReadRequest::new("SRC\\A.BIN", 3, 4),
            completion,
        );
        let BackingDispatch::Pending(Some(_retirement)) = dispatch else {
            panic!("deferred file data");
        };
        let data = result
            .recv_timeout(Duration::from_secs(1))
            .expect("file read completion")
            .expect("file read result");
        assert_eq!(data.as_slice(), b"3456");

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn directory_enumeration_comes_from_projected_index() {
        let source = temp_file(b"abc");
        let backing = NativeFileBacking::build([
            directory("src"),
            directory("src\\nested"),
            file_entry("src\\file.bin", source.clone(), 3),
        ])
        .expect("backing");

        let dispatch = backing.enumerate_directory(
            DirectoryEnumerationRequest::new("SRC"),
            inline_completion(),
        );
        let BackingDispatch::Complete(Ok(entries)) = dispatch else {
            panic!("inline directory entries");
        };
        let names = entries
            .iter()
            .map(|entry| entry.name().to_os_string())
            .collect::<Vec<_>>();
        assert!(names.contains(&OsString::from("nested")));
        assert!(names.contains(&OsString::from("file.bin")));

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn child_indexes_are_sorted_by_projfs_name_order() {
        let backing = NativeFileBacking::build([
            directory("zeta"),
            directory("Alpha"),
            directory("middle"),
            directory("beta"),
        ])
        .expect("backing");

        for pair in backing.roots.windows(2) {
            let ordering = compare_file_names(
                backing.entries[pair[0]].name.as_os_str(),
                backing.entries[pair[1]].name.as_os_str(),
            )
            .expect("ProjFS comparison");
            assert_ne!(ordering, Ordering::Greater);
        }
    }

    #[test]
    fn large_flat_index_resolves_case_insensitive_names() {
        let entries = (0..4096)
            .map(|index| directory(&format!("entry-{index:04}")))
            .collect::<Vec<_>>();
        let backing = NativeFileBacking::build(entries).expect("backing");

        let dispatch = backing.get_placeholder(
            PlaceholderRequest::new("ENTRY-4095"),
            inline_completion(),
        );
        let BackingDispatch::Complete(Ok(Some(_))) = dispatch else {
            panic!("case-insensitive lookup in large sibling set");
        };
    }

    #[test]
    fn case_insensitive_duplicate_paths_are_rejected() {
        let result = NativeFileBacking::build([directory("Src"), directory("src")]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::DuplicatePath { .. })
        ));
    }

    #[test]
    fn missing_parent_is_rejected() {
        let result = NativeFileBacking::build([directory("missing\\child")]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::MissingParent { .. })
        ));
    }

    #[test]
    fn regular_file_requires_matching_source_size() {
        let source = temp_file(b"abc");
        let result = NativeFileBacking::build([file_entry("file.bin", source.clone(), 4)]);
        assert!(matches!(
            result,
            Err(NativeFileBackingBuildError::SourceSizeMismatch { .. })
        ));
        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn backing_file_size_drift_fails_closed() {
        let source = temp_file(b"abcdef");
        let backing = NativeFileBacking::build([file_entry("file.bin", source.clone(), 6)])
            .expect("backing");
        fs::write(&source, b"abc").expect("truncate source");

        let (completion, result) = deferred_completion();
        let dispatch = backing.read_file(
            FileReadRequest::new("file.bin", 0, 3),
            completion,
        );
        let BackingDispatch::Pending(Some(_retirement)) = dispatch else {
            panic!("deferred size drift check");
        };
        let error = result
            .recv_timeout(Duration::from_secs(1))
            .expect("size drift completion")
            .expect_err("size drift error");
        assert_eq!(error.kind(), BackingErrorKind::InvalidData);

        fs::remove_file(source).expect("remove temp file");
    }

    #[test]
    fn symlink_is_namespace_only_and_does_not_require_file_data() {
        let symlink = NativeFileEntry::new(
            "link",
            PlaceholderInfo::symlink(
                metadata(EntryKind::File, 0),
                version(3),
                "target.bin",
            )
            .expect("symlink placeholder"),
            None,
        );
        let backing = NativeFileBacking::build([symlink]).expect("backing");

        let dispatch = backing.get_placeholder(
            PlaceholderRequest::new("LINK"),
            inline_completion(),
        );
        assert!(matches!(dispatch, BackingDispatch::Complete(Ok(Some(_)))));
    }

use super::*;

#[test]
fn immutable_policy_rejects_file_symlink_observations() {
    let observation = SourceObservation {
        is_file: true,
        is_symlink_file: true,
        is_read_only: true,
        len: 1,
    };
    assert!(!observation.is_regular_file(SourceValidationPolicy::Immutable));
    assert!(observation.is_regular_file(SourceValidationPolicy::Regular));
}

#[test]
fn immutable_policy_accepts_only_non_symlink_files() {
    let observation = SourceObservation {
        is_file: true,
        is_symlink_file: false,
        is_read_only: true,
        len: 1,
    };
    assert!(observation.is_regular_file(SourceValidationPolicy::Immutable));
}

#[test]
fn immutable_batch_observes_each_source_once_but_checks_every_entry() {
    use crate::{namespace::EntryMetadata, windows::PlaceholderVersion};

    let placeholder = |size| {
        PlaceholderInfo::new(
            EntryMetadata::new(EntryKind::File, size, 0, 0, 0, 0, 0).expect("metadata"),
            PlaceholderVersion::new([0; 128], [1; 128]),
        )
    };
    let a = PathBuf::from("a.bin");
    let b = PathBuf::from("b.bin");
    let valid = placeholder(3);
    let invalid = placeholder(4);
    let error = validate_sources_with_observer(
        [
            (Path::new("first.bin"), &valid, Some(&a)),
            (Path::new("second.bin"), &valid, Some(&b)),
            (Path::new("third.bin"), &invalid, Some(&a)),
        ],
        SourceValidationPolicy::Immutable,
        |paths, policy| {
            assert_eq!(paths, &[a.clone(), b.clone()]);
            assert!(policy == SourceValidationPolicy::Immutable);
            vec![
                Ok(SourceObservation {
                    is_file: true,
                    is_symlink_file: false,
                    is_read_only: true,
                    len: 3,
                });
                paths.len()
            ]
        },
    )
    .expect_err("each projected size must be checked");
    assert!(matches!(
        error,
        NativeFileBackingBuildError::SourceSizeMismatch {
            path,
            expected: 4,
            actual: 3,
            ..
        } if path == Path::new("third.bin")
    ));
}

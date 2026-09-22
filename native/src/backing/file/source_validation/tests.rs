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

use super::*;

#[test]
fn delta_shared_source_validation_is_atomic_and_scoped_to_one_delta() {
    let source = temp_file(b"abc");
    let backing = NativeVersionedFileBacking::build("g1".into(), []).expect("backing");
    let error = backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![
                NativeVersionedFileChange::new(
                    "first.bin",
                    Some(file("first.bin", source.clone(), 3)),
                ),
                NativeVersionedFileChange::new(
                    "second.bin",
                    Some(file("second.bin", source.clone(), 4)),
                ),
            ],
        })
        .expect_err("second projected size must be checked");
    assert!(error.contains("second.bin"));
    assert!(error.contains("has size 3, expected 4"));
    assert_eq!(backing.generation(), "g1");
    assert!(backing.current().entries.is_empty());

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![
                NativeVersionedFileChange::new(
                    "first.bin",
                    Some(file("first.bin", source.clone(), 3)),
                ),
                NativeVersionedFileChange::new(
                    "second.bin",
                    Some(file("second.bin", source.clone(), 3)),
                ),
            ],
        })
        .expect("valid shared source");
    assert_eq!(backing.current().entries.len(), 2);

    set_read_only(&source, false);
    let error = backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g2".into(),
            generation: "g3".into(),
            changes: vec![NativeVersionedFileChange::new(
                "third.bin",
                Some(file("third.bin", source.clone(), 3)),
            )],
        })
        .expect_err("a later delta must observe the source again");
    assert!(error.contains("third.bin"));
    assert_eq!(backing.generation(), "g2");
    assert_eq!(backing.current().entries.len(), 2);
    remove_temp_file(&source);
}

#[test]
fn delta_preserves_source_error_precedence_over_later_path_errors() {
    let source = temp_file(b"abc");
    let backing = NativeVersionedFileBacking::build("g1".into(), []).expect("backing");
    for later in [
        NativeVersionedFileChange::new("..\\invalid", None),
        NativeVersionedFileChange::new("first.bin", None),
        NativeVersionedFileChange::new("different.bin", Some(directory("other.bin"))),
    ] {
        let error = backing
            .apply_delta(NativeVersionedFileDelta {
                base_generation: "g1".into(),
                generation: "g2".into(),
                changes: vec![
                    NativeVersionedFileChange::new(
                        "first.bin",
                        Some(file("first.bin", source.clone(), 4)),
                    ),
                    later,
                ],
            })
            .expect_err("earlier source error must win");
        assert!(error.contains("first.bin"));
        assert!(error.contains("has size 3, expected 4"));
        assert_eq!(backing.generation(), "g1");
        assert!(backing.current().entries.is_empty());
    }
    remove_temp_file(&source);
}

#[test]
fn delta_validates_mismatched_entry_source_before_reporting_path_mismatch() {
    let source = temp_file(b"abc");
    let backing = NativeVersionedFileBacking::build("g1".into(), []).expect("backing");
    for size in [4, 3] {
        let error = backing
            .apply_delta(NativeVersionedFileDelta {
                base_generation: "g1".into(),
                generation: "g2".into(),
                changes: vec![NativeVersionedFileChange::new(
                    "declared.bin",
                    Some(file("actual.bin", source.clone(), size)),
                )],
            })
            .expect_err("mismatched path must fail");
        if size == 4 {
            assert!(error.contains("has size 3, expected 4"));
        } else {
            assert!(error.contains("delta entry path mismatch"));
        }
        assert!(error.contains("actual.bin"));
        assert_eq!(backing.generation(), "g1");
        assert!(backing.current().entries.is_empty());
    }
    remove_temp_file(&source);
}

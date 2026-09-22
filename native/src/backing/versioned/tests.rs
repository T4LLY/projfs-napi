use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;
use crate::{
    namespace::EntryMetadata,
    windows::PlaceholderVersion,
};

fn version(byte: u8) -> PlaceholderVersion {
    PlaceholderVersion::new([byte; 128], [byte.wrapping_add(1); 128])
}

fn directory(path: &str) -> NativeFileEntry {
    NativeFileEntry::new(
        path,
        PlaceholderInfo::new(
            EntryMetadata::new(EntryKind::Directory, 0, 0, 0, 0, 0, 0)
                .expect("metadata"),
            version(1),
        ),
        None,
    )
}

fn file(path: &str, source_path: PathBuf, size: u64) -> NativeFileEntry {
    NativeFileEntry::new(
        path,
        PlaceholderInfo::new(
            EntryMetadata::new(EntryKind::File, size, 0, 0, 0, 0, 0).expect("metadata"),
            version(2),
        ),
        Some(source_path),
    )
}

fn set_read_only(path: &Path, read_only: bool) {
    let mut permissions = fs::metadata(path).expect("temp file metadata").permissions();
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions).expect("set temp file read-only state");
}

fn temp_file(bytes: &[u8]) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "projfs-versioned-file-backing-{}-{nonce}.bin",
        std::process::id()
    ));
    fs::write(&path, bytes).expect("write temp file");
    set_read_only(&path, true);
    path
}

fn remove_temp_file(path: &Path) {
    set_read_only(path, false);
    fs::remove_file(path).expect("remove temp file");
}

#[test]
fn delta_advances_only_from_the_current_generation() {
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [directory("src")])
        .expect("backing");
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: vec![NativeVersionedFileChange::new(
                "src\\nested",
                Some(directory("src\\nested")),
            )],
        })
        .expect("delta");
    assert_eq!(backing.generation(), "g2");

    let stale = backing.apply_delta(NativeVersionedFileDelta {
        base_generation: "g1".to_owned(),
        generation: "g3".to_owned(),
        changes: Vec::new(),
    });
    assert!(stale.is_err());
    assert_eq!(backing.generation(), "g2");
}

#[test]
fn build_accepts_parent_casing_through_projfs_name_comparison() {
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [directory("Src"), directory("src\\nested")],
    )
    .expect("backing");
    let snapshot = backing.current();
    assert!(snapshot.resolve_request(OsStr::new("SRC\\NESTED")).expect("lookup").is_some());
}

#[test]
fn delta_rejects_case_insensitive_duplicate_paths() {
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [directory("src")])
        .expect("backing");
    let result = backing.apply_delta(NativeVersionedFileDelta {
        base_generation: "g1".to_owned(),
        generation: "g2".to_owned(),
        changes: vec![
            NativeVersionedFileChange::new("src\\A", Some(directory("src\\A"))),
            NativeVersionedFileChange::new("SRC\\a", Some(directory("SRC\\a"))),
        ],
    });
    assert!(result.is_err());
    assert_eq!(backing.generation(), "g1");
}

#[test]
fn delta_rejects_non_empty_directory_deletion() {
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [directory("src"), directory("src\\nested")],
    )
    .expect("backing");
    let result = backing.apply_delta(NativeVersionedFileDelta {
        base_generation: "g1".to_owned(),
        generation: "g2".to_owned(),
        changes: vec![NativeVersionedFileChange::new("src", None)],
    });
    assert!(result.is_err());
    assert_eq!(backing.generation(), "g1");
}

#[test]
fn delta_batches_wide_sibling_mutations_without_changing_namespace_semantics() {
    let mut initial = vec![directory("root")];
    for index in 0..256 {
        initial.push(directory(&format!("root\\old-{index:03}")));
    }
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), initial).expect("backing");

    let mut changes = Vec::new();
    for index in 0..256 {
        changes.push(NativeVersionedFileChange::new(
            format!("root\\old-{index:03}"),
            None,
        ));
        changes.push(NativeVersionedFileChange::new(
            format!("root\\new-{index:03}"),
            Some(directory(&format!("root\\new-{index:03}"))),
        ));
    }

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes,
        })
        .expect("delta");

    let snapshot = backing.current();
    assert!(snapshot
        .resolve_request(OsStr::new("root\\old-000"))
        .expect("old lookup")
        .is_none());
    assert!(snapshot
        .resolve_request(OsStr::new("root\\new-000"))
        .expect("new lookup")
        .is_some());
    assert!(snapshot
        .resolve_request(OsStr::new("root\\new-255"))
        .expect("new lookup")
        .is_some());
    assert_eq!(
        snapshot
            .namespace_children(OsStr::new("root"))
            .expect("children")
            .len(),
        256,
    );
}

#[test]
fn delta_preserves_depth_order_when_batching_parent_updates() {
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [directory("root")])
        .expect("backing");
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: vec![
                NativeVersionedFileChange::new(
                    "root\\parent",
                    Some(directory("root\\parent")),
                ),
                NativeVersionedFileChange::new(
                    "root\\parent\\child",
                    Some(directory("root\\parent\\child")),
                ),
                NativeVersionedFileChange::new(
                    "root\\sibling",
                    Some(directory("root\\sibling")),
                ),
            ],
        })
        .expect("add nested delta");

    let snapshot = backing.current();
    assert!(snapshot
        .resolve_request(OsStr::new("root\\parent\\child"))
        .expect("nested lookup")
        .is_some());

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g2".to_owned(),
            generation: "g3".to_owned(),
            changes: vec![
                NativeVersionedFileChange::new("root\\parent", None),
                NativeVersionedFileChange::new("root\\parent\\child", None),
                NativeVersionedFileChange::new("root\\sibling", None),
            ],
        })
        .expect("delete nested delta");

    let snapshot = backing.current();
    assert!(snapshot
        .resolve_request(OsStr::new("root\\parent"))
        .expect("parent lookup")
        .is_none());
    assert!(snapshot
        .resolve_request(OsStr::new("root\\sibling"))
        .expect("sibling lookup")
        .is_none());
    assert!(snapshot
        .namespace_children(OsStr::new("root"))
        .expect("children")
        .is_empty());
}

#[test]
fn build_accepts_read_only_versioned_source() {
    let source = temp_file(b"abc");

    NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [file("file.bin", source.clone(), 3)],
    )
    .expect("read-only versioned source");

    remove_temp_file(&source);
}

#[test]
fn build_rejects_writable_versioned_source() {
    let source = temp_file(b"abc");
    set_read_only(&source, false);

    let result = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [file("file.bin", source.clone(), 3)],
    );
    let error = match result {
        Ok(_) => panic!("writable versioned source must be rejected"),
        Err(error) => error,
    };
    assert!(error.contains("file.bin"));
    assert!(error.contains("is writable"));

    fs::remove_file(source).expect("remove writable temp file");
}

#[test]
fn delta_rejects_writable_versioned_source_without_advancing_generation() {
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [directory("root")])
        .expect("backing");
    let source = temp_file(b"abc");
    set_read_only(&source, false);

    let result = backing.apply_delta(NativeVersionedFileDelta {
        base_generation: "g1".to_owned(),
        generation: "g2".to_owned(),
        changes: vec![NativeVersionedFileChange::new(
            "root\\file.bin",
            Some(file("root\\file.bin", source.clone(), 3)),
        )],
    });
    assert!(result.is_err());
    assert_eq!(backing.generation(), "g1");

    fs::remove_file(source).expect("remove writable temp file");
}

#[test]
fn build_validates_shared_source_size_for_each_projected_entry() {
    let source = temp_file(b"abc");
    let result = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [
            file("first.bin", source.clone(), 3),
            file("second.bin", source.clone(), 4),
        ],
    );
    let error = match result {
        Ok(_) => panic!("second projected size must still be validated"),
        Err(error) => error,
    };
    assert!(error.contains("second.bin"));
    assert!(error.contains("has size 3, expected 4"));
    remove_temp_file(&source);
}

#[test]
fn build_preserves_earlier_source_error_before_later_path_error() {
    let source = temp_file(b"abc");
    let result = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [
            file("first.bin", source.clone(), 4),
            directory("..\\invalid"),
        ],
    );
    let error = match result {
        Ok(_) => panic!("earlier source validation must win"),
        Err(error) => error,
    };
    assert!(error.contains("first.bin"));
    assert!(error.contains("has size 3, expected 4"));
    remove_temp_file(&source);
}


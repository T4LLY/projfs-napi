use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;
use crate::{namespace::EntryMetadata, windows::PlaceholderVersion};

mod delta_source_validation;

fn version(byte: u8) -> PlaceholderVersion {
    PlaceholderVersion::new([byte; 128], [byte.wrapping_add(1); 128])
}

fn directory(path: &str) -> NativeFileEntry {
    NativeFileEntry::new(
        path,
        PlaceholderInfo::new(
            EntryMetadata::new(EntryKind::Directory, 0, 0, 0, 0, 0, 0).expect("metadata"),
            version(1),
        ),
        None,
    )
}

fn symlink_directory(path: &str, target: &str) -> NativeFileEntry {
    NativeFileEntry::new(
        path,
        PlaceholderInfo::symlink(
            EntryMetadata::new(EntryKind::Directory, 0, 0, 0, 0, 0, 0).expect("metadata"),
            version(3),
            target,
        )
        .expect("directory symlink"),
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
    let mut permissions = fs::metadata(path)
        .expect("temp file metadata")
        .permissions();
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
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("src")]).expect("backing");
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
    assert!(snapshot
        .resolve_request(OsStr::new("SRC\\NESTED"))
        .expect("lookup")
        .is_some());
}

#[test]
fn delta_rejects_case_insensitive_duplicate_paths() {
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("src")]).expect("backing");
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
fn delta_rejects_replacing_non_empty_directory_with_directory_symlink_atomically() {
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [directory("parent"), directory("parent\\child")],
    )
    .expect("backing");

    let result = backing.apply_delta(NativeVersionedFileDelta {
        base_generation: "g1".to_owned(),
        generation: "g2".to_owned(),
        changes: vec![NativeVersionedFileChange::new(
            "parent",
            Some(symlink_directory("parent", "outside")),
        )],
    });

    assert!(result.is_err());
    assert_eq!(backing.generation(), "g1");
    let snapshot = backing.current();
    let parent = snapshot
        .resolve_request(OsStr::new("parent"))
        .expect("parent lookup")
        .expect("parent remains");
    assert_eq!(parent.placeholder.metadata().kind(), EntryKind::Directory);
    assert!(parent.placeholder.extended_info().is_none());
    assert!(snapshot
        .resolve_request(OsStr::new("parent\\child"))
        .expect("child lookup")
        .is_some());
    assert_eq!(
        snapshot
            .namespace_children(OsStr::new("parent"))
            .expect("parent children")
            .len(),
        1,
    );
}

#[test]
fn delta_allows_directory_symlink_after_deleting_descendants_in_same_batch() {
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [
            directory("parent"),
            directory("parent\\child"),
            directory("parent\\child\\nested"),
        ],
    )
    .expect("backing");

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: vec![
                NativeVersionedFileChange::new("parent\\child\\nested", None),
                NativeVersionedFileChange::new("parent\\child", None),
                NativeVersionedFileChange::new(
                    "parent",
                    Some(symlink_directory("parent", "outside")),
                ),
            ],
        })
        .expect("delete descendants before replacing parent");

    assert_eq!(backing.generation(), "g2");
    let snapshot = backing.current();
    let parent = snapshot
        .resolve_request(OsStr::new("parent"))
        .expect("parent lookup")
        .expect("parent remains");
    assert_eq!(parent.placeholder.metadata().kind(), EntryKind::Directory);
    assert!(parent.placeholder.extended_info().is_some());
    assert!(snapshot
        .resolve_request(OsStr::new("parent\\child"))
        .expect("child lookup")
        .is_none());
    assert!(snapshot
        .resolve_request(OsStr::new("parent\\child\\nested"))
        .expect("nested lookup")
        .is_none());
    // A directory symlink cannot be enumerated through the backing. Verify
    // deletion independently of that rejection, including the internal indexes.
    for path in ["parent\\child", "parent\\child\\nested"] {
        assert!(!snapshot.entries.contains_key(Path::new(path)));
        assert!(!snapshot.children.contains_key(Path::new(path)));
    }
    assert!(snapshot
        .children
        .get(Path::new("parent"))
        .is_none_or(|children| children.is_empty()));
    let result = snapshot.namespace_children(OsStr::new("parent"));
    assert!(matches!(result, Err(error) if error.kind() == BackingErrorKind::InvalidData));
}

#[test]
fn delta_allows_replacing_empty_directory_with_directory_symlink() {
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("parent")]).expect("backing");

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: vec![NativeVersionedFileChange::new(
                "parent",
                Some(symlink_directory("parent", "outside")),
            )],
        })
        .expect("empty directory replacement");

    assert_eq!(backing.generation(), "g2");
    let parent = backing
        .current()
        .resolve_request(OsStr::new("parent"))
        .expect("parent lookup")
        .expect("parent remains");
    assert!(parent.placeholder.extended_info().is_some());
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
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("root")]).expect("backing");
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: vec![
                NativeVersionedFileChange::new("root\\parent", Some(directory("root\\parent"))),
                NativeVersionedFileChange::new(
                    "root\\parent\\child",
                    Some(directory("root\\parent\\child")),
                ),
                NativeVersionedFileChange::new("root\\sibling", Some(directory("root\\sibling"))),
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

    NativeVersionedFileBacking::build("g1".to_owned(), [file("file.bin", source.clone(), 3)])
        .expect("read-only versioned source");

    remove_temp_file(&source);
}

#[test]
fn build_rejects_writable_versioned_source() {
    let source = temp_file(b"abc");
    set_read_only(&source, false);

    let result =
        NativeVersionedFileBacking::build("g1".to_owned(), [file("file.bin", source.clone(), 3)]);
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
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("root")]).expect("backing");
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

// New-admission saturation is intentional production behavior; isolate these
// deterministic read tests from each other rather than retrying/backing off.
static C1_NATIVE_READ_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct C1Sources(Vec<PathBuf>);

impl C1Sources {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn add(&mut self, byte: u8, size: usize) -> PathBuf {
        let path = temp_file(&vec![byte; size]);
        self.0.push(path.clone());
        path
    }
}

impl Drop for C1Sources {
    fn drop(&mut self) {
        for path in &self.0 {
            if path.exists() {
                remove_temp_file(path);
            }
        }
    }
}

fn c1_metadata(source: &dyn BackingSource) -> Option<PlaceholderInfo> {
    match source.get_placeholder(
        PlaceholderRequest::new("data.bin"),
        BackingCompletion::new(|_| panic!("native metadata is inline")),
    ) {
        BackingDispatch::Complete(result) => result.expect("metadata lookup"),
        _ => panic!("native metadata unexpectedly pending"),
    }
}

fn c1_read(
    source: &dyn BackingSource,
    offset: u64,
    length: u32,
    admission: crate::backing::FileReadAdmission,
) -> Result<Vec<u8>, BackingError> {
    c1_read_path(source, "data.bin", offset, length, admission)
}

fn c1_read_path(
    source: &dyn BackingSource,
    path: &str,
    offset: u64,
    length: u32,
    admission: crate::backing::FileReadAdmission,
) -> Result<Vec<u8>, BackingError> {
    use std::{sync::mpsc, time::Duration};
    let (tx, rx) = mpsc::channel();
    let dispatch = source.read_file(
        FileReadRequest::new(path, offset, length).with_admission(admission),
        BackingCompletion::new(move |result| tx.send(result).expect("read receiver alive")),
    );
    match dispatch {
        BackingDispatch::Complete(result) => {
            assert!(result.is_err(), "nonzero native file I/O must defer");
            result.map(|data| data.as_slice().to_vec())
        }
        BackingDispatch::Pending(retirement) => {
            let retirement = retirement.expect("native deferred read retains retirement");
            let result = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("native read settles");
            // Retiring after completion cannot deliver a second result.
            retirement.retire();
            assert!(rx.try_recv().is_err());
            result.map(|data| data.as_slice().to_vec())
        }
    }
}

fn c1_publish(
    backing: &NativeVersionedFileBacking,
    base: &str,
    generation: &str,
    replacement: Option<NativeFileEntry>,
) {
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: base.to_owned(),
            generation: generation.to_owned(),
            changes: vec![NativeVersionedFileChange::new("data.bin", replacement)],
        })
        .expect("publish generation");
}

#[test]
fn hydration_pin_keeps_metadata_size_and_reads_across_publications() {
    let _reads = C1_NATIVE_READ_TESTS
        .lock()
        .expect("serialize native read tests");
    use crate::backing::FileReadAdmission::{Continuation, New};
    let mut sources = C1Sources::new();
    let old = sources.add(0x11, 8);
    let newer = sources.add(0x22, 12);
    let newest = sources.add(0x33, 16);
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [file("data.bin", old, 8)])
        .expect("backing");
    let pinned = backing.pin_hydration().expect("versioned pin");
    assert_eq!(
        pinned.max_file_read_length(),
        backing.max_file_read_length()
    );
    assert_eq!(pinned.max_file_read_length(), io::max_file_read_length());

    // Publication wins before metadata lookup, but after snapshot capture.
    c1_publish(&backing, "g1", "g2", Some(file("data.bin", newer, 12)));
    assert_eq!(
        c1_metadata(pinned.as_ref())
            .expect("pinned file")
            .metadata()
            .file_size(),
        8
    );
    assert_eq!(
        c1_read(pinned.as_ref(), 0, 4, New).expect("first old range"),
        vec![0x11; 4]
    );
    let fresh = backing.pin_hydration().expect("fresh pin");
    assert_eq!(
        c1_metadata(fresh.as_ref())
            .expect("new file")
            .metadata()
            .file_size(),
        12
    );
    assert_eq!(
        c1_read(fresh.as_ref(), 0, 4, New).expect("new source"),
        vec![0x22; 4]
    );

    // A second publication falls between chunks for both retained views.
    c1_publish(&backing, "g2", "g3", Some(file("data.bin", newest, 16)));
    assert_eq!(
        c1_read(pinned.as_ref(), 4, 4, Continuation).expect("second old range"),
        vec![0x11; 4]
    );
    assert_eq!(
        c1_read(fresh.as_ref(), 8, 4, Continuation).expect("new-generation tail"),
        vec![0x22; 4]
    );
    assert_eq!(
        c1_metadata(pinned.as_ref())
            .expect("old metadata")
            .metadata()
            .file_size(),
        8
    );
    let latest = backing.pin_hydration().expect("latest pin");
    assert_eq!(
        c1_metadata(latest.as_ref())
            .expect("latest file")
            .metadata()
            .file_size(),
        16
    );
    assert_eq!(
        c1_read(latest.as_ref(), 12, 4, New).expect("latest source"),
        vec![0x33; 4]
    );
}

#[test]
fn hydration_pin_survives_logical_deletion_but_fresh_view_is_missing() {
    let _reads = C1_NATIVE_READ_TESTS
        .lock()
        .expect("serialize native read tests");
    use crate::backing::FileReadAdmission::{Continuation, New};
    let mut sources = C1Sources::new();
    let old = sources.add(0x11, 8);
    let backing = NativeVersionedFileBacking::build("g1".to_owned(), [file("data.bin", old, 8)])
        .expect("backing");
    let pinned = backing.pin_hydration().expect("pin");
    c1_publish(&backing, "g1", "g2", None);
    assert_eq!(
        c1_metadata(pinned.as_ref())
            .expect("old metadata")
            .metadata()
            .file_size(),
        8
    );
    assert_eq!(
        c1_read(pinned.as_ref(), 0, 4, New).expect("old first range"),
        vec![0x11; 4]
    );
    assert_eq!(
        c1_read(pinned.as_ref(), 4, 4, Continuation).expect("old second range"),
        vec![0x11; 4]
    );
    let fresh = backing.pin_hydration().expect("fresh pin");
    assert!(c1_metadata(fresh.as_ref()).is_none());
    assert_eq!(
        c1_read(fresh.as_ref(), 0, 4, New)
            .expect_err("deleted mapping")
            .kind(),
        BackingErrorKind::NotFound
    );
    for (view, expected_children) in [(pinned.as_ref(), 1), (fresh.as_ref(), 0)] {
        match view.enumerate_directory(
            DirectoryEnumerationRequest::new(""),
            BackingCompletion::new(|_| panic!("native enumeration is inline")),
        ) {
            BackingDispatch::Complete(result) => {
                assert_eq!(result.expect("children").len(), expected_children)
            }
            _ => panic!("native enumeration unexpectedly pending"),
        }
    }
}

#[test]
fn hydration_publication_capture_race_keeps_one_complete_generation() {
    let _reads = C1_NATIVE_READ_TESTS
        .lock()
        .expect("serialize native read tests");
    use crate::backing::FileReadAdmission::{Continuation, New};
    use std::{sync::Barrier, thread};
    let mut sources = C1Sources::new();
    let old = sources.add(0x11, 8);
    let new = sources.add(0x22, 12);
    let backing = Arc::new(
        NativeVersionedFileBacking::build("g1".to_owned(), [file("data.bin", old, 8)])
            .expect("backing"),
    );
    let gate = Arc::new(Barrier::new(3));
    let capture_backing = backing.clone();
    let capture_gate = gate.clone();
    let capture = thread::spawn(move || {
        capture_gate.wait();
        capture_backing.pin_hydration().expect("racing capture")
    });
    let publish_backing = backing.clone();
    let publish_gate = gate.clone();
    let publish = thread::spawn(move || {
        publish_gate.wait();
        c1_publish(
            &publish_backing,
            "g1",
            "g2",
            Some(file("data.bin", new, 12)),
        );
    });
    gate.wait();
    let pinned = capture.join().expect("capture thread");
    publish.join().expect("publication thread");
    let size = c1_metadata(pinned.as_ref())
        .expect("captured metadata")
        .metadata()
        .file_size();
    let byte = match size {
        8 => 0x11,
        12 => 0x22,
        _ => panic!("mixed metadata"),
    };
    assert_eq!(
        c1_read(pinned.as_ref(), 0, 4, New).expect("first captured range"),
        vec![byte; 4]
    );
    assert_eq!(
        c1_read(pinned.as_ref(), size - 4, 4, Continuation).expect("last captured range"),
        vec![byte; 4]
    );
    let fresh = backing.pin_hydration().expect("post-publication capture");
    assert_eq!(
        c1_metadata(fresh.as_ref())
            .expect("latest metadata")
            .metadata()
            .file_size(),
        12
    );
    assert_eq!(
        c1_read(fresh.as_ref(), 8, 4, New).expect("latest bytes"),
        vec![0x22; 4]
    );
}

#[test]
fn hydration_pin_missing_physical_source_fails_without_new_generation_fallback() {
    let _reads = C1_NATIVE_READ_TESTS
        .lock()
        .expect("serialize native read tests");
    use crate::backing::FileReadAdmission::{Continuation, New};
    let mut sources = C1Sources::new();
    let old = sources.add(0x11, 8);
    let new = sources.add(0x22, 12);
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [file("data.bin", old.clone(), 8)])
            .expect("backing");
    let pinned = backing.pin_hydration().expect("pin");
    assert_eq!(
        c1_read(pinned.as_ref(), 0, 4, New).expect("old first range"),
        vec![0x11; 4]
    );
    c1_publish(&backing, "g1", "g2", Some(file("data.bin", new, 12)));
    // Intentional violation of caller-owned-source availability; a pin is not a lease.
    remove_temp_file(&old);
    assert_eq!(
        c1_read(pinned.as_ref(), 4, 4, Continuation)
            .expect_err("old source missing")
            .kind(),
        BackingErrorKind::NotFound
    );
    assert_eq!(
        c1_metadata(pinned.as_ref())
            .expect("old mapping retained")
            .metadata()
            .file_size(),
        8
    );
    let fresh = backing.pin_hydration().expect("fresh pin");
    assert_eq!(
        c1_read(fresh.as_ref(), 4, 4, New).expect("valid new source remains available"),
        vec![0x22; 4]
    );
}

#[test]
fn non_versioned_default_pin_preserves_arc_identity_and_native_read_cap() {
    let _reads = C1_NATIVE_READ_TESTS
        .lock()
        .expect("serialize native read tests");
    use crate::backing::{FileReadAdmission::New, NativeFileBacking};
    let mut sources = C1Sources::new();
    let source_path = sources.add(0x44, 8);
    let backing: Arc<dyn BackingSource> = Arc::new(
        NativeFileBacking::build([file("data.bin", source_path, 8)]).expect("static backing"),
    );
    assert!(backing.pin_hydration().is_none());
    let selected = backing
        .pin_hydration()
        .unwrap_or_else(|| Arc::clone(&backing));
    assert!(Arc::ptr_eq(&selected, &backing));
    assert_eq!(selected.max_file_read_length(), io::max_file_read_length());
    assert_eq!(
        c1_metadata(selected.as_ref())
            .expect("static metadata")
            .metadata()
            .file_size(),
        8
    );
    assert_eq!(
        c1_read(selected.as_ref(), 0, 4, New).expect("static native I/O"),
        vec![0x44; 4]
    );
}

#[test]
fn hydration_pin_retains_snapshot_only_until_its_view_is_dropped() {
    let backing =
        NativeVersionedFileBacking::build("g1".to_owned(), [directory("src")]).expect("backing");
    let snapshot = backing.current();
    let weak = Arc::downgrade(&snapshot);
    let pinned = backing.pin_hydration().expect("pin");
    drop(snapshot);
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".to_owned(),
            generation: "g2".to_owned(),
            changes: Vec::new(),
        })
        .expect("publication");
    assert!(weak.upgrade().is_some());
    drop(pinned);
    assert!(
        weak.upgrade().is_none(),
        "pin must not create a snapshot cycle"
    );
}

fn versioned_file(path: &str, source: PathBuf, id: PlaceholderVersion) -> NativeFileEntry {
    NativeFileEntry::new(
        path,
        PlaceholderInfo::new(
            EntryMetadata::new(EntryKind::File, 4, 0, 0, 0, 0, 0).expect("metadata"),
            id,
        ),
        Some(source),
    )
}

#[test]
fn hydration_uses_original_content_after_rename_and_source_path_reuse() {
    let _reads = C1_NATIVE_READ_TESTS.lock().expect("serialize native reads");
    use crate::backing::FileReadAdmission::New;
    let mut files = C1Sources::new();
    let original_source = files.add(b'A', 4);
    let replacement_source = files.add(b'B', 4);
    let old_identity = version(17);
    let newer_identity = version(33);
    // The renamed item keeps its content identity, but publication changes
    // the provider generation (ProviderID).
    let renamed_identity = PlaceholderVersion::new([55; 128], [18; 128]);
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [versioned_file(
            "original.txt",
            original_source.clone(),
            old_identity.clone(),
        )],
    )
    .expect("original backing");
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![
                NativeVersionedFileChange::new(
                    "original.txt",
                    Some(versioned_file(
                        "original.txt",
                        replacement_source,
                        newer_identity.clone(),
                    )),
                ),
                NativeVersionedFileChange::new(
                    "renamed.txt",
                    Some(versioned_file(
                        "renamed.txt",
                        original_source,
                        renamed_identity,
                    )),
                ),
            ],
        })
        .expect("publish renamed mapping");

    let renamed_hydration = backing
        .pin_hydration_for_version(Some(old_identity))
        .expect("pin placeholder identity");
    let returned_metadata = match renamed_hydration.get_placeholder(
        PlaceholderRequest::new("original.txt"),
        BackingCompletion::new(|_| panic!("native placeholder should be inline")),
    ) {
        BackingDispatch::Complete(Ok(Some(info))) => info,
        _ => panic!("renamed metadata was not resolved"),
    };
    assert_eq!(returned_metadata.metadata().file_size(), 4);
    assert_eq!(
        c1_read_path(renamed_hydration.as_ref(), "original.txt", 0, 4, New)
            .expect("renamed original content"),
        b"AAAA"
    );
    // A fresh placeholder at the reused name must get the replacement.
    let replacement_hydration = backing
        .pin_hydration_for_version(Some(newer_identity))
        .expect("pin replacement");
    assert_eq!(
        c1_read_path(replacement_hydration.as_ref(), "original.txt", 0, 4, New)
            .expect("replacement content"),
        b"BBBB"
    );
}

#[test]
fn hydration_refuses_ambiguous_or_missing_content_identity() {
    let _reads = C1_NATIVE_READ_TESTS.lock().expect("serialize native reads");
    use crate::backing::FileReadAdmission::New;
    let mut files = C1Sources::new();
    let newer_source = files.add(b'B', 4);
    let alias_one = files.add(b'A', 4);
    let alias_two = files.add(b'A', 4);
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [
            versioned_file("original.txt", newer_source, version(33)),
            versioned_file("alias-one.txt", alias_one, version(17)),
            versioned_file("alias-two.txt", alias_two, version(17)),
        ],
    )
    .expect("conflicting content ID backing");
    let ambiguous = backing
        .pin_hydration_for_version(Some(version(17)))
        .expect("pin ambiguous identity");
    assert_eq!(
        c1_read_path(ambiguous.as_ref(), "original.txt", 0, 4, New)
            .expect_err("conflicting sources must fail")
            .kind(),
        BackingErrorKind::InvalidData
    );
    assert_eq!(
        c1_read_path(ambiguous.as_ref(), "alias-one.txt", 0, 4, New)
            .expect_err("matching path must not bypass conflicting identity")
            .kind(),
        BackingErrorKind::InvalidData
    );
    let absent = backing
        .pin_hydration_for_version(Some(version(100)))
        .expect("pin missing identity");
    assert_eq!(
        c1_read_path(absent.as_ref(), "original.txt", 0, 4, New)
            .expect_err("missing identity must not read reused path")
            .kind(),
        BackingErrorKind::NotFound
    );
}

#[test]
fn publication_rejects_stale_snapshot_without_consuming_candidate_generation() {
    let backing = NativeVersionedFileBacking::build("g1".into(), [directory("src")])
        .expect("initial backing");
    let captured = backing.current();
    let stale = Arc::new(
        captured
            .apply_delta(NativeVersionedFileDelta {
                base_generation: "g1".into(),
                generation: "candidate".into(),
                changes: vec![],
            })
            .expect("prepare competing delta"),
    );
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![],
        })
        .expect("publish intervening delta");
    let current = backing.current();
    assert!(backing.publish_delta(&captured, stale).is_err());
    assert!(Arc::ptr_eq(&backing.current(), &current));

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g2".into(),
            generation: "candidate".into(),
            changes: vec![],
        })
        .expect("failed publication did not consume candidate ID");
}

#[test]
fn publication_rejects_reused_generations_without_changing_snapshot() {
    let backing = NativeVersionedFileBacking::build("g1".into(), [directory("src")])
        .expect("initial backing");
    for (base, generation) in [("g1", "g2"), ("g2", "g3")] {
        backing
            .apply_delta(NativeVersionedFileDelta {
                base_generation: base.into(),
                generation: generation.into(),
                changes: vec![],
            })
            .expect("publish new generation");
    }
    let current = backing.current();
    for generation in ["g1", "g2", "g3"] {
        assert!(backing
            .apply_delta(NativeVersionedFileDelta {
                base_generation: "g3".into(),
                generation: generation.into(),
                changes: vec![NativeVersionedFileChange::new("src", None)],
            })
            .is_err());
        assert!(Arc::ptr_eq(&backing.current(), &current));
    }
    assert!(backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g3".into(),
            generation: "g4".into(),
            changes: vec![NativeVersionedFileChange::new("missing", None)],
        })
        .is_err());
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g3".into(),
            generation: "g4".into(),
            changes: vec![],
        })
        .expect("validation failure did not consume generation ID");
}

#[test]
fn rename_fallback_does_not_consider_file_symlinks_as_content_sources() {
    let mut files = C1Sources::new();
    let old_source = files.add(b'A', 4);
    let new_source = files.add(b'B', 4);
    let identity = version(17);
    let link = NativeFileEntry::new(
        "link.txt",
        PlaceholderInfo::symlink(
            EntryMetadata::new(EntryKind::File, 0, 0, 0, 0, 0, 0).expect("metadata"),
            identity.clone(),
            "renamed.txt",
        )
        .expect("file symlink"),
        None,
    );
    let backing = NativeVersionedFileBacking::build(
        "g1".into(),
        [
            versioned_file("original.txt", new_source, version(33)),
            versioned_file("renamed.txt", old_source.clone(), identity.clone()),
            link,
        ],
    )
    .expect("backing with ordinary file and symlink");
    let snapshot = backing.current();
    let resolved = resolve_hydration_entry(&snapshot, OsStr::new("original.txt"), Some(&identity))
        .expect("unambiguous regular source")
        .expect("renamed file");
    assert_eq!(resolved.source_path.as_ref(), Some(&old_source));
    let resolved = resolve_hydration_entry(&snapshot, OsStr::new("link.txt"), Some(&identity))
        .expect("symlink path must not hide regular source")
        .expect("ordinary file");
    assert_eq!(resolved.source_path.as_ref(), Some(&old_source));
}

#[test]
fn enumeration_rejects_files_and_directory_symlinks() {
    let source = temp_file(b"abc");
    let backing = NativeVersionedFileBacking::build(
        "g1".to_owned(),
        [
            directory("folder"),
            file("file.bin", source.clone(), 3),
            symlink_directory("link", "folder"),
        ],
    )
    .expect("backing");
    let snapshot = backing.current();
    assert_eq!(
        snapshot
            .namespace_children(OsStr::new(""))
            .expect("root")
            .len(),
        3
    );
    assert!(snapshot
        .namespace_children(OsStr::new("folder"))
        .expect("directory")
        .is_empty());
    for path in ["file.bin", "link"] {
        let result = snapshot.namespace_children(OsStr::new(path));
        assert!(matches!(result, Err(error) if error.kind() == BackingErrorKind::InvalidData));
    }
    let missing = snapshot.namespace_children(OsStr::new("missing"));
    assert!(matches!(missing, Err(error) if error.kind() == BackingErrorKind::NotFound));
    remove_temp_file(&source);
}

#[test]
fn content_index_tracks_alias_removal_replacement_and_pinned_generations() {
    let mut files = C1Sources::new();
    let source_a = files.add(b'A', 4);
    let source_b = files.add(b'B', 4);
    let identity = version(17);
    let backing = NativeVersionedFileBacking::build(
        "g1".into(),
        [
            versioned_file("first.txt", source_a.clone(), identity.clone()),
            versioned_file("alias.txt", source_a.clone(), identity.clone()),
            versioned_file("conflict.txt", source_b.clone(), identity.clone()),
        ],
    )
    .expect("initial content index");
    let old = backing.current();
    let resolve = |snapshot: &VersionedFileSnapshot| {
        resolve_hydration_entry(snapshot, OsStr::new("missing.txt"), Some(&identity))
    };
    assert!(matches!(resolve(&old), Err(error) if error.kind() == BackingErrorKind::InvalidData));

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![NativeVersionedFileChange::new("CONFLICT.txt", None)],
        })
        .expect("remove conflicting alias");
    let middle = backing.current();
    let candidate = resolve(&middle)
        .expect("equivalent aliases")
        .expect("source");
    assert_eq!(candidate.source_path.as_ref(), Some(&source_a));
    assert!(resolve(&old).is_err());

    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g2".into(),
            generation: "g3".into(),
            changes: vec![
                NativeVersionedFileChange::new("FIRST.txt", None),
                NativeVersionedFileChange::new(
                    "ALIAS.txt",
                    Some(versioned_file("ALIAS.txt", source_b.clone(), version(33))),
                ),
            ],
        })
        .expect("remove final aliases and replace content");
    let current = backing.current();
    assert!(resolve(&current).expect("old identity absent").is_none());
    assert!(resolve(&middle).expect("pinned alias").is_some());
    let replacement =
        resolve_hydration_entry(&current, OsStr::new("missing.txt"), Some(&version(33)))
            .expect("new content indexed")
            .expect("replacement source");
    assert_eq!(replacement.source_path.as_ref(), Some(&source_b));
}

#[test]
fn pinned_hydration_caches_resolution_without_redirecting_other_paths() {
    let mut files = C1Sources::new();
    let source = files.add(b'A', 4);
    let backing = NativeVersionedFileBacking::build(
        "g1".into(),
        [versioned_file("data.bin", source, version(17))],
    )
    .expect("backing");
    let pin = PinnedVersionedFileBacking {
        snapshot: backing.current(),
        requested_version: None,
        resolution: Default::default(),
    };
    assert!(pin.resolution.get().is_none());
    assert!(c1_metadata(&pin).is_some());
    let (path, cached) = pin.resolution.get().expect("metadata cached");
    assert_eq!(path.as_os_str(), OsStr::new("data.bin"));
    let cached = cached
        .as_ref()
        .expect("successful lookup")
        .as_ref()
        .expect("entry");
    let missing = pin.get_placeholder(
        PlaceholderRequest::new("missing.bin"),
        BackingCompletion::new(|_| panic!("native metadata is inline")),
    );
    assert!(matches!(missing, BackingDispatch::Complete(Ok(None))));
    let (_, retained) = pin.resolution.get().expect("original cache retained");
    assert!(Arc::ptr_eq(
        cached,
        retained
            .as_ref()
            .expect("successful lookup")
            .as_ref()
            .expect("entry"),
    ));
}

#[test]
fn later_hydration_respects_placeholder_identity_after_publication() {
    let _reads = C1_NATIVE_READ_TESTS.lock().expect("serialize native reads");
    use crate::backing::FileReadAdmission::New;
    let mut files = C1Sources::new();
    let old_source = files.add(b'A', 4);
    let new_source = files.add(b'B', 4);
    let old_identity = version(17);
    let new_identity = version(33);
    let initial = versioned_file("data.bin", old_source.clone(), old_identity.clone());
    let replacement = versioned_file("data.bin", new_source, new_identity.clone());
    let archive = versioned_file("archive.bin", old_source, old_identity.clone());
    let backing =
        NativeVersionedFileBacking::build("g1".into(), [initial]).expect("initial backing");
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g1".into(),
            generation: "g2".into(),
            changes: vec![
                NativeVersionedFileChange::new("data.bin", Some(replacement)),
                NativeVersionedFileChange::new("archive.bin", Some(archive)),
            ],
        })
        .expect("publish replacement and retain old mapping");
    let old = backing
        .pin_hydration_for_version(Some(old_identity.clone()))
        .expect("pin old placeholder after publication");
    assert_eq!(
        c1_read_path(old.as_ref(), "data.bin", 0, 2, New).expect("old first range"),
        b"AA"
    );
    backing
        .apply_delta(NativeVersionedFileDelta {
            base_generation: "g2".into(),
            generation: "g3".into(),
            changes: vec![NativeVersionedFileChange::new("archive.bin", None)],
        })
        .expect("drop old mapping");
    assert_eq!(
        c1_read_path(old.as_ref(), "data.bin", 2, 2, New).expect("old remaining range"),
        b"AA"
    );
    let missing = backing
        .pin_hydration_for_version(Some(old_identity))
        .expect("pin retired identity");
    assert_eq!(
        c1_read_path(missing.as_ref(), "data.bin", 2, 2, New)
            .expect_err("must not substitute current bytes")
            .kind(),
        BackingErrorKind::NotFound
    );
    let fresh = backing
        .pin_hydration_for_version(Some(new_identity))
        .expect("pin new placeholder");
    assert_eq!(
        c1_read_path(fresh.as_ref(), "data.bin", 0, 4, New).expect("new bytes"),
        b"BBBB"
    );
}

#[test]
fn build_and_delta_reject_invalid_raw_projected_paths() {
    for path in ["bad\0name", "parent\\.\\child", "parent/./child"] {
        let entries = [directory("parent"), directory(path)];
        assert!(NativeVersionedFileBacking::build("g1".into(), entries).is_err());
        let entries = [directory("parent"), directory("parent/child")];
        let backing = NativeVersionedFileBacking::build("g1".into(), entries).unwrap();
        assert!(backing
            .apply_delta(NativeVersionedFileDelta {
                base_generation: "g1".into(),
                generation: "g2".into(),
                changes: vec![NativeVersionedFileChange::new(path, Some(directory(path)))],
            })
            .is_err());
        assert_eq!(backing.generation(), "g1");
    }
}

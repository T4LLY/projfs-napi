use std::{sync::Arc, thread};

use super::*;
use crate::namespace::entry::{EntryKind, EntryMetadata, NamespaceEntry};

struct FakeSink {
    capacity: usize,
    names: Vec<OsString>,
}

impl FakeSink {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            names: Vec::new(),
        }
    }
}

impl DirectoryEntrySink for FakeSink {
    fn push(&mut self, entry: &NamespaceEntry) -> Result<DirectoryEntryFill, ProjectedFsError> {
        if self.names.len() == self.capacity {
            return Ok(DirectoryEntryFill::InsufficientBuffer);
        }
        self.names.push(entry.name().to_os_string());
        Ok(DirectoryEntryFill::Added)
    }
}

fn entries(names: &[&str]) -> Vec<NamespaceEntry> {
    let metadata = EntryMetadata::new(EntryKind::File, 1, 0, 0, 0, 0, 0).expect("metadata");
    let mut entries = names
        .iter()
        .map(|name| NamespaceEntry::new(*name, metadata).expect("entry"))
        .collect::<Vec<_>>();
    sort_entries(&mut entries).expect("sort");
    entries
}

#[test]
fn enumeration_session_ids_have_explicit_start_and_end_ownership() {
    let enumerations = DirectoryEnumerations::default();
    let id = GuidValue::from_u128(0x11223344);

    assert!(enumerations.start(id).is_ok());
    assert!(matches!(
        enumerations.start(id),
        Err(EnumerationError::DuplicateEnumeration)
    ));
    assert!(enumerations.end(id).is_ok());
    assert!(matches!(
        enumerations.end(id),
        Err(EnumerationError::UnknownEnumeration)
    ));
}

#[test]
fn poisoned_session_state_is_discarded_before_enumeration_recovers() {
    let enumerations = Arc::new(DirectoryEnumerations::default());
    let stale_id = GuidValue::from_u128(0x1111);
    enumerations.start(stale_id).expect("start stale session");

    let poisoned = enumerations.clone();
    let panic = thread::spawn(move || {
        let _guard = poisoned.sessions.lock().expect("lock before poisoning");
        panic!("poison enumeration sessions");
    })
    .join();
    assert!(panic.is_err());

    // The first post-poison access drops all possibly inconsistent session
    // state. The stale id therefore cannot be resumed or ended as if it
    // were still trustworthy.
    assert!(matches!(
        enumerations.end(stale_id),
        Err(EnumerationError::UnknownEnumeration)
    ));

    // clear_poison() makes recovery one-shot: future sessions use the
    // normal lock path and retain ordinary start/end ownership.
    let fresh_id = GuidValue::from_u128(0x2222);
    assert!(enumerations.start(fresh_id).is_ok());
    assert!(enumerations.end(fresh_id).is_ok());
    assert!(!enumerations.sessions.is_poisoned());
}

#[test]
fn first_get_restarts_even_without_restart_flag() {
    let mut session = EnumerationSession::new();
    session.next_index = usize::MAX;
    session.completed = true;
    let mut sink = FakeSink::with_capacity(8);
    let result = session.fill(0, None, &entries(&["b", "a"]), &mut sink);
    assert_eq!(result.hresult(), HResult::new(S_OK));
    assert_eq!(sink.names.len(), 2);
}

#[test]
fn empty_search_expression_projects_all_entries() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a.txt", "b.bin"]);
    let mut sink = FakeSink::with_capacity(8);

    let result = session.fill(0, Some(OsString::new()), &current, &mut sink);

    assert_eq!(result.hresult(), HResult::new(S_OK));
    assert_eq!(result.matched_item_count(), 2);
    assert_eq!(result.projected_item_count(), 2);
    assert_eq!(
        sink.names,
        vec![OsString::from("a.txt"), OsString::from("b.bin")]
    );
}

#[test]
fn search_expression_is_captured_until_restart() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a.txt", "b.bin", "c.txt"]);

    let mut first = FakeSink::with_capacity(1);
    assert_eq!(
        session
            .fill(0, Some(OsString::from("*.txt")), &current, &mut first)
            .hresult(),
        HResult::new(S_OK)
    );
    assert_eq!(first.names, vec![OsString::from("a.txt")]);

    let mut resumed = FakeSink::with_capacity(8);
    assert_eq!(
        session
            .fill(0, Some(OsString::from("*.bin")), &current, &mut resumed,)
            .hresult(),
        HResult::new(S_OK)
    );
    assert_eq!(resumed.names, vec![OsString::from("c.txt")]);

    let mut restarted = FakeSink::with_capacity(8);
    assert_eq!(
        session
            .fill(
                PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN,
                Some(OsString::from("*.bin")),
                &current,
                &mut restarted,
            )
            .hresult(),
        HResult::new(S_OK)
    );
    assert_eq!(restarted.names, vec![OsString::from("b.bin")]);
}

#[test]
fn full_buffer_after_an_entry_returns_success_and_retries_current_entry() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a", "b"]);

    let mut first = FakeSink::with_capacity(1);
    assert_eq!(
        session.fill(0, None, &current, &mut first).hresult(),
        HResult::new(S_OK)
    );
    assert_eq!(first.names, vec![OsString::from("a")]);

    let mut second = FakeSink::with_capacity(1);
    assert_eq!(
        session.fill(0, None, &current, &mut second).hresult(),
        HResult::new(S_OK)
    );
    assert_eq!(second.names, vec![OsString::from("b")]);
}

#[test]
fn full_buffer_before_first_entry_returns_insufficient_buffer() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a"]);
    let mut sink = FakeSink::with_capacity(0);
    assert_eq!(
        session.fill(0, None, &current, &mut sink).hresult(),
        HResult::from_win32(ERROR_INSUFFICIENT_BUFFER)
    );
    assert_eq!(session.next_index, 0);
}

#[test]
fn single_entry_flag_stops_after_one_added_entry() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a", "b"]);

    let mut first = FakeSink::with_capacity(8);
    session.fill(
        PRJ_CB_DATA_FLAG_ENUM_RETURN_SINGLE_ENTRY,
        None,
        &current,
        &mut first,
    );
    assert_eq!(first.names.len(), 1);

    let mut second = FakeSink::with_capacity(8);
    session.fill(
        PRJ_CB_DATA_FLAG_ENUM_RETURN_SINGLE_ENTRY,
        None,
        &current,
        &mut second,
    );
    assert_eq!(second.names.len(), 1);
    assert_ne!(first.names, second.names);
}

#[test]
fn continuation_advances_an_index_cursor_and_restart_resets_it() {
    let mut session = EnumerationSession::new();
    let current = entries(&["a", "b", "c"]);

    let mut first = FakeSink::with_capacity(1);
    session.fill(0, None, &current, &mut first);
    assert_eq!(first.names, vec![OsString::from("a")]);
    assert_eq!(session.next_index, 1);

    let mut second = FakeSink::with_capacity(1);
    session.fill(0, None, &current, &mut second);
    assert_eq!(second.names, vec![OsString::from("b")]);
    assert_eq!(session.next_index, 2);

    let mut restarted = FakeSink::with_capacity(1);
    session.fill(
        PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN,
        None,
        &current,
        &mut restarted,
    );
    assert_eq!(restarted.names, vec![OsString::from("a")]);
    assert_eq!(session.next_index, 1);
}

#[test]
fn continuation_keeps_the_first_retrieved_namespace_snapshot() {
    let mut session = EnumerationSession::new();
    let mut first = FakeSink::with_capacity(1);
    session.fill(0, None, &entries(&["a", "c"]), &mut first);
    assert_eq!(first.names, vec![OsString::from("a")]);

    let mut second = FakeSink::with_capacity(8);
    session.fill(0, None, &entries(&["a", "b", "c"]), &mut second);
    assert_eq!(second.names, vec![OsString::from("c")]);

    let mut restarted = FakeSink::with_capacity(8);
    session.fill(
        PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN,
        None,
        &entries(&["a", "b", "c"]),
        &mut restarted,
    );
    assert_eq!(
        restarted.names,
        vec![OsString::from("a"), OsString::from("c")]
    );
}

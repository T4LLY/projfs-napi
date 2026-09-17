use std::{
    cmp::Ordering,
    collections::HashMap,
    ffi::{OsStr, OsString},
    sync::{Mutex, MutexGuard},
};

use windows_sys::Win32::Storage::ProjectedFileSystem::{
    PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN, PRJ_CB_DATA_FLAG_ENUM_RETURN_SINGLE_ENTRY,
};

use crate::windows::{
    DirectoryEntryBufferHandle, DirectoryEntryFill, E_FAIL, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_PARAMETER, GuidValue, HResult, ProjectedFsError, S_OK, compare_file_names,
    file_name_matches, name_contains_wildcards,
};

use super::entry::{EntryExtendedInfo, NamespaceEntry};

#[derive(Default)]
pub(crate) struct DirectoryEnumerations {
    sessions: Mutex<HashMap<u128, EnumerationSession>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EnumerationFillOutcome {
    hresult: HResult,
    matched_item_count: u32,
    projected_item_count: u32,
    buffer_full: bool,
}

impl EnumerationFillOutcome {
    const fn completed(
        hresult: HResult,
        matched_item_count: u32,
        projected_item_count: u32,
        buffer_full: bool,
    ) -> Self {
        Self {
            hresult,
            matched_item_count,
            projected_item_count,
            buffer_full,
        }
    }

    const fn failed(hresult: HResult) -> Self {
        Self::completed(hresult, 0, 0, false)
    }

    pub(crate) const fn hresult(self) -> HResult { self.hresult }
    pub(crate) const fn matched_item_count(self) -> u32 { self.matched_item_count }
    pub(crate) const fn projected_item_count(self) -> u32 { self.projected_item_count }
    pub(crate) const fn buffer_full(self) -> bool { self.buffer_full }
}

impl DirectoryEnumerations {
    pub(crate) fn start(&self, enumeration_id: GuidValue) -> Result<(), EnumerationError> {
        let mut sessions = self.lock();
        let key = enumeration_id.as_u128();
        if sessions.contains_key(&key) {
            return Err(EnumerationError::DuplicateEnumeration);
        }
        sessions.insert(key, EnumerationSession::new());
        Ok(())
    }

    pub(crate) fn end(&self, enumeration_id: GuidValue) -> Result<(), EnumerationError> {
        if self
            .lock()
            .remove(&enumeration_id.as_u128())
            .is_none()
        {
            return Err(EnumerationError::UnknownEnumeration);
        }
        Ok(())
    }

    pub(crate) fn fill(
        &self,
        enumeration_id: GuidValue,
        flags: i32,
        search_expression: Option<OsString>,
        entries: Vec<NamespaceEntry>,
        buffer: DirectoryEntryBufferHandle,
    ) -> EnumerationFillOutcome {
        let mut sessions = self.lock();
        let Some(session) = sessions.get_mut(&enumeration_id.as_u128()) else {
            return EnumerationFillOutcome::failed(HResult::from_win32(ERROR_INVALID_PARAMETER));
        };

        let mut sink = ProjFsEntrySink { buffer };
        session.fill(flags, search_expression, &entries, &mut sink)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u128, EnumerationSession>> {
        match self.sessions.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // Enumeration sessions are disposable protocol state. A panic
                // while one session is being advanced can leave its bookmark
                // or captured search expression logically inconsistent even
                // though the HashMap itself remains memory-safe. Do not resume
                // from that state: discard every in-flight session, clear the
                // poison marker, and allow later START callbacks to establish
                // fresh sessions. Existing enumeration ids fail closed until
                // the OS starts them again.
                let mut sessions = poisoned.into_inner();
                sessions.clear();
                self.sessions.clear_poison();
                sessions
            }
        }
    }
}

struct EnumerationSession {
    search_expression: Option<OsString>,
    search_captured: bool,
    resume_after: Option<OsString>,
    completed: bool,
    first_get: bool,
    entries: Option<Vec<NamespaceEntry>>,
}

impl EnumerationSession {
    fn new() -> Self {
        Self {
            search_expression: None,
            search_captured: false,
            resume_after: None,
            completed: false,
            first_get: true,
            entries: None,
        }
    }

    fn fill(
        &mut self,
        flags: i32,
        search_expression: Option<OsString>,
        entries: &[NamespaceEntry],
        sink: &mut impl DirectoryEntrySink,
    ) -> EnumerationFillOutcome {
        if self.entries.is_none() {
            let mut captured = entries.to_vec();
            if let Err(error) = sort_entries(&mut captured) {
                return EnumerationFillOutcome::failed(native_error_hresult(error));
            }
            self.entries = Some(captured);
        }
        let entries = self.entries.as_deref().unwrap_or(&[]);
        let restart = self.first_get || flags & PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN != 0;
        self.first_get = false;

        if !self.search_captured || restart {
            self.search_expression = search_expression;
            self.search_captured = true;
        }
        if restart {
            self.resume_after = None;
            self.completed = false;
        }
        if self.completed {
            return EnumerationFillOutcome::completed(HResult::new(S_OK), 0, 0, false);
        }

        let return_single = flags & PRJ_CB_DATA_FLAG_ENUM_RETURN_SINGLE_ENTRY != 0;
        let mut matched = 0u32;
        let mut added = 0u32;

        for entry in entries {
            match self.is_after_bookmark(entry.name()) {
                Ok(false) => continue,
                Err(error) => {
                    return EnumerationFillOutcome::completed(
                        native_error_hresult(error), matched, added, false,
                    );
                }
                Ok(true) => {}
            }

            match self.matches(entry.name()) {
                Ok(false) => {
                    self.resume_after = Some(entry.name().to_os_string());
                    continue;
                }
                Err(error) => {
                    return EnumerationFillOutcome::completed(
                        native_error_hresult(error), matched, added, false,
                    );
                }
                Ok(true) => matched = matched.saturating_add(1),
            }

            match sink.push(entry) {
                Ok(DirectoryEntryFill::Added) => {
                    self.resume_after = Some(entry.name().to_os_string());
                    added = added.saturating_add(1);
                    if return_single {
                        return EnumerationFillOutcome::completed(
                            HResult::new(S_OK), matched, added, false,
                        );
                    }
                }
                Ok(DirectoryEntryFill::InsufficientBuffer) => {
                    let hresult = if added == 0 {
                        HResult::from_win32(ERROR_INSUFFICIENT_BUFFER)
                    } else {
                        HResult::new(S_OK)
                    };
                    return EnumerationFillOutcome::completed(hresult, matched, added, true);
                }
                Err(error) => {
                    return EnumerationFillOutcome::completed(
                        native_error_hresult(error), matched, added, false,
                    );
                }
            }
        }

        self.completed = true;
        EnumerationFillOutcome::completed(HResult::new(S_OK), matched, added, false)
    }

    fn is_after_bookmark(&self, name: &OsStr) -> Result<bool, ProjectedFsError> {
        match self.resume_after.as_deref() {
            Some(bookmark) => Ok(compare_file_names(name, bookmark)? == Ordering::Greater),
            None => Ok(true),
        }
    }

    fn matches(&self, name: &OsStr) -> Result<bool, ProjectedFsError> {
        let Some(pattern) = self.search_expression.as_deref() else {
            return Ok(true);
        };
        // Windows can surface an empty, non-NULL search expression for an
        // ordinary unfiltered directory read. Treat it as the no-filter form
        // so the provider does not compare every entry name against L"".
        if pattern.is_empty() {
            return Ok(true);
        }
        if name_contains_wildcards(pattern)? {
            file_name_matches(name, pattern)
        } else {
            Ok(compare_file_names(name, pattern)? == Ordering::Equal)
        }
    }
}

trait DirectoryEntrySink {
    fn push(&mut self, entry: &NamespaceEntry) -> Result<DirectoryEntryFill, ProjectedFsError>;
}

struct ProjFsEntrySink {
    buffer: DirectoryEntryBufferHandle,
}

impl DirectoryEntrySink for ProjFsEntrySink {
    fn push(&mut self, entry: &NamespaceEntry) -> Result<DirectoryEntryFill, ProjectedFsError> {
        self.buffer.fill_entry(
            entry.name(),
            entry.metadata().to_file_basic_info(),
            entry
                .extended_info()
                .map(EntryExtendedInfo::symlink_target),
        )
    }
}

fn sort_entries(entries: &mut [NamespaceEntry]) -> Result<(), ProjectedFsError> {
    // Entry construction rejects NUL characters, so conversion to the UTF-16
    // inputs required by PrjFileNameCompare cannot fail here. Keep the sort at
    // the ProjFS boundary rather than substituting Rust/Unicode collation.
    let mut comparison_error = None;
    entries.sort_by(|left, right| {
        match compare_file_names(left.name(), right.name()) {
            Ok(ordering) => ordering,
            Err(error) => {
                comparison_error.get_or_insert(error);
                Ordering::Equal
            }
        }
    });
    comparison_error.map_or(Ok(()), Err)
}

fn native_error_hresult(error: ProjectedFsError) -> HResult {
    error.hresult().unwrap_or_else(|| HResult::new(E_FAIL))
}

#[derive(Debug)]
pub(crate) enum EnumerationError {
    DuplicateEnumeration,
    UnknownEnumeration,
}

#[cfg(test)]
mod tests {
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
        fn push(
            &mut self,
            entry: &NamespaceEntry,
        ) -> Result<DirectoryEntryFill, ProjectedFsError> {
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
        session.resume_after = Some(OsString::from("z"));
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
            session.fill(0, Some(OsString::from("*.txt")), &current, &mut first).hresult(),
            HResult::new(S_OK)
        );
        assert_eq!(first.names, vec![OsString::from("a.txt")]);

        let mut resumed = FakeSink::with_capacity(8);
        assert_eq!(
            session.fill(
                0,
                Some(OsString::from("*.bin")),
                &current,
                &mut resumed,
            ).hresult(),
            HResult::new(S_OK)
        );
        assert_eq!(resumed.names, vec![OsString::from("c.txt")]);

        let mut restarted = FakeSink::with_capacity(8);
        assert_eq!(
            session.fill(
                PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN,
                Some(OsString::from("*.bin")),
                &current,
                &mut restarted,
            ).hresult(),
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
        assert!(session.resume_after.is_none());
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
    fn continuation_keeps_the_first_retrieved_namespace_snapshot() {
        let mut session = EnumerationSession::new();
        let mut first = FakeSink::with_capacity(1);
        session.fill(0, None, &entries(&["a", "c"]), &mut first);
        assert_eq!(first.names, vec![OsString::from("a")]);

        let mut second = FakeSink::with_capacity(8);
        session.fill(0, None, &entries(&["a", "b", "c"]), &mut second);
        assert_eq!(second.names, vec![OsString::from("c")]);
    }
}

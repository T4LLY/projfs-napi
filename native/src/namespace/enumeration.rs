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
    compare_file_names, file_name_matches, name_contains_wildcards, DirectoryEntryBufferHandle,
    DirectoryEntryFill, GuidValue, HResult, ProjectedFsError, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_PARAMETER, E_FAIL, S_OK,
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

    pub(crate) const fn hresult(self) -> HResult {
        self.hresult
    }
    pub(crate) const fn matched_item_count(self) -> u32 {
        self.matched_item_count
    }
    pub(crate) const fn projected_item_count(self) -> u32 {
        self.projected_item_count
    }
    pub(crate) const fn buffer_full(self) -> bool {
        self.buffer_full
    }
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
        if self.lock().remove(&enumeration_id.as_u128()).is_none() {
            return Err(EnumerationError::UnknownEnumeration);
        }
        Ok(())
    }

    pub(crate) fn fill_captured(
        &self,
        enumeration_id: GuidValue,
        flags: i32,
        search_expression: Option<OsString>,
        buffer: DirectoryEntryBufferHandle,
    ) -> Result<Option<(u32, EnumerationFillOutcome)>, EnumerationError> {
        let mut sessions = self.lock();
        let Some(session) = sessions.get_mut(&enumeration_id.as_u128()) else {
            return Err(EnumerationError::UnknownEnumeration);
        };
        if !session.has_entries() {
            return Ok(None);
        }

        let entry_count = session.entry_count();
        let mut sink = ProjFsEntrySink { buffer };
        Ok(Some((
            entry_count,
            session.fill_captured(flags, search_expression, &mut sink),
        )))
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
                // while one session is being advanced can leave its cursor,
                // captured snapshot, or search expression logically inconsistent even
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
    search: Option<CapturedSearch>,
    next_index: usize,
    completed: bool,
    first_get: bool,
    entries: Option<Vec<NamespaceEntry>>,
}

#[derive(Clone, Debug)]
enum CapturedSearch {
    All,
    Wildcard(OsString),
    Exact(OsString),
}

impl EnumerationSession {
    fn new() -> Self {
        Self {
            search: None,
            next_index: 0,
            completed: false,
            first_get: true,
            entries: None,
        }
    }

    fn has_entries(&self) -> bool {
        self.entries.is_some()
    }

    fn entry_count(&self) -> u32 {
        self.entries
            .as_ref()
            .map(|entries| u32::try_from(entries.len()).unwrap_or(u32::MAX))
            .unwrap_or(0)
    }

    fn capture_entries(&mut self, entries: &[NamespaceEntry]) -> Result<(), ProjectedFsError> {
        if self.entries.is_some() {
            return Ok(());
        }
        let mut captured = entries.to_vec();
        sort_entries(&mut captured)?;
        self.entries = Some(captured);
        Ok(())
    }

    fn fill(
        &mut self,
        flags: i32,
        search_expression: Option<OsString>,
        entries: &[NamespaceEntry],
        sink: &mut impl DirectoryEntrySink,
    ) -> EnumerationFillOutcome {
        if let Err(error) = self.capture_entries(entries) {
            return EnumerationFillOutcome::failed(native_error_hresult(error));
        }
        self.fill_captured(flags, search_expression, sink)
    }

    fn fill_captured(
        &mut self,
        flags: i32,
        search_expression: Option<OsString>,
        sink: &mut impl DirectoryEntrySink,
    ) -> EnumerationFillOutcome {
        let restart = self.first_get || flags & PRJ_CB_DATA_FLAG_ENUM_RESTART_SCAN != 0;
        let captured_search = if self.search.is_none() || restart {
            match capture_search(search_expression) {
                Ok(search) => Some(search),
                Err(error) => {
                    return EnumerationFillOutcome::failed(native_error_hresult(error));
                }
            }
        } else {
            None
        };

        if let Some(search) = captured_search {
            self.search = Some(search);
        }
        if restart {
            self.next_index = 0;
            self.completed = false;
        }
        self.first_get = false;
        if self.completed {
            return EnumerationFillOutcome::completed(HResult::new(S_OK), 0, 0, false);
        }

        let return_single = flags & PRJ_CB_DATA_FLAG_ENUM_RETURN_SINGLE_ENTRY != 0;
        let mut matched = 0u32;
        let mut added = 0u32;
        let entries = self.entries.as_deref().unwrap_or(&[]);
        let search = self.search.as_ref().expect("enumeration search captured");

        while self.next_index < entries.len() {
            let entry = &entries[self.next_index];
            match matches_search(search, entry.name()) {
                Ok(false) => {
                    self.next_index += 1;
                    continue;
                }
                Err(error) => {
                    return EnumerationFillOutcome::completed(
                        native_error_hresult(error),
                        matched,
                        added,
                        false,
                    );
                }
                Ok(true) => matched = matched.saturating_add(1),
            }

            match sink.push(entry) {
                Ok(DirectoryEntryFill::Added) => {
                    self.next_index += 1;
                    added = added.saturating_add(1);
                    if return_single {
                        return EnumerationFillOutcome::completed(
                            HResult::new(S_OK),
                            matched,
                            added,
                            false,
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
                        native_error_hresult(error),
                        matched,
                        added,
                        false,
                    );
                }
            }
        }

        self.completed = true;
        EnumerationFillOutcome::completed(HResult::new(S_OK), matched, added, false)
    }
}

fn capture_search(search_expression: Option<OsString>) -> Result<CapturedSearch, ProjectedFsError> {
    let Some(pattern) = search_expression else {
        return Ok(CapturedSearch::All);
    };
    if pattern.is_empty() {
        return Ok(CapturedSearch::All);
    }
    if name_contains_wildcards(&pattern)? {
        Ok(CapturedSearch::Wildcard(pattern))
    } else {
        Ok(CapturedSearch::Exact(pattern))
    }
}

fn matches_search(search: &CapturedSearch, name: &OsStr) -> Result<bool, ProjectedFsError> {
    match search {
        CapturedSearch::All => Ok(true),
        CapturedSearch::Wildcard(pattern) => file_name_matches(name, pattern),
        CapturedSearch::Exact(pattern) => Ok(compare_file_names(name, pattern)? == Ordering::Equal),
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
            entry.extended_info().map(EntryExtendedInfo::symlink_target),
        )
    }
}

fn sort_entries(entries: &mut [NamespaceEntry]) -> Result<(), ProjectedFsError> {
    // Entry construction rejects NUL characters, so conversion to the UTF-16
    // inputs required by PrjFileNameCompare cannot fail here. Keep the sort at
    // the ProjFS boundary rather than substituting Rust/Unicode collation.
    let mut comparison_error = None;
    entries.sort_by(
        |left, right| match compare_file_names(left.name(), right.name()) {
            Ok(ordering) => ordering,
            Err(error) => {
                comparison_error.get_or_insert(error);
                Ordering::Equal
            }
        },
    );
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
mod tests;

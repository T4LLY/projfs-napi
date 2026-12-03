use std::{path::PathBuf, sync::Arc};

use im::HashMap;

use crate::{
    backing::{BackingError, BackingErrorKind},
    namespace::EntryKind,
};

use super::VersionedEntry;

type ContentId = [u8; 128];

/// Persistent secondary index, updated in the same unpublished snapshot as
/// the path indexes. Most identities have only one entry; allocate a second
/// map only for aliases.
#[derive(Clone, Default)]
pub(super) struct ContentIndex(HashMap<ContentId, Bucket>);

#[derive(Clone)]
enum Bucket {
    One(Arc<VersionedEntry>),
    Many(HashMap<PathBuf, Arc<VersionedEntry>>),
}

fn content_key(entry: &VersionedEntry) -> Option<ContentId> {
    (entry.placeholder.metadata().kind() == EntryKind::File
        && entry.placeholder.extended_info().is_none())
    .then(|| *entry.placeholder.version().content_id())
}

impl ContentIndex {
    pub(super) fn insert(&mut self, entry: Arc<VersionedEntry>) {
        let Some(key) = content_key(&entry) else {
            return;
        };
        let bucket = match self.0.remove(&key) {
            None => Bucket::One(entry),
            Some(Bucket::One(previous)) => {
                let mut entries = HashMap::new();
                entries.insert(previous.path.clone(), previous);
                entries.insert(entry.path.clone(), entry);
                Bucket::Many(entries)
            }
            Some(Bucket::Many(mut entries)) => {
                entries.insert(entry.path.clone(), entry);
                Bucket::Many(entries)
            }
        };
        self.0.insert(key, bucket);
    }

    pub(super) fn remove(&mut self, entry: &VersionedEntry) {
        let Some(key) = content_key(entry) else {
            return;
        };
        if let Some(Bucket::Many(mut entries)) = self.0.remove(&key) {
            entries.remove(&entry.path);
            if entries.len() == 1 {
                let remaining = entries.values().next().expect("one remaining alias");
                self.0.insert(key, Bucket::One(remaining.clone()));
            } else if !entries.is_empty() {
                self.0.insert(key, Bucket::Many(entries));
            }
        }
    }

    pub(super) fn resolve(
        &self,
        key: &ContentId,
    ) -> Result<Option<Arc<VersionedEntry>>, BackingError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(Bucket::One(entry)) => Ok(Some(entry.clone())),
            Some(Bucket::Many(entries)) => {
                let mut matching = entries.values();
                let candidate = matching.next().expect("nonempty content bucket");
                if matching.any(|other| {
                    other.source_path != candidate.source_path
                        || other.placeholder.metadata().file_size()
                            != candidate.placeholder.metadata().file_size()
                }) {
                    return Err(BackingError::new(
                        BackingErrorKind::InvalidData,
                        "ambiguous projected ContentID for hydration",
                    ));
                }
                Ok(Some(candidate.clone()))
            }
        }
    }
}

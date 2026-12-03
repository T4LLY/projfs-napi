use std::{
    cmp::Reverse,
    collections::{HashMap as StdHashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use crate::namespace::EntryKind;

use super::{
    index::{
        normalize_declared_path, parent_path, path_depth, resolve_path,
        update_parent_children_batch, validate_unique_paths,
    },
    parse_entry_unvalidated, source_validation, validate_generation, NativeVersionedFileDelta,
    VersionedEntry, VersionedFileSnapshot,
};

/// Child changes grouped under one parent directory while applying a delta.
type ParentBatch = (PathBuf, Vec<(PathBuf, Option<Arc<VersionedEntry>>)>);

impl VersionedFileSnapshot {
    pub(super) fn apply_delta(&self, delta: NativeVersionedFileDelta) -> Result<Self, String> {
        if delta.base_generation != self.generation.as_ref() {
            return Err(format!(
                "stale versioned file delta: expected base {}, got {}",
                self.generation, delta.base_generation,
            ));
        }
        validate_generation(&delta.generation, Some(&delta.base_generation))?;

        enum Change {
            Delete(PathBuf),
            Upsert(PathBuf, Arc<VersionedEntry>),
        }

        let mut seen = HashSet::with_capacity(delta.changes.len());
        let mut deletes = Vec::new();
        let mut upserts = Vec::new();
        let mut declared_paths = Vec::with_capacity(delta.changes.len());
        // Stop at the first structural error, but validate every preceding
        // source (including a mismatched entry) before reporting that error.
        // This preserves the original input-order error precedence while
        // sharing each source observation across the entire parsed prefix.
        let parse_result = delta.changes.into_iter().try_for_each(|change| {
            let path = normalize_declared_path(&change.path)?;
            if !seen.insert(path.clone()) {
                return Err(format!(
                    "duplicate versioned file delta path: {}",
                    path.display()
                ));
            }
            declared_paths.push(path.clone());
            match change.entry {
                None => deletes.push(Change::Delete(path)),
                Some(entry) => {
                    let parsed = Arc::new(parse_entry_unvalidated(entry)?);
                    let mismatch = (parsed.path != path).then(|| {
                        format!(
                            "versioned file delta entry path mismatch: expected {}, got {}",
                            path.display(),
                            parsed.path.display(),
                        )
                    });
                    upserts.push(Change::Upsert(path, parsed));
                    if let Some(error) = mismatch {
                        return Err(error);
                    }
                }
            }
            Ok(())
        });

        source_validation::validate_immutable_sources(upserts.iter().map(|change| {
            let Change::Upsert(_, entry) = change else {
                unreachable!()
            };
            (
                entry.path.as_path(),
                &entry.placeholder,
                entry.source_path.as_ref(),
            )
        }))
        .map_err(|error| error.to_string())?;
        parse_result?;

        validate_unique_paths(&mut declared_paths)?;

        deletes.sort_by_key(|change| match change {
            Change::Delete(path) => Reverse(path_depth(path)),
            Change::Upsert(_, _) => unreachable!(),
        });
        upserts.sort_by_key(|change| match change {
            Change::Upsert(path, _) => path_depth(path),
            Change::Delete(_) => unreachable!(),
        });

        let mut entries = self.entries.clone();
        let mut children = self.children.clone();
        let mut content_index = self.content_index.clone();

        let mut cursor = 0;
        while cursor < deletes.len() {
            let depth = match &deletes[cursor] {
                Change::Delete(path) => path_depth(path),
                Change::Upsert(_, _) => unreachable!(),
            };
            let mut end = cursor + 1;
            while end < deletes.len()
                && match &deletes[end] {
                    Change::Delete(path) => path_depth(path) == depth,
                    Change::Upsert(_, _) => unreachable!(),
                }
            {
                end += 1;
            }

            let mut parent_batches: Vec<ParentBatch> = Vec::new();
            let mut batch_indices = StdHashMap::new();
            for change in &deletes[cursor..end] {
                let Change::Delete(path) = change else {
                    unreachable!()
                };
                let Some(existing) = resolve_path(&children, path.as_os_str())? else {
                    return Err(format!(
                        "versioned file delete target is missing: {}",
                        path.display()
                    ));
                };
                let effective_path = existing.path.clone();
                if existing.placeholder.metadata().kind() == EntryKind::Directory
                    && children
                        .get(&effective_path)
                        .is_some_and(|items| !items.is_empty())
                {
                    return Err(format!(
                        "versioned projected directory delete still has children: {}",
                        effective_path.display(),
                    ));
                }

                content_index.remove(&existing);
                entries.remove(&effective_path);
                children.remove(&effective_path);
                let parent = parent_path(&effective_path);
                let batch_index = *batch_indices.entry(parent.clone()).or_insert_with(|| {
                    let index = parent_batches.len();
                    parent_batches.push((parent, Vec::new()));
                    index
                });
                parent_batches[batch_index].1.push((effective_path, None));
            }

            for (parent, changes) in parent_batches {
                update_parent_children_batch(&mut children, &parent, changes)?;
            }
            cursor = end;
        }

        let mut cursor = 0;
        while cursor < upserts.len() {
            let depth = match &upserts[cursor] {
                Change::Upsert(path, _) => path_depth(path),
                Change::Delete(_) => unreachable!(),
            };
            let mut end = cursor + 1;
            while end < upserts.len()
                && match &upserts[end] {
                    Change::Upsert(path, _) => path_depth(path) == depth,
                    Change::Delete(_) => unreachable!(),
                }
            {
                end += 1;
            }

            let mut parent_batches: Vec<ParentBatch> = Vec::new();
            let mut batch_indices = StdHashMap::new();
            for change in &upserts[cursor..end] {
                let Change::Upsert(path, entry) = change else {
                    unreachable!()
                };
                let declared_parent = parent_path(path);
                let parent = if declared_parent.as_os_str().is_empty() {
                    PathBuf::new()
                } else {
                    let parent_entry = resolve_path(&children, declared_parent.as_os_str())?
                        .ok_or_else(|| {
                            format!(
                                "versioned projected parent is missing: {}",
                                declared_parent.display(),
                            )
                        })?;
                    if parent_entry.placeholder.metadata().kind() != EntryKind::Directory
                        || parent_entry.placeholder.extended_info().is_some()
                    {
                        return Err(format!(
                            "versioned projected parent is not an ordinary directory: {}",
                            parent_entry.path.display(),
                        ));
                    }
                    parent_entry.path.clone()
                };
                let existing = resolve_path(&children, path.as_os_str())?;
                let effective_path = existing
                    .as_ref()
                    .map(|existing| existing.path.clone())
                    .unwrap_or_else(|| parent.join(&entry.name));
                if let Some(existing) = existing {
                    if existing.placeholder.metadata().kind() == EntryKind::Directory
                        && (entry.placeholder.metadata().kind() != EntryKind::Directory
                            || entry.placeholder.extended_info().is_some())
                        && children
                            .get(&effective_path)
                            .is_some_and(|items| !items.is_empty())
                    {
                        return Err(format!(
                            "versioned projected directory replacement still has children: {}",
                            effective_path.display(),
                        ));
                    }
                }
                let entry = Arc::new(VersionedEntry {
                    path: effective_path.clone(),
                    name: effective_path
                        .file_name()
                        .expect("non-root projected path")
                        .to_os_string(),
                    placeholder: entry.placeholder.clone(),
                    source_path: entry.source_path.clone(),
                });
                if let Some(previous) = entries.insert(effective_path.clone(), entry.clone()) {
                    content_index.remove(&previous);
                }
                content_index.insert(entry.clone());
                let batch_index = *batch_indices.entry(parent.clone()).or_insert_with(|| {
                    let index = parent_batches.len();
                    parent_batches.push((parent, Vec::new()));
                    index
                });
                parent_batches[batch_index]
                    .1
                    .push((effective_path, Some(entry)));
            }

            for (parent, changes) in parent_batches {
                update_parent_children_batch(&mut children, &parent, changes)?;
            }
            cursor = end;
        }

        Ok(Self {
            generation: Arc::from(delta.generation),
            entries,
            children,
            content_index,
        })
    }
}

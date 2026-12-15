//! A volume journal can omit filenames. Resolve the parent from the verified
//! baseline, then enumerate just that level and any newly reachable subtrees.
use super::*;
use flowgo_platform::windows::{JournalBatch, JournalWindow, history_number, usn_reason::*};
use imbl::ordmap::DiffItem;
use std::{
    collections::{BTreeMap, HashSet},
    os::windows::fs::MetadataExt,
};

#[derive(Default)]
pub(super) struct Parents {
    baseline: Snapshot,
    dirs: HashMap<u64, PathBuf>,
}

impl Parents {
    fn sync(&mut self, entries: &Snapshot, ticket: &Ticket) -> io::Result<()> {
        // A moved directory may sort before its previous name. Retire old
        // references before installing replacements.
        let mut additions = Vec::new();
        for change in self.baseline.diff(entries) {
            if !ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (old, new) = match change {
                DiffItem::Add(p, e) => (None, Some((p, e))),
                DiffItem::Remove(_, e) => (Some(e), None),
                DiffItem::Update { old, new } => (Some(old.1), Some(new)),
            };
            if let Some(e) = old
                && e.directory
                && let Some(id) = e.number
            {
                self.dirs.remove(&id.get());
            }
            if let Some((p, e)) = new
                && e.directory
                && let Some(id) = e.number
            {
                additions.push((id.get(), p));
            }
        }
        for (id, path) in additions {
            if self.dirs.insert(id, path.clone()).is_some() {
                *self = Self::default();
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        self.baseline = entries.clone();
        Ok(())
    }

    pub(super) fn replay(
        &mut self,
        scan: &incremental::Scan<'_>,
        previous: &Snapshot,
        start: JournalCheckpoint,
        window: JournalWindow,
        mut read: impl FnMut(i64) -> io::Result<JournalBatch>,
        recheck: impl FnOnce() -> io::Result<JournalWindow>,
    ) -> io::Result<incremental::Update> {
        self.sync(previous, scan.ticket)?;
        let root_id = history_number(&scan.root.path)
            .ok_or(io::ErrorKind::InvalidData)?
            .get();
        let mut cursor = start.next_usn;
        let mut parents = BTreeMap::new();
        let mut moving = HashSet::new();
        for page in 0..1024 {
            if !scan.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if page > 0 && cursor >= window.end {
                break;
            }
            let batch = read(cursor)?;
            if cursor == window.end && batch.next_usn == cursor && batch.records.is_empty() {
                break;
            }
            if batch.next_usn <= cursor {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut last = None;
            for rec in batch.records {
                if rec.usn < cursor
                    || rec.usn >= batch.next_usn
                    || last.replace(rec.usn).is_some_and(|n| n >= rec.usn)
                    || rec.file_ref == 0
                    || rec.parent_ref == 0
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if rec.reason & USN_REASON_RENAME_NEW_NAME != 0 {
                    moving.remove(&rec.file_ref);
                }
                let parent = if rec.parent_ref == root_id {
                    Path::new("")
                } else if let Some(path) = self.dirs.get(&rec.parent_ref) {
                    path.as_path()
                } else {
                    // Outside the visible tree, or a new directory covered by
                    // the create/move record for its nearest existing ancestor.
                    continue;
                };
                if rec.reason & USN_REASON_RENAME_OLD_NAME != 0 {
                    moving.insert(rec.file_ref);
                }
                parents.insert(parent, rec.parent_ref);
            }
            cursor = batch.next_usn;
        }
        if cursor < window.end || !moving.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut next = previous.clone();
        for (parent, id) in parents {
            if !scan.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if !parent.as_os_str().is_empty()
                && !next
                    .get(parent)
                    .is_some_and(|e| e.directory && e.number.is_some_and(|n| n.get() == id))
            {
                continue;
            }
            refresh_parent(scan, &mut next, parent, id)?;
        }
        let end = recheck()?;
        if !end.contains(start.journal_id, start.next_usn)
            || !end.contains(start.journal_id, cursor)
            || !current(scan.root)
            || !scan.ticket.current()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(incremental::Update {
            entries: next,
            checkpoint: Some(JournalCheckpoint {
                next_usn: cursor,
                ..start
            }),
            gap: false,
        })
    }
}

fn same_dir(old: Option<&crate::Entry>, new: &crate::Entry) -> bool {
    new.directory
        && new.number.is_some()
        && old.is_some_and(|e| e.directory && e.number == new.number)
}

fn refresh_parent(
    scan: &incremental::Scan<'_>,
    next: &mut Snapshot,
    parent: &Path,
    id: u64,
) -> io::Result<()> {
    let base = scan.root.path.join(parent);
    directory_identity(&base)?;
    if scan.excluded(&base) || history_number(&base).is_none_or(|n| n.get() != id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let fresh = crate::walk_matching(
        &base,
        scan.scope.history || scan.root.path.parent().is_some(),
        |p| scan.excluded(p),
        &mut |_| scan.ticket.current(),
        |_| true,
        |rel, e| !same_dir(next.get(&parent.join(rel)), e),
        true,
    )?;
    if history_number(&base).is_none_or(|n| n.get() != id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let old = next.clone();
    use std::ops::Bound::{Excluded, Unbounded};
    for (path, _) in old
        .range::<_, Path>((Excluded(parent), Unbounded))
        .take_while(|(p, _)| p.starts_with(parent))
    {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let rel = path.strip_prefix(parent).map_err(io::Error::other)?;
        let first = Path::new(
            rel.components()
                .next()
                .ok_or(io::ErrorKind::InvalidData)?
                .as_os_str(),
        );
        if first == rel {
            if !fresh.contains_key(rel) {
                next.remove(path);
            }
        } else if !fresh
            .get(first)
            .is_some_and(|new| same_dir(old.get(&parent.join(first)), new))
        {
            next.remove(path);
        }
    }
    for (rel, e) in fresh {
        let p = parent.join(rel);
        if next.get(&p) != Some(&e) {
            next.insert(p, e);
        }
    }
    if let Some(mut e) = next.get(parent).cloned() {
        let meta = fs::symlink_metadata(base)?;
        e.modified = meta.modified().ok();
        e.created = meta.created().ok();
        e.attributes = meta.file_attributes();
        if next.get(parent) != Some(&e) {
            next.insert(parent.to_owned(), e);
        }
    }
    Ok(())
}

pub(super) fn cold_pair(rows: &[Coverage], private: &Path) -> bool {
    rows.iter().all(|row| {
        row.phase == Phase::Waiting
            && row.updated == 0
            && row.root.path.parent().is_none()
            && !covered(&row.root.path, private)
            && current(&row.root)
    })
}

/// Only cold starts overlap. Bound transient MFT buffers to two drives, and
/// keep the controller as the only publisher and owner of the checkpoint file.
pub(super) fn start_pair(
    scope: &IndexSettings,
    first: usize,
    private: &Path,
    ticket: &Ticket,
    maps: &mut [std::cell::RefCell<Parents>],
    mut progress: impl FnMut(usize, Phase, usize),
) -> VecDeque<io::Result<incremental::Update>> {
    thread::scope(|workers| {
        let (tx, rx) = mpsc::channel();
        let mut jobs = Vec::new();
        for (offset, map) in maps.iter_mut().enumerate() {
            let i = first + offset;
            let send = tx.clone();
            progress(i, Phase::Building, 0);
            let job = thread::Builder::new()
                .name(format!("flowgo-volume-{i}"))
                .spawn_scoped(workers, move || {
                    let scan = incremental::Scan {
                        root: &scope.roots[i],
                        scope,
                        private,
                        ticket,
                        volume: Some(map),
                    };
                    let mut last = (Phase::Building, 0);
                    scan.refresh(&Snapshot::new(), None, true, |phase, n| {
                        if last.0 != phase || n >= last.1 + 8192 {
                            last = (phase, n);
                            let _ = send.send((i, phase, n));
                        }
                    })
                });
            jobs.push(job);
        }
        drop(tx);
        for (i, phase, n) in rx {
            progress(i, phase, n);
        }
        jobs.into_iter()
            .map(|job| {
                job?.join()
                    .map_err(|_| io::Error::other("volume worker stopped"))?
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_platform::windows::JournalRecord;
    use std::cell::RefCell;
    #[test]
    fn paired_workers_preserve_root_order_and_cancellation() -> io::Result<()> {
        let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let private = base.join("private");
        let mut config = IndexSettings {
            enabled: true,
            ..Default::default()
        };
        for name in ["first", "second"] {
            let path = base.join(name);
            fs::create_dir_all(&path)?;
            fs::write(path.join(name), "test")?;
            config
                .roots
                .push(authorize(&path, name, &config, &private)?);
        }
        let generation = Generation::default();
        let ticket = generation.begin();
        let mut maps = [RefCell::default(), RefCell::default()];
        let batch = start_pair(&config, 0, &private, &ticket, &mut maps, |_, _, _| {});
        assert_eq!(batch.len(), 2);
        for (result, name) in batch.into_iter().zip(["first", "second"]) {
            assert!(result?.entries.contains_key(Path::new(name)));
        }
        generation.cancel();
        let batch = start_pair(&config, 0, &private, &ticket, &mut maps, |_, _, _| {});
        assert!(
            batch
                .into_iter()
                .all(|r| r.is_err_and(|e| e.kind() == io::ErrorKind::Interrupted))
        );
        fs::remove_dir_all(base)
    }

    #[test]
    fn unnamed_volume_batches_update_only_visible_parents_and_keep_old_readers() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let private = dir.join("private");
        let omitted = dir.join("omit");
        let old = dir.join("z");
        let new = dir.join("a");
        fs::create_dir_all(old.join("nested"))?;
        fs::create_dir_all(&private)?;
        fs::create_dir_all(&omitted)?;
        fs::write(old.join("nested/x"), "abc")?;
        let mut scope = IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        };
        let root = authorize(&dir, "sample", &scope, &private)?;
        scope.roots.push(root.clone());
        scope.excluded.push(omitted.clone());
        let ticket = Generation::default().begin();
        let parents = RefCell::new(Parents::default());
        let scan = incremental::Scan {
            root: &root,
            scope: &scope,
            private: &private,
            ticket: &ticket,
            volume: Some(&parents),
        };
        let full = || walk(&dir, true, |p| scan.excluded(p), |_| true);
        let before = full()?;
        let rid = history_number(&dir).unwrap().get();
        let did = history_number(&old).unwrap().get();
        let replay = |snapshot: &Snapshot, records: Vec<(u64, u64, u32)>| {
            let cp = JournalCheckpoint {
                journal_id: 42,
                next_usn: 10,
            };
            let window = JournalWindow {
                id: 42,
                first: 0,
                end: 10 + records.len() as i64,
            };
            parents.borrow_mut().replay(
                &scan,
                snapshot,
                cp,
                window,
                |_| {
                    Ok(JournalBatch {
                        next_usn: window.end,
                        records: records
                            .iter()
                            .enumerate()
                            .map(|(i, &(parent_ref, file_ref, reason))| JournalRecord {
                                usn: 10 + i as i64,
                                parent_ref,
                                file_ref,
                                reason,
                                attributes: 0,
                                file_name: String::new(),
                            })
                            .collect(),
                    })
                },
                || Ok(window),
            )
        };
        fs::rename(&old, &new)?;
        fs::write(private.join("secret"), "x")?;
        fs::write(omitted.join("ignored"), "x")?;
        assert!(replay(&before, vec![(rid, did, USN_REASON_RENAME_OLD_NAME)]).is_err());
        let moved = replay(
            &before,
            vec![
                (rid, did, USN_REASON_RENAME_OLD_NAME),
                (rid, did, USN_REASON_RENAME_NEW_NAME),
            ],
        )?;
        assert_eq!(moved.entries, full()?);
        assert!(before.contains_key(Path::new("z/nested/x")));
        let file = new.join("created");
        fs::write(&file, "abc")?;
        let fid = history_number(&file).unwrap().get();
        let created = replay(&moved.entries, vec![(did, fid, USN_REASON_FILE_CREATE)])?;
        assert_eq!(created.entries, full()?);
        fs::remove_file(&file)?;
        let deleted = replay(&created.entries, vec![(did, fid, USN_REASON_FILE_DELETE)])?;
        assert_eq!(deleted.entries, full()?);
        let invisible = replay(
            &deleted.entries,
            vec![(
                history_number(&private).unwrap().get(),
                fid,
                USN_REASON_FILE_CREATE,
            )],
        )?;
        assert!(invisible.entries.ptr_eq(&deleted.entries));
        fs::remove_dir_all(dir)
    }

    #[test]
    #[ignore = "requires a live readable NTFS change journal"]
    fn probe_unprivileged_volume_replay() -> io::Result<()> {
        let dir = std::env::current_dir()?.join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir_all(dir.join("child"))?;
        let private = dir.join("private");
        let mut scope = IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        };
        let root = authorize(&dir, "probe", &scope, &private)?;
        scope.roots.push(root.clone());
        let ticket = Generation::default().begin();
        let parents = RefCell::new(Parents::default());
        let scan = incremental::Scan {
            root: &root,
            scope: &scope,
            private: &private,
            ticket: &ticket,
            volume: Some(&parents),
        };
        let mut state = scan.refresh(&Snapshot::new(), None, false, |_, _| {})?;
        let replay = |before: incremental::Update| -> io::Result<incremental::Update> {
            let cp = before.checkpoint.ok_or(io::ErrorKind::Unsupported)?;
            let mut walked = false;
            let next = scan.refresh(&before.entries, Some(cp), false, |phase, _| {
                walked |= phase == Phase::Building
            })?;
            assert!(!walked && !next.gap && next.checkpoint.is_some());
            assert_eq!(
                next.entries,
                walk(&dir, true, |p| scan.excluded(p), |_| true)?
            );
            Ok(next)
        };
        fs::write(dir.join("x"), "abc")?;
        state = replay(state)?;
        fs::rename(dir.join("x"), dir.join("child/y"))?;
        state = replay(state)?;
        fs::remove_file(dir.join("child/y"))?;
        replay(state)?;
        fs::remove_dir_all(dir)
    }
}

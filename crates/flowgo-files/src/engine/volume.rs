//! A volume journal can omit filenames. Resolve the parent from the verified
//! baseline, then enumerate just that level and any newly reachable subtrees.
use super::*;
use flowgo_platform::windows::{JournalBatch, JournalWindow, history_number, usn_reason::*};
use std::ops::ControlFlow;
use std::{
    collections::{BTreeMap, HashSet},
    os::windows::fs::MetadataExt,
};

/// In `Parents::dirs`, the parent of a directory directly below the root.
const ROOT: u64 = 0;
/// The parent has no number of its own (rare); the path is in `orphans`.
const ORPHAN: u64 = u64::MAX;

#[derive(Default)]
pub(super) struct Parents {
    baseline: Snapshot,
    /// Directory number to its parent's number. Paths are rebuilt from the
    /// baseline on demand, so this costs 16 bytes per directory, not a path.
    dirs: HashMap<u64, u64>,
    orphans: HashMap<u64, PathBuf>,
}

impl Parents {
    fn sync(&mut self, entries: &Snapshot, ticket: &Ticket) -> io::Result<()> {
        if entries.is_disk() {
            self.dirs.clear();
            self.orphans.clear();
            self.baseline = entries.clone();
            return Ok(());
        }
        if self.baseline.is_empty() {
            // No moves to reconcile yet. Build directly into the final table,
            // avoiding a second vector of every directory on the volume.
            let mut initial = Self::default();
            let result = entries.directory_links(|path, id, parent| {
                if !ticket.current() {
                    return ControlFlow::Break(io::ErrorKind::Interrupted);
                }
                let link = match parent {
                    Some(p) if p != ORPHAN => p,
                    None if path.parent() == Some(Path::new("")) => ROOT,
                    _ => {
                        initial.orphans.insert(id, path.to_owned());
                        ORPHAN
                    }
                };
                if initial.dirs.insert(id, link).is_some() {
                    return ControlFlow::Break(io::ErrorKind::InvalidData);
                }
                ControlFlow::Continue(())
            });
            if let ControlFlow::Break(error) = result {
                return Err(error.into());
            }
            initial.baseline = entries.clone();
            *self = initial;
            return Ok(());
        }
        // A moved directory may sort before its previous name. Retire old
        // references before installing replacements.
        let mut additions = Vec::new();
        let dirs = &mut self.dirs;
        let orphans = &mut self.orphans;
        let walked = self.baseline.diff(entries, |path, old, new| {
            if !ticket.current() {
                return ControlFlow::Break(());
            }
            if let Some(e) = old
                && e.directory
                && let Some(id) = e.number
                && dirs.remove(&id.get()) == Some(ORPHAN)
            {
                orphans.remove(&id.get());
            }
            if let Some(e) = new
                && e.directory
                && let Some(id) = e.number
            {
                let parent = path.parent().unwrap_or(Path::new(""));
                let link = if parent.as_os_str().is_empty() {
                    (ROOT, None)
                } else {
                    match entries
                        .get(parent)
                        .filter(|p| p.directory)
                        .and_then(|p| p.number)
                        .filter(|n| n.get() != ORPHAN)
                    {
                        Some(n) => (n.get(), None),
                        None => (ORPHAN, Some(path.to_owned())),
                    }
                };
                additions.push((id.get(), link));
            }
            ControlFlow::Continue(())
        });
        if walked.is_break() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.dirs.reserve(additions.len());
        for (id, (parent, path)) in additions {
            if self.dirs.insert(id, parent).is_some() {
                *self = Self::default();
                return Err(io::ErrorKind::InvalidData.into());
            }
            if let Some(path) = path {
                self.orphans.insert(id, path);
            }
        }
        self.baseline = entries.clone();
        Ok(())
    }

    /// The baseline path of directory `id`, if it is in the visible tree.
    fn resolve(&self, id: u64) -> Option<PathBuf> {
        if self.baseline.is_disk() {
            return self.baseline.path_by_dir_number(id).ok().flatten();
        }
        let mut chain = vec![id];
        let start = loop {
            let last = *chain.last()?;
            match *self.dirs.get(&last)? {
                ROOT => break PathBuf::new(),
                ORPHAN => {
                    chain.pop();
                    break self.orphans.get(&last)?.clone();
                }
                p => {
                    if chain.len() > 4096 {
                        return None;
                    }
                    chain.push(p);
                }
            }
        };
        chain.reverse();
        self.baseline.path_by_numbers(&start, &chain)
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
        let mut resolved: HashMap<u64, Option<PathBuf>> = HashMap::new();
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
                    PathBuf::new()
                } else if let Some(path) = resolved
                    .entry(rec.parent_ref)
                    .or_insert_with(|| self.resolve(rec.parent_ref))
                {
                    path.clone()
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
                    .get(&parent)
                    .is_some_and(|e| e.directory && e.number.is_some_and(|n| n.get() == id))
            {
                continue;
            }
            refresh_parent(scan, &mut next, &parent, id)?;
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

fn same_dir(old: Option<crate::Entry>, new: &crate::Entry) -> bool {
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
        None,
    )?;
    if history_number(&base).is_none_or(|n| n.get() != id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let old = next.clone();
    // Per direct child: drop a vanished entry, and drop everything below a
    // directory that was removed or replaced by a different object.
    for name in old.child_names(parent) {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let rel = Path::new(&name);
        let path = parent.join(rel);
        if !fresh.contains_key(rel) {
            next.remove(&path);
        }
        if !fresh
            .get(rel)
            .is_some_and(|new| same_dir(old.get(&path), &new))
        {
            next.remove_subtree(&path);
        }
    }
    for (rel, e) in &fresh {
        let p = parent.join(rel);
        if next.get(&p) != Some(e) {
            next.insert(p, e);
        }
    }
    if let Some(mut e) = next.get(parent) {
        let meta = fs::symlink_metadata(base)?;
        e.modified = meta.modified().ok();
        e.created = meta.created().ok();
        e.attributes = meta.file_attributes();
        if next.get(parent) != Some(e) {
            next.insert(parent, e);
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
    seg_dir: Option<&Path>,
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
                        seg_dir,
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
    fn directory_links_resolve_through_the_baseline() {
        let dir = |n: u64| crate::Entry {
            number: std::num::NonZeroU64::new(n),
            directory: true,
            size: 0,
            modified: None,
            created: None,
            attributes: 0x10,
        };
        let mut s = Snapshot::new();
        s.insert(r"a", dir(1));
        s.insert(r"a\b", dir(2));
        s.insert(r"a\b\c", dir(3));
        s.insert(r"a\b2", dir(4));
        // `x` has no entry of its own, so `y` keeps its full path.
        s.insert(r"x\y", dir(5));
        s.insert(r"x\y\z", dir(6));
        let mut parents = Parents::default();
        let ticket = flowgo_core::Generation::default().begin();
        parents.sync(&s, &ticket).unwrap();
        let path = |id| parents.resolve(id);
        assert_eq!(path(3), Some(PathBuf::from(r"a\b\c")));
        assert_eq!(path(4), Some(PathBuf::from(r"a\b2")));
        assert_eq!(path(1), Some(PathBuf::from("a")));
        assert_eq!(path(5), Some(PathBuf::from(r"x\y")));
        assert_eq!(path(6), Some(PathBuf::from(r"x\y\z")));
        assert_eq!(path(99), None);
        // A rename is a removal plus an addition; descendants follow it.
        let mut next = s.clone();
        next.remove(Path::new("a"));
        next.remove_subtree(Path::new("a"));
        next.insert(r"m", dir(1));
        next.insert(r"m\b", dir(2));
        next.insert(r"m\b\c", dir(3));
        parents.sync(&next, &ticket).unwrap();
        assert_eq!(parents.resolve(3), Some(PathBuf::from(r"m\b\c")));
        assert_eq!(parents.resolve(4), None);
    }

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
        let batch = start_pair(&config, 0, &private, None, &ticket, &mut maps, |_, _, _| {});
        assert_eq!(batch.len(), 2);
        for (result, name) in batch.into_iter().zip(["first", "second"]) {
            assert!(result?.entries.contains_key(Path::new(name)));
        }
        generation.cancel();
        let batch = start_pair(&config, 0, &private, None, &ticket, &mut maps, |_, _, _| {});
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
            seg_dir: None,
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
            seg_dir: None,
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

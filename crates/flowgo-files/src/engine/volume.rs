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
const DISK_DIR_CACHE_CAP: usize = 4096;
const EXTRA_RENAME_PAGES: usize = 4;

#[derive(Default)]
pub(super) struct Parents {
    baseline: Snapshot,
    /// Directory number to its parent's number. Paths are rebuilt from the
    /// baseline on demand, so this costs 16 bytes per directory, not a path.
    dirs: HashMap<u64, u64>,
    orphans: HashMap<u64, PathBuf>,
    /// Persistent cache of resolved disk directory IDs across polls for the same segment.
    disk_dir_cache: HashMap<u64, Option<PathBuf>>,
}

impl Parents {
    fn sync(&mut self, entries: &Snapshot, ticket: &Ticket) -> io::Result<()> {
        if entries.is_disk() {
            self.dirs.clear();
            self.orphans.clear();
            if !self.baseline.same_disk_segment(entries) {
                self.disk_dir_cache.clear();
            }
            self.baseline = entries.clone();
            return Ok(());
        }
        self.disk_dir_cache.clear();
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

    fn resolve_cached(&mut self, id: u64) -> Option<PathBuf> {
        if self.baseline.is_disk() {
            if let Some(override_path) = self.baseline.delta_dir_number(id) {
                return override_path;
            }
            if !self.disk_dir_cache.contains_key(&id) {
                let seg_path = self.baseline.segment_dir_number(id).ok().flatten();
                if self.disk_dir_cache.len() >= DISK_DIR_CACHE_CAP {
                    self.disk_dir_cache.clear();
                }
                self.disk_dir_cache.insert(id, seg_path);
            }
            let path = self.disk_dir_cache.get(&id).and_then(|p| p.as_ref())?;
            if self.baseline.is_disk_delta_overridden(path) {
                return None;
            }
            return Some(path.clone());
        }
        self.resolve(id)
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
        let mut all_named = true;
        let mut named_events = Vec::new();
        let mut extra_pages = 0usize;
        for page in 0..4096 {
            if !scan.ticket.current() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if page > 0 && cursor >= window.end {
                if moving.is_empty() || extra_pages >= EXTRA_RENAME_PAGES {
                    break;
                }
                extra_pages += 1;
            }
            let batch = read(cursor)?;
            if extra_pages > 0 && (batch.records.is_empty() || batch.next_usn <= cursor) {
                break;
            }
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
                } else if let Some(path) = self.resolve_cached(rec.parent_ref) {
                    path
                } else {
                    // Outside the visible tree, or a new directory covered by
                    // the create/move record for its nearest existing ancestor.
                    continue;
                };
                if rec.reason & USN_REASON_RENAME_OLD_NAME != 0 {
                    moving.insert(rec.file_ref);
                }
                if all_named && !rec.file_name.is_empty() {
                    named_events.push((parent, rec));
                } else {
                    all_named = false;
                    parents.insert(parent, rec.parent_ref);
                }
            }
            cursor = batch.next_usn;
        }
        if cursor < window.end || !moving.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut next = previous.clone();
        if all_named {
            apply_named_events(scan, &mut next, named_events)?;
        } else {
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
        }
        let end = recheck()?;
        if !end.contains(start.journal_id, cursor)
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
            base_checkpoint: None,
            gap: false,
        })
    }
}

fn same_dir(old: Option<crate::Entry>, new: &crate::Entry) -> bool {
    new.directory
        && new.number.is_some()
        && old.is_some_and(|e| e.directory && e.number == new.number)
}

fn apply_named_events(
    scan: &incremental::Scan<'_>,
    next: &mut Snapshot,
    events: Vec<(PathBuf, flowgo_platform::windows::JournalRecord)>,
) -> io::Result<()> {
    use std::ffi::OsStr;
    const DIR_ATTR: u32 = 0x10;
    const REPARSE_ATTR: u32 = 0x400;

    const RELEVANT_NAMED_REASONS: u32 = USN_REASON_FILE_CREATE
        | USN_REASON_FILE_DELETE
        | USN_REASON_RENAME_OLD_NAME
        | USN_REASON_RENAME_NEW_NAME
        | USN_REASON_CLOSE
        | USN_REASON_BASIC_INFO_CHANGE;
    const STRUCTURE_REASONS: u32 = USN_REASON_FILE_CREATE
        | USN_REASON_FILE_DELETE
        | USN_REASON_RENAME_OLD_NAME
        | USN_REASON_RENAME_NEW_NAME;

    if events.is_empty() {
        return Ok(());
    }
    let mut populate_dirs = BTreeMap::<PathBuf, u64>::new();
    let mut dir_meta = BTreeMap::<PathBuf, u64>::new();
    let mut pending_files = std::collections::BTreeSet::<PathBuf>::new();

    for (parent, rec) in events {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if rec.reason & RELEVANT_NAMED_REASONS == 0 {
            continue;
        }
        if parent.as_os_str().is_empty() && crate::system_folder(OsStr::new(&rec.file_name)) {
            continue;
        }
        let rel = parent.join(&rec.file_name);
        let full = scan.root.path.join(&rel);
        if scan.excluded(&full) || (rec.attributes & REPARSE_ATTR) != 0 {
            continue;
        }
        let is_dir = (rec.attributes & DIR_ATTR) != 0;
        let removed = (rec.reason & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME)) != 0;
        if (rec.reason & STRUCTURE_REASONS) != 0
            && !parent.as_os_str().is_empty()
            && next.contains_key(&parent)
        {
            dir_meta.entry(parent.clone()).or_insert(rec.parent_ref);
        }
        if removed {
            if is_dir {
                populate_dirs.retain(|p, _| !p.starts_with(&rel));
                dir_meta.retain(|p, _| !p.starts_with(&rel));
                pending_files.retain(|p| !p.starts_with(&rel));
                next.remove(&rel);
                next.remove_subtree(&rel);
            } else {
                pending_files.remove(&rel);
                next.remove(&rel);
            }
            continue;
        }
        if is_dir {
            if (rec.reason & (USN_REASON_FILE_CREATE | USN_REASON_RENAME_NEW_NAME)) != 0 {
                populate_dirs.insert(rel.clone(), rec.file_ref);
            }
            dir_meta.insert(rel, rec.file_ref);
        } else {
            pending_files.insert(rel);
        }
    }

    for (rel, id) in populate_dirs {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let full = scan.root.path.join(&rel);
        if scan.excluded(&full) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&full) else {
            next.remove(&rel);
            next.remove_subtree(&rel);
            continue;
        };
        if !meta.is_dir() || (meta.file_attributes() & REPARSE_ATTR) != 0 {
            continue;
        }
        let dir_entry = crate::Entry {
            number: Some(std::num::NonZeroU64::new(id).ok_or(io::ErrorKind::InvalidData)?),
            directory: true,
            size: 0,
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            attributes: meta.file_attributes(),
        };
        next.upsert(&rel, dir_entry);
        let Ok(subtree) = crate::walk_matching(
            &full,
            scan.scope.history || scan.root.path.parent().is_some(),
            |p| scan.excluded(p),
            &mut |_| scan.ticket.current(),
            |_| true,
            |_, _| true,
            true,
            None,
        ) else {
            continue;
        };
        next.remove_subtree(&rel);
        for (sub_rel, e) in &subtree {
            next.insert(rel.join(sub_rel), e);
        }
    }

    for (rel, id) in dir_meta {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let full = scan.root.path.join(&rel);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            next.remove(&rel);
            next.remove_subtree(&rel);
            continue;
        };
        if !meta.is_dir() || (meta.file_attributes() & REPARSE_ATTR) != 0 {
            continue;
        }
        let entry = crate::Entry {
            number: std::num::NonZeroU64::new(id),
            directory: true,
            size: 0,
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            attributes: meta.file_attributes(),
        };
        next.upsert(&rel, entry);
    }

    for rel in pending_files {
        if !scan.ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let full = scan.root.path.join(&rel);
        match fs::symlink_metadata(&full) {
            Ok(meta) => {
                if meta.is_dir() || (meta.file_attributes() & REPARSE_ATTR) != 0 {
                    continue;
                }
                let entry = crate::Entry {
                    number: if scan.scope.history || scan.root.path.parent().is_some() {
                        flowgo_platform::windows::history_number(&full)
                    } else {
                        None
                    },
                    directory: false,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                    created: meta.created().ok(),
                    attributes: meta.file_attributes(),
                };
                next.upsert(&rel, entry);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) || e.raw_os_error() == Some(303) =>
            {
                next.remove(&rel);
            }
            Err(e) if crate::skippable(&e) => (),
            Err(e) => return Err(e),
        }
    }

    Ok(())
}

fn refresh_parent(
    scan: &incremental::Scan<'_>,
    next: &mut Snapshot,
    parent: &Path,
    id: u64,
) -> io::Result<()> {
    let base = scan.root.path.join(parent);
    if scan.excluded(&base) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Err(e) = directory_identity(&base) {
        if !parent.as_os_str().is_empty() && crate::skippable(&e) {
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                if next.contains_key(parent) {
                    next.remove(parent);
                }
                next.remove_subtree(parent);
            }
            return Ok(());
        }
        return Err(e);
    }
    if history_number(&base).is_none_or(|n| n.get() != id) {
        if !parent.as_os_str().is_empty() {
            if next.contains_key(parent) {
                next.remove(parent);
            }
            next.remove_subtree(parent);
            return Ok(());
        }
        return Err(io::ErrorKind::InvalidData.into());
    }
    let fresh = match crate::walk_matching(
        &base,
        scan.scope.history || scan.root.path.parent().is_some(),
        |p| scan.excluded(p),
        &mut |_| scan.ticket.current(),
        |_| true,
        |rel, e| !same_dir(next.get(&parent.join(rel)), e),
        true,
        None,
    ) {
        Ok(fresh) => fresh,
        Err(e) if !parent.as_os_str().is_empty() && crate::skippable(&e) => {
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) {
                if next.contains_key(parent) {
                    next.remove(parent);
                }
                next.remove_subtree(parent);
            }
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if history_number(&base).is_none_or(|n| n.get() != id) {
        if !parent.as_os_str().is_empty() {
            if next.contains_key(parent) {
                next.remove(parent);
            }
            next.remove_subtree(parent);
            return Ok(());
        }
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
    fn named_usn_events_and_vanished_parent_cleanup_preserve_continuity() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let private = dir.join("private");
        let sub = dir.join("sub");
        fs::create_dir_all(&private)?;
        fs::create_dir_all(&sub)?;
        let f1 = sub.join("a.txt");
        fs::write(&f1, "hello")?;
        let mut scope = IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        };
        let root = authorize(&dir, "sample", &scope, &private)?;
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
        let full = || walk(&dir, true, |p| scan.excluded(p), |_| true);
        let before = full()?;
        let rid = history_number(&dir).unwrap().get();
        let sid = history_number(&sub).unwrap().get();
        let f1_id = history_number(&f1).unwrap().get();
        let f2 = sub.join("b.txt");
        fs::write(&f2, "world")?;
        let f2_id = history_number(&f2).unwrap().get();
        fs::remove_file(&f1)?;

        let cp = JournalCheckpoint {
            journal_id: 7,
            next_usn: 100,
        };
        let window = JournalWindow {
            id: 7,
            first: 0,
            end: 102,
        };
        let updated = parents.borrow_mut().replay(
            &scan,
            &before,
            cp,
            window,
            |_| {
                Ok(JournalBatch {
                    next_usn: 102,
                    records: vec![
                        JournalRecord {
                            usn: 100,
                            parent_ref: sid,
                            file_ref: f2_id,
                            reason: USN_REASON_FILE_CREATE,
                            attributes: 0x20,
                            file_name: "b.txt".into(),
                        },
                        JournalRecord {
                            usn: 101,
                            parent_ref: sid,
                            file_ref: f1_id,
                            reason: USN_REASON_FILE_DELETE,
                            attributes: 0x20,
                            file_name: "a.txt".into(),
                        },
                    ],
                })
            },
            || Ok(window),
        )?;
        assert_eq!(updated.entries, full()?);

        // Unprivileged fallback cleanly removes a vanished non-root directory.
        fs::remove_dir_all(&sub)?;
        let vanished = parents.borrow_mut().replay(
            &scan,
            &updated.entries,
            JournalCheckpoint {
                journal_id: 7,
                next_usn: 102,
            },
            JournalWindow {
                id: 7,
                first: 0,
                end: 103,
            },
            |_| {
                Ok(JournalBatch {
                    next_usn: 103,
                    records: vec![JournalRecord {
                        usn: 102,
                        parent_ref: sid,
                        file_ref: f2_id,
                        reason: USN_REASON_FILE_DELETE,
                        attributes: 0,
                        file_name: String::new(),
                    }],
                })
            },
            || {
                Ok(JournalWindow {
                    id: 7,
                    first: 0,
                    end: 103,
                })
            },
        )?;
        assert_eq!(vanished.entries, full()?);
        let _ = rid;
        fs::remove_dir_all(dir)
    }

    #[test]
    fn split_rename_across_window_and_noisy_data_overwrite_handled_cleanly() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let private = dir.join("private");
        let sub = dir.join("sub");
        let old_dir = sub.join("old");
        let new_dir = sub.join("new");
        fs::create_dir_all(&private)?;
        fs::create_dir_all(&old_dir)?;
        let f = old_dir.join("doc.txt");
        fs::write(&f, "hello")?;

        let mut scope = IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        };
        let root = authorize(&dir, "sample", &scope, &private)?;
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
        let full = || walk(&dir, true, |p| scan.excluded(p), |_| true);
        let before = full()?;
        let rid = history_number(&dir).unwrap().get();
        let sid = history_number(&sub).unwrap().get();
        let odid = history_number(&old_dir).unwrap().get();
        let fid = history_number(&f).unwrap().get();
        let _ = rid;

        // 1. Unclosed DATA_OVERWRITE without CLOSE is ignored as noise on a disk-backed snapshot,
        // or even in memory: modify file size without CLOSE and verify snapshot keeps prior size.
        fs::write(&f, "hello world changed")?;
        let cp1 = JournalCheckpoint {
            journal_id: 9,
            next_usn: 100,
        };
        let w1 = JournalWindow {
            id: 9,
            first: 0,
            end: 101,
        };
        let ignored = parents.borrow_mut().replay(
            &scan,
            &before,
            cp1,
            w1,
            |_| {
                Ok(JournalBatch {
                    next_usn: 101,
                    records: vec![JournalRecord {
                        usn: 100,
                        parent_ref: odid,
                        file_ref: fid,
                        reason: USN_REASON_DATA_OVERWRITE,
                        attributes: 0x20,
                        file_name: "doc.txt".into(),
                    }],
                })
            },
            || Ok(w1),
        )?;
        assert_eq!(ignored.entries, before);

        // 2. Rename whose OLD_NAME ends at window.end and NEW_NAME arrives in the next batch
        // advances one extra page instead of discarding the snapshot.
        fs::rename(&old_dir, &new_dir)?;
        let cp2 = JournalCheckpoint {
            journal_id: 9,
            next_usn: 200,
        };
        let w2 = JournalWindow {
            id: 9,
            first: 0,
            end: 201,
        };
        let w2_after = JournalWindow {
            id: 9,
            first: 0,
            end: 202,
        };
        let split = parents.borrow_mut().replay(
            &scan,
            &before,
            cp2,
            w2,
            |cursor| match cursor {
                200 => Ok(JournalBatch {
                    next_usn: 201,
                    records: vec![JournalRecord {
                        usn: 200,
                        parent_ref: sid,
                        file_ref: odid,
                        reason: USN_REASON_RENAME_OLD_NAME,
                        attributes: 0x10,
                        file_name: "old".into(),
                    }],
                }),
                201 => Ok(JournalBatch {
                    next_usn: 202,
                    records: vec![JournalRecord {
                        usn: 201,
                        parent_ref: sid,
                        file_ref: odid,
                        reason: USN_REASON_RENAME_NEW_NAME,
                        attributes: 0x10,
                        file_name: "new".into(),
                    }],
                }),
                _ => Ok(JournalBatch {
                    next_usn: cursor,
                    records: vec![],
                }),
            },
            || Ok(w2_after),
        )?;
        assert_eq!(split.checkpoint.unwrap().next_usn, 202);
        assert!(split.entries.contains_key(Path::new("sub/new/doc.txt")));
        assert!(!split.entries.contains_key(Path::new("sub/old/doc.txt")));

        fs::remove_dir_all(dir)
    }

    #[test]
    fn replay_accepts_trimmed_start_when_cursor_stays_in_window() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let private = dir.join("private");
        fs::create_dir_all(&private)?;
        let mut scope = IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        };
        let root = authorize(&dir, "sample", &scope, &private)?;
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
        let before = walk(&dir, true, |p| scan.excluded(p), |_| true)?;
        let rid = history_number(&dir).unwrap().get();
        let created_file = dir.join("new.txt");
        fs::write(&created_file, "ok")?;
        let fid = history_number(&created_file).unwrap().get();
        let start = JournalCheckpoint {
            journal_id: 9,
            next_usn: 100,
        };
        let window = JournalWindow {
            id: 9,
            first: 50,
            end: 101,
        };
        let make_batch = |_: i64| {
            Ok(JournalBatch {
                next_usn: 101,
                records: vec![JournalRecord {
                    usn: 100,
                    parent_ref: rid,
                    file_ref: fid,
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    file_name: "new.txt".into(),
                }],
            })
        };
        let updated = parents.borrow_mut().replay(
            &scan,
            &before,
            start,
            window,
            make_batch,
            || {
                Ok(JournalWindow {
                    id: 9,
                    first: 101,
                    end: 120,
                })
            },
        )?;
        assert_eq!(
            updated.checkpoint,
            Some(JournalCheckpoint {
                journal_id: 9,
                next_usn: 101,
            })
        );
        assert!(updated.entries.contains_key(Path::new("new.txt")));
        for bad_end in [
            JournalWindow {
                id: 9,
                first: 102,
                end: 120,
            },
            JournalWindow {
                id: 10,
                first: 50,
                end: 120,
            },
        ] {
            let err = parents
                .borrow_mut()
                .replay(&scan, &before, start, window, make_batch, || Ok(bad_end))
                .err()
                .unwrap();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        }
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

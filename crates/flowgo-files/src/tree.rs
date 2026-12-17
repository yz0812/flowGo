//! Path-ordered snapshot of an index root stored as a copy-on-write
//! directory tree. Each name is stored once in its parent directory; full
//! relative paths are rebuilt only when a caller needs one.
//!
//! The observable behaviour matches the previous `OrdMap<PathBuf, Entry>`:
//! keys iterate in `Path` order (depth first, children by encoded name bytes),
//! rebuilt keys are joined with the platform separator, an intermediate
//! directory need not have an entry of its own, and removing a key keeps
//! its descendants. Clones share every untouched directory.
//!
//! Bulk snapshots share bounded pages of names and property columns.
//! A change expands only the affected directory. Entries are returned by value.
mod columns;
mod disk;
mod ordered;
mod suggestions;
pub use suggestions::ExclusionSuggestion;
use crate::Entry;
use columns::{Columns, Packer};
pub(crate) use disk::DiskSnapshot;
pub(crate) use ordered::{walk_directories, walk_directories_to_disk};
use serde::{Deserialize, Serialize, de, ser::SerializeMap};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    fmt,
    io,
    num::NonZeroU64,
    ops::{Bound, ControlFlow},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PRESENT: u32 = 1 << 31;
const DIRECTORY: u32 = 1 << 30;
const NUMBERED: u32 = 1 << 29;
const END: u32 = NUMBERED - 1;

/// 100 ns intervals from 1601-01-01 (FILETIME) to 1970-01-01.
const UNIX_TICKS: u64 = 116_444_736_000_000_000;
const TICKS_PER_SECOND: u64 = 10_000_000;

/// FILETIME ticks plus one; zero is `None`. Exact for Windows times, which
/// have 100 ns resolution.
pub(crate) fn pack_time(t: Option<SystemTime>) -> u64 {
    let ticks = |d: Duration| {
        debug_assert!(d.subsec_nanos().is_multiple_of(100), "time below 100 ns");
        d.as_secs()
            .checked_mul(TICKS_PER_SECOND)?
            .checked_add(u64::from(d.subsec_nanos() / 100))
    };
    let ticks = match t {
        None => return 0,
        Some(t) => match t.duration_since(UNIX_EPOCH) {
            Ok(d) => ticks(d).and_then(|n| UNIX_TICKS.checked_add(n)),
            Err(e) => ticks(e.duration()).and_then(|n| UNIX_TICKS.checked_sub(n)),
        },
    };
    ticks.and_then(|n| n.checked_add(1)).unwrap_or(0)
}

pub(crate) fn unpack_time(v: u64) -> Option<SystemTime> {
    let ticks = v.checked_sub(1)?;
    let span = |n: u64| Duration::new(n / TICKS_PER_SECOND, (n % TICKS_PER_SECOND * 100) as u32);
    if ticks >= UNIX_TICKS {
        UNIX_EPOCH.checked_add(span(ticks - UNIX_TICKS))
    } else {
        UNIX_EPOCH.checked_sub(span(UNIX_TICKS - ticks))
    }
}

/// One child slot. `end` holds the name end in `Dir::names` (low bits) and
/// the PRESENT / DIRECTORY / NUMBERED flags. A slot without PRESENT is a
/// placeholder kept only for its descendants.
#[derive(Clone, Copy, Default)]
struct Row {
    size: u64,
    modified: u64,
    created: u64,
    attributes: u32,
    end: u32,
}

impl Row {
    fn present(&self) -> bool {
        self.end & PRESENT != 0
    }
    fn end(&self) -> usize {
        (self.end & END) as usize
    }
    fn set(&mut self, entry: Option<&Entry>) {
        let end = self.end & END;
        *self = Self {
            end,
            ..Self::default()
        };
        if let Some(e) = entry {
            self.end |= PRESENT;
            if e.directory {
                self.end |= DIRECTORY;
            }
            if e.number.is_some() {
                self.end |= NUMBERED;
            }
            self.size = e.size;
            self.modified = pack_time(e.modified);
            self.created = pack_time(e.created);
            self.attributes = e.attributes;
        }
    }
}

/// Data for the few slots that have a file number or descendants.
#[derive(Clone)]
struct Extra {
    slot: u32,
    number: Option<NonZeroU64>,
    sub: Option<Arc<Dir>>,
}

#[derive(Clone, Default)]
pub(super) struct Dir {
    columns: Columns,
    /// Sorted by slot.
    extra: Box<[Extra]>,
    /// Number of present entries below this directory.
    count: usize,
}

fn edit<T>(slice: &mut Box<[T]>, f: impl FnOnce(&mut Vec<T>)) {
    let mut v = std::mem::take(slice).into_vec();
    f(&mut v);
    *slice = v.into_boxed_slice();
}

impl Dir {
    fn len(&self) -> usize {
        self.columns.len()
    }
    fn name(&self, i: usize) -> &OsStr {
        self.columns.name(i)
    }
    fn text(&self, i: usize) -> Option<&str> {
        self.columns.text(i)
    }
    fn find(&self, name: &OsStr) -> Result<usize, usize> {
        let key = name.as_encoded_bytes();
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.name(mid).as_encoded_bytes().cmp(key) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }
    fn extra(&self, i: usize) -> Option<&Extra> {
        if self.extra.is_empty() {
            return None;
        }
        let k = self
            .extra
            .binary_search_by_key(&(i as u32), |x| x.slot)
            .ok()?;
        Some(&self.extra[k])
    }
    /// The extra record of slot `i`, created when missing.
    fn extra_mut(&mut self, i: usize) -> &mut Extra {
        let k = match self.extra.binary_search_by_key(&(i as u32), |x| x.slot) {
            Ok(k) => k,
            Err(k) => {
                edit(&mut self.extra, |v| {
                    v.insert(
                        k,
                        Extra {
                            slot: i as u32,
                            number: None,
                            sub: None,
                        },
                    )
                });
                k
            }
        };
        &mut self.extra[k]
    }
    /// Drop the extra record of slot `i` when it no longer carries data.
    fn tidy(&mut self, i: usize) {
        if let Ok(k) = self.extra.binary_search_by_key(&(i as u32), |x| x.slot)
            && self.extra[k].number.is_none()
            && self.extra[k].sub.as_ref().is_none_or(|d| d.count == 0)
        {
            edit(&mut self.extra, |v| {
                v.remove(k);
            });
        }
    }
    fn sub(&self, i: usize) -> Option<&Arc<Dir>> {
        self.extra(i)?.sub.as_ref().filter(|d| d.count > 0)
    }
    /// Existing descendants of slot `i`, for a copy-on-write descent.
    fn sub_mut(&mut self, i: usize) -> Option<&mut Arc<Dir>> {
        let k = self
            .extra
            .binary_search_by_key(&(i as u32), |x| x.slot)
            .ok()?;
        self.extra[k].sub.as_mut()
    }
    fn present(&self, i: usize) -> bool {
        self.columns.flags(i) & PRESENT != 0
    }
    fn entry(&self, i: usize) -> Option<Entry> {
        let row = self.columns.row(i);
        if !row.present() {
            return None;
        }
        Some(Entry {
            number: if row.end & NUMBERED != 0 {
                self.extra(i).and_then(|x| x.number)
            } else {
                None
            },
            directory: row.end & DIRECTORY != 0,
            size: row.size,
            modified: unpack_time(row.modified),
            created: unpack_time(row.created),
            attributes: row.attributes,
        })
    }
    /// Replace the entry of slot `i` and return the previous one.
    fn set_entry(&mut self, i: usize, entry: Option<Entry>) -> Option<Entry> {
        let old = self.entry(i);
        self.columns.edit().rows[i].set(entry.as_ref());
        let number = entry.and_then(|e| e.number);
        if number.is_some() {
            self.extra_mut(i).number = number;
        } else if old.is_some_and(|e| e.number.is_some()) {
            self.extra_mut(i).number = None;
            self.tidy(i);
        }
        old
    }

    fn insert_slot(&mut self, at: usize, name: &OsStr) {
        let t = self.columns.edit();
        let start = if at == 0 { 0 } else { t.rows[at - 1].end() };
        let text = name.to_str();
        let added = text.map_or(0, str::len);
        let mut names = String::from(std::mem::take(&mut t.names));
        names.insert_str(start, text.unwrap_or(""));
        debug_assert!(names.len() <= END as usize);
        t.names = names.into_boxed_str();
        for row in &mut t.rows[at..] {
            row.end += added as u32;
        }
        edit(&mut t.rows, |v| {
            v.insert(
                at,
                Row {
                    end: (start + added) as u32,
                    ..Row::default()
                },
            )
        });
        for x in &mut self.extra {
            if x.slot as usize >= at {
                x.slot += 1;
            }
        }
        if !t.odd.is_empty() || text.is_none() {
            edit(&mut t.odd, |odd| {
                for (slot, _) in odd.iter_mut() {
                    if *slot as usize >= at {
                        *slot += 1;
                    }
                }
                if text.is_none() {
                    let k = odd.partition_point(|(s, _)| (*s as usize) < at);
                    odd.insert(k, (at as u32, name.to_owned()));
                }
            });
        }
    }
    fn remove_slot(&mut self, at: usize) {
        let t = self.columns.edit();
        let start = if at == 0 { 0 } else { t.rows[at - 1].end() };
        let removed = t.rows[at].end() - start;
        let mut names = String::from(std::mem::take(&mut t.names));
        names.replace_range(start..start + removed, "");
        t.names = names.into_boxed_str();
        edit(&mut t.rows, |v| {
            v.remove(at);
        });
        for row in &mut t.rows[at..] {
            row.end -= removed as u32;
        }
        edit(&mut self.extra, |v| {
            v.retain(|x| x.slot as usize != at);
            for x in v.iter_mut() {
                if x.slot as usize > at {
                    x.slot -= 1;
                }
            }
        });
        if !t.odd.is_empty() {
            edit(&mut t.odd, |odd| {
                odd.retain(|(s, _)| *s as usize != at);
                for (slot, _) in odd.iter_mut() {
                    if *slot as usize > at {
                        *slot -= 1;
                    }
                }
            });
        }
    }
    /// Keep only slots with an entry or present descendants.
    fn prune(&mut self, i: usize) {
        if self.sub(i).is_none() {
            if let Ok(k) = self.extra.binary_search_by_key(&(i as u32), |x| x.slot) {
                self.extra[k].sub = None;
            }
            self.tidy(i);
            if !self.present(i) {
                self.remove_slot(i);
            }
        }
    }
    /// Entries in slot `i` and below it.
    fn weight(&self, i: usize) -> usize {
        usize::from(self.present(i)) + self.sub(i).map_or(0, |d| d.count)
    }
}

fn components(path: &Path) -> Option<Vec<&OsStr>> {
    let mut out = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(name) => out.push(name),
            _ => return None,
        }
    }
    Some(out)
}

#[derive(Clone)]
enum SnapshotInner {
    Memory(Arc<Dir>),
    Disk(Arc<DiskSnapshot>),
}

impl Default for SnapshotInner {
    fn default() -> Self {
        Self::Memory(Arc::default())
    }
}

/// Relative paths below the root are the keys. Clone is O(1).
#[derive(Clone, Default)]
pub struct Snapshot {
    inner: SnapshotInner,
}

impl Snapshot {
    pub fn new() -> Self {
        Self::default()
    }
    pub(crate) fn from_disk(segment: Arc<crate::disk::DiskSegment>) -> Self {
        Self {
            inner: SnapshotInner::Disk(Arc::new(DiskSnapshot::from_segment(segment))),
        }
    }
    pub(crate) fn is_disk(&self) -> bool {
        matches!(self.inner, SnapshotInner::Disk(_))
    }
    pub(super) fn memory_root(&self) -> Option<&Arc<Dir>> {
        match &self.inner {
            SnapshotInner::Memory(root) => Some(root),
            SnapshotInner::Disk(_) => None,
        }
    }
    #[cfg(test)]
    pub(super) fn root_dir(&self) -> &Arc<Dir> {
        self.memory_root().expect("memory snapshot")
    }
    #[cfg(test)]
    pub(super) fn dir_at_mem(&self, parent: &Path) -> Option<&Dir> {
        Self::dir_at(self.root_dir(), parent)
    }
    pub(crate) fn disk_snapshot(&self) -> Option<&DiskSnapshot> {
        match &self.inner {
            SnapshotInner::Disk(d) => Some(d),
            SnapshotInner::Memory(_) => None,
        }
    }
    pub(crate) fn disk_parts(&self) -> Option<(&Arc<crate::disk::DiskSegment>, bool)> {
        match &self.inner {
            SnapshotInner::Disk(d) => Some((&d.segment, d.has_delta())),
            SnapshotInner::Memory(_) => None,
        }
    }
    pub(crate) fn delta_len(&self) -> usize {
        match &self.inner {
            SnapshotInner::Disk(d) => d.delta.changes.len() + d.delta.removed_subtrees.len(),
            SnapshotInner::Memory(_) => 0,
        }
    }
    pub(crate) fn path_by_dir_number(&self, number: u64) -> io::Result<Option<PathBuf>> {
        match &self.inner {
            SnapshotInner::Disk(d) => d.lookup_dir_number(number),
            SnapshotInner::Memory(_) => Ok(None),
        }
    }
    pub(crate) fn same_disk_segment(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (SnapshotInner::Disk(a), SnapshotInner::Disk(b)) => a.same_segment(b),
            _ => false,
        }
    }
    pub(crate) fn delta_dir_number(&self, number: u64) -> Option<Option<PathBuf>> {
        match &self.inner {
            SnapshotInner::Disk(d) => d.delta_dir_number(number),
            SnapshotInner::Memory(_) => None,
        }
    }
    pub(crate) fn segment_dir_number(&self, number: u64) -> io::Result<Option<PathBuf>> {
        match &self.inner {
            SnapshotInner::Disk(d) => d.segment_dir_number(number),
            SnapshotInner::Memory(_) => Ok(None),
        }
    }
    pub(crate) fn is_disk_delta_overridden(&self, path: &Path) -> bool {
        match &self.inner {
            SnapshotInner::Disk(d) => d.is_delta_overridden(path),
            SnapshotInner::Memory(_) => false,
        }
    }
    pub fn len(&self) -> usize {
        match &self.inner {
            SnapshotInner::Memory(root) => root.count,
            SnapshotInner::Disk(d) => d.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn clear(&mut self) {
        self.inner = SnapshotInner::default();
    }
    /// True when both values share the same root, or are both empty.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (SnapshotInner::Memory(a), SnapshotInner::Memory(b)) => {
                Arc::ptr_eq(a, b) || (a.count == 0 && b.count == 0)
            }
            (SnapshotInner::Disk(a), SnapshotInner::Disk(b)) => {
                a.ptr_eq(b) || (a.len() == 0 && b.len() == 0)
            }
            _ => self.is_empty() && other.is_empty(),
        }
    }

    fn locate_mem<'a>(root: &'a Dir, path: &Path) -> Option<(&'a Dir, usize)> {
        let comps = components(path)?;
        let (last, parents) = comps.split_last()?;
        let mut dir = root;
        for name in parents {
            let i = dir.find(name).ok()?;
            dir = dir.sub(i)?;
        }
        Some((dir, dir.find(last).ok()?))
    }

    pub fn get(&self, path: &Path) -> Option<Entry> {
        match &self.inner {
            SnapshotInner::Memory(root) => {
                let (dir, i) = Self::locate_mem(root, path)?;
                dir.entry(i)
            }
            SnapshotInner::Disk(d) => d.get(path),
        }
    }
    pub fn contains_key(&self, path: &Path) -> bool {
        match &self.inner {
            SnapshotInner::Memory(root) => {
                Self::locate_mem(root, path).is_some_and(|(d, i)| d.present(i))
            }
            SnapshotInner::Disk(d) => d.contains_key(path),
        }
    }
    /// Change an existing entry in place. Returns false (and copies nothing)
    /// when there is no entry at `path`.
    pub fn update(&mut self, path: &Path, f: impl FnOnce(&mut Entry)) -> bool {
        match &mut self.inner {
            SnapshotInner::Disk(d) => Arc::make_mut(d).update(path, f),
            SnapshotInner::Memory(root) => {
                let Some(mut entry) = Self::locate_mem(root, path).and_then(|(d, i)| d.entry(i))
                else {
                    return false;
                };
                f(&mut entry);
                let Some(comps) = components(path) else {
                    return false;
                };
                let Some((last, parents)) = comps.split_last() else {
                    return false;
                };
                let mut dir = Arc::make_mut(root);
                for name in parents {
                    let Some(sub) = dir.find(name).ok().and_then(|i| dir.sub_mut(i)) else {
                        return false;
                    };
                    dir = Arc::make_mut(sub);
                }
                match dir.find(last) {
                    Ok(i) => {
                        dir.set_entry(i, Some(entry));
                        true
                    }
                    Err(_) => false,
                }
            }
        }
    }

    /// Insert or replace the entry only if it differs from the current value.
    /// Avoids cloning copy-on-write state on no-op updates.
    pub fn upsert(&mut self, path: impl AsRef<Path>, entry: Entry) -> bool {
        let path = path.as_ref();
        match &mut self.inner {
            SnapshotInner::Disk(d) => Arc::make_mut(d).upsert(path, entry),
            SnapshotInner::Memory(_) => {
                if self.get(path) == Some(entry) {
                    return false;
                }
                self.insert(path, entry);
                true
            }
        }
    }

    /// Insert or replace the entry at a relative path. Missing parents are
    /// created without entries of their own.
    pub fn insert(&mut self, path: impl AsRef<Path>, entry: Entry) -> Option<Entry> {
        let path = path.as_ref();
        let Some(comps) = components(path).filter(|c| !c.is_empty()) else {
            debug_assert!(false, "not a relative path: {path:?}");
            return None;
        };
        match &mut self.inner {
            SnapshotInner::Disk(d) => Arc::make_mut(d).insert(path, entry),
            SnapshotInner::Memory(root) => {
                fn go(dir: &mut Arc<Dir>, comps: &[&OsStr], entry: Entry) -> Option<Entry> {
                    let dir = Arc::make_mut(dir);
                    let i = match dir.find(comps[0]) {
                        Ok(i) => i,
                        Err(i) => {
                            dir.insert_slot(i, comps[0]);
                            i
                        }
                    };
                    let old = if comps.len() == 1 {
                        dir.set_entry(i, Some(entry))
                    } else {
                        go(
                            dir.extra_mut(i).sub.get_or_insert_default(),
                            &comps[1..],
                            entry,
                        )
                    };
                    if old.is_none() {
                        dir.count += 1;
                    }
                    old
                }
                go(root, &comps, entry)
            }
        }
    }

    /// Remove only the entry at `path`. Its descendants, if any, remain.
    pub fn remove(&mut self, path: &Path) -> Option<Entry> {
        match &mut self.inner {
            SnapshotInner::Disk(d) => Arc::make_mut(d).remove(path),
            SnapshotInner::Memory(root) => {
                if !Self::locate_mem(root, path).is_some_and(|(d, i)| d.present(i)) {
                    return None;
                }
                let comps = components(path)?;
                fn go(dir: &mut Arc<Dir>, comps: &[&OsStr]) -> Option<Entry> {
                    let dir = Arc::make_mut(dir);
                    let i = dir.find(comps[0]).ok()?;
                    let old = if comps.len() == 1 {
                        dir.set_entry(i, None)
                    } else {
                        go(dir.sub_mut(i)?, &comps[1..])
                    };
                    if old.is_some() {
                        dir.count -= 1;
                        dir.prune(i);
                    }
                    old
                }
                go(root, &comps)
            }
        }
    }

    /// Remove every key strictly below `path` (not `path` itself). An empty
    /// path clears the snapshot. Returns the number of removed entries.
    pub fn remove_subtree(&mut self, path: &Path) -> usize {
        let Some(comps) = components(path) else {
            return 0;
        };
        if comps.is_empty() {
            let n = self.len();
            if n > 0 {
                self.inner = SnapshotInner::default();
            }
            return n;
        }
        match &mut self.inner {
            SnapshotInner::Disk(d) => Arc::make_mut(d).remove_subtree(path),
            SnapshotInner::Memory(root) => {
                if Self::locate_mem(root, path).is_none_or(|(d, i)| d.sub(i).is_none()) {
                    return 0;
                }
                fn go(dir: &mut Arc<Dir>, comps: &[&OsStr]) -> usize {
                    let dir = Arc::make_mut(dir);
                    let Ok(i) = dir.find(comps[0]) else {
                        return 0;
                    };
                    let removed = if comps.len() == 1 {
                        dir.sub_mut(i).map_or(0, |d| std::mem::take(d).count)
                    } else {
                        dir.sub_mut(i).map_or(0, |d| go(d, &comps[1..]))
                    };
                    dir.count -= removed;
                    dir.prune(i);
                    removed
                }
                go(root, &comps)
            }
        }
    }

    /// Direct children of `parent` (an empty path for the root), including
    /// names that only exist as parents of deeper keys.
    pub fn child_names(&self, parent: &Path) -> Vec<OsString> {
        match &self.inner {
            SnapshotInner::Memory(root) => Self::dir_at(root, parent)
                .map(|d| (0..d.len()).map(|i| d.name(i).to_owned()).collect())
                .unwrap_or_default(),
            SnapshotInner::Disk(d) => d.child_names(parent),
        }
    }

    /// Direct children of `parent` that have entries, in name order.
    pub fn children<'a>(&'a self, parent: &Path) -> Children<'a> {
        Children(match &self.inner {
            SnapshotInner::Memory(root) => ChildrenInner::Memory {
                dir: Self::dir_at(root, parent),
                pos: 0,
            },
            SnapshotInner::Disk(d) => ChildrenInner::Disk(d.children_vec(parent).into_iter()),
        })
    }

    /// Initial journal replay needs directory links, not file properties.
    /// Visit just slots with a number or a subtree, using one path buffer.
    pub(crate) fn directory_links<B>(
        &self,
        mut visit: impl FnMut(&Path, u64, Option<u64>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let SnapshotInner::Memory(root) = &self.inner else {
            return ControlFlow::Continue(());
        };
        fn walk<B>(
            dir: &Dir,
            path: &mut PathBuf,
            parent: Option<u64>,
            visit: &mut impl FnMut(&Path, u64, Option<u64>) -> ControlFlow<B>,
        ) -> ControlFlow<B> {
            for link in &dir.extra {
                let i = link.slot as usize;
                let number = link
                    .number
                    .filter(|_| dir.columns.flags(i) & DIRECTORY != 0)
                    .map(NonZeroU64::get);
                if number.is_none() && link.sub.is_none() {
                    continue;
                }
                path.push(dir.name(i));
                if let Some(id) = number {
                    visit(path, id, parent)?;
                }
                if let Some(sub) = &link.sub {
                    walk(sub, path, number, visit)?;
                }
                path.pop();
            }
            ControlFlow::Continue(())
        }
        walk(root, &mut PathBuf::new(), None, &mut visit)
    }

    /// Follow file numbers down from `start`: each number names one child
    /// of the previous level. Returns the path of the last one.
    pub fn path_by_numbers(&self, start: &Path, numbers: &[u64]) -> Option<PathBuf> {
        if numbers.is_empty() {
            return Some(start.to_owned());
        }
        let SnapshotInner::Memory(root) = &self.inner else {
            return None;
        };
        let mut dir = Self::dir_at(root, start)?;
        let mut path = start.to_owned();
        for (k, &n) in numbers.iter().enumerate() {
            let x = dir
                .extra
                .iter()
                .find(|x| x.number.is_some_and(|v| v.get() == n))?;
            let slot = x.slot as usize;
            path.push(dir.name(slot));
            if k + 1 < numbers.len() {
                dir = dir.sub(slot)?;
            }
        }
        Some(path)
    }

    fn dir_at<'a>(root: &'a Dir, parent: &Path) -> Option<&'a Dir> {
        let comps = components(parent)?;
        let mut dir = root;
        for name in comps {
            let i = dir.find(name).ok()?;
            dir = dir.sub(i)?;
        }
        Some(dir)
    }

    /// Visit keys in order with a reused path buffer.
    pub fn visit<B>(&self, f: impl FnMut(Item<'_, '_>) -> ControlFlow<B>) -> ControlFlow<B> {
        self.visit_from(Bound::Unbounded, f)
    }

    /// Visit keys after (or from) `start` in order.
    pub fn visit_from<B>(
        &self,
        start: Bound<&Path>,
        mut f: impl FnMut(Item<'_, '_>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match &self.inner {
            SnapshotInner::Memory(root) => {
                let (lower, inclusive) = match start {
                    Bound::Unbounded => (None, false),
                    Bound::Included(p) => (components(p), true),
                    Bound::Excluded(p) => (components(p), false),
                };
                let mut buf = PathBuf::new();
                let mut ordinal = 0;
                match lower {
                    Some(c) if !c.is_empty() => {
                        visit_dir(root, &mut buf, &mut ordinal, Some((&c, inclusive)), &mut f)
                    }
                    // An empty lower bound sorts before every key.
                    _ => visit_dir(root, &mut buf, &mut ordinal, None, &mut f),
                }
            }
            SnapshotInner::Disk(d) => d.visit_from(start, |path, name, text, entry, ordinal| {
                f(Item {
                    path,
                    name,
                    text,
                    entry,
                    ordinal,
                })
            }),
        }
    }

    /// Visit the keys whose ordinal lies in `range`, in order. Whole
    /// directories before the range are skipped by their counts.
    /// Without `paths`, `Item::path` is empty, which saves rebuilding a path
    /// for every key when only names and entries are needed.
    pub fn visit_ordinals<B>(
        &self,
        range: std::ops::Range<usize>,
        paths: bool,
        mut f: impl FnMut(Item<'_, '_>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match &self.inner {
            SnapshotInner::Memory(_) => self.visit_candidates(range, paths, |item| {
                f(Item {
                    path: item.path,
                    name: item.name(),
                    text: item.text(),
                    entry: &item.entry(),
                    ordinal: item.ordinal,
                })
            }),
            SnapshotInner::Disk(_) => self.visit(|item| {
                if item.ordinal < range.start {
                    return ControlFlow::Continue(());
                }
                if item.ordinal >= range.end {
                    return ControlFlow::Continue(());
                }
                f(item)
            }),
        }
    }

    /// Query filters can examine a name without decoding both timestamps
    /// and looking up the NTFS number for every non-matching key.
    pub(crate) fn visit_candidates<'a, B>(
        &'a self,
        range: std::ops::Range<usize>,
        paths: bool,
        mut f: impl FnMut(Candidate<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let SnapshotInner::Memory(root) = &self.inner else {
            return ControlFlow::Continue(());
        };
        fn go<'a, B>(
            dir: &'a Dir,
            buf: &mut PathBuf,
            paths: bool,
            ordinal: &mut usize,
            range: &std::ops::Range<usize>,
            f: &mut impl FnMut(Candidate<'_, 'a>) -> ControlFlow<B>,
        ) -> ControlFlow<Option<B>> {
            for i in 0..dir.len() {
                if *ordinal >= range.end {
                    return ControlFlow::Break(None);
                }
                if *ordinal < range.start {
                    let weight = dir.weight(i);
                    if *ordinal + weight <= range.start {
                        *ordinal += weight;
                        continue;
                    }
                }
                if paths {
                    buf.push(dir.name(i));
                }
                if dir.present(i) {
                    if *ordinal >= range.start
                        && let ControlFlow::Break(b) = f(Candidate {
                            path: buf,
                            dir,
                            slot: i,
                            ordinal: *ordinal,
                        })
                    {
                        return ControlFlow::Break(Some(b));
                    }
                    *ordinal += 1;
                }
                if let Some(sub) = dir.sub(i) {
                    go(sub, buf, paths, ordinal, range, f)?;
                }
                if paths {
                    buf.pop();
                }
            }
            ControlFlow::Continue(())
        }
        let mut buf = PathBuf::new();
        match go(root, &mut buf, paths, &mut 0, &range, &mut f) {
            ControlFlow::Break(Some(b)) => ControlFlow::Break(b),
            _ => ControlFlow::Continue(()),
        }
    }

    /// Names, entries and ordinals in key order, without building paths.
    pub fn names(&self) -> Names<'_> {
        Names(match &self.inner {
            SnapshotInner::Memory(root) => NamesInner::Memory {
                stack: vec![(&**root, 0)],
                ordinal: 0,
            },
            SnapshotInner::Disk(d) => NamesInner::Disk {
                iter: d.iter(),
                ordinal: 0,
            },
        })
    }

    pub fn iter(&self) -> Iter<'_> {
        Iter(match &self.inner {
            SnapshotInner::Memory(root) => IterInner::Memory {
                stack: vec![(&**root, 0)],
                buf: PathBuf::new(),
            },
            SnapshotInner::Disk(d) => IterInner::Disk(d.iter()),
        })
    }

    /// Visit non-directory entries whose extension matches `ext` (ASCII case-insensitive),
    /// using the segment trigram index when backed by a disk segment.
    pub fn for_each_extension(
        &self,
        ext: &str,
        mut f: impl FnMut(&Path, Entry) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        match &self.inner {
            SnapshotInner::Disk(d) => d.for_each_extension(ext, f),
            SnapshotInner::Memory(_) => {
                for (path, entry) in self.iter() {
                    if !entry.directory
                        && path
                            .extension()
                            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                    {
                        f(&path, entry)?;
                    }
                }
                ControlFlow::Continue(())
            }
        }
    }
    pub fn keys(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.iter().map(|(p, _)| p)
    }
    pub fn values(&self) -> impl Iterator<Item = Entry> + '_ {
        self.names().map(|(_, _, e)| e)
    }

    /// The entry at position `n` in key order.
    pub fn nth(&self, mut n: usize) -> Option<(PathBuf, Entry)> {
        if n >= self.len() {
            return None;
        }
        match &self.inner {
            SnapshotInner::Disk(d) => d.nth(n),
            SnapshotInner::Memory(root) => {
                let mut dir = &**root;
                let mut path = PathBuf::new();
                'level: loop {
                    for i in 0..dir.len() {
                        if dir.present(i) {
                            if n == 0 {
                                path.push(dir.name(i));
                                return Some((path, dir.entry(i)?));
                            }
                            n -= 1;
                        }
                        if let Some(sub) = dir.sub(i) {
                            if n < sub.count {
                                path.push(dir.name(i));
                                dir = sub;
                                continue 'level;
                            }
                            n -= sub.count;
                        }
                    }
                    return None;
                }
            }
        }
    }

    /// Report keys whose entry differs, skipping directories shared by both.
    /// `f(path, old, new)` sees keys in order; at least one side is present.
    pub fn diff<B>(
        &self,
        other: &Self,
        mut f: impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match (&self.inner, &other.inner) {
            (SnapshotInner::Memory(a), SnapshotInner::Memory(b)) => {
                let mut buf = PathBuf::new();
                diff_dir(Some(a), Some(b), &mut buf, &mut f)
            }
            (SnapshotInner::Disk(a), SnapshotInner::Disk(b)) => a.diff(b, f),
            _ => disk::diff_iters(self.iter(), other.iter(), &mut f),
        }
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = (PathBuf, Entry)>) {
        for (path, entry) in items {
            self.insert(path, entry);
        }
    }
}

enum ChildrenInner<'a> {
    Memory { dir: Option<&'a Dir>, pos: usize },
    Disk(std::vec::IntoIter<(Cow<'static, OsStr>, Entry)>),
}

pub struct Children<'a>(ChildrenInner<'a>);

impl<'a> Iterator for Children<'a> {
    type Item = (Cow<'a, OsStr>, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            ChildrenInner::Memory { dir, pos } => {
                let d = (*dir)?;
                while *pos < d.len() {
                    let i = *pos;
                    *pos += 1;
                    if let Some(e) = d.entry(i) {
                        return Some((Cow::Borrowed(d.name(i)), e));
                    }
                }
                None
            }
            ChildrenInner::Disk(iter) => iter.next(),
        }
    }
}

pub(crate) struct Candidate<'p, 'a> {
    pub path: &'p Path,
    pub ordinal: usize,
    dir: &'a Dir,
    slot: usize,
}

impl<'a> Candidate<'_, 'a> {
    pub fn entry(&self) -> Entry {
        self.dir
            .entry(self.slot)
            .expect("only present rows are visited")
    }
    pub fn name(&self) -> &'a OsStr {
        self.dir.name(self.slot)
    }
    pub fn text(&self) -> Option<&'a str> {
        self.dir.text(self.slot)
    }
    pub fn directory(&self) -> bool {
        self.dir.columns.flags(self.slot) & DIRECTORY != 0
    }
    pub fn size(&self) -> u64 {
        self.dir.columns.size(self.slot)
    }
}

/// One key during an ordered visit. `path` and `entry` are only valid for
/// the call.
pub struct Item<'p, 'a> {
    pub path: &'p Path,
    pub name: &'a OsStr,
    /// `name` as UTF-8, when it is.
    pub text: Option<&'a str>,
    pub entry: &'p Entry,
    /// Position of this key in the whole snapshot (see `nth`).
    pub ordinal: usize,
}

fn visit_dir<'a, B>(
    dir: &'a Dir,
    buf: &mut PathBuf,
    ordinal: &mut usize,
    lower: Option<(&[&OsStr], bool)>,
    f: &mut impl FnMut(Item<'_, 'a>) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let (first, bound) = match lower {
        None => (0, None),
        Some((comps, inclusive)) => match dir.find(comps[0]) {
            Ok(i) => (i, Some((i, &comps[1..], inclusive))),
            Err(i) => (i, None),
        },
    };
    for i in 0..first {
        *ordinal += dir.weight(i);
    }
    for i in first..dir.len() {
        buf.push(dir.name(i));
        let mut flow = ControlFlow::Continue(());
        let (own, rest) = match bound {
            // The bound names this slot: its own key is included only for an
            // inclusive bound on exactly this path; descendants use the rest.
            Some((j, rest, inclusive)) if j == i => (
                rest.is_empty() && inclusive,
                (!rest.is_empty()).then_some((rest, inclusive)),
            ),
            _ => (true, None),
        };
        if dir.present(i) {
            if own && let Some(entry) = dir.entry(i) {
                flow = f(Item {
                    path: buf,
                    name: dir.name(i),
                    text: dir.text(i),
                    entry: &entry,
                    ordinal: *ordinal,
                });
            }
            *ordinal += 1;
        }
        if flow.is_continue()
            && let Some(sub) = dir.sub(i)
        {
            flow = visit_dir(sub, buf, ordinal, rest, f);
        }
        buf.pop();
        flow?;
    }
    ControlFlow::Continue(())
}

enum NamesInner<'a> {
    Memory {
        stack: Vec<(&'a Dir, usize)>,
        ordinal: usize,
    },
    Disk {
        iter: disk::DiskIter<'a>,
        ordinal: usize,
    },
}

/// `(ordinal, name, entry)` in key order.
pub struct Names<'a>(NamesInner<'a>);

impl<'a> Iterator for Names<'a> {
    type Item = (usize, Cow<'a, OsStr>, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            NamesInner::Memory { stack, ordinal } => loop {
                let top = stack.last_mut()?;
                let (dir, i) = (top.0, top.1);
                if i == dir.len() {
                    stack.pop();
                    continue;
                }
                top.1 += 1;
                if let Some(sub) = dir.sub(i) {
                    stack.push((&**sub, 0));
                }
                if let Some(e) = dir.entry(i) {
                    *ordinal += 1;
                    return Some((*ordinal - 1, Cow::Borrowed(dir.name(i)), e));
                }
            },
            NamesInner::Disk { iter, ordinal } => {
                let (path, entry) = iter.next()?;
                let name = path.file_name().unwrap_or_default().to_owned();
                *ordinal += 1;
                Some((*ordinal - 1, Cow::Owned(name), entry))
            }
        }
    }
}

fn diff_dir<B>(
    a: Option<&Arc<Dir>>,
    b: Option<&Arc<Dir>>,
    buf: &mut PathBuf,
    f: &mut impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let a = a.filter(|d| d.count > 0);
    let b = b.filter(|d| d.count > 0);
    if let (Some(x), Some(y)) = (a, b)
        && Arc::ptr_eq(x, y)
    {
        return ControlFlow::Continue(());
    }
    let empty = Dir::default();
    let (x, y) = (a.map_or(&empty, |d| &**d), b.map_or(&empty, |d| &**d));
    let (mut i, mut j) = (0, 0);
    while i < x.len() || j < y.len() {
        let order = match (i < x.len(), j < y.len()) {
            (true, true) => x
                .name(i)
                .as_encoded_bytes()
                .cmp(y.name(j).as_encoded_bytes()),
            (true, false) => std::cmp::Ordering::Less,
            _ => std::cmp::Ordering::Greater,
        };
        let (left, right) = match order {
            std::cmp::Ordering::Less => (Some(i), None),
            std::cmp::Ordering::Greater => (None, Some(j)),
            std::cmp::Ordering::Equal => (Some(i), Some(j)),
        };
        let name = left.map_or_else(|| y.name(j), |i| x.name(i));
        buf.push(name);
        let old = left.and_then(|i| x.entry(i));
        let new = right.and_then(|j| y.entry(j));
        let mut flow = ControlFlow::Continue(());
        if old != new {
            flow = f(buf, old.as_ref(), new.as_ref());
        }
        if flow.is_continue() {
            flow = diff_dir(
                left.and_then(|i| x.sub(i)),
                right.and_then(|j| y.sub(j)),
                buf,
                f,
            );
        }
        buf.pop();
        flow?;
        i += usize::from(left.is_some());
        j += usize::from(right.is_some());
    }
    ControlFlow::Continue(())
}

enum IterInner<'a> {
    Memory {
        stack: Vec<(&'a Dir, usize)>,
        buf: PathBuf,
    },
    Disk(disk::DiskIter<'a>),
}

/// Keys in order. Each item owns its rebuilt path.
pub struct Iter<'a>(IterInner<'a>);

impl Iterator for Iter<'_> {
    type Item = (PathBuf, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterInner::Memory { stack, buf } => loop {
                let top = stack.last_mut()?;
                let (dir, i) = (top.0, top.1);
                if i == dir.len() {
                    stack.pop();
                    if !stack.is_empty() {
                        buf.pop();
                    }
                    continue;
                }
                top.1 += 1;
                buf.push(dir.name(i));
                let item = dir.entry(i).map(|e| (buf.clone(), e));
                match dir.sub(i) {
                    Some(sub) => stack.push((&**sub, 0)),
                    None => {
                        buf.pop();
                    }
                }
                if item.is_some() {
                    return item;
                }
            },
            IterInner::Disk(iter) => iter.next(),
        }
    }
}

impl<'a> IntoIterator for &'a Snapshot {
    type Item = (PathBuf, Entry);
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl IntoIterator for Snapshot {
    type Item = (PathBuf, Entry);
    type IntoIter = std::vec::IntoIter<(PathBuf, Entry)>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter().collect::<Vec<_>>().into_iter()
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .diff(other, |_, _, _| ControlFlow::Break(()))
                .is_continue()
    }
}
impl Eq for Snapshot {}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

/// A child during bulk construction: where its name is in the node's arena,
/// its packed entry (a row without PRESENT is a placeholder) and the node of
/// its children, if any.
struct Slot {
    start: u32,
    /// ODD: the name is the node's odd name number `start`.
    len: u32,
    row: Row,
    number: Option<NonZeroU64>,
    node: u32,
}
const NO_NODE: u32 = u32::MAX;
const ODD: u32 = u32::MAX;

/// One directory under construction. Names share one buffer instead of
/// one allocation each.
#[derive(Default)]
struct Node {
    names: String,
    odd: Vec<OsString>,
    slots: Vec<Slot>,
}

impl Node {
    fn name(&self, s: &Slot) -> &OsStr {
        if s.len == ODD {
            &self.odd[s.start as usize]
        } else {
            OsStr::new(&self.names[s.start as usize..(s.start + s.len) as usize])
        }
    }
    fn add(&mut self, name: &OsStr, row: Row, number: Option<NonZeroU64>, node: u32) {
        let (start, len) = match name.to_str() {
            Some(text) => {
                let start = self.names.len() as u32;
                self.names.push_str(text);
                (start, text.len() as u32)
            }
            None => {
                self.odd.push(name.to_owned());
                ((self.odd.len() - 1) as u32, ODD)
            }
        };
        self.slots.push(Slot {
            start,
            len,
            row,
            number,
            node,
        });
    }
}

/// Bulk construction: children are appended unsorted and each directory is
/// sorted once in `finish`. Later duplicates replace earlier ones.
pub struct Builder {
    nodes: Vec<Node>,
    /// Names and nodes of the directories that the last `insert` went
    /// through. Keys usually arrive in path order, so this is enough to find
    /// a parent; a directory reached again later gets a second node, which
    /// `finish` merges.
    stack: Vec<(OsString, usize)>,
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    /// The node of the root directory, for `push`.
    pub const ROOT: usize = 0;

    pub fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
            stack: Vec::new(),
        }
    }
    fn node(&mut self, dirs: &[&OsStr]) -> usize {
        let keep = self
            .stack
            .iter()
            .zip(dirs)
            .take_while(|((a, _), b)| a == *b)
            .count();
        self.stack.truncate(keep);
        for name in &dirs[keep..] {
            let parent = self.stack.last().map_or(Self::ROOT, |(_, n)| *n);
            let n = self.child(parent, name, None);
            self.stack.push(((*name).to_owned(), n));
        }
        self.stack.last().map_or(Self::ROOT, |(_, n)| *n)
    }
    fn child(&mut self, parent: usize, name: &OsStr, entry: Option<Entry>) -> usize {
        let n = self.nodes.len();
        self.nodes.push(Node::default());
        self.slot(parent, name, entry, n as u32);
        n
    }
    fn slot(&mut self, parent: usize, name: &OsStr, entry: Option<Entry>, node: u32) {
        let mut row = Row::default();
        row.set(entry.as_ref());
        self.nodes[parent].add(name, row, entry.and_then(|e| e.number), node);
    }
    pub fn insert(&mut self, path: &Path, entry: Entry) {
        let Some(comps) = components(path).filter(|c| !c.is_empty()) else {
            debug_assert!(false, "not a relative path: {path:?}");
            return;
        };
        let p = self.node(&comps[..comps.len() - 1]);
        self.slot(p, comps[comps.len() - 1], Some(entry), NO_NODE);
    }
    /// Add an entry directly below node `parent`, without a path lookup.
    /// A directory gets a node for its own children. Do not mix with
    /// `insert` for the same directory.
    pub fn push(&mut self, parent: usize, name: &OsStr, entry: Entry) -> Option<usize> {
        if entry.directory {
            Some(self.child(parent, name, Some(entry)))
        } else {
            self.slot(parent, name, Some(entry), NO_NODE);
            None
        }
    }
    pub fn finish(self) -> Snapshot {
        self.finish_checked(false).unwrap_or_default()
    }
    /// Like `finish`, but `None` when a directory received the same name twice.
    pub fn finish_unique(self) -> Option<Snapshot> {
        self.finish_checked(true)
    }
    fn finish_checked(mut self, unique: bool) -> Option<Snapshot> {
        self.stack = Vec::new();
        let mut duplicate = false;
        let mut packer = Packer::default();
        let root = build(&mut self.nodes, Self::ROOT, &mut duplicate, &mut packer);
        packer.seal();
        (!(unique && duplicate)).then(|| Snapshot {
            inner: SnapshotInner::Memory(Arc::new(root)),
        })
    }
}

#[derive(Default)]
struct Parts {
    names: String,
    odd: Vec<(u32, OsString)>,
    rows: Vec<Row>,
    extra: Vec<Extra>,
    count: usize,
}

fn flush(
    nodes: &mut [Node],
    duplicate: &mut bool,
    packer: &mut Packer,
    out: &mut Parts,
    name: &OsStr,
    item: &Slot,
) {
    let sub = (item.node != NO_NODE)
        .then(|| build(nodes, item.node as usize, duplicate, packer))
        .filter(|d| d.count > 0);
    out.append(name, item.row, item.number, sub);
}

impl Parts {
    fn append(&mut self, name: &OsStr, mut row: Row, number: Option<NonZeroU64>, sub: Option<Dir>) {
        let present = row.present();
        if !present && sub.is_none() {
            return;
        }
        let slot = self.rows.len() as u32;
        match name.to_str() {
            Some(s) => self.names.push_str(s),
            None => self.odd.push((slot, name.to_owned())),
        }
        debug_assert!(self.names.len() <= END as usize);
        row.end = (row.end & !END) | self.names.len() as u32;
        self.rows.push(row);
        self.count += usize::from(present) + sub.as_ref().map_or(0, |d| d.count);
        if number.is_some() || sub.is_some() {
            self.extra.push(Extra {
                slot,
                number,
                sub: sub.map(Arc::new),
            });
        }
    }
}

fn build(nodes: &mut [Node], n: usize, duplicate: &mut bool, packer: &mut Packer) -> Dir {
    let mut node = std::mem::take(&mut nodes[n]);
    let mut slots = std::mem::take(&mut node.slots);
    // Stable: for equal names the later insertion wins below.
    slots.sort_by(|a, b| {
        node.name(a)
            .as_encoded_bytes()
            .cmp(node.name(b).as_encoded_bytes())
    });
    let mut out = Parts {
        rows: Vec::with_capacity(slots.len()),
        ..Parts::default()
    };
    let mut pending: Option<Slot> = None;
    for item in slots {
        match &mut pending {
            Some(p) if node.name(p) == node.name(&item) => {
                if item.row.present() {
                    *duplicate |= p.row.present();
                    p.row = item.row;
                    p.number = item.number;
                }
                if item.node != NO_NODE {
                    if p.node != NO_NODE {
                        // Two nodes for one directory: keep both sets of children.
                        let moved = std::mem::take(&mut nodes[item.node as usize]);
                        let target = &mut nodes[p.node as usize];
                        for s in &moved.slots {
                            target.add(moved.name(s), s.row, s.number, s.node);
                        }
                    } else {
                        p.node = item.node;
                    }
                }
            }
            _ => {
                if let Some(p) = pending.replace(item) {
                    flush(nodes, duplicate, packer, &mut out, node.name(&p), &p);
                }
            }
        }
    }
    if let Some(p) = pending {
        flush(nodes, duplicate, packer, &mut out, node.name(&p), &p);
    }
    packer.finish_dir(out)
}

impl FromIterator<(PathBuf, Entry)> for Snapshot {
    fn from_iter<I: IntoIterator<Item = (PathBuf, Entry)>>(iter: I) -> Self {
        let mut b = Builder::new();
        for (path, entry) in iter {
            b.insert(&path, entry);
        }
        b.finish()
    }
}

impl Serialize for Snapshot {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.len()))?;
        match self.visit(|item| match map.serialize_entry(item.path, item.entry) {
            Ok(()) => ControlFlow::Continue(()),
            Err(e) => ControlFlow::Break(e),
        }) {
            ControlFlow::Break(e) => Err(e),
            ControlFlow::Continue(()) => map.end(),
        }
    }
}

impl<'de> Deserialize<'de> for Snapshot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = Snapshot;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of relative paths to entries")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Snapshot, A::Error> {
                let mut sorted = ordered::Ordered::default();
                while let Some((path, entry)) = map.next_entry::<PathBuf, Entry>()? {
                    let Some(names) = components(&path).filter(|c| !c.is_empty()) else {
                        return Err(de::Error::custom("invalid relative path"));
                    };
                    if !sorted.push(&names, entry) {
                        // Older and externally generated maps need not be ordered.
                        // Keep the old bulk builder's duplicate and merge semantics.
                        let mut b = sorted.into_builder();
                        b.insert(&path, entry);
                        while let Some((path, entry)) = map.next_entry::<PathBuf, Entry>()? {
                            if components(&path).is_none_or(|c| c.is_empty()) {
                                return Err(de::Error::custom("invalid relative path"));
                            }
                            b.insert(&path, entry);
                        }
                        return Ok(b.finish());
                    }
                }
                Ok(sorted.finish())
            }
        }
        d.deserialize_map(Visitor)
    }
}

#[cfg(test)]
mod tests;

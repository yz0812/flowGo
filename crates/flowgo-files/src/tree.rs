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
//! Rows are packed into 32 fixed bytes. Entries are therefore returned by
//! value; `Entry` is `Copy`.
use crate::Entry;
use serde::{Deserialize, Serialize, de, ser::SerializeMap};
use std::{
    ffi::{OsStr, OsString},
    fmt,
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
fn pack_time(t: Option<SystemTime>) -> u64 {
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

fn unpack_time(v: u64) -> Option<SystemTime> {
    let ticks = v.checked_sub(1)?;
    let span = |n: u64| {
        Duration::new(
            n / TICKS_PER_SECOND,
            (n % TICKS_PER_SECOND * 100) as u32,
        )
    };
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
struct Dir {
    /// UTF-8 names, concatenated in slot order. A name that is not valid
    /// UTF-8 occupies an empty range here and lives in `odd`.
    names: Box<str>,
    odd: Box<[(u32, OsString)]>,
    rows: Box<[Row]>,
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
        self.rows.len()
    }
    fn name(&self, i: usize) -> &OsStr {
        match self.text(i) {
            Some(text) => OsStr::new(text),
            None => &self.odd[self.odd_slot(i).unwrap_or_default()].1,
        }
    }
    fn odd_slot(&self, i: usize) -> Option<usize> {
        if self.odd.is_empty() {
            return None;
        }
        self.odd
            .binary_search_by_key(&(i as u32), |(s, _)| *s)
            .ok()
    }
    /// The name of slot `i` when it is valid UTF-8, without revalidating.
    fn text(&self, i: usize) -> Option<&str> {
        if self.odd_slot(i).is_some() {
            return None;
        }
        let start = if i == 0 { 0 } else { self.rows[i - 1].end() };
        Some(&self.names[start..self.rows[i].end()])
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
        self.rows[i].present()
    }
    fn entry(&self, i: usize) -> Option<Entry> {
        let row = &self.rows[i];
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
        self.rows[i].set(entry.as_ref());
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
        let start = if at == 0 { 0 } else { self.rows[at - 1].end() };
        let text = name.to_str();
        let added = text.map_or(0, str::len);
        let mut names = String::from(std::mem::take(&mut self.names));
        names.insert_str(start, text.unwrap_or(""));
        debug_assert!(names.len() <= END as usize);
        self.names = names.into_boxed_str();
        for row in &mut self.rows[at..] {
            row.end += added as u32;
        }
        edit(&mut self.rows, |v| {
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
        if !self.odd.is_empty() || text.is_none() {
            edit(&mut self.odd, |odd| {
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
        let start = if at == 0 { 0 } else { self.rows[at - 1].end() };
        let removed = self.rows[at].end() - start;
        let mut names = String::from(std::mem::take(&mut self.names));
        names.replace_range(start..start + removed, "");
        self.names = names.into_boxed_str();
        edit(&mut self.rows, |v| {
            v.remove(at);
        });
        for row in &mut self.rows[at..] {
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
        if !self.odd.is_empty() {
            edit(&mut self.odd, |odd| {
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

/// Relative paths below the root are the keys. Clone is O(1).
#[derive(Clone, Default)]
pub struct Snapshot {
    root: Arc<Dir>,
}

impl Snapshot {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.root.count
    }
    pub fn is_empty(&self) -> bool {
        self.root.count == 0
    }
    pub fn clear(&mut self) {
        self.root = Arc::default();
    }
    /// True when both values share the same root, or are both empty.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.root, &other.root) || (self.is_empty() && other.is_empty())
    }

    fn locate(&self, path: &Path) -> Option<(&Dir, usize)> {
        let comps = components(path)?;
        let (last, parents) = comps.split_last()?;
        let mut dir = &*self.root;
        for name in parents {
            let i = dir.find(name).ok()?;
            dir = dir.sub(i)?;
        }
        Some((dir, dir.find(last).ok()?))
    }

    pub fn get(&self, path: &Path) -> Option<Entry> {
        let (dir, i) = self.locate(path)?;
        dir.entry(i)
    }
    pub fn contains_key(&self, path: &Path) -> bool {
        self.locate(path).is_some_and(|(d, i)| d.present(i))
    }
    /// Change an existing entry in place. Returns false (and copies nothing)
    /// when there is no entry at `path`.
    pub fn update(&mut self, path: &Path, f: impl FnOnce(&mut Entry)) -> bool {
        let Some(mut entry) = self.get(path) else {
            return false;
        };
        f(&mut entry);
        let Some(comps) = components(path) else {
            return false;
        };
        let Some((last, parents)) = comps.split_last() else {
            return false;
        };
        let mut dir = Arc::make_mut(&mut self.root);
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

    /// Insert or replace the entry at a relative path. Missing parents are
    /// created without entries of their own.
    pub fn insert(&mut self, path: impl AsRef<Path>, entry: Entry) -> Option<Entry> {
        let path = path.as_ref();
        let Some(comps) = components(path).filter(|c| !c.is_empty()) else {
            debug_assert!(false, "not a relative path: {path:?}");
            return None;
        };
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
        go(&mut self.root, &comps, entry)
    }

    /// Remove only the entry at `path`. Its descendants, if any, remain.
    pub fn remove(&mut self, path: &Path) -> Option<Entry> {
        if !self.contains_key(path) {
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
        go(&mut self.root, &comps)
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
                self.root = Arc::default();
            }
            return n;
        }
        if self.locate(path).is_none_or(|(d, i)| d.sub(i).is_none()) {
            return 0;
        }
        fn go(dir: &mut Arc<Dir>, comps: &[&OsStr]) -> usize {
            let dir = Arc::make_mut(dir);
            let Ok(i) = dir.find(comps[0]) else {
                return 0;
            };
            let removed = if comps.len() == 1 {
                dir.sub_mut(i)
                    .map_or(0, |d| std::mem::take(d).count)
            } else {
                dir.sub_mut(i).map_or(0, |d| go(d, &comps[1..]))
            };
            dir.count -= removed;
            dir.prune(i);
            removed
        }
        go(&mut self.root, &comps)
    }

    /// Direct children of `parent` (an empty path for the root), including
    /// names that only exist as parents of deeper keys.
    pub fn child_names(&self, parent: &Path) -> Vec<OsString> {
        self.dir_at(parent)
            .map(|d| (0..d.len()).map(|i| d.name(i).to_owned()).collect())
            .unwrap_or_default()
    }

    /// Direct children of `parent` that have entries, in name order.
    pub fn children<'a>(&'a self, parent: &Path) -> impl Iterator<Item = (&'a OsStr, Entry)> {
        let dir = self.dir_at(parent);
        (0..dir.map_or(0, Dir::len)).filter_map(move |i| {
            let d = dir?;
            Some((d.name(i), d.entry(i)?))
        })
    }

    /// Follow file numbers down from `start`: each number names one child
    /// of the previous level. Returns the path of the last one.
    pub fn path_by_numbers(&self, start: &Path, numbers: &[u64]) -> Option<PathBuf> {
        if numbers.is_empty() {
            return Some(start.to_owned());
        }
        let mut dir = self.dir_at(start)?;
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

    fn dir_at(&self, parent: &Path) -> Option<&Dir> {
        let comps = components(parent)?;
        let mut dir = &*self.root;
        for name in comps {
            let i = dir.find(name).ok()?;
            dir = dir.sub(i)?;
        }
        Some(dir)
    }

    /// Visit keys in order with a reused path buffer.
    pub fn visit<'a, B>(&'a self, f: impl FnMut(Item<'_, 'a>) -> ControlFlow<B>) -> ControlFlow<B> {
        self.visit_from(Bound::Unbounded, f)
    }

    /// Visit keys after (or from) `start` in order.
    pub fn visit_from<'a, B>(
        &'a self,
        start: Bound<&Path>,
        mut f: impl FnMut(Item<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let (lower, inclusive) = match start {
            Bound::Unbounded => (None, false),
            Bound::Included(p) => (components(p), true),
            Bound::Excluded(p) => (components(p), false),
        };
        let mut buf = PathBuf::new();
        let mut ordinal = 0;
        match lower {
            Some(c) if !c.is_empty() => visit_dir(
                &self.root,
                &mut buf,
                &mut ordinal,
                Some((&c, inclusive)),
                &mut f,
            ),
            // An empty lower bound sorts before every key.
            _ => visit_dir(&self.root, &mut buf, &mut ordinal, None, &mut f),
        }
    }

    /// Visit the keys whose ordinal lies in `range`, in order. Whole
    /// directories before the range are skipped by their counts.
    /// Without `paths`, `Item::path` is empty, which saves rebuilding a path
    /// for every key when only names and entries are needed.
    pub fn visit_ordinals<'a, B>(
        &'a self,
        range: std::ops::Range<usize>,
        paths: bool,
        mut f: impl FnMut(Item<'_, 'a>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        fn go<'a, B>(
            dir: &'a Dir,
            buf: &mut PathBuf,
            paths: bool,
            ordinal: &mut usize,
            range: &std::ops::Range<usize>,
            f: &mut impl FnMut(Item<'_, 'a>) -> ControlFlow<B>,
        ) -> ControlFlow<Option<B>> {
            for i in 0..dir.len() {
                if *ordinal >= range.end {
                    return ControlFlow::Break(None);
                }
                let weight = dir.weight(i);
                if *ordinal + weight <= range.start {
                    *ordinal += weight;
                    continue;
                }
                if paths {
                    buf.push(dir.name(i));
                }
                if dir.present(i) {
                    if *ordinal >= range.start
                        && let Some(entry) = dir.entry(i)
                        && let ControlFlow::Break(b) = f(Item {
                            path: buf,
                            name: dir.name(i),
                            text: dir.text(i),
                            entry: &entry,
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
        match go(&self.root, &mut buf, paths, &mut 0, &range, &mut f) {
            ControlFlow::Break(Some(b)) => ControlFlow::Break(b),
            _ => ControlFlow::Continue(()),
        }
    }

    /// Names, entries and ordinals in key order, without building paths.
    pub fn names(&self) -> Names<'_> {
        Names {
            stack: vec![(&*self.root, 0)],
            ordinal: 0,
        }
    }

    pub fn iter(&self) -> Iter<'_> {
        Iter {
            stack: vec![(&*self.root, 0)],
            buf: PathBuf::new(),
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
        let mut dir = &*self.root;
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

    /// Report keys whose entry differs, skipping directories shared by both.
    /// `f(path, old, new)` sees keys in order; at least one side is present.
    pub fn diff<B>(
        &self,
        other: &Self,
        mut f: impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let mut buf = PathBuf::new();
        diff_dir(Some(&self.root), Some(&other.root), &mut buf, &mut f)
    }

    pub fn extend(&mut self, items: impl IntoIterator<Item = (PathBuf, Entry)>) {
        for (path, entry) in items {
            self.insert(path, entry);
        }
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

/// `(ordinal, name, entry)` in key order.
pub struct Names<'a> {
    stack: Vec<(&'a Dir, usize)>,
    ordinal: usize,
}

impl<'a> Iterator for Names<'a> {
    type Item = (usize, &'a OsStr, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let top = self.stack.last_mut()?;
            let (dir, i) = (top.0, top.1);
            if i == dir.len() {
                self.stack.pop();
                continue;
            }
            top.1 += 1;
            if let Some(sub) = dir.sub(i) {
                self.stack.push((&**sub, 0));
            }
            if let Some(e) = dir.entry(i) {
                self.ordinal += 1;
                return Some((self.ordinal - 1, dir.name(i), e));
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

/// Keys in order. Each item owns its rebuilt path.
pub struct Iter<'a> {
    stack: Vec<(&'a Dir, usize)>,
    buf: PathBuf,
}

impl Iterator for Iter<'_> {
    type Item = (PathBuf, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let top = self.stack.last_mut()?;
            let (dir, i) = (top.0, top.1);
            if i == dir.len() {
                self.stack.pop();
                if !self.stack.is_empty() {
                    self.buf.pop();
                }
                continue;
            }
            top.1 += 1;
            self.buf.push(dir.name(i));
            let item = dir.entry(i).map(|e| (self.buf.clone(), e));
            match dir.sub(i) {
                Some(sub) => self.stack.push((&**sub, 0)),
                None => {
                    self.buf.pop();
                }
            }
            if item.is_some() {
                return item;
            }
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
        let root = build(&mut self.nodes, Self::ROOT, &mut duplicate);
        (!(unique && duplicate)).then(|| Snapshot {
            root: Arc::new(root),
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

fn flush(nodes: &mut [Node], duplicate: &mut bool, out: &mut Parts, name: &OsStr, item: &Slot) {
    let sub = (item.node != NO_NODE)
        .then(|| build(nodes, item.node as usize, duplicate))
        .filter(|d| d.count > 0);
    let present = item.row.present();
    if !present && sub.is_none() {
        return;
    }
    let i = out.rows.len();
    match name.to_str() {
        Some(s) => out.names.push_str(s),
        None => out.odd.push((i as u32, name.to_owned())),
    }
    debug_assert!(out.names.len() <= END as usize);
    let mut row = item.row;
    row.end = (row.end & !END) | out.names.len() as u32;
    out.rows.push(row);
    out.count += usize::from(present) + sub.as_ref().map_or(0, |d| d.count);
    let number = item.number.filter(|_| present);
    if number.is_some() || sub.is_some() {
        out.extra.push(Extra {
            slot: i as u32,
            number,
            sub: sub.map(Arc::new),
        });
    }
}

fn build(nodes: &mut [Node], n: usize, duplicate: &mut bool) -> Dir {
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
                    flush(nodes, duplicate, &mut out, node.name(&p), &p);
                }
            }
        }
    }
    if let Some(p) = pending {
        flush(nodes, duplicate, &mut out, node.name(&p), &p);
    }
    out.names.shrink_to_fit();
    Dir {
        names: out.names.into_boxed_str(),
        odd: out.odd.into_boxed_slice(),
        rows: out.rows.into_boxed_slice(),
        extra: out.extra.into_boxed_slice(),
        count: out.count,
    }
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
                let mut b = Builder::new();
                while let Some((path, entry)) = map.next_entry::<PathBuf, Entry>()? {
                    if components(&path).is_none_or(|c| c.is_empty()) {
                        return Err(de::Error::custom("invalid relative path"));
                    }
                    b.insert(&path, entry);
                }
                Ok(b.finish())
            }
        }
        d.deserialize_map(Visitor)
    }
}

#[cfg(test)]
mod tests;

//! Disk-backed copy-on-write snapshot: immutable per-volume segment + tiny
//! in-memory delta layer for USN updates before periodic compaction.
use crate::{
    Entry,
    disk::{
        BLOCK_SIZE, DiskSegment, META_RECORD_SIZE, OrderedPath, cmp_paths, decode_meta, scan::Row,
        split_normal_components, visit_raw_block,
    },
};
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    io,
    ops::{Bound, ControlFlow},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) fn is_strict_descendant(prefix: &Path, candidate: &Path) -> bool {
    let mut p = prefix.components();
    let mut c = candidate.components();
    for pc in &mut p {
        let Some(cc) = c.next() else { return false };
        if pc.as_os_str().as_encoded_bytes() != cc.as_os_str().as_encoded_bytes() {
            return false;
        }
    }
    c.next().is_some()
}

fn first_component_bytes(path: &Path) -> Option<&[u8]> {
    path.components()
        .next()
        .map(|c| c.as_os_str().as_encoded_bytes())
}

fn first_component_os(path: &Path) -> Option<&OsStr> {
    path.components().next().map(|c| c.as_os_str())
}

fn hash_path(path: &Path) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for c in path.components() {
        for &b in c.as_os_str().as_encoded_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[derive(Clone, Default)]
pub(crate) struct Delta {
    pub changes: BTreeMap<OrderedPath, Option<Entry>>,
    pub removed_subtrees: BTreeSet<OrderedPath>,
    pub dir_numbers: HashMap<u64, Option<OrderedPath>>,
    /// Sound supersets for zero-allocation negative lookups during disk scans.
    pub changed_hashes: HashSet<u64>,
    pub removed_first: HashSet<OsString>,
    pub len: usize,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.removed_subtrees.is_empty()
    }

    pub fn is_masked_by_removed_subtrees(&self, path: &Path) -> bool {
        if self.removed_subtrees.is_empty() {
            return false;
        }
        let Some(first_os) = first_component_os(path) else {
            return false;
        };
        if !self.removed_first.contains(first_os) {
            return false;
        }
        let first = first_os.as_encoded_bytes();
        let key = OrderedPath(path.to_path_buf());
        for prefix in self.removed_subtrees.range(..key).rev() {
            if first_component_bytes(&prefix.0) != Some(first) {
                break;
            }
            if is_strict_descendant(&prefix.0, path) {
                return true;
            }
        }
        false
    }

    /// Look up the delta override for a path that may still exist in `segment`.
    /// Returns `Some(entry_opt)` if `delta` overrides `segment` at `path`,
    /// or `None` if `segment` is authoritative for `path`.
    pub fn override_for(&self, path: &Path) -> Option<Option<Entry>> {
        if self.is_empty() {
            return None;
        }
        if !self.changes.is_empty()
            && self.changed_hashes.contains(&hash_path(path))
            && let Some(val) = self.changes.get(&OrderedPath(path.to_path_buf()))
        {
            return Some(*val);
        }
        if self.is_masked_by_removed_subtrees(path) {
            return Some(None);
        }
        None
    }

    /// Which rows of one block the delta can override. Edits cluster, so most
    /// blocks need no path at all to know that their rows still hold.
    pub fn overrides_in(&self, segment: &DiskSegment, block_id: usize) -> io::Result<Overrides> {
        if self.is_empty() {
            return Ok(Overrides::None);
        }
        let first = OrderedPath(segment.first_key(block_id)?);
        let next = if block_id + 1 < segment.block_count() {
            let next = OrderedPath(segment.first_key(block_id + 1)?);
            if next <= first {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Bound::Excluded(next)
        } else {
            Bound::Unbounded
        };
        let rows = (Bound::Included(&first), next.as_ref());
        // Descendants follow their directory directly. One removed before
        // this block therefore reaches into it only as an ancestor of its
        // first row.
        if self
            .removed_subtrees
            .range::<OrderedPath, _>(rows)
            .next()
            .is_some()
            || self.is_masked_by_removed_subtrees(&first.0)
        {
            return Ok(Overrides::Any);
        }
        let mut names: Vec<_> = self
            .changes
            .range::<OrderedPath, _>(rows)
            .filter_map(|(path, _)| path.0.file_name())
            .map(|name| name.as_encoded_bytes().into())
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(if names.is_empty() {
            Overrides::None
        } else {
            Overrides::Named(names)
        })
    }
}

pub(crate) enum Overrides {
    None,
    /// Only rows with one of these names, in byte order.
    Named(Vec<Box<[u8]>>),
    Any,
}

impl Overrides {
    /// False if the segment is certain to be authoritative for the row.
    pub fn may_apply(&self, row: &Row<'_>) -> bool {
        match self {
            Self::None => false,
            Self::Named(names) => {
                row.wide()
                    || names
                        .binary_search_by(|name| name.as_ref().cmp(row.bytes()))
                        .is_ok()
            }
            Self::Any => true,
        }
    }
}

#[derive(Clone)]
pub(crate) struct DiskSnapshot {
    pub segment: Arc<DiskSegment>,
    pub delta: Arc<Delta>,
}

impl DiskSnapshot {
    pub fn from_segment(segment: Arc<DiskSegment>) -> Self {
        let len = segment.row_count();
        Self {
            segment,
            delta: Arc::new(Delta {
                len,
                ..Default::default()
            }),
        }
    }

    pub fn len(&self) -> usize {
        self.delta.len
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.segment, &other.segment) && Arc::ptr_eq(&self.delta, &other.delta)
    }

    pub fn has_delta(&self) -> bool {
        !self.delta.is_empty()
    }

    pub fn get(&self, path: &Path) -> Option<Entry> {
        if let Some(over) = self.delta.override_for(path) {
            return over;
        }
        let comps = split_normal_components(path)?;
        self.segment.get_by_components(&comps).ok().flatten()
    }

    pub fn contains_key(&self, path: &Path) -> bool {
        if let Some(over) = self.delta.override_for(path) {
            return over.is_some();
        }
        let Some(comps) = split_normal_components(path) else {
            return false;
        };
        self.segment.contains_by_components(&comps).unwrap_or(false)
    }

    pub fn insert(&mut self, path: &Path, entry: Entry) -> Option<Entry> {
        let old = self.get(path);
        self.insert_with_old(path, entry, old);
        old
    }

    pub fn upsert(&mut self, path: &Path, entry: Entry) -> bool {
        let old = self.get(path);
        if old == Some(entry) {
            return false;
        }
        self.insert_with_old(path, entry, old);
        true
    }

    fn insert_with_old(&mut self, path: &Path, entry: Entry, old: Option<Entry>) {
        let d = Arc::make_mut(&mut self.delta);
        if old.is_none() {
            d.len += 1;
        }
        if let Some(old_e) = old
            && old_e.directory
            && let Some(old_num) = old_e.number
            && (!entry.directory || entry.number != Some(old_num))
        {
            let still_here = match d.dir_numbers.get(&old_num.get()) {
                None => true,
                Some(Some(p)) => cmp_paths(&p.0, path) == Ordering::Equal,
                Some(None) => false,
            };
            if still_here {
                d.dir_numbers.insert(old_num.get(), None);
            }
        }
        if entry.directory
            && let Some(new_num) = entry.number
        {
            d.dir_numbers
                .insert(new_num.get(), Some(OrderedPath(path.to_path_buf())));
        }
        d.changed_hashes.insert(hash_path(path));
        d.changes
            .insert(OrderedPath(path.to_path_buf()), Some(entry));
    }

    pub fn update(&mut self, path: &Path, f: impl FnOnce(&mut Entry)) -> bool {
        let Some(mut entry) = self.get(path) else {
            return false;
        };
        f(&mut entry);
        self.insert(path, entry);
        true
    }

    pub fn remove(&mut self, path: &Path) -> Option<Entry> {
        let old = self.get(path)?;
        let in_segment = !self.delta.is_masked_by_removed_subtrees(path)
            && split_normal_components(path)
                .is_some_and(|c| self.segment.contains_by_components(&c).unwrap_or(false));
        let d = Arc::make_mut(&mut self.delta);
        d.len -= 1;
        if old.directory
            && let Some(old_num) = old.number
        {
            let still_here = match d.dir_numbers.get(&old_num.get()) {
                None => true,
                Some(Some(p)) => cmp_paths(&p.0, path) == Ordering::Equal,
                Some(None) => false,
            };
            if still_here {
                d.dir_numbers.insert(old_num.get(), None);
            }
        }
        let key = OrderedPath(path.to_path_buf());
        if in_segment {
            d.changed_hashes.insert(hash_path(path));
            d.changes.insert(key, None);
        } else {
            d.changes.remove(&key);
            if d.changes.is_empty() {
                d.changed_hashes.clear();
            }
        }
        Some(old)
    }

    pub fn remove_subtree(&mut self, path: &Path) -> usize {
        let Some(comps) = split_normal_components(path) else {
            return 0;
        };
        if comps.is_empty() {
            return 0;
        }
        let key = OrderedPath(path.to_path_buf());
        let mut removed_from_delta = 0usize;
        let mut delta_descendants = Vec::new();
        for (k, v) in self
            .delta
            .changes
            .range((Bound::Excluded(&key), Bound::Unbounded))
        {
            if !is_strict_descendant(path, &k.0) {
                break;
            }
            if v.is_some() {
                removed_from_delta += 1;
            }
            delta_descendants.push(k.clone());
        }

        let mut removed_from_seg = 0usize;
        let mut seg_has_descendants = false;
        if !self.delta.is_masked_by_removed_subtrees(path)
            && let Ok(range) = self.segment.block_range_for_prefix(&comps)
        {
            for block_id in range {
                let _ = self.segment.visit_block_rows(block_id, |row| {
                    if is_strict_descendant(path, row.path) {
                        seg_has_descendants = true;
                        let rkey = OrderedPath(row.path.to_path_buf());
                        if !self.delta.is_masked_by_removed_subtrees(row.path)
                            && !self.delta.changes.contains_key(&rkey)
                        {
                            removed_from_seg += 1;
                        }
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        }

        let total_removed = removed_from_delta + removed_from_seg;
        if total_removed == 0 && delta_descendants.is_empty() && !seg_has_descendants {
            return 0;
        }

        let d = Arc::make_mut(&mut self.delta);
        for k in delta_descendants {
            if let Some(Some(e)) = d.changes.remove(&k)
                && e.directory
                && let Some(n) = e.number
                && d.dir_numbers
                    .get(&n.get())
                    .is_some_and(|p| p.as_ref().is_some_and(|op| op == &k))
            {
                d.dir_numbers.insert(n.get(), None);
            }
        }
        if d.changes.is_empty() {
            d.changed_hashes.clear();
        }
        let nested_removed: Vec<OrderedPath> = d
            .removed_subtrees
            .range((Bound::Excluded(&key), Bound::Unbounded))
            .take_while(|k| is_strict_descendant(path, &k.0))
            .cloned()
            .collect();
        for n in nested_removed {
            d.removed_subtrees.remove(&n);
        }
        if seg_has_descendants && !d.is_masked_by_removed_subtrees(path) {
            if let Some(first) = first_component_os(path) {
                d.removed_first.insert(first.to_owned());
            }
            d.removed_subtrees.insert(key);
        } else if d.removed_subtrees.is_empty() {
            d.removed_first.clear();
        }
        d.len -= total_removed;
        total_removed
    }

    pub fn same_segment(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.segment, &other.segment)
    }

    pub fn delta_dir_number(&self, number: u64) -> Option<Option<PathBuf>> {
        self.delta
            .dir_numbers
            .get(&number)
            .map(|o| o.as_ref().map(|p| p.0.clone()))
    }

    pub fn segment_dir_number(&self, number: u64) -> io::Result<Option<PathBuf>> {
        self.segment.lookup_dir_number(number)
    }

    pub fn is_delta_overridden(&self, path: &Path) -> bool {
        self.delta.override_for(path).is_some()
    }

    pub fn lookup_dir_number(&self, number: u64) -> io::Result<Option<PathBuf>> {
        if let Some(override_path) = self.delta.dir_numbers.get(&number) {
            return Ok(override_path.as_ref().map(|p| p.0.clone()));
        }
        let Some(seg_path) = self.segment.lookup_dir_number(number)? else {
            return Ok(None);
        };
        if self.delta.override_for(&seg_path).is_some() {
            return Ok(None);
        }
        Ok(Some(seg_path))
    }

    pub fn child_names(&self, parent: &Path) -> Vec<OsString> {
        let Some(comps) = split_normal_components(parent) else {
            return Vec::new();
        };
        let parent_depth = comps.len();
        let mut names = BTreeSet::<Vec<u8>>::new();
        let mut out = Vec::<OsString>::new();

        if !self.delta.is_masked_by_removed_subtrees(parent)
            && let Ok(range) = self.segment.block_range_for_prefix(&comps)
        {
            let mut last_seg_child: Option<OsString> = None;
            for block_id in range.clone() {
                if let Some(prev) = last_seg_child.as_deref()
                    && block_id + 1 < range.end
                    && self
                        .segment
                        .first_key_component(block_id, parent_depth)
                        .as_deref()
                        == Some(prev)
                    && self
                        .segment
                        .first_key_component(block_id + 1, parent_depth)
                        .as_deref()
                        == Some(prev)
                {
                    continue;
                }
                let _ = self.segment.visit_block_rows(block_id, |row| {
                    if row.depth > parent_depth
                        && (parent_depth == 0 || is_strict_descendant(parent, row.path))
                        && let Some(child_comp) = row.path.components().nth(parent_depth)
                    {
                        let child_os = child_comp.as_os_str();
                        if last_seg_child.as_deref() != Some(child_os) {
                            let is_live = !self.delta.is_masked_by_removed_subtrees(row.path)
                                && !matches!(
                                    self.delta.changes.get(&OrderedPath(row.path.to_path_buf())),
                                    Some(None)
                                );
                            if is_live {
                                last_seg_child = Some(child_os.to_owned());
                                if names.insert(child_os.as_encoded_bytes().to_vec()) {
                                    out.push(child_os.to_owned());
                                }
                            }
                        }
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        }

        let start_bound = if parent_depth == 0 {
            Bound::Unbounded
        } else {
            Bound::Excluded(OrderedPath(parent.to_path_buf()))
        };
        for (k, v) in self.delta.changes.range((start_bound, Bound::Unbounded)) {
            if parent_depth > 0 && !is_strict_descendant(parent, &k.0) {
                break;
            }
            if v.is_some()
                && let Some(child_comp) = k.0.components().nth(parent_depth)
            {
                let child_os = child_comp.as_os_str();
                if names.insert(child_os.as_encoded_bytes().to_vec()) {
                    out.push(child_os.to_owned());
                }
            }
        }
        out.sort_unstable_by(|a, b| a.as_encoded_bytes().cmp(b.as_encoded_bytes()));
        out
    }

    pub fn children_vec(&self, parent: &Path) -> Vec<(Cow<'static, OsStr>, Entry)> {
        let Some(comps) = split_normal_components(parent) else {
            return Vec::new();
        };
        let parent_depth = comps.len();
        let target_depth = parent_depth + 1;
        let mut by_name = BTreeMap::<Vec<u8>, (OsString, Entry)>::new();

        if !self.delta.is_masked_by_removed_subtrees(parent)
            && let Ok(range) = self.segment.block_range_for_prefix(&comps)
        {
            for block_id in range {
                let _ = self.segment.visit_block_rows(block_id, |row| {
                    if row.depth == target_depth
                        && (parent_depth == 0 || is_strict_descendant(parent, row.path))
                        && self.delta.override_for(row.path).is_none()
                        && let Ok(entry) = self.segment.read_meta(row.row_id)
                    {
                        by_name.insert(
                            row.name.as_encoded_bytes().to_vec(),
                            (row.name.to_owned(), entry),
                        );
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        }

        let start_bound = if parent_depth == 0 {
            Bound::Unbounded
        } else {
            Bound::Excluded(OrderedPath(parent.to_path_buf()))
        };
        for (k, v) in self.delta.changes.range((start_bound, Bound::Unbounded)) {
            if parent_depth > 0 && !is_strict_descendant(parent, &k.0) {
                break;
            }
            if k.0.components().count() == target_depth
                && let Some(entry) = v
                && let Some(name) = k.0.file_name()
            {
                by_name.insert(name.as_encoded_bytes().to_vec(), (name.to_owned(), *entry));
            }
        }

        by_name
            .into_values()
            .map(|(n, e)| (Cow::Owned(n), e))
            .collect()
    }

    pub fn for_each_extension(
        &self,
        ext: &str,
        mut f: impl FnMut(&Path, Entry) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let mut trigrams = Vec::new();
        let needle = format!(".{}", ext.to_ascii_lowercase());
        crate::disk::collect_trigrams(&needle, &mut trigrams);
        let candidate_blocks: Vec<u32> = if trigrams.is_empty() {
            (0..self.segment.block_count() as u32).collect()
        } else {
            let mut lists = Vec::with_capacity(trigrams.len());
            for tg in trigrams {
                let Ok(list) = self.segment.query_trigram_blocks_cached(tg) else {
                    return ControlFlow::Continue(());
                };
                if list.is_empty() {
                    lists.clear();
                    break;
                }
                lists.push(list);
            }
            if lists.is_empty() {
                Vec::new()
            } else {
                lists.sort_by_key(|l| l.len());
                let mut merged = lists[0].to_vec();
                for other in &lists[1..] {
                    merged.retain(|b| other.binary_search(b).is_ok());
                    if merged.is_empty() {
                        break;
                    }
                }
                merged
            }
        };

        let mut block_buf = Vec::new();
        for block_id in candidate_blocks {
            if self
                .segment
                .read_block(block_id as usize, &mut block_buf)
                .is_err()
            {
                break;
            }
            let flow = visit_raw_block(block_id as usize, &block_buf, &mut |row| {
                if row.directory
                    || !row
                        .path
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                    || self.delta.override_for(row.path).is_some()
                {
                    return ControlFlow::Continue(());
                }
                let Ok(entry) = self.segment.read_meta(row.row_id) else {
                    return ControlFlow::Continue(());
                };
                f(row.path, entry)
            });
            match flow {
                Ok(ControlFlow::Break(())) => return ControlFlow::Break(()),
                Ok(ControlFlow::Continue(())) => {}
                Err(_) => break,
            }
        }

        for (k, v) in &self.delta.changes {
            if let Some(entry) = v
                && !entry.directory
                && k.0.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))
            {
                f(&k.0, *entry)?;
            }
        }
        ControlFlow::Continue(())
    }

    pub fn nth(&self, mut n: usize) -> Option<(PathBuf, Entry)> {
        if n >= self.len() {
            return None;
        }
        if self.delta.is_empty() {
            return self.segment.nth(n).ok().flatten();
        }
        let mut out = None;
        let _ = self.visit_from(Bound::Unbounded, |path, _name, _text, entry, _ordinal| {
            if n == 0 {
                out = Some((path.to_path_buf(), *entry));
                return ControlFlow::Break(());
            }
            n -= 1;
            ControlFlow::Continue(())
        });
        out
    }

    pub fn visit_from<B>(
        &self,
        start: Bound<&Path>,
        mut f: impl FnMut(&Path, &OsStr, Option<&str>, &Entry, usize) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let (start_key, inclusive) = match start {
            Bound::Unbounded => (None, true),
            Bound::Included(p) => (Some(OrderedPath(p.to_path_buf())), true),
            Bound::Excluded(p) => (Some(OrderedPath(p.to_path_buf())), false),
        };
        let delta_empty = self.delta.is_empty();
        let start_block = if delta_empty {
            match &start_key {
                Some(k) => split_normal_components(&k.0)
                    .and_then(|c| self.segment.locate_block_for_key(&c).ok().flatten())
                    .unwrap_or(0),
                None => 0,
            }
        } else {
            0
        };
        let mut delta_iter = self.delta.changes.iter().peekable();

        let in_range = |path: &Path| match &start_key {
            None => true,
            Some(k) => {
                let ord = cmp_paths(path, &k.0);
                ord == Ordering::Greater || (inclusive && ord == Ordering::Equal)
            }
        };

        let mut ordinal = start_block * BLOCK_SIZE;
        let mut block_buf = Vec::new();
        let mut meta_buf = Vec::new();

        for block_id in start_block..self.segment.block_count() {
            if self.segment.read_block(block_id, &mut block_buf).is_err() {
                break;
            }
            meta_buf.clear();
            let base_row = (block_id * BLOCK_SIZE) as u32;
            let row_count_in_block = if block_buf.len() >= 2 {
                u16::from_le_bytes([block_buf[0], block_buf[1]]) as usize
            } else {
                0
            };

            let flow = visit_raw_block(block_id, &block_buf, &mut |row| {
                emit_delta_before(
                    &mut delta_iter,
                    Some(row.path),
                    &mut ordinal,
                    &in_range,
                    &mut f,
                )?;

                // Check if delta has an entry at this exact path.
                let mut exact_override = None;
                if let Some((dk, _)) = delta_iter.peek()
                    && cmp_paths(&dk.0, row.path) == Ordering::Equal
                {
                    let (_, dv) = delta_iter.next().unwrap();
                    exact_override = Some(dv);
                }

                if let Some(ov) = exact_override {
                    if let Some(entry) = ov {
                        let cur = ordinal;
                        ordinal += 1;
                        if in_range(row.path) {
                            return f(row.path, row.name, row.text, entry, cur);
                        }
                    }
                    return ControlFlow::Continue(());
                }

                if self.delta.is_masked_by_removed_subtrees(row.path) {
                    return ControlFlow::Continue(());
                }

                let cur = ordinal;
                ordinal += 1;
                if !in_range(row.path) {
                    return ControlFlow::Continue(());
                }

                if meta_buf.is_empty() && row_count_in_block > 0 {
                    let _ =
                        self.segment
                            .read_meta_range(base_row, row_count_in_block, &mut meta_buf);
                }
                let local_idx = (row.row_id - base_row) as usize;
                let off = local_idx * META_RECORD_SIZE;
                let Ok(entry) = meta_buf
                    .get(off..off + META_RECORD_SIZE)
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
                    .and_then(decode_meta)
                else {
                    return ControlFlow::Continue(());
                };
                f(row.path, row.name, row.text, &entry, cur)
            });
            match flow {
                Ok(ControlFlow::Break(b)) => return ControlFlow::Break(b),
                Ok(ControlFlow::Continue(())) => {}
                Err(_) => break,
            }
        }
        emit_delta_before(&mut delta_iter, None, &mut ordinal, &in_range, &mut f)
    }

    pub fn diff<B>(
        &self,
        other: &Self,
        mut f: impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.ptr_eq(other) {
            return ControlFlow::Continue(());
        }
        if Arc::ptr_eq(&self.segment, &other.segment) {
            return self.diff_same_segment(other, &mut f);
        }
        // Different segments: stream both in two-way merge with O(1) block memory.
        diff_iters(self.iter(), other.iter(), &mut f)
    }

    pub fn iter(&self) -> DiskIter<'_> {
        DiskIter {
            snap: self,
            next_block: 0,
            buf: VecDeque::new(),
            delta_iter: self.delta.changes.iter().peekable(),
            block_buf: Vec::new(),
            meta_buf: Vec::new(),
        }
    }

    fn diff_same_segment<B>(
        &self,
        other: &Self,
        f: &mut impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let mut keys = BTreeSet::new();
        for k in self.delta.changes.keys() {
            keys.insert(k.clone());
        }
        for k in other.delta.changes.keys() {
            keys.insert(k.clone());
        }
        // Any segment rows falling under a removed_subtree on only one side also differ.
        let mut collect_subtree_rows = |prefix: &Path| {
            let Some(comps) = split_normal_components(prefix) else {
                return;
            };
            let Ok(range) = self.segment.block_range_for_prefix(&comps) else {
                return;
            };
            for block_id in range {
                let _ = self.segment.visit_block_rows(block_id, |row| {
                    if is_strict_descendant(prefix, row.path) {
                        keys.insert(OrderedPath(row.path.to_path_buf()));
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        };
        for p in &self.delta.removed_subtrees {
            if !other.delta.removed_subtrees.contains(p) {
                collect_subtree_rows(&p.0);
            }
        }
        for p in &other.delta.removed_subtrees {
            if !self.delta.removed_subtrees.contains(p) {
                collect_subtree_rows(&p.0);
            }
        }

        for k in keys {
            let old = self.get(&k.0);
            let new = other.get(&k.0);
            if old != new {
                f(&k.0, old.as_ref(), new.as_ref())?;
            }
        }
        ControlFlow::Continue(())
    }
}

fn emit_delta_before<'a, B>(
    delta_iter: &mut std::iter::Peekable<
        std::collections::btree_map::Iter<'a, OrderedPath, Option<Entry>>,
    >,
    limit: Option<&Path>,
    ordinal: &mut usize,
    in_range: &dyn Fn(&Path) -> bool,
    f: &mut impl FnMut(&Path, &OsStr, Option<&str>, &Entry, usize) -> ControlFlow<B>,
) -> ControlFlow<B> {
    while let Some((dk, _)) = delta_iter.peek() {
        if let Some(lim) = limit {
            match cmp_paths(&dk.0, lim) {
                Ordering::Less => {}
                Ordering::Equal | Ordering::Greater => break,
            }
        }
        let (dk, dv) = delta_iter.next().unwrap();
        if let Some(entry) = dv {
            let cur = *ordinal;
            *ordinal += 1;
            if in_range(&dk.0) {
                let name = dk.0.file_name().unwrap_or_default();
                f(&dk.0, name, name.to_str(), entry, cur)?;
            }
        }
    }
    ControlFlow::Continue(())
}

pub(crate) struct DiskIter<'a> {
    snap: &'a DiskSnapshot,
    next_block: usize,
    buf: VecDeque<(PathBuf, Entry)>,
    delta_iter:
        std::iter::Peekable<std::collections::btree_map::Iter<'a, OrderedPath, Option<Entry>>>,
    block_buf: Vec<u8>,
    meta_buf: Vec<u8>,
}

impl DiskIter<'_> {
    fn refill(&mut self) {
        while self.buf.is_empty() && self.next_block < self.snap.segment.block_count() {
            let block_id = self.next_block;
            self.next_block += 1;
            if self
                .snap
                .segment
                .read_block(block_id, &mut self.block_buf)
                .is_err()
            {
                break;
            }
            let base_row = (block_id * BLOCK_SIZE) as u32;
            let row_count = if self.block_buf.len() >= 2 {
                u16::from_le_bytes([self.block_buf[0], self.block_buf[1]]) as usize
            } else {
                0
            };
            self.meta_buf.clear();
            let buf = &mut self.buf;
            let delta = &self.snap.delta;
            let segment = &self.snap.segment;
            let meta_buf = &mut self.meta_buf;
            let delta_iter = &mut self.delta_iter;
            let _ = visit_raw_block(block_id, &self.block_buf, &mut |row| {
                while let Some((dk, _)) = delta_iter.peek() {
                    match cmp_paths(&dk.0, row.path) {
                        Ordering::Less => {
                            let (dk, dv) = delta_iter.next().unwrap();
                            if let Some(entry) = dv {
                                buf.push_back((dk.0.clone(), *entry));
                            }
                        }
                        Ordering::Equal | Ordering::Greater => break,
                    }
                }
                let mut exact_override = None;
                if let Some((dk, _)) = delta_iter.peek()
                    && cmp_paths(&dk.0, row.path) == Ordering::Equal
                {
                    let (_, dv) = delta_iter.next().unwrap();
                    exact_override = Some(dv);
                }
                if let Some(ov) = exact_override {
                    if let Some(entry) = ov {
                        buf.push_back((row.path.to_path_buf(), *entry));
                    }
                    return ControlFlow::<()>::Continue(());
                }
                if delta.is_masked_by_removed_subtrees(row.path) {
                    return ControlFlow::<()>::Continue(());
                }
                if meta_buf.is_empty() && row_count > 0 {
                    let _ = segment.read_meta_range(base_row, row_count, meta_buf);
                }
                let off = ((row.row_id - base_row) as usize) * META_RECORD_SIZE;
                if let Some(slice) = meta_buf.get(off..off + META_RECORD_SIZE)
                    && let Ok(entry) = decode_meta(slice)
                {
                    buf.push_back((row.path.to_path_buf(), entry));
                }
                ControlFlow::Continue(())
            });
        }
        if self.buf.is_empty() {
            for (dk, dv) in self.delta_iter.by_ref() {
                if let Some(entry) = dv {
                    self.buf.push_back((dk.0.clone(), *entry));
                }
            }
        }
    }
}

impl Iterator for DiskIter<'_> {
    type Item = (PathBuf, Entry);
    fn next(&mut self) -> Option<Self::Item> {
        if self.buf.is_empty() {
            self.refill();
        }
        self.buf.pop_front()
    }
}

pub(crate) fn diff_iters<B>(
    mut a: impl Iterator<Item = (PathBuf, Entry)>,
    mut b: impl Iterator<Item = (PathBuf, Entry)>,
    f: &mut impl FnMut(&Path, Option<&Entry>, Option<&Entry>) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let mut next_a = a.next();
    let mut next_b = b.next();
    loop {
        match (&next_a, &next_b) {
            (None, None) => return ControlFlow::Continue(()),
            (Some((pa, ea)), None) => {
                f(pa, Some(ea), None)?;
                next_a = a.next();
            }
            (None, Some((pb, eb))) => {
                f(pb, None, Some(eb))?;
                next_b = b.next();
            }
            (Some((pa, ea)), Some((pb, eb))) => match cmp_paths(pa, pb) {
                Ordering::Less => {
                    f(pa, Some(ea), None)?;
                    next_a = a.next();
                }
                Ordering::Greater => {
                    f(pb, None, Some(eb))?;
                    next_b = b.next();
                }
                Ordering::Equal => {
                    if ea != eb {
                        f(pa, Some(ea), Some(eb))?;
                    }
                    next_a = a.next();
                    next_b = b.next();
                }
            },
        }
    }
}

//! The rows of a segment that a search matches, one bit per row. Names and
//! sizes decide that in memory; only dates read the metadata records. Edits
//! since the segment was written, the order and the page do not matter, so
//! that a column serves every later search with the same conditions.
use super::*;
use crate::disk::names::{Names, size_codes};
use std::sync::atomic::AtomicU64;
use syntax::Expr;

/// Kept per segment. Each has one bit per row in the blocks with a match.
const COLUMNS: usize = 32;
const WORDS: usize = BLOCK_SIZE / 64;

pub(super) type Rows = [u64; WORDS];

pub(super) struct Mask {
    pub rows: Rows,
    /// First and last name code of these rows.
    pub names: (u32, u32),
}

impl Mask {
    pub fn without(&self, hidden: Option<&Rows>) -> Rows {
        let mut rows = self.rows;
        if let Some(hidden) = hidden {
            for (word, hidden) in rows.iter_mut().zip(hidden) {
                *word &= !hidden;
            }
        }
        rows
    }
}

pub(super) fn count(rows: &Rows) -> usize {
    rows.iter().map(|word| word.count_ones() as usize).sum()
}

/// `None` in a block without a match.
pub(super) type Column = Arc<[OnceLock<Option<Box<Mask>>>]>;

#[derive(Default)]
pub(crate) struct Cache(Mutex<VecDeque<(String, Column)>>);

impl Cache {
    fn column(&self, key: &str, blocks: usize) -> Column {
        let mut columns = self.0.lock().unwrap();
        let entry = if let Some(at) = columns.iter().position(|(k, _)| k == key) {
            columns.remove(at).unwrap()
        } else {
            // A search that still uses the column keeps it alive.
            if columns.len() == COLUMNS {
                columns.pop_front();
            }
            (
                key.to_owned(),
                (0..blocks).map(|_| OnceLock::new()).collect(),
            )
        };
        let result = entry.1.clone();
        columns.push_back(entry);
        result
    }
}

/// In the order of what it costs to test a row.
enum Node {
    /// Place in `Filter::names`.
    Names(usize),
    Size(Range<u16>),
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    /// These need the metadata record.
    AtLeast(u64),
    Record(Expr),
}

impl Node {
    fn cost(&self) -> usize {
        match self {
            Self::Names(_) => 0,
            Self::Size(_) => 1,
            Self::All(parts) | Self::Any(parts) => {
                parts.iter().map(Self::cost).max().unwrap_or(0).max(2)
            }
            Self::Not(part) => part.cost(),
            Self::AtLeast(_) | Self::Record(_) => 3,
        }
    }
}

/// A condition on nothing but the name and whether it is a directory.
struct NameTest {
    expr: Expr,
    folders: bool,
    needles: Option<Needles>,
}

/// The conditions of a search that a column answers.
pub(super) struct Filter {
    key: String,
    names: Vec<NameTest>,
    node: Node,
    /// The rows of a column are all matches, not just candidates.
    pub exact: bool,
}

/// Drops the conditions on paths. The rest matches at least as much.
fn without_paths(expr: &Expr) -> Expr {
    match expr {
        Expr::All(parts) => Expr::All(parts.iter().map(without_paths).collect()),
        Expr::Any(parts) => Expr::Any(parts.iter().map(without_paths).collect()),
        expr if expr.needs_path() => Expr::All(Vec::new()),
        expr => expr.clone(),
    }
}

fn always(expr: &Expr) -> bool {
    match expr {
        Expr::All(parts) => parts.iter().all(always),
        Expr::Any(parts) => parts.iter().any(always),
        _ => false,
    }
}

impl Filter {
    /// `None` if every row is a candidate.
    pub fn new(criteria: &Criteria) -> Option<Self> {
        let exact = !criteria.absolute;
        let mut parts = vec![if exact {
            criteria.expr.clone()
        } else {
            without_paths(&criteria.expr)
        }];
        if criteria.category != All {
            parts.push(Expr::Kind(criteria.category));
        }
        parts.extend(criteria.recent.map(|days| Expr::Date(days, false)));
        let expr = Expr::All(parts);
        if !exact && criteria.min_bytes == 0 && always(&expr) {
            return None;
        }
        let mut key = format!("{} ", criteria.min_bytes);
        expr.write_key(&mut key);
        let mut names = Vec::new();
        let mut node = node(&expr, &mut names);
        if criteria.min_bytes != 0 {
            // Whatever has the code of a smaller size need not be read.
            let (codes, _) = size_codes(0, criteria.min_bytes);
            let smaller = Node::Size(0..codes.end - 1);
            node = Node::All(vec![
                node,
                Node::Not(Box::new(smaller)),
                Node::AtLeast(criteria.min_bytes),
            ]);
        }
        Some(Self {
            key,
            names,
            node,
            exact,
        })
    }
}

fn node(expr: &Expr, names: &mut Vec<NameTest>) -> Node {
    if !expr.needs_meta() {
        names.push(NameTest {
            needles: expr.needles(),
            folders: expr.only_folders(),
            expr: expr.clone(),
        });
        return Node::Names(names.len() - 1);
    }
    // One walk over the names answers all conditions on them.
    let mut split = |parts: &[Expr], join: fn(Vec<Expr>) -> Expr| {
        let (other, named): (Vec<_>, Vec<_>) = parts.iter().partition(|p| p.needs_meta());
        let mut nodes: Vec<_> = other.into_iter().map(|p| node(p, names)).collect();
        if !named.is_empty() {
            nodes.push(node(&join(named.into_iter().cloned().collect()), names));
        }
        nodes.sort_by_key(Node::cost);
        nodes
    };
    match expr {
        Expr::All(parts) => Node::All(split(parts, Expr::All)),
        Expr::Any(parts) => Node::Any(split(parts, Expr::Any)),
        Expr::Not(part) => Node::Not(Box::new(node(part, names))),
        Expr::Size(low, high) => {
            let (codes, exact) = size_codes(*low, *high);
            if exact {
                Node::Size(codes)
            } else {
                Node::All(vec![Node::Size(codes), Node::Record(expr.clone())])
            }
        }
        _ => Node::Record(expr.clone()),
    }
}

/// The names of one segment that pass each test of a filter.
pub(super) type NameBits = Vec<Vec<AtomicU64>>;

impl Filter {
    pub fn name_bits(&self, names: &Names) -> NameBits {
        let words = names.words();
        self.names
            .iter()
            .map(|_| {
                let mut bits = Vec::with_capacity(words);
                bits.resize_with(words, AtomicU64::default);
                bits
            })
            .collect()
    }

    /// Work that threads can share: the tests of all names in one part.
    pub fn select(&self, names: &Names, part: usize, bits: &NameBits, lower: &mut Vec<u8>) {
        for (test, bits) in self.names.iter().zip(bits) {
            let expr = &test.expr;
            let literal = expr.is_literal();
            let needles = test.needles.as_ref();
            names.select(
                part,
                test.folders,
                needles,
                lower,
                bits,
                |name, lower, hit| {
                    if literal && hit {
                        return 0b11;
                    }
                    let matches = |directory| {
                        let entry = Properties::Disk {
                            directory,
                            meta: None,
                        };
                        expr.quick(Some(lower), entry).unwrap_or_else(|| {
                            std::str::from_utf8(name)
                                .is_ok_and(|name| expr.test(name, Path::new(""), entry))
                        })
                    };
                    u64::from(matches(false)) | u64::from(matches(true)) << 1
                },
            );
        }
    }
}

/// Tests the rows of blocks. Reads metadata only for candidates.
pub(super) struct Tester<'a> {
    pub segment: &'a DiskSegment,
    pub filter: &'a Filter,
    pub names: &'a Names,
    pub bits: &'a NameBits,
}

struct Block<'a> {
    id: usize,
    codes: &'a [u32],
    sizes: &'a [u16],
    records: &'a mut Vec<u8>,
    loaded: bool,
}

/// The places of these rows in their block.
pub(super) fn each(rows: &Rows) -> impl Iterator<Item = usize> + '_ {
    rows.iter().enumerate().flat_map(|(i, &word)| {
        let mut rest = word;
        std::iter::from_fn(move || {
            let bit = rest.trailing_zeros() as usize;
            (rest != 0).then(|| {
                rest &= rest - 1;
                i * 64 + bit
            })
        })
    })
}

impl Tester<'_> {
    /// `None` if the block has a name that only a scan can deal with.
    pub fn fill(&self, id: usize, records: &mut Vec<u8>) -> io::Result<Option<Option<Box<Mask>>>> {
        let Some(codes) = self.names.codes(id) else {
            return Ok(None);
        };
        let mut block = Block {
            id,
            codes,
            sizes: self.names.sizes(id),
            records,
            loaded: false,
        };
        let mut all = [0; WORDS];
        for (word, rows) in all.iter_mut().zip(codes.chunks(64)) {
            *word = u64::MAX >> (64 - rows.len());
        }
        let rows = self.test(&self.filter.node, &all, &mut block)?;
        if rows == [0; WORDS] {
            return Ok(Some(None));
        }
        let (mut first, mut last) = (u32::MAX, 0);
        for i in each(&rows) {
            first = first.min(codes[i]);
            last = last.max(codes[i]);
        }
        Ok(Some(Some(Box::new(Mask {
            rows,
            names: (first, last),
        }))))
    }

    /// Those of the rows that match.
    fn test(&self, node: &Node, rows: &Rows, block: &mut Block<'_>) -> io::Result<Rows> {
        let mut found = [0; WORDS];
        if *rows == found {
            return Ok(found);
        }
        match node {
            Node::Names(at) => {
                let bits = &self.bits[*at];
                if self.filter.names[*at].folders {
                    let mut folders = [0; WORDS];
                    let words = self.names.folders(block.id).iter().zip(rows);
                    for (word, (folders, rows)) in folders.iter_mut().zip(words) {
                        *word = folders & rows;
                    }
                    for i in each(&folders) {
                        let code = block.codes[i];
                        let bits = bits[code as usize / 64].load(AtomicOrdering::Relaxed);
                        found[i / 64] |= (bits >> (code % 64) & 1) << (i % 64);
                    }
                    return Ok(found);
                }
                for (i, codes) in block.codes.chunks(64).enumerate() {
                    if rows[i] == 0 {
                        continue;
                    }
                    let mut word = 0;
                    for (j, &code) in codes.iter().enumerate() {
                        let bits = bits[code as usize / 64].load(AtomicOrdering::Relaxed);
                        word |= (bits >> (code % 64) & 1) << j;
                    }
                    found[i] = word & rows[i];
                }
            }
            Node::Size(range) => {
                for (i, sizes) in block.sizes.chunks(64).enumerate() {
                    let mut word = 0;
                    for (j, size) in sizes.iter().enumerate() {
                        word |= u64::from(range.contains(size)) << j;
                    }
                    found[i] = word & rows[i];
                }
            }
            Node::All(parts) => {
                found = *rows;
                for part in parts {
                    found = self.test(part, &found, block)?;
                }
            }
            Node::Any(parts) => {
                let mut rest = *rows;
                for part in parts {
                    let more = self.test(part, &rest, block)?;
                    for ((found, rest), more) in found.iter_mut().zip(&mut rest).zip(more) {
                        *found |= more;
                        *rest &= !more;
                    }
                }
            }
            Node::Not(part) => {
                let other = self.test(part, rows, block)?;
                for ((found, rows), other) in found.iter_mut().zip(rows).zip(other) {
                    *found = rows & !other;
                }
            }
            Node::AtLeast(least) => {
                if self
                    .segment
                    .zone(block.id)
                    .is_none_or(|z| z.largest >= *least)
                {
                    self.records(rows, block, &mut found, |record| {
                        crate::disk::reader::meta_size(record) >= *least
                    })?;
                }
            }
            Node::Record(expr) => {
                if self.segment.zone(block.id).is_none_or(|z| expr.in_zone(z)) {
                    self.records(rows, block, &mut found, |record| {
                        expr.column(Properties::Disk {
                            directory: record[META_RECORD_SIZE - 1] != 0,
                            meta: Some(record),
                        })
                    })?;
                }
            }
        }
        Ok(found)
    }

    fn records(
        &self,
        rows: &Rows,
        block: &mut Block<'_>,
        found: &mut Rows,
        matches: impl Fn(&[u8]) -> bool,
    ) -> io::Result<()> {
        if !block.loaded {
            let first = (block.id * BLOCK_SIZE) as u32;
            self.segment
                .read_meta_range(first, block.codes.len(), block.records)?;
            block.loaded = true;
        }
        let records = block.records.as_chunks::<META_RECORD_SIZE>().0;
        for i in each(rows) {
            found[i / 64] |= u64::from(matches(&records[i])) << (i % 64);
        }
        Ok(())
    }
}

/// What the columns say about one search.
pub(super) struct Lookup {
    filter: Filter,
    /// Without a name table, all rows of a segment are candidates.
    roots: Vec<Option<(Column, NameBits)>>,
}

/// What is known about the rows of a block.
pub(super) enum Known<'a> {
    Nothing,
    Empty,
    Rows(&'a Mask),
}

impl Lookup {
    /// Tests all names, unless earlier searches already know the `blocks`
    /// that this one has to look at.
    pub fn new(
        roots: &Arc<[OwnedRoot]>,
        filter: Filter,
        blocks: &[Option<syntax::BlockFilter>],
    ) -> Result<Arc<Self>, Error> {
        let mut jobs = Vec::new();
        let mut found = Vec::with_capacity(roots.len());
        for (at, (root, blocks)) in roots.iter().zip(blocks).enumerate() {
            let segment = root.entries.disk_snapshot().map(|disk| &disk.segment);
            found.push(segment.and_then(|segment| {
                let names = segment.names()?;
                let column = segment.columns.column(&filter.key, segment.block_count());
                let mut ids = blocks.as_ref()?.runs(column.len(), column.len()).flatten();
                let bits = if ids.any(|id| column[id].get().is_none() && !names.wide(id)) {
                    jobs.extend((0..names.parts()).map(|part| (at, part)));
                    filter.name_bits(names)
                } else {
                    Vec::new()
                };
                Some((column, bits))
            }));
        }
        let lookup = Arc::new(Self {
            filter,
            roots: found,
        });
        if jobs.is_empty() || lookup.filter.names.is_empty() {
            return Ok(lookup);
        }
        // A part has few names of directories.
        let few = lookup.filter.names.iter().all(|test| test.folders);
        let workers = workers(jobs.len() / if few { 16 } else { 1 });
        let (shared, roots, next) = (lookup.clone(), roots.clone(), AtomicUsize::new(0));
        QueryPool::run(workers, move || {
            let mut lower = Vec::new();
            while let Some(&(at, part)) = jobs.get(next.fetch_add(1, AtomicOrdering::Relaxed)) {
                if let Some((_, bits)) = &shared.roots[at]
                    && let Some(disk) = roots[at].entries.disk_snapshot()
                    && let Some(names) = disk.segment.names()
                {
                    shared.filter.select(names, part, bits, &mut lower);
                }
            }
        })?;
        Ok(lookup)
    }

    /// The rows of a column are all matches, not just candidates.
    pub fn exact(&self) -> bool {
        self.filter.exact
    }

    pub fn known(&self, at: usize, id: usize) -> Known<'_> {
        match self.roots[at]
            .as_ref()
            .and_then(|(column, _)| column[id].get())
        {
            Some(Some(mask)) => Known::Rows(mask),
            Some(None) => Known::Empty,
            None => Known::Nothing,
        }
    }

    /// `known`, but first tests the rows if no search has done that yet.
    pub fn find(
        &self,
        at: usize,
        segment: &DiskSegment,
        id: usize,
        records: &mut Vec<u8>,
    ) -> io::Result<Known<'_>> {
        if let (Some((column, bits)), Some(names)) = (&self.roots[at], segment.names())
            && column[id].get().is_none()
        {
            let tester = Tester {
                segment,
                filter: &self.filter,
                names,
                bits,
            };
            if let Some(found) = tester.fill(id, records)? {
                let _ = column[id].set(found);
            }
        }
        Ok(self.known(at, id))
    }

    /// The number of matches in the known blocks of a segment, and those
    /// that can be among the first `keep` by name or path.
    pub fn page(
        &self,
        at: usize,
        disk: &DiskSnapshot,
        request: &Request,
        keep: usize,
    ) -> Option<(usize, Vec<u32>)> {
        let mut total = 0;
        let mut page = Vec::new();
        let (Some((column, _)), Some(names)) = (&self.roots[at], disk.segment.names()) else {
            return Some((total, page));
        };
        let reverse = request.reverse;
        let key = |code| {
            let place = Names::place(code);
            if reverse { !place } else { place }
        };
        // The best name of each block, and the block.
        let mut blocks = Vec::new();
        for (id, slot) in column.iter().enumerate() {
            let Some(Some(mask)) = slot.get() else {
                continue;
            };
            let hidden = disk.delta.hidden(id);
            let rows = mask.without(hidden);
            let found = count(&rows);
            if found == 0 {
                continue;
            }
            total += found;
            let mut best = 0;
            if request.sort == Sort::Name {
                best = key(if reverse { mask.names.1 } else { mask.names.0 });
                if let Some(hidden) = hidden {
                    let codes = names.codes(id)?;
                    let edited: Rows = std::array::from_fn(|i| mask.rows[i] & hidden[i]);
                    if each(&edited).any(|i| key(codes[i]) == best) {
                        best = each(&rows).map(|i| key(codes[i])).min()?;
                    }
                }
            }
            blocks.push((best, id));
        }
        let rows = |id: usize| -> Option<Rows> {
            let mask = column[id].get()?.as_ref()?;
            Some(mask.without(disk.delta.hidden(id)))
        };
        if request.sort != Sort::Name {
            // Rows are in path order.
            if reverse {
                blocks.reverse();
            }
            for (_, id) in blocks {
                if page.len() >= keep {
                    break;
                }
                let found = page.len();
                page.extend(each(&rows(id)?).map(|i| (id * BLOCK_SIZE + i) as u32));
                if reverse {
                    page[found..].reverse();
                }
            }
            page.truncate(keep);
            return Some((total, page));
        }
        // Each block has a row with its best name. That is `keep` rows in
        // the first `keep` blocks, and equal names are in path order.
        let mut worst = u32::MAX;
        if blocks.len() > keep {
            worst = blocks.select_nth_unstable(keep - 1).1.0;
            blocks.truncate(keep);
        }
        let mut best = Vec::new();
        for (_, id) in blocks {
            let codes = names.codes(id)?;
            best.extend(
                each(&rows(id)?)
                    .map(|i| (key(codes[i]), (id * BLOCK_SIZE + i) as u32))
                    .filter(|(key, _)| *key <= worst),
            );
        }
        if best.len() > keep {
            best.select_nth_unstable(keep - 1);
            best.truncate(keep);
        }
        page.extend(best.into_iter().map(|(_, row)| row));
        Some((total, page))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_in_use_outlive_the_ones_nobody_asks_for() {
        let cache = Cache::default();
        let first = cache.column("first", 3);
        assert_eq!(first.len(), 3);
        let _ = first[1].set(None);
        for i in 0..COLUMNS * 2 {
            cache.column(&i.to_string(), 3);
            assert!(Arc::ptr_eq(&cache.column("first", 3), &first));
        }
        assert_eq!(cache.0.lock().unwrap().len(), COLUMNS);
        // Forgotten by now, so it starts over.
        assert!(cache.column("0", 3).iter().all(|slot| slot.get().is_none()));
        for i in 0..COLUMNS {
            cache.column(&i.to_string(), 3);
        }
        assert!(cache.column("first", 3)[1].get().is_none());
        assert!(first[1].get().is_some());
    }
}

//! The rows of a segment that a search matches, one bit per row. Names, sizes
//! and what the directories above a row match decide that in memory; only
//! dates read the metadata records. Edits since the segment was written, the
//! order and the page do not matter, so that a column serves every later
//! search with the same conditions.
use super::*;
use crate::disk::{
    fronts::{self, Kind, Order},
    names::{NO_CODES, Names, Span, size_codes},
};
use crate::tree::unpack_time;
use patterns::{Step, Steps, Text};
use std::sync::atomic::AtomicU64;
use syntax::{BlockFilter, Expr};

/// Kept per segment. Each has one bit per row in the blocks with a match.
const COLUMNS: usize = 32;
const WORDS: usize = BLOCK_SIZE / 64;

pub(super) type Rows = [u64; WORDS];

pub(super) struct Mask {
    /// First and last name code of the rows.
    names: Span,
    count: u16,
    /// Those that are not directories.
    files: u16,
    rows: Box<Rows>,
}

impl Mask {
    pub fn rows(&self) -> &Rows {
        &self.rows
    }

    pub fn without(&self, hidden: Option<&Rows>) -> Rows {
        let mut rows = *self.rows;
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

fn both(a: &Rows, b: &[u64]) -> Rows {
    let mut both = [0; WORDS];
    for ((both, a), b) in both.iter_mut().zip(a).zip(b) {
        *both = a & b;
    }
    both
}

pub(super) struct Column {
    /// `None` in a block without a match. Not set if only a scan can tell.
    blocks: Box<[OnceLock<Option<Mask>>]>,
    /// Set once a search has been through all blocks.
    whole: OnceLock<Whole>,
}

/// Saves later searches from looking at every block.
struct Whole {
    count: usize,
    files: usize,
    /// The ones with a match.
    blocks: Vec<u32>,
    /// Every search has to scan these.
    scans: Vec<u32>,
}

impl Column {
    fn new(blocks: usize) -> Self {
        Self {
            blocks: (0..blocks).map(|_| OnceLock::new()).collect(),
            whole: OnceLock::new(),
        }
    }

    fn mask(&self, id: usize) -> Option<&Mask> {
        self.blocks[id].get()?.as_ref()
    }

    /// Only once a search has been through all blocks.
    fn whole(&self) -> &Whole {
        self.whole.get_or_init(|| {
            let mut whole = Whole {
                count: 0,
                files: 0,
                blocks: Vec::new(),
                scans: Vec::new(),
            };
            for (id, slot) in (0..).zip(&self.blocks) {
                match slot.get() {
                    Some(Some(mask)) => {
                        whole.count += usize::from(mask.count);
                        whole.files += usize::from(mask.files);
                        whole.blocks.push(id);
                    }
                    Some(None) => (),
                    None => whole.scans.push(id),
                }
            }
            whole
        })
    }
}

/// Bitmaps that no search uses at the moment. Windows hands out new memory
/// page by page as it is first written, which the thread that starts a search
/// would have to wait for.
type Spare = Arc<Mutex<Vec<Vec<AtomicU64>>>>;
const SPARE: usize = 2;

#[derive(Default)]
pub(crate) struct Cache {
    columns: Mutex<VecDeque<(String, Arc<Column>)>>,
    /// The columns of all rows, all files and all directories.
    fixed: OnceLock<[(String, Arc<Column>); 3]>,
    spare: Spare,
}

impl Cache {
    /// Have ready what the first searches need.
    pub fn prepare(&self, names: &Names) {
        drop(self.bits(names.words()));
        self.fixed.get_or_init(|| {
            let kinds = [
                (Expr::All(Vec::new()), true, true),
                (Expr::Kind(Files), true, false),
                (Expr::Kind(Folders), false, true),
            ];
            kinds.map(|(expr, files, folders)| {
                let column = Column::new(names.blocks());
                for (id, slot) in column.blocks.iter().enumerate() {
                    if let Some(codes) = names.codes(id) {
                        let bounds = names.bounds(id);
                        let all = all_rows(codes.len());
                        let dirs = both(&all, names.folders(id));
                        let rows = std::array::from_fn(|i| {
                            (dirs[i] * u64::from(folders))
                                | ((all[i] & !dirs[i]) * u64::from(files))
                        });
                        let spans = [(files, bounds.files), (folders, bounds.folders)];
                        let span = spans.into_iter().filter(|(wanted, _)| *wanted);
                        let span = span.fold(NO_CODES, |all, (_, span)| {
                            (all.0.min(span.0), all.1.max(span.1))
                        });
                        let _ = slot.set(mask(rows, span, names.folders(id)));
                    }
                }
                column.whole();
                (key(0, &expr), Arc::new(column))
            })
        });
    }

    /// Can still hold the names of an earlier search.
    fn bits(&self, words: usize) -> Bits {
        let spare = self.spare.lock().unwrap().pop();
        Bits {
            words: spare.unwrap_or_else(|| {
                let mut new = Vec::with_capacity(words);
                new.resize_with(words, AtomicU64::default);
                new
            }),
            home: self.spare.clone(),
        }
    }

    fn column(&self, key: &str, blocks: usize) -> Arc<Column> {
        let mut fixed = self.fixed.get().into_iter().flatten();
        if let Some((_, column)) = fixed.find(|(k, _)| k == key) {
            return column.clone();
        }
        let mut columns = self.columns.lock().unwrap();
        let entry = if let Some(at) = columns.iter().position(|(k, _)| k == key) {
            columns.remove(at).unwrap()
        } else {
            // A search that still uses the column keeps it alive.
            if columns.len() == COLUMNS {
                columns.pop_front();
            }
            (key.to_owned(), Arc::new(Column::new(blocks)))
        };
        let result = entry.1.clone();
        columns.push_back(entry);
        result
    }
}

/// The first `count` rows of a block.
fn all_rows(count: usize) -> Rows {
    std::array::from_fn(|i| match count.saturating_sub(i * 64) {
        0 => 0,
        n => u64::MAX >> (64 - n.min(64)),
    })
}

/// `None` without a row. `folders` has a bit for each directory.
fn mask(rows: Rows, names: Span, folders: &[u64]) -> Option<Mask> {
    let all = count(&rows);
    let folders = count(&both(&rows, folders));
    (all != 0).then(|| Mask {
        names,
        count: all as u16,
        files: (all - folders) as u16,
        rows: Box::new(rows),
    })
}

/// In the order of what it costs to test a row.
enum Node {
    Folders,
    /// Place in `Filter::names`.
    Names(usize),
    Size(Range<u16>),
    /// Place in `Filter::paths`.
    Path(usize),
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
            Self::Folders | Self::Names(_) => 0,
            Self::Size(_) => 1,
            Self::Path(_) => 2,
            Self::All(parts) | Self::Any(parts) => {
                parts.iter().map(Self::cost).max().unwrap_or(0).max(2)
            }
            Self::Not(part) => part.cost(),
            Self::AtLeast(_) | Self::Record(_) => 3,
        }
    }
}

/// A condition on nothing but the name and whether it is a directory.
#[derive(Clone)]
enum Test {
    Expr(Expr),
    Step(Step),
}

#[derive(Clone)]
struct NameTest {
    test: Test,
    /// Only directories matter.
    folders: bool,
    /// Names that contain a needle match.
    literal: bool,
    needles: Option<Needles>,
}

impl NameTest {
    /// One bit for a file with the name and one for a directory.
    fn matches(&self, name: Text<'_>) -> u64 {
        let text = || std::str::from_utf8(name.raw);
        match &self.test {
            Test::Step(step) => {
                let known = step.quick(name);
                let test = || text().is_ok_and(|name| step.is_match(name));
                u64::from(known.unwrap_or_else(test)) * 0b11
            }
            Test::Expr(expr) => {
                let matches = |directory| {
                    let entry = Properties::Disk {
                        directory,
                        meta: None,
                    };
                    let known = expr.quick(Some(name), entry);
                    known.unwrap_or_else(|| {
                        text().is_ok_and(|name| expr.test(name, Path::new(""), entry))
                    })
                };
                if expr.needs_kind() {
                    u64::from(matches(false)) | u64::from(matches(true)) << 1
                } else {
                    u64::from(matches(false)) * 0b11
                }
            }
        }
    }
}

/// A condition on a path. What a row matches follows from its own name and
/// from what the directory it is in has matched.
struct PathTest {
    steps: Arc<Steps>,
    /// Places in `Filter::names`. `None` matches every name.
    names: Vec<Option<usize>>,
}

/// The conditions of a search that a column answers.
pub(super) struct Filter {
    key: String,
    names: Vec<NameTest>,
    paths: Vec<PathTest>,
    node: Node,
    expr: Expr,
    /// The rows of a column are all matches, not just candidates.
    pub exact: bool,
}

/// Tells columns apart.
fn key(min_bytes: u64, expr: &Expr) -> String {
    let mut key = format!("{min_bytes} ");
    expr.write_key(&mut key);
    key
}

/// Drops the conditions on the whole text of a path. The rest matches at
/// least as much.
fn without_texts(expr: &Expr) -> Expr {
    match expr {
        Expr::All(parts) => Expr::All(parts.iter().map(without_texts).collect()),
        Expr::Any(parts) => Expr::Any(parts.iter().map(without_texts).collect()),
        expr if expr.needs_text() => Expr::All(Vec::new()),
        expr => expr.clone(),
    }
}

impl Filter {
    /// `None` if every row is a candidate.
    pub fn new(criteria: &Criteria) -> Option<Self> {
        let exact = !criteria.expr.needs_text();
        let mut parts = vec![if exact {
            criteria.expr.clone()
        } else {
            without_texts(&criteria.expr)
        }];
        if criteria.category != All {
            parts.push(Expr::Kind(criteria.category));
        }
        parts.extend(criteria.recent.map(|days| Expr::Date(days, false)));
        let expr = Expr::All(parts).simplify();
        let always = matches!(&expr, Expr::All(parts) if parts.is_empty());
        if !exact && criteria.min_bytes == 0 && always {
            return None;
        }
        let mut filter = Self {
            key: key(criteria.min_bytes, &expr),
            names: Vec::new(),
            paths: Vec::new(),
            node: Node::Folders,
            expr: Expr::All(Vec::new()),
            exact,
        };
        filter.node = filter.node(&expr);
        filter.expr = expr;
        if criteria.min_bytes != 0 {
            // Whatever has the code of a smaller size need not be read.
            let (codes, _) = size_codes(0, criteria.min_bytes);
            let smaller = Node::Size(0..codes.end - 1);
            filter.node = Node::All(vec![
                filter.node,
                Node::Not(Box::new(smaller)),
                Node::AtLeast(criteria.min_bytes),
            ]);
        }
        Some(filter)
    }

    fn node(&mut self, expr: &Expr) -> Node {
        // One walk over the names answers all conditions on them.
        let mut split = |parts: &[Expr], join: fn(Vec<Expr>) -> Expr| {
            let (other, named): (Vec<_>, Vec<_>) = parts
                .iter()
                .partition(|part| part.needs_meta() || part.needs_path());
            let mut nodes: Vec<_> = other.into_iter().map(|part| self.node(part)).collect();
            if !named.is_empty() {
                nodes.push(match &named[..] {
                    [part] => self.node(part),
                    _ => self.name(join(named.into_iter().cloned().collect())),
                });
            }
            nodes.sort_by_key(Node::cost);
            nodes
        };
        match expr {
            Expr::Kind(Folders) => Node::Folders,
            Expr::Kind(Files) => Node::Not(Box::new(Node::Folders)),
            Expr::All(parts) => Node::All(split(parts, Expr::All)),
            Expr::Any(parts) => Node::Any(split(parts, Expr::Any)),
            Expr::Not(part) => Node::Not(Box::new(self.node(part))),
            Expr::Size(low, high) => {
                let (codes, exact) = size_codes(*low, *high);
                if exact {
                    Node::Size(codes)
                } else {
                    Node::All(vec![Node::Size(codes), Node::Record(expr.clone())])
                }
            }
            Expr::Date(..) => Node::Record(expr.clone()),
            Expr::Path(..) | Expr::Absolute(..) => match expr.steps() {
                Some(steps) => self.path(steps),
                // `without_texts` has left none of these.
                None => Node::All(Vec::new()),
            },
            _ => self.name(expr.clone()),
        }
    }

    fn name(&mut self, expr: Expr) -> Node {
        self.names.push(NameTest {
            needles: expr.needles(),
            folders: expr.only_folders(),
            literal: expr.is_literal(),
            test: Test::Expr(expr),
        });
        Node::Names(self.names.len() - 1)
    }

    fn path(&mut self, steps: Arc<Steps>) -> Node {
        let names = steps.names.iter().enumerate().map(|(i, step)| {
            let step = step.clone()?;
            self.names.push(NameTest {
                needles: step.needles(),
                folders: steps.folders(i),
                literal: matches!(&step, Step::Name(name) if name.exact),
                test: Test::Step(step),
            });
            Some(self.names.len() - 1)
        });
        let names = names.collect();
        self.paths.push(PathTest { steps, names });
        Node::Path(self.paths.len() - 1)
    }
}

/// The names of one segment that pass a test.
pub(super) struct Bits {
    words: Vec<AtomicU64>,
    home: Spare,
}

impl Bits {
    fn has(&self, code: u32) -> u64 {
        self.words[code as usize / 64].load(AtomicOrdering::Relaxed) >> (code % 64) & 1
    }
}

impl Drop for Bits {
    fn drop(&mut self) {
        if let Ok(mut spare) = self.home.lock()
            && spare.len() < SPARE
        {
            spare.push(std::mem::take(&mut self.words));
        }
    }
}

/// For each test of a filter.
type NameBits = Vec<Bits>;

/// Tests the rows of blocks. Reads metadata only for candidates.
struct Tester<'a> {
    segment: &'a DiskSegment,
    filter: &'a Filter,
    names: &'a Names,
    bits: &'a NameBits,
    /// What the root itself matches of each path. `None` if it is not text.
    root: Option<&'a [u64]>,
}

struct Block<'a> {
    id: usize,
    codes: &'a [u32],
    records: &'a mut Vec<u8>,
    loaded: bool,
    /// Only a scan can deal with the block.
    unknown: bool,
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
    /// `None` if only a scan can deal with the block.
    fn fill(&self, id: usize, records: &mut Vec<u8>) -> io::Result<Option<Option<Mask>>> {
        let Some(codes) = self.names.codes(id) else {
            return Ok(None);
        };
        let mut block = Block {
            id,
            codes,
            records,
            loaded: false,
            unknown: false,
        };
        let all = all_rows(codes.len());
        let rows = self.test(&self.filter.node, &all, &mut block)?;
        if block.unknown {
            return Ok(None);
        }
        let mut span = NO_CODES;
        for i in each(&rows) {
            span = (span.0.min(codes[i]), span.1.max(codes[i]));
        }
        Ok(Some(mask(rows, span, self.names.folders(id))))
    }

    /// Those of the rows that match.
    fn test(&self, node: &Node, rows: &Rows, block: &mut Block<'_>) -> io::Result<Rows> {
        let mut found = [0; WORDS];
        if *rows == found {
            return Ok(found);
        }
        match node {
            Node::Folders => found = both(rows, self.names.folders(block.id)),
            Node::Names(at) => {
                let bits = &self.bits[*at];
                if self.filter.names[*at].folders {
                    let folders = both(&[u64::MAX; WORDS], self.names.folders(block.id));
                    let codes = self.names.folder_codes(block.id);
                    for (i, &code) in each(&folders).zip(codes) {
                        found[i / 64] |= bits.has(code) << (i % 64);
                    }
                    return Ok(both(&found, rows));
                }
                for (i, codes) in block.codes.chunks(64).enumerate() {
                    if rows[i] == 0 {
                        continue;
                    }
                    let mut word = 0;
                    for (j, &code) in codes.iter().enumerate() {
                        word |= bits.has(code) << j;
                    }
                    found[i] = word & rows[i];
                }
            }
            Node::Size(range) => {
                let sizes = self.names.sizes(block.id);
                for (i, sizes) in sizes.chunks(64).enumerate() {
                    let mut word = 0;
                    for (j, size) in sizes.iter().enumerate() {
                        word |= u64::from(range.contains(size)) << j;
                    }
                    found[i] = word & rows[i];
                }
            }
            Node::Path(at) => match self.paths(*at, rows, block) {
                Some(rows) => found = rows,
                None => block.unknown = true,
            },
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

    /// Those of the rows whose path matches. `None` if only the text of the
    /// paths can tell.
    fn paths(&self, at: usize, rows: &Rows, block: &Block<'_>) -> Option<Rows> {
        let PathTest { steps, names } = &self.filter.paths[at];
        let depths = self.names.depths(block.id)?;
        // The state of the last directory seen at each depth.
        let mut states = [0; u8::MAX as usize + 1];
        states[0] = self.root?[at];
        let above = usize::from(depths[0]) - 1;
        if above != 0 {
            let path = self.segment.first_key_start(block.id, above).ok()?;
            for (i, name) in path.to_str()?.split('\\').enumerate() {
                states[i + 1] = steps.next(states[i], steps.hits(name));
            }
        }
        let hit = |test: &Option<usize>, code| test.is_none_or(|at| self.bits[at].has(code) != 0);
        let last = names.len() - 1;
        let mut found = [0; WORDS];
        let folders = both(&[u64::MAX; WORDS], self.names.folders(block.id));
        for (word, (rows, folders)) in rows.iter().zip(&folders).enumerate() {
            let mut rest = rows | folders;
            while rest != 0 {
                let bit = rest.trailing_zeros();
                rest &= rest - 1;
                let i = word * 64 + bit as usize;
                let (code, depth) = (block.codes[i], usize::from(depths[i]));
                let parent = states[depth - 1];
                let matches = if folders >> bit & 1 != 0 {
                    let hits = names.iter().enumerate();
                    let hits = hits.fold(0, |all, (i, test)| all | u64::from(hit(test, code)) << i);
                    let state = steps.next(parent, hits);
                    states[depth] = state;
                    steps.matches(parent, state, true)
                } else {
                    steps.file_matches(parent, || hit(&names[last], code))
                };
                found[word] |= u64::from(matches) << bit;
            }
            found[word] &= rows;
        }
        Some(found)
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
    roots: Vec<Option<Answer>>,
}

/// For one root.
struct Answer {
    column: Arc<Column>,
    bits: NameBits,
    /// See `Tester::root`.
    states: Option<Vec<u64>>,
}

/// What is known about the rows of a block.
pub(super) enum Known<'a> {
    Nothing,
    Empty,
    Rows(&'a Mask),
}

/// The best matches of a segment, and the number of all.
#[derive(Default)]
pub(super) struct Page {
    pub count: usize,
    /// With as much of the record as puts them in order.
    pub rows: Vec<(u32, Option<Entry>)>,
    /// To find the best files, a search has to read the records of all.
    pub records: bool,
}

impl Lookup {
    /// Tests all names, unless earlier searches already know the blocks that
    /// this one has to look at. Also returns those, for roots with a segment.
    pub fn new(
        roots: &Arc<[OwnedRoot]>,
        filter: Filter,
        criteria: &Criteria,
    ) -> Result<(Arc<Self>, Vec<Option<BlockFilter>>), Error> {
        let mut jobs = Vec::new();
        let mut found = Vec::with_capacity(roots.len());
        let mut blocks = Vec::with_capacity(roots.len());
        for (at, owner) in roots.iter().enumerate() {
            let Some(segment) = owner.entries.disk_snapshot().map(|disk| &disk.segment) else {
                found.push(None);
                blocks.push(None);
                continue;
            };
            let Some(names) = segment.names() else {
                found.push(None);
                blocks.push(Some(criteria.blocks(segment, &owner.root)));
                continue;
            };
            let root = owner.root.path.as_path();
            let column = if filter.paths.is_empty() {
                segment.columns.column(&filter.key, names.blocks())
            } else {
                let key = format!("{}{root:?}", filter.key);
                segment.columns.column(&key, names.blocks())
            };
            let todo = if !filter.exact {
                criteria.blocks(segment, &owner.root)
            } else if let Some(whole) = column.whole.get() {
                BlockFilter::Blocks(whole.scans.clone())
            } else {
                // The names in memory do without the index of the segment.
                let todo = filter.expr.within(segment, root);
                if todo != BlockFilter::All {
                    let mut inside = vec![false; names.blocks()];
                    for id in todo.runs(names.blocks(), usize::MAX / 2).flatten() {
                        inside[id] = true;
                    }
                    for (slot, inside) in column.blocks.iter().zip(inside) {
                        if !inside {
                            let _ = slot.set(None);
                        }
                    }
                }
                todo
            };
            let mut bits = Vec::new();
            if todo
                .runs(names.blocks(), usize::MAX / 2)
                .flatten()
                .any(|id| column.blocks[id].get().is_none() && !names.wide(id))
            {
                jobs.extend((0..names.parts()).map(|part| (at, part)));
                let tests = filter.names.iter();
                bits.extend(tests.map(|_| segment.columns.bits(names.words())));
            }
            let states = root
                .to_str()
                .filter(|root| !root.contains('/'))
                .map(|root| {
                    let root = root.strip_suffix('\\').unwrap_or(root);
                    let state = |test: &PathTest| {
                        let steps = &test.steps;
                        let next = |state, name| steps.next(state, steps.hits(name));
                        root.split('\\').fold(steps.start(), next)
                    };
                    filter.paths.iter().map(state).collect()
                });
            blocks.push(Some(todo));
            found.push(Some(Answer {
                column,
                bits,
                states,
            }));
        }
        let lookup = Arc::new(Self {
            filter,
            roots: found,
        });
        if jobs.is_empty() || lookup.filter.names.is_empty() {
            return Ok((lookup, blocks));
        }
        // A part has few names of directories.
        let few = lookup.filter.names.iter().all(|test| test.folders);
        let workers = workers(jobs.len() / if few { 4 } else { 1 });
        let (shared, roots, next) = (lookup.clone(), roots.clone(), AtomicUsize::new(0));
        QueryPool::run(workers, move || {
            let mut lower = Vec::new();
            // Regular expressions share their scratch space between threads.
            let tests = shared.filter.names.clone();
            while let Some(&(at, part)) = jobs.get(next.fetch_add(1, AtomicOrdering::Relaxed)) {
                if let Some(answer) = &shared.roots[at]
                    && let Some(disk) = roots[at].entries.disk_snapshot()
                    && let Some(names) = disk.segment.names()
                {
                    for (test, bits) in tests.iter().zip(&answer.bits) {
                        let needles = test.needles.as_ref();
                        let matches = |raw: &_, lower: &_, hit| {
                            if test.literal && hit {
                                0b11
                            } else {
                                test.matches(Text { raw, lower })
                            }
                        };
                        let bits = &bits.words;
                        names.select(part, test.folders, needles, &mut lower, bits, matches);
                    }
                }
            }
        })?;
        Ok((lookup, blocks))
    }

    /// The rows of a column are all matches, not just candidates.
    pub fn exact(&self) -> bool {
        self.filter.exact
    }

    pub fn known(&self, at: usize, id: usize) -> Known<'_> {
        let slot = self.roots[at].as_ref();
        match slot.and_then(|answer| answer.column.blocks[id].get()) {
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
        if let (Some(answer), Some(names)) = (&self.roots[at], segment.names())
            && answer.column.blocks[id].get().is_none()
        {
            let tester = Tester {
                segment,
                filter: &self.filter,
                names,
                bits: &answer.bits,
                root: answer.states.as_deref(),
            };
            if let Some(found) = tester.fill(id, records)? {
                let _ = answer.column.blocks[id].set(found);
            }
        }
        Ok(self.known(at, id))
    }

    /// The blocks with a match, once a search has been through all of them.
    pub fn matched(&self, at: usize) -> BlockFilter {
        let answer = self.roots[at].as_ref();
        BlockFilter::Blocks(answer.map_or(Vec::new(), |a| a.column.whole().blocks.clone()))
    }

    /// The matches in all blocks that need no scan, and those of them that
    /// can be among the first `keep`. Only once a search has been through all
    /// blocks.
    pub fn page(
        &self,
        at: usize,
        disk: &DiskSnapshot,
        request: &Request,
        keep: usize,
    ) -> Option<Page> {
        let mut page = Page::default();
        let (Some(answer), Some(names)) = (&self.roots[at], disk.segment.names()) else {
            return Some(page);
        };
        let column = &*answer.column;
        let whole = column.whole();
        let mut files = whole.files;
        page.count = whole.count;
        for (id, hidden) in disk.delta.hidden_blocks() {
            if let Some(mask) = column.mask(id) {
                let edited = both(&mask.rows, hidden);
                let all = count(&edited);
                page.count -= all;
                files -= all - count(&both(&edited, names.folders(id)));
            }
        }
        let rows =
            |id: usize| -> Option<Rows> { Some(column.mask(id)?.without(disk.delta.hidden(id))) };
        let reverse = request.reverse;
        let (order, wanted) = match request.sort {
            Sort::Path => {
                let ids = whole.blocks.iter().map(|id| *id as usize);
                let mut add = |id: usize| -> Option<bool> {
                    let known = page.rows.len();
                    let rows = rows(id)?;
                    let rows = each(&rows).map(|i| ((id * BLOCK_SIZE + i) as u32, None));
                    page.rows.extend(rows);
                    if reverse {
                        page.rows[known..].reverse();
                    }
                    Some(page.rows.len() < keep)
                };
                // Rows are in path order.
                if reverse {
                    for id in ids.rev() {
                        if !add(id)? {
                            break;
                        }
                    }
                } else {
                    for id in ids {
                        if !add(id)? {
                            break;
                        }
                    }
                }
                page.rows.truncate(keep);
                return Some(page);
            }
            Sort::Name => (Order::Name, page.count),
            Sort::Size => (Order::Size, files),
            Sort::Modified => (Order::Modified, page.count),
            Sort::Created => (Order::Created, page.count),
        };
        let wanted = wanted.min(keep);
        let kind = match whole.files {
            0 => Kind::Folders,
            files if files == whole.count => Kind::Files,
            _ => Kind::Both,
        };
        // A few matches are not likely to have the first names of all.
        let share = page.count.saturating_mul(fronts::LENGTH) / names.count(kind).max(1);
        if wanted != 0 && (request.sort != Sort::Name || share >= wanted / 2) {
            for (value, row) in names.fronts.get(order, reverse, kind) {
                let (id, i) = (row as usize / BLOCK_SIZE, row as usize % BLOCK_SIZE);
                let bit = |rows: &Rows| rows[i / 64] >> (i % 64) & 1 != 0;
                if column.mask(id).is_some_and(|mask| bit(&mask.rows))
                    && !disk.delta.hidden(id).is_some_and(bit)
                {
                    page.rows.push((row, entry(order, value)));
                    if page.rows.len() == wanted {
                        break;
                    }
                }
            }
        }
        if page.rows.len() < wanted {
            page.rows.clear();
            if request.sort == Sort::Name {
                page.rows = self.names(names, column, disk, reverse, wanted)?;
            } else {
                page.records = true;
            }
        }
        if request.sort == Sort::Size && wanted < keep {
            // Directories come last, all in path order.
            let end = page.rows.len() + (keep - wanted).min(page.count - files);
            for &id in &whole.blocks {
                if page.rows.len() >= end {
                    break;
                }
                let id = id as usize;
                let folders = both(&rows(id)?, names.folders(id));
                let rows = each(&folders).map(|i| (id * BLOCK_SIZE + i) as u32);
                page.rows.extend(rows.map(|row| (row, Some(FOLDER))));
            }
            page.rows.truncate(end);
        }
        Some(page)
    }

    /// The first `keep` matches by name, out of at least as many.
    fn names(
        &self,
        names: &Names,
        column: &Column,
        disk: &DiskSnapshot,
        reverse: bool,
        keep: usize,
    ) -> Option<Vec<(u32, Option<Entry>)>> {
        let key = |code| {
            let place = Names::place(code);
            if reverse { !place } else { place }
        };
        // The best name of each block, and the block.
        let mut blocks = Vec::new();
        for &id in &column.whole().blocks {
            let id = id as usize;
            let mask = column.mask(id)?;
            let mut best = key(if reverse { mask.names.1 } else { mask.names.0 });
            if let Some(hidden) = disk.delta.hidden(id) {
                let codes = names.codes(id)?;
                let rows = mask.without(Some(hidden));
                match each(&rows).map(|i| key(codes[i])).min() {
                    Some(first) => best = first,
                    None => continue,
                }
            }
            blocks.push((best, id));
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
            let rows = column.mask(id)?.without(disk.delta.hidden(id));
            best.extend(
                each(&rows)
                    .map(|i| (key(codes[i]), (id * BLOCK_SIZE + i) as u32))
                    .filter(|(key, _)| *key <= worst),
            );
        }
        if best.len() > keep {
            best.select_nth_unstable(keep - 1);
            best.truncate(keep);
        }
        Some(best.into_iter().map(|(_, row)| (row, None)).collect())
    }
}

/// Enough to compare directories by size.
const FOLDER: Entry = Entry {
    number: None,
    directory: true,
    size: 0,
    modified: None,
    created: None,
    attributes: 0,
};

/// Enough to compare a row in this order.
fn entry(order: Order, value: u64) -> Option<Entry> {
    let mut entry = Entry {
        directory: false,
        ..FOLDER
    };
    match order {
        Order::Name => return None,
        Order::Size => entry.size = value,
        Order::Modified => entry.modified = unpack_time(value),
        Order::Created => entry.created = unpack_time(value),
    }
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_in_use_outlive_the_ones_nobody_asks_for() {
        let cache = Cache::default();
        let first = cache.column("first", 3);
        assert_eq!(first.blocks.len(), 3);
        let _ = first.blocks[1].set(None);
        for i in 0..COLUMNS * 2 {
            cache.column(&i.to_string(), 3);
            assert!(Arc::ptr_eq(&cache.column("first", 3), &first));
        }
        assert_eq!(cache.columns.lock().unwrap().len(), COLUMNS);
        // Forgotten by now, so it starts over.
        let again = cache.column("0", 3);
        assert!(again.blocks.iter().all(|slot| slot.get().is_none()));
        for i in 0..COLUMNS {
            cache.column(&i.to_string(), 3);
        }
        assert!(cache.column("first", 3).blocks[1].get().is_none());
        assert!(first.blocks[1].get().is_some());
    }

    #[test]
    fn bitmaps_are_used_again_but_few_are_kept() {
        let cache = Cache::default();
        let bits: Vec<_> = (0..SPARE + 2).map(|_| cache.bits(8)).collect();
        let first = bits[0].words.as_ptr();
        drop(bits);
        assert_eq!(cache.spare.lock().unwrap().len(), SPARE);
        let bits: Vec<_> = (0..SPARE).map(|_| cache.bits(8)).collect();
        assert!(bits.iter().any(|bits| bits.words.as_ptr() == first));
        assert!(bits.iter().all(|bits| bits.words.len() == 8));
    }
}

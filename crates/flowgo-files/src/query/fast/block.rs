//! Each block keeps name order, with an ordinal back to the authoritative
//! path order. No Entry or absolute path is copied during the initial build.
use super::*;

pub(super) const COUNT: usize = 32768;
const SKIP: usize = 128;
const DIRECTORY: u32 = 1 << 31;
const MAX_COLUMN: usize = 32 * 1024 * 1024;

#[derive(Default)]
struct Column {
    text: String,
    ends: Vec<u32>,
}

impl Column {
    fn push(&mut self, text: &str) -> Option<()> {
        self.text.try_reserve(text.len()).ok()?;
        self.text.push_str(text);
        self.ends.push(self.text.len().try_into().ok()?);
        Some(())
    }
    fn get(&self, i: usize) -> &str {
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.text[start..self.ends[i] as usize]
    }
    fn bytes(&self) -> usize {
        self.text.capacity() + self.ends.capacity() * 4
    }
}

struct Parents {
    prefixes: Column,
    by_ordinal: Vec<u32>,
}

pub(super) struct Block {
    names: Column,
    indices: Vec<u32>,
    anchors: Vec<PathBuf>,
    parents: Lazy<Parents>,
    roman: [Lazy<Column>; 2],
}

impl Block {
    pub(super) fn build(chunk: &[(&PathBuf, &Entry)], remaining: usize) -> Option<Self> {
        let mut order = Vec::with_capacity(chunk.len());
        let mut anchors = Vec::with_capacity(chunk.len().div_ceil(SKIP));
        let mut bytes = 0;
        for (i, (path, entry)) in chunk.iter().enumerate() {
            let name = path.file_name()?.to_str()?;
            if i % SKIP == 0 {
                anchors.push((*path).clone());
            }
            bytes += name.len();
            order.push((name, i as u32, entry.directory));
        }
        if bytes > remaining.min(MAX_COLUMN) {
            return None;
        }
        // For equal names the incoming BTreeMap order is the path tie-break.
        order.sort_unstable_by_key(|&(name, i, _)| (name, i));
        let mut names = Column {
            text: String::new(),
            ends: Vec::with_capacity(chunk.len()),
        };
        names.text.try_reserve_exact(bytes).ok()?;
        let mut indices = Vec::with_capacity(chunk.len());
        for (name, i, directory) in order {
            names.push(name)?;
            indices.push(if directory { i | DIRECTORY } else { i });
        }
        Some(Self {
            names,
            indices,
            anchors,
            parents: Lazy::default(),
            roman: Default::default(),
        })
    }

    pub(super) fn bytes(&self) -> usize {
        self.names.bytes()
            + self.indices.capacity() * 4
            + self.anchors.capacity() * size_of::<PathBuf>()
            + self.anchors.iter().map(|p| p.capacity()).sum::<usize>()
    }
    pub(super) fn len(&self) -> usize {
        self.indices.len()
    }
    pub(super) fn name(&self, i: usize) -> &str {
        self.names.get(i)
    }
    fn ordinal(&self, i: usize) -> usize {
        (self.indices[i] & !DIRECTORY) as usize
    }

    pub(super) fn entry<'a>(
        &self,
        snapshot: &'a Snapshot,
        i: usize,
    ) -> Option<(&'a PathBuf, &'a Entry)> {
        let row = self.ordinal(i);
        snapshot
            .range::<_, PathBuf>(&self.anchors[row / SKIP]..)
            .nth(row % SKIP)
    }

    fn romanized(&self, initials: bool, budget: &Budget, ticket: &Ticket) -> Option<&Column> {
        self.roman[initials as usize].get_or_build(|| {
            let mut col = Column {
                ends: Vec::with_capacity(self.indices.len()),
                ..Default::default()
            };
            col.text.try_reserve_exact(self.names.text.len()).ok()?;
            for i in 0..self.indices.len() {
                if i % 128 == 0
                    && (!ticket.current() || col.text.len() > budget.remaining().min(MAX_COLUMN))
                {
                    return None;
                }
                syntax::romanize(self.name(i), initials, &mut col.text);
                col.ends.push(col.text.len().try_into().ok()?);
            }
            if !ticket.current() {
                return None;
            }
            col.text.shrink_to_fit();
            budget.charge(col.bytes())?;
            Some(col)
        })
    }

    fn parents(&self, range: &Coverage, budget: &Budget, ticket: &Ticket) -> Option<&Parents> {
        self.parents.get_or_build(|| {
            let mut prefixes = Column::default();
            let mut by_ordinal = Vec::with_capacity(self.indices.len());
            let mut previous = None;
            let paths = range
                .entries
                .range::<_, PathBuf>(&self.anchors[0]..)
                .take(self.indices.len());
            for (i, (path, _)) in paths.enumerate() {
                if i % 128 == 0
                    && (!ticket.current() || prefixes.bytes() > budget.remaining().min(MAX_COLUMN))
                {
                    return None;
                }
                let name = path.file_name()?.to_str()?;
                // Compare raw prefixes, not Path equality, which normalizes
                // slashes. Full path patterns must see the original spelling.
                let parent = path.to_str()?.strip_suffix(name)?;
                if previous != Some(parent) {
                    let full = range.root.path.join(path);
                    let prefix = full.to_str()?.strip_suffix(name)?;
                    if !prefix.ends_with(['/', '\\']) {
                        return None;
                    }
                    prefixes.push(prefix)?;
                    previous = Some(parent);
                }
                by_ordinal.push((prefixes.ends.len() - 1).try_into().ok()?);
            }
            if by_ordinal.len() != self.indices.len() || !ticket.current() {
                return None;
            }
            prefixes.text.shrink_to_fit();
            budget.charge(prefixes.bytes() + by_ordinal.capacity() * 4)?;
            Some(Parents {
                prefixes,
                by_ordinal,
            })
        })
    }

    fn scan(
        &self,
        ticket: &Ticket,
        selection: Selection,
        mut matches: impl FnMut(usize) -> bool,
    ) -> Option<(usize, Vec<usize>)> {
        let mut rows = Vec::new();
        let mut count = 0;
        for i in 0..self.indices.len() {
            if i % 512 == 0 && !ticket.current() {
                return None;
            }
            let directory = self.indices[i] & DIRECTORY != 0;
            if (selection.category == Category::Files && directory)
                || (selection.category == Category::Folders && !directory)
            {
                continue;
            }
            if matches(i) {
                if rows.len() < selection.take {
                    rows.push(i);
                }
                count += 1;
            }
        }
        Some((count, rows))
    }

    pub(super) fn search(
        &self,
        expr: &Expr,
        range: &Coverage,
        budget: &Budget,
        ticket: &Ticket,
        selection: Selection,
    ) -> Option<(usize, Vec<usize>)> {
        match expr {
            Expr::All(items) if items.is_empty() && selection.category == Category::All => {
                let n = self.indices.len();
                Some((n, (0..n.min(selection.take)).collect()))
            }
            Expr::All(items) if items.is_empty() => self.scan(ticket, selection, |_| true),
            Expr::Name(re) => self.scan(ticket, selection, |i| re.is_match(self.name(i))),
            Expr::Path(re, component) => {
                let parents = self.parents(range, budget, ticket)?;
                let prefix = |i| parents.by_ordinal[self.ordinal(i)] as usize;
                if *component {
                    let mut hits = Vec::with_capacity(parents.prefixes.ends.len());
                    for i in 0..parents.prefixes.ends.len() {
                        if i % 512 == 0 && !ticket.current() {
                            return None;
                        }
                        hits.push(re.is_match(parents.prefixes.get(i)));
                    }
                    self.scan(ticket, selection, |i| {
                        hits[prefix(i)] || re.is_match(self.name(i))
                    })
                } else {
                    let mut full = String::new();
                    self.scan(ticket, selection, |i| {
                        full.clear();
                        full.push_str(parents.prefixes.get(prefix(i)));
                        full.push_str(self.name(i));
                        re.is_match(&full)
                    })
                }
            }
            Expr::Extension(exts) => self.scan(ticket, selection, |i| {
                if self.indices[i] & DIRECTORY != 0 {
                    return false;
                }
                let Some((stem, ext)) = self.names.get(i).rsplit_once('.') else {
                    return false;
                };
                if stem.is_empty() {
                    return false;
                }
                if ext.is_ascii() {
                    exts.iter().any(|v| v.eq_ignore_ascii_case(ext))
                } else {
                    exts.contains(&ext.to_lowercase())
                }
            }),
            Expr::Roman(term, initials) => {
                let roman = self.romanized(*initials, budget, ticket)?;
                self.scan(ticket, selection, |i| roman.get(i).contains(term))
            }
            _ => None,
        }
    }
}

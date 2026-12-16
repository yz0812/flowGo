//! Packed directory columns for bulk-built snapshots. Pages contain only data,
//! never links to other pages. Replacing a subtree can therefore release its
//! pages even if an old sibling is still in use.
use super::{END, OsStr, OsString, Parts, Row};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

// Each row contributes at most two distinct FILETIMEs. Each name reference
// uses a 22-bit byte offset and a 10-bit UTF-8 length. Exceptional directories
// use the editable representation, so these are not limits on the index.
const ROWS: usize = u16::MAX as usize / 2;
const NAME_BITS: u32 = 10;
const NAME_LIMIT: usize = 1 << NAME_BITS;
const BYTES: usize = 1 << (32 - NAME_BITS);

// Keep the three flags at the same positions as in Row. A typical file needs
// only its size and the archive attribute. Large sizes and unusual attribute
// masks use an out-of-line pair, preserving every bit.
const KIND_SHIFT: u32 = 27;
const VALUE: u32 = (1 << KIND_SHIFT) - 1;
const COMMON: [u32; 3] = [0, 0x10, 0x20];

struct Key {
    name: u32,
    info: u32,
}

#[derive(Default)]
struct Page {
    keys: Vec<Key>,
    names: String,
    dates: Vec<[u16; 2]>,
    times: Vec<u64>,
    exceptions: Vec<(u64, u32)>,
}

impl Page {
    fn name(&self, key: u32) -> &str {
        let start = (key >> NAME_BITS) as usize;
        let len = key as usize & (NAME_LIMIT - 1);
        &self.names[start..start + len]
    }

    fn properties(&self, i: usize) -> (u64, u32) {
        let info = self.keys[i].info;
        let value = info & VALUE;
        let kind = ((info & END) >> KIND_SHIFT) as usize;
        match COMMON.get(kind) {
            Some(&attributes) => (u64::from(value), attributes),
            None => self.exceptions[value as usize],
        }
    }

    fn row(&self, i: usize) -> Row {
        let info = self.keys[i].info;
        let (size, attributes) = self.properties(i);
        let [modified, created] = self.dates[i];
        Row {
            size,
            modified: self.times[modified as usize],
            created: self.times[created as usize],
            attributes,
            end: info & !END,
        }
    }
}

#[derive(Clone)]
pub(super) struct Plain {
    pub names: Box<str>,
    pub odd: Box<[(u32, OsString)]>,
    pub rows: Box<[Row]>,
}

#[derive(Clone)]
pub(super) struct Slice {
    page: Arc<OnceLock<Page>>,
    start: u16,
    len: u16,
}

impl Slice {
    fn page(&self) -> &Page {
        self.page
            .get()
            .expect("pages are sealed before publication")
    }
    fn index(&self, i: usize) -> usize {
        debug_assert!(i < self.len as usize);
        self.start as usize + i
    }
    fn expand(&self) -> Plain {
        let page = self.page();
        let mut names = String::new();
        let mut rows = Vec::with_capacity(self.len as usize);
        for i in 0..self.len as usize {
            let j = self.index(i);
            names.push_str(page.name(page.keys[j].name));
            let mut row = page.row(j);
            row.end |= names.len() as u32;
            rows.push(row);
        }
        Plain {
            names: names.into_boxed_str(),
            odd: Box::default(),
            rows: rows.into_boxed_slice(),
        }
    }
}

#[derive(Clone)]
pub(super) enum Columns {
    Packed(Slice),
    Editable(Box<Plain>),
}

impl Default for Columns {
    fn default() -> Self {
        Self::Editable(Box::new(Plain {
            names: Box::default(),
            odd: Box::default(),
            rows: Box::default(),
        }))
    }
}

impl Columns {
    pub fn len(&self) -> usize {
        match self {
            Self::Packed(s) => s.len as usize,
            Self::Editable(t) => t.rows.len(),
        }
    }
    pub fn name(&self, i: usize) -> &OsStr {
        match self {
            Self::Packed(s) => {
                let p = s.page();
                OsStr::new(p.name(p.keys[s.index(i)].name))
            }
            Self::Editable(t) => {
                if !t.odd.is_empty()
                    && let Ok(n) = t.odd.binary_search_by_key(&(i as u32), |x| x.0)
                {
                    return &t.odd[n].1;
                }
                let start = if i == 0 { 0 } else { t.rows[i - 1].end() };
                OsStr::new(&t.names[start..t.rows[i].end()])
            }
        }
    }
    pub fn text(&self, i: usize) -> Option<&str> {
        match self {
            Self::Packed(s) => {
                let p = s.page();
                Some(p.name(p.keys[s.index(i)].name))
            }
            Self::Editable(t) if t.odd.is_empty() => {
                let start = if i == 0 { 0 } else { t.rows[i - 1].end() };
                Some(&t.names[start..t.rows[i].end()])
            }
            Self::Editable(_) => self.name(i).to_str(),
        }
    }
    pub fn flags(&self, i: usize) -> u32 {
        match self {
            Self::Packed(s) => s.page().keys[s.index(i)].info & !END,
            Self::Editable(t) => t.rows[i].end & !END,
        }
    }
    pub fn size(&self, i: usize) -> u64 {
        match self {
            Self::Packed(s) => s.page().properties(s.index(i)).0,
            Self::Editable(t) => t.rows[i].size,
        }
    }
    pub fn row(&self, i: usize) -> Row {
        match self {
            Self::Packed(s) => s.page().row(s.index(i)),
            Self::Editable(t) => t.rows[i],
        }
    }
    pub fn edit(&mut self) -> &mut Plain {
        if let Self::Packed(s) = self {
            *self = Self::Editable(Box::new(s.expand()));
        }
        let Self::Editable(t) = self else {
            unreachable!()
        };
        t
    }
}

/// A page is shared across many small directories. Only the builder owns
/// the lookup tables. Neither table survives publication of the snapshot.
#[derive(Default)]
pub(super) struct Packer {
    current: Arc<OnceLock<Page>>,
    page: Page,
    names: HashMap<Box<str>, u32>,
    times: HashMap<u64, u16>,
}

impl Packer {
    pub fn seal(&mut self) {
        if self.page.keys.is_empty() {
            return;
        }
        let mut page = std::mem::take(&mut self.page);
        page.keys.shrink_to_fit();
        page.names.shrink_to_fit();
        page.dates.shrink_to_fit();
        page.times.shrink_to_fit();
        page.exceptions.shrink_to_fit();
        let previous = std::mem::take(&mut self.current);
        assert!(previous.set(page).is_ok());
        self.times.clear();
        self.names.clear();
    }

    fn time(&mut self, value: u64) -> u16 {
        *self.times.entry(value).or_insert_with(|| {
            let key = self.page.times.len() as u16;
            self.page.times.push(value);
            key
        })
    }

    fn name(&mut self, text: &str) -> u32 {
        if let Some(key) = self.names.get(text) {
            return *key;
        }
        let key = ((self.page.names.len() as u32) << NAME_BITS) | text.len() as u32;
        self.page.names.push_str(text);
        self.names.insert(text.into(), key);
        key
    }

    pub fn finish_dir(&mut self, parts: Parts) -> super::Dir {
        let Parts {
            names,
            odd,
            rows,
            extra,
            count,
        } = parts;
        let mut start = 0;
        let fits = rows.len() <= ROWS
            && names.len() <= BYTES
            && odd.is_empty()
            && rows.iter().all(|r| {
                let len = r.end() - start;
                start = r.end();
                len < NAME_LIMIT
            });
        let columns = if fits && !rows.is_empty() {
            if self.page.keys.len() + rows.len() > ROWS
                || self.page.names.len() + names.len() > BYTES
            {
                self.seal();
            }
            let slice = Slice {
                page: self.current.clone(),
                start: self.page.keys.len() as u16,
                len: rows.len() as u16,
            };
            let mut start = 0;
            for row in rows {
                let name = self.name(&names[start..row.end()]);
                start = row.end();
                let kind = COMMON.iter().position(|a| *a == row.attributes);
                let payload = match kind {
                    Some(k) if row.size <= u64::from(VALUE) => {
                        (k as u32) << KIND_SHIFT | row.size as u32
                    }
                    _ => {
                        let i = self.page.exceptions.len() as u32;
                        self.page.exceptions.push((row.size, row.attributes));
                        (3 << KIND_SHIFT) | i
                    }
                };
                self.page.keys.push(Key {
                    name,
                    info: row.end & !END | payload,
                });
                let times = [self.time(row.modified), self.time(row.created)];
                self.page.dates.push(times);
            }
            Columns::Packed(slice)
        } else {
            Columns::Editable(Box::new(Plain {
                names: names.into_boxed_str(),
                odd: odd.into_boxed_slice(),
                rows: rows.into_boxed_slice(),
            }))
        };
        super::Dir {
            columns,
            extra: extra.into_boxed_slice(),
            count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::PRESENT;

    fn dir(n: usize, name: &str) -> Parts {
        let mut parts = Parts::default();
        for i in 0..n {
            let row = Row {
                end: PRESENT,
                modified: 2 * i as u64 + 1,
                created: 2 * i as u64 + 2,
                ..Row::default()
            };
            let key = if n == 1 {
                name.to_owned()
            } else {
                format!("{name}{i:05}")
            };
            parts.append(OsStr::new(&key), row, None, None);
        }
        parts
    }

    #[test]
    fn repeated_names_and_times_are_local_to_the_page() {
        let mut p = Packer::default();
        let a = p.finish_dir(dir(1, "lib.rs"));
        let b = p.finish_dir(dir(1, "lib.rs"));
        assert_eq!(p.page.names, "lib.rs");
        assert_eq!(p.page.times, [1, 2]);
        p.seal();
        assert_eq!(a.name(0), b.name(0));
        assert_eq!(a.columns.row(0).created, 2);
    }

    #[test]
    fn page_limit_and_unusual_directories_never_truncate_fields() {
        let mut p = Packer::default();
        let full = p.finish_dir(dir(ROWS, "x"));
        let next = p.finish_dir(dir(1, "next"));
        let wide = p.finish_dir(dir(ROWS + 1, "wide"));
        let long = p.finish_dir(dir(1, &"x".repeat(NAME_LIMIT)));
        p.seal();
        assert!(matches!(full.columns, Columns::Packed(_)));
        assert_eq!(full.columns.row(ROWS - 1).created, 2 * ROWS as u64);
        assert_eq!(next.name(0), "next");
        assert!(matches!(wide.columns, Columns::Editable(_)));
        assert_eq!(wide.columns.row(ROWS).created, 2 * (ROWS + 1) as u64);
        assert!(matches!(long.columns, Columns::Editable(_)));
        assert_eq!(long.name(0).len(), NAME_LIMIT);
    }
}

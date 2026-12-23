//! The first rows of a segment in every order but that of their paths, which
//! rows are stored in. A search with many matches finds its page there and
//! need not compare them all.
use super::{
    format::META_RECORD_SIZE,
    reader::{meta_raw_date, meta_size},
};

/// Rows per order and kind. A search that matches one of these in forty finds
/// a usual page.
pub(crate) const LENGTH: usize = if cfg!(test) { 24 } else { 2048 };

#[derive(Clone, Copy)]
pub(crate) enum Order {
    /// The places of names, which compare like them.
    Name,
    /// Without directories, which have no size.
    Size,
    /// Packed times. Without rows that have none.
    Modified,
    Created,
}

/// Rows and what puts them in order: the lowest first, and equal ones in the
/// order of the rows.
#[derive(Default)]
struct Front {
    rows: Vec<(u64, u32)>,
    /// Whatever comes after this one is not among the first.
    last: Option<(u64, u32)>,
}

impl Front {
    fn offer(&mut self, rank: u64, row: u32) {
        if self.last.is_some_and(|last| (rank, row) > last) {
            return;
        }
        self.rows.push((rank, row));
        if self.rows.len() == LENGTH * 2 {
            self.cut();
        }
    }

    fn cut(&mut self) {
        if self.rows.len() > LENGTH {
            self.last = Some(*self.rows.select_nth_unstable(LENGTH - 1).1);
            self.rows.truncate(LENGTH);
        }
    }
}

/// Which rows a search is about.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Files,
    Folders,
    Both,
}

/// Upwards and downwards for each order, and files apart from directories.
#[derive(Default)]
pub(crate) struct Fronts([[Front; 2]; 8]);

impl Fronts {
    pub(super) fn offer(&mut self, order: Order, value: u64, row: u32, folder: bool) {
        let at = order as usize * 2;
        self.0[at][usize::from(folder)].offer(value, row);
        self.0[at + 1][usize::from(folder)].offer(!value, row);
    }

    /// `records` belong to the rows from `row` on.
    pub(super) fn learn(&mut self, row: u32, records: &[u8]) {
        for (row, record) in (row..).zip(records.as_chunks::<META_RECORD_SIZE>().0) {
            let folder = record[META_RECORD_SIZE - 1] != 0;
            if !folder {
                self.offer(Order::Size, meta_size(record), row, false);
            }
            for (order, created) in [(Order::Modified, false), (Order::Created, true)] {
                let time = meta_raw_date(record, created);
                if time != 0 {
                    self.offer(order, time, row, folder);
                }
            }
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        let others = other.0.into_iter().flatten();
        for (all, other) in self.0.iter_mut().flatten().zip(others) {
            all.rows.extend(other.rows);
            all.cut();
        }
    }

    pub(super) fn sort(&mut self) {
        for front in self.0.iter_mut().flatten() {
            front.rows.sort_unstable();
            front.rows.shrink_to_fit();
        }
    }

    /// The first rows, as far as known, each with the value that puts it
    /// there.
    pub fn get(&self, order: Order, reverse: bool, kind: Kind) -> impl Iterator<Item = (u64, u32)> {
        let [files, folders] = &self.0[order as usize * 2 + usize::from(reverse)];
        let wanted = [
            (files, kind != Kind::Folders),
            (folders, kind != Kind::Files),
        ];
        let mut rest = wanted.map(|(front, wanted)| if wanted { &front.rows[..] } else { &[] });
        // Nobody knows what follows a full list.
        let full = rest.map(|rows| rows.len() >= LENGTH);
        std::iter::from_fn(move || {
            let [a, b] = [rest[0].first(), rest[1].first()];
            if (a.is_none() && full[0]) || (b.is_none() && full[1]) {
                return None;
            }
            let second = a.is_none_or(|a| b.is_some_and(|b| b < a));
            let (&(rank, row), more) = rest[usize::from(second)].split_first()?;
            rest[usize::from(second)] = more;
            Some((if reverse { !rank } else { rank }, row))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fronts_hold_the_first_rows_both_ways() {
        // Many equal values, split between two threads. The directories are
        // few enough to keep them all.
        let values: Vec<u64> = (0..400).map(|i| i * 7919 % 37).collect();
        let folder = |row: u32| row.is_multiple_of(23);
        let mut halves = [Fronts::default(), Fronts::default()];
        for (row, &value) in (0..).zip(&values) {
            halves[row as usize / 50 % 2].offer(Order::Size, value, row, folder(row));
        }
        let [mut all, other] = halves;
        all.merge(other);
        all.sort();
        for reverse in [false, true] {
            for (kind, least) in [
                (Kind::Files, LENGTH),
                (Kind::Folders, 18),
                (Kind::Both, LENGTH),
            ] {
                let mut sorted: Vec<_> = (0..)
                    .zip(&values)
                    .map(|(row, &v)| (v, row))
                    .filter(|&(_, row)| {
                        kind == Kind::Both || folder(row) == (kind == Kind::Folders)
                    })
                    .collect();
                sorted.sort_by_key(|&(v, row)| (if reverse { !v } else { v }, row));
                let found: Vec<_> = all.get(Order::Size, reverse, kind).collect();
                assert!(found.len() >= least);
                assert_eq!(found, sorted[..found.len()]);
                assert_eq!(all.get(Order::Name, reverse, kind).count(), 0);
            }
        }
    }
}

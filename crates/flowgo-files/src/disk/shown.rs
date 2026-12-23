//! The rows on the first page of a search for everything, for all files or for
//! all directories, in each order. Reading these from the file takes longer
//! than finding them.
use super::{
    format::{BLOCK_SIZE, META_RECORD_SIZE},
    fronts::{Kind, LENGTH, Order},
    names::{Names, parallel},
    reader::{DiskSegment, decode_meta},
};
use crate::Entry;
use std::{
    io,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Rows per page. The most that a window or a tool asks for by default.
const PAGE: usize = if cfg!(test) { 3 } else { 250 };
const THREADS: usize = 4;

type Row = (u32, PathBuf, Entry);

/// In the order of the rows.
#[derive(Default)]
pub(super) struct Shown(Box<[Row]>);

impl Shown {
    pub fn read(segment: &DiskSegment, names: &Names) -> io::Result<Self> {
        // The first files and the first directories. One of these pages, or
        // both together, start with the first rows of any kind.
        let mut rows = Vec::new();
        for reverse in [false, true] {
            for kind in [Kind::Files, Kind::Folders] {
                for order in [Order::Name, Order::Size, Order::Modified, Order::Created] {
                    let front = names.fronts.get(order, reverse, kind);
                    rows.extend(front.take(PAGE).map(|(_, row)| row));
                }
            }
        }
        let is_folder = |row: &u32| {
            let (block, at) = (*row as usize / BLOCK_SIZE, *row as usize % BLOCK_SIZE);
            let word = names.folders(block).get(at / 64).copied();
            word.unwrap_or(0) >> (at % 64) & 1 != 0
        };
        for folder in [false, true] {
            let all = 0..segment.row_count() as u32;
            let wanted = |row: &u32| is_folder(row) == folder;
            rows.extend(all.clone().take(LENGTH).filter(wanted).take(PAGE));
            rows.extend(all.rev().take(LENGTH).filter(wanted).take(PAGE));
        }
        rows.sort_unstable();
        rows.dedup();

        let blocks = rows.chunk_by(|a, b| *a as usize / BLOCK_SIZE == *b as usize / BLOCK_SIZE);
        let blocks = Mutex::new(blocks);
        let shown = Mutex::new(Vec::with_capacity(rows.len()));
        parallel(THREADS, || {
            let mut found = Vec::new();
            let mut records = Vec::new();
            loop {
                let next = blocks.lock().unwrap().next();
                let Some(rows) = next else {
                    shown.lock().unwrap().append(&mut found);
                    return Ok(());
                };
                read_rows(segment, names, rows, &mut records, &mut found)?;
            }
        })?;
        let mut shown = shown.into_inner().unwrap();
        shown.sort_unstable_by_key(|(row, ..)| *row);
        Ok(Self(shown.into()))
    }

    pub fn get(&self, row: u32) -> Option<(&Path, &Entry)> {
        let at = self.0.binary_search_by_key(&row, |(row, ..)| *row).ok()?;
        let (_, path, entry) = &self.0[at];
        Some((path, entry))
    }
}

/// `rows` of one block, in order.
fn read_rows(
    segment: &DiskSegment,
    names: &Names,
    rows: &[u32],
    records: &mut Vec<u8>,
    found: &mut Vec<Row>,
) -> io::Result<()> {
    let (first, last) = (rows[0], rows[rows.len() - 1]);
    segment.read_meta_range(first, (last - first) as usize + 1, records)?;
    let records = records.as_chunks::<META_RECORD_SIZE>().0;
    for &row in rows {
        if let Some(path) = names.path(segment, row) {
            found.push((row, path, decode_meta(&records[(row - first) as usize])?));
        }
    }
    Ok(())
}

//! The distinct names of a segment in memory. Four out of five files share
//! their name with another one, so a search tests each name once and then
//! only looks up which rows carry it. Names are stored in byte order: their
//! numbers compare like the names themselves.
//!
//! Derived from the blocks when a segment is opened or written. Nothing of
//! it is stored on disk.
use super::{
    format::{BLOCK_SIZE, META_RECORD_SIZE},
    fronts::{Fronts, Kind, Order},
    reader::{DiskSegment, meta_size},
    scan::{Needles, RowScan},
    zones::Zones,
};
use std::{
    cmp::Ordering,
    io,
    ops::{ControlFlow, Range},
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering},
    },
};

/// Blocks per unit of work while reading. More rows find more duplicates,
/// but every thread buffers this many blocks.
const RUN: usize = if cfg!(test) { 2 } else { 64 };
/// Names per part before duplicates in different runs are merged.
const PART: usize = if cfg!(test) { 1 << 8 } else { 1 << 15 };
/// Names searched at once. Fits the cache along with its lowered copy.
const CHUNK: usize = if cfg!(test) { 100 } else { 64 * 1024 };
/// Codes per name: one for files and one for directories.
const KINDS: u32 = 2;
/// Bits of different parts never share a word.
const ALIGN: u32 = u64::BITS / KINDS;
/// Volumes are opened side by side.
const MAX_THREADS: usize = 8;
/// Not the code of any size.
pub(crate) const DIRECTORY: u16 = u16::MAX;

/// Monotone size code with ten significant bits. The low bit distinguishes
/// a representable value from the gap after it, including at powers of two.
fn size_code(size: u64) -> u16 {
    let shift = 54u32.saturating_sub(size.leading_zeros());
    let head = (size >> shift) as u16;
    let tail = u16::from((u64::from(head) << shift) != size);
    ((shift as u16 * 512 + head) << 1) | tail
}

/// The codes of all sizes in a range, and whether no other size has them.
pub(crate) fn size_codes(low: u64, high: u64) -> (Range<u16>, bool) {
    let (a, b) = (size_code(low), size_code(high));
    let exact =
        (low == 0 || size_code(low - 1) != a) && (high == u64::MAX || size_code(high + 1) != b);
    (a..b + 1, exact)
}

/// Texts back to back. Text `i` starts where the one before it ends.
#[derive(Default)]
struct Texts {
    bytes: Vec<u8>,
    ends: Vec<u32>,
}

impl Texts {
    fn len(&self) -> usize {
        self.ends.len()
    }

    fn start(&self, i: usize) -> usize {
        i.checked_sub(1).map_or(0, |last| self.ends[last] as usize)
    }

    fn get(&self, i: usize) -> &[u8] {
        &self.bytes[self.start(i)..self.ends[i] as usize]
    }

    fn push(&mut self, text: &[u8]) -> io::Result<()> {
        self.bytes.extend_from_slice(text);
        let end = u32::try_from(self.bytes.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
        self.ends.push(end);
        Ok(())
    }

    fn shrink(&mut self) {
        self.bytes.shrink_to_fit();
        self.ends.shrink_to_fit();
    }

    /// The number of texts in byte order before `text`.
    fn before(&self, text: &[u8]) -> usize {
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let mid = (low + high) / 2;
            if self.get(mid) < text {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }
}

/// The first bytes as a number that compares like them.
fn head(text: &[u8]) -> u64 {
    if let Some(word) = text.first_chunk::<8>() {
        return u64::from_be_bytes(*word);
    }
    let mut word = [0; 8];
    word[..text.len()].copy_from_slice(text);
    u64::from_be_bytes(word)
}

struct Part {
    /// The number of the first name.
    first: u32,
    texts: Texts,
    /// Once more the names that directories have. They are few, and many
    /// searches are for directories only.
    folders: Texts,
    /// Where these are in `texts`.
    places: Vec<u32>,
}

pub(crate) struct Names {
    parts: Vec<Part>,
    /// The code of each row: twice the number of its name, plus one for a
    /// directory.
    rows: Vec<u32>,
    /// The size code of each row, or `DIRECTORY`.
    sizes: Vec<u16>,
    /// The number of components in the path of each row. All zero in a block
    /// where rows add more than their own name to the path before them.
    depths: Vec<u8>,
    /// One bit per row, set for directories.
    folders: Vec<u64>,
    /// Once more the codes of the rows that are directories, close together.
    folder_rows: Vec<u32>,
    /// Where those of each block end.
    folder_ends: Vec<u32>,
    /// The codes in each block.
    bounds: Vec<Bounds>,
    /// The first rows in each order.
    pub fronts: Fronts,
    /// Blocks with a name that is not Unicode, in order.
    wide: Vec<u32>,
}

/// The first and the last code. Out of order if there is none.
pub(crate) type Span = (u32, u32);
pub(crate) const NO_CODES: Span = (u32::MAX, 0);

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub files: Span,
    pub folders: Span,
}

impl Names {
    /// Read all blocks of a segment. Also returns their column bounds.
    pub(super) fn read(segment: &DiskSegment) -> io::Result<(Self, Zones)> {
        let count = segment.row_count();
        let mut rows = vec![0; count];
        let mut sizes = vec![0; count];
        let mut depths = vec![0; count];
        let zones = Zones::default();
        let runs = segment.block_count().div_ceil(RUN);
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get() / 2)
            .clamp(1, MAX_THREADS.min(runs.max(1)));

        // Distinct names of each run, in order. Rows refer to those for now.
        let work = Mutex::new(
            rows.chunks_mut(RUN * BLOCK_SIZE)
                .zip(sizes.chunks_mut(RUN * BLOCK_SIZE))
                .zip(depths.chunks_mut(RUN * BLOCK_SIZE))
                .enumerate(),
        );
        let locals: Vec<OnceLock<Local>> = (0..runs).map(|_| OnceLock::new()).collect();
        let fronts = Mutex::new(Fronts::default());
        parallel(threads, || {
            let mut reader = Reader::default();
            loop {
                let next = work.lock().unwrap().next();
                let Some((run, ((rows, sizes), depths))) = next else {
                    fronts.lock().unwrap().merge(reader.fronts);
                    return Ok(());
                };
                let columns = Columns {
                    rows,
                    sizes,
                    depths,
                };
                let local = reader.run(segment, run, columns, &zones)?;
                let _ = locals[run].set(local);
            }
        })?;
        let locals: Vec<Local> = locals
            .into_iter()
            .filter_map(OnceLock::into_inner)
            .collect();
        if locals.len() != runs {
            return Err(io::ErrorKind::InvalidData.into());
        }

        // Cut all runs at the same names. Each piece merges on its own.
        let bounds = bounds(&locals);
        let cuts: Vec<Vec<usize>> = locals
            .iter()
            .map(|local| {
                let inner = bounds.iter().map(|name| local.texts.before(name));
                std::iter::once(0)
                    .chain(inner)
                    .chain([local.texts.len()])
                    .collect()
            })
            .collect();
        let merged: Vec<OnceLock<(Texts, Vec<u32>)>> =
            (0..=bounds.len()).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        parallel(threads, || {
            loop {
                let at = next.fetch_add(1, AtomicOrdering::Relaxed);
                let Some(slot) = merged.get(at) else {
                    return Ok(());
                };
                let _ = slot.set(merge(&locals, &cuts, at)?);
            }
        })?;
        let wide = locals.iter().flat_map(|l| l.wide.iter().copied()).collect();
        drop(locals);
        let mut parts = Vec::with_capacity(merged.len());
        let mut numbers = Vec::with_capacity(merged.len());
        let mut first = 0u32;
        for slot in merged {
            let (texts, ids) = slot.into_inner().ok_or(io::ErrorKind::InvalidData)?;
            let len = u32::try_from(texts.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
            numbers.push(ids);
            parts.push(Part {
                first,
                texts,
                folders: Texts::default(),
                places: Vec::new(),
            });
            first = first
                .checked_add(len)
                .and_then(|end| end.checked_next_multiple_of(ALIGN))
                .filter(|end| end.checked_mul(KINDS).is_some())
                .ok_or(io::ErrorKind::FileTooLarge)?;
        }

        // Number the names of each run across the segment, and note which
        // ones directories have.
        let mut shared = Vec::new();
        shared.resize_with(first as usize / 64 + 1, AtomicU64::default);
        let mut folders = vec![0u64; count.div_ceil(64)];
        let empty = Bounds {
            files: NO_CODES,
            folders: NO_CODES,
        };
        let mut bounds = vec![empty; segment.block_count()];
        let work = Mutex::new(
            rows.chunks_mut(RUN * BLOCK_SIZE)
                .zip(folders.chunks_mut(RUN * BLOCK_SIZE / 64))
                .zip(bounds.chunks_mut(RUN))
                .enumerate(),
        );
        let found: Vec<OnceLock<Vec<u32>>> = (0..runs).map(|_| OnceLock::new()).collect();
        parallel(threads, || {
            let mut map = Vec::new();
            let mut first_names = Fronts::default();
            loop {
                let next = work.lock().unwrap().next();
                let Some((run, ((rows, folders), bounds))) = next else {
                    fronts.lock().unwrap().merge(first_names);
                    return Ok(());
                };
                let mut found_here = Vec::new();
                map.clear();
                for (part, (ids, spans)) in numbers.iter().zip(cuts[run].windows(2)).enumerate() {
                    // Earlier runs come first in the numbers of a part.
                    let skip: usize = cuts[..run].iter().map(|c| c[part + 1] - c[part]).sum();
                    let ids = &ids[skip..skip + spans[1] - spans[0]];
                    map.extend(ids.iter().map(|id| (parts[part].first + id) * KINDS));
                }
                for (n, (codes, word)) in rows.chunks_mut(64).zip(folders).enumerate() {
                    let bounds = &mut bounds[n * 64 / BLOCK_SIZE];
                    let first_row = (run * RUN * BLOCK_SIZE + n * 64) as u32;
                    for (i, code) in codes.iter_mut().enumerate() {
                        // A wide name has no number. Its block is not searched.
                        let Some(name) = map.get((*code / KINDS) as usize) else {
                            continue;
                        };
                        let folder = !code.is_multiple_of(KINDS);
                        *code = name + u32::from(folder);
                        let place = u64::from(Self::place(*code));
                        first_names.offer(Order::Name, place, first_row + i as u32, folder);
                        let span = if folder {
                            &mut bounds.folders
                        } else {
                            &mut bounds.files
                        };
                        *span = (span.0.min(*code), span.1.max(*code));
                        if folder {
                            *word |= 1 << i;
                            found_here.push(*code);
                            let place = Self::place(*code) as usize;
                            let (word, bit) = (&shared[place / 64], 1 << (place % 64));
                            if word.load(AtomicOrdering::Relaxed) & bit == 0 {
                                word.fetch_or(bit, AtomicOrdering::Relaxed);
                            }
                        }
                    }
                }
                let _ = found[run].set(found_here);
            }
        })?;
        let found: Vec<_> = found.into_iter().filter_map(OnceLock::into_inner).collect();
        let folder_rows = found.concat();
        drop(found);
        let mut end = 0;
        let folder_ends = folders
            .chunks(BLOCK_SIZE / 64)
            .map(|words| {
                end += words.iter().map(|word| word.count_ones()).sum::<u32>();
                end
            })
            .collect();
        let work = Mutex::new(parts.iter_mut());
        parallel(threads, || {
            loop {
                let Some(part) = work.lock().unwrap().next() else {
                    return Ok(());
                };
                for i in 0..part.texts.len() {
                    let place = part.first as usize + i;
                    let word = shared[place / 64].load(AtomicOrdering::Relaxed);
                    if word >> (place % 64) & 1 != 0 {
                        part.folders.push(part.texts.get(i))?;
                        part.places.push(i as u32);
                    }
                }
                part.folders.shrink();
                part.places.shrink_to_fit();
            }
        })?;
        let mut fronts = fronts.into_inner().unwrap();
        fronts.sort();
        Ok((
            Self {
                parts,
                rows,
                sizes,
                depths,
                folders,
                folder_rows,
                folder_ends,
                bounds,
                fronts,
                wide,
            },
            zones,
        ))
    }

    /// Separate units of work for `select`.
    pub fn parts(&self) -> usize {
        self.parts.len()
    }

    /// The number of bits that `select` needs, in words.
    pub fn words(&self) -> usize {
        self.parts.last().map_or(0, |p| {
            (p.first as usize + p.texts.len()).div_ceil(ALIGN as usize)
        })
    }

    /// Whether a name in the block is not Unicode.
    pub fn wide(&self, block_id: usize) -> bool {
        self.wide.binary_search(&(block_id as u32)).is_ok()
    }

    /// The code of each row of a block, unless it has a wide name.
    pub fn codes(&self, block_id: usize) -> Option<&[u32]> {
        if self.wide(block_id) {
            return None;
        }
        self.rows.chunks(BLOCK_SIZE).nth(block_id)
    }

    /// The place of the name among all names. Files and directories with the
    /// same name share it.
    pub fn place(code: u32) -> u32 {
        code / KINDS
    }

    /// Rows of this kind.
    pub fn count(&self, kind: Kind) -> usize {
        match kind {
            Kind::Files => self.rows.len() - self.folder_rows.len(),
            Kind::Folders => self.folder_rows.len(),
            Kind::Both => self.rows.len(),
        }
    }

    pub fn blocks(&self) -> usize {
        self.bounds.len()
    }

    pub fn bounds(&self, block_id: usize) -> Bounds {
        self.bounds[block_id]
    }

    /// The number of components in the path of each row of a block. `None` if
    /// the names of its rows alone do not lead to their paths.
    pub fn depths(&self, block_id: usize) -> Option<&[u8]> {
        let depths = self.depths.chunks(BLOCK_SIZE).nth(block_id)?;
        (*depths.first()? != 0).then_some(depths)
    }

    /// The size code of each row of a block. No size has that of a directory.
    pub fn sizes(&self, block_id: usize) -> &[u16] {
        self.sizes.chunks(BLOCK_SIZE).nth(block_id).unwrap_or(&[])
    }

    /// One bit per row of a block, set for directories.
    pub fn folders(&self, block_id: usize) -> &[u64] {
        let words = self.folders.chunks(BLOCK_SIZE / 64).nth(block_id);
        words.unwrap_or(&[])
    }

    /// The codes of the directories in a block, in the order of their rows.
    pub fn folder_codes(&self, block_id: usize) -> &[u32] {
        let start = block_id
            .checked_sub(1)
            .map_or(0, |last| self.folder_ends[last]);
        &self.folder_rows[start as usize..self.folder_ends[block_id] as usize]
    }

    /// The name that a code stands for.
    pub fn name(&self, code: u32) -> &[u8] {
        let id = code / KINDS;
        let part = &self.parts[self.parts.partition_point(|p| p.first <= id) - 1];
        part.texts.get((id - part.first) as usize)
    }

    /// The name of a row, unless a name in its block is wide.
    pub fn of_row(&self, row: u32) -> Option<&str> {
        let codes = self.codes(row as usize / BLOCK_SIZE)?;
        let name = self.name(*codes.get(row as usize % BLOCK_SIZE)?);
        std::str::from_utf8(name).ok()
    }

    /// The path of a row, unless only its block can tell.
    pub fn path(&self, segment: &DiskSegment, row: u32) -> Option<PathBuf> {
        let (block, at) = (row as usize / BLOCK_SIZE, row as usize % BLOCK_SIZE);
        let codes = self.codes(block)?;
        let depths = self.depths.chunks(BLOCK_SIZE).nth(block)?;
        let mut depth = usize::from(*depths.get(at)?);
        if depth == 0 {
            return None;
        }
        // The parent is the closest row before with one component less, and
        // so on. Parents in earlier blocks are part of the first path.
        let mut names = Vec::with_capacity(depth);
        for (&code, &found) in codes[..=at].iter().zip(&depths[..=at]).rev() {
            if usize::from(found) == depth {
                names.push(std::str::from_utf8(self.name(code)).ok()?);
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
        }
        let mut path = segment.first_key_start(block, depth).ok()?.into_os_string();
        for name in names.iter().rev() {
            if !path.is_empty() {
                path.push("\\");
            }
            path.push(name);
        }
        Some(path.into())
    }

    /// Set the bits of the names in a part that match, and clear all others.
    /// Only looks at names that contain a needle, if there are any, and with
    /// `folders` only at those of directories. `test` gets the name, its
    /// lowered bytes and whether it contains one, and returns a bit for files
    /// and one for directories.
    pub fn select(
        &self,
        part: usize,
        folders: bool,
        needles: Option<&Needles>,
        lower: &mut Vec<u8>,
        bits: &[AtomicU64],
        mut test: impl FnMut(&[u8], &[u8], bool) -> u64,
    ) {
        let part = &self.parts[part];
        let first = part.first as usize;
        let words = first / ALIGN as usize..(first + part.texts.len()).div_ceil(ALIGN as usize);
        for word in &bits[words] {
            word.store(0, AtomicOrdering::Relaxed);
        }
        let texts = if folders { &part.folders } else { &part.texts };
        let mut from = 0;
        while from < texts.len() {
            let base = texts.start(from);
            let more = &texts.ends[from..];
            let to = from
                + more
                    .partition_point(|&end| end as usize <= base + CHUNK)
                    .max(1);
            let raw = &texts.bytes[base..texts.ends[to - 1] as usize];
            lower.clear();
            lower.extend_from_slice(raw);
            lower.make_ascii_lowercase();
            let span = |i: usize| texts.start(i) - base..texts.ends[i] as usize - base;
            let mut visit = |i: usize, hit: bool| {
                let place = if folders { part.places[i] as usize } else { i };
                let code = (part.first as usize + place) * KINDS as usize;
                let word = &bits[code / 64];
                let span = span(i);
                let found = test(&raw[span.clone()], &lower[span], hit) << (code % 64);
                // No other thread writes to the words of this part.
                word.store(
                    word.load(AtomicOrdering::Relaxed) | found,
                    AtomicOrdering::Relaxed,
                );
            };
            let Some(needles) = needles else {
                (from..to).for_each(|i| visit(i, false));
                from = to;
                continue;
            };
            for finder in needles.finders() {
                let (mut i, mut pos) = (from, 0);
                while let Some(n) = finder.find(&lower[pos..]) {
                    let at = pos + n;
                    i = seek(&texts.ends, i, (base + at) as u32);
                    let end = texts.ends[i] as usize - base;
                    if at + finder.needle().len() > end {
                        // Part of one name and part of the next.
                        pos = at + 1;
                        continue;
                    }
                    visit(i, true);
                    pos = end;
                }
            }
            if !raw.is_ascii() && needles.check_other_scripts(raw) {
                for i in from..to {
                    if !raw[span(i)].is_ascii() {
                        visit(i, false);
                    }
                }
            }
            from = to;
        }
    }
}

/// The first text from `i` that ends after `pos`. Usually a close one.
fn seek(ends: &[u32], mut i: usize, pos: u32) -> usize {
    for _ in 0..4 {
        if ends[i] > pos {
            return i;
        }
        i += 1;
    }
    let mut step = 8;
    while ends.get(i + step).is_some_and(|&end| end <= pos) {
        i += step;
        step *= 2;
    }
    let near = &ends[i..(i + step + 1).min(ends.len())];
    i + near.partition_point(|&end| end <= pos)
}

/// Run `work` on the calling thread and on up to `threads - 1` others.
pub(super) fn parallel(threads: usize, work: impl Fn() -> io::Result<()> + Sync) -> io::Result<()> {
    std::thread::scope(|scope| {
        let others: Vec<_> = (1..threads)
            .map_while(|_| {
                std::thread::Builder::new()
                    .name("flowgo-names".into())
                    .spawn_scoped(scope, &work)
                    .ok()
            })
            .collect();
        let own = work();
        others
            .into_iter()
            .map(|t| {
                t.join()
                    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))
            })
            .fold(own, |all, part| all.and(part))
    })
}

/// The distinct names of one run in byte order.
struct Local {
    texts: Texts,
    wide: Vec<u32>,
}

const EMPTY: u32 = u32::MAX;

/// What to learn about the rows of one run.
struct Columns<'a> {
    rows: &'a mut [u32],
    sizes: &'a mut [u16],
    depths: &'a mut [u8],
}

/// Buffers that a thread reuses from run to run.
#[derive(Default)]
struct Reader {
    blocks: Vec<u8>,
    metadata: Vec<u8>,
    scan: RowScan,
    /// Hash table of indexes into `hashes`.
    slots: Vec<u32>,
    hashes: Vec<u32>,
    fronts: Fronts,
}

impl Reader {
    fn run(
        &mut self,
        segment: &DiskSegment,
        run: usize,
        columns: Columns<'_>,
        zones: &Zones,
    ) -> io::Result<Local> {
        let Columns {
            rows,
            sizes,
            depths,
        } = columns;
        let start = run * RUN;
        let end = (start + RUN).min(segment.block_count());
        let first_row = (start * BLOCK_SIZE) as u32;
        segment.read_meta_range(first_row, rows.len(), &mut self.metadata)?;
        for (size, record) in sizes
            .iter_mut()
            .zip(self.metadata.as_chunks::<META_RECORD_SIZE>().0)
        {
            let directory = record[META_RECORD_SIZE - 1] != 0;
            *size = if directory {
                DIRECTORY
            } else {
                size_code(meta_size(record))
            };
        }
        for (i, records) in self
            .metadata
            .chunks(META_RECORD_SIZE * BLOCK_SIZE)
            .enumerate()
        {
            zones.learn(segment.block_count(), start + i, records);
        }
        self.fronts.learn(first_row, &self.metadata);

        segment.read_block_run(start, end - start, &mut self.blocks)?;
        let mask = (rows.len() * 2).next_power_of_two() - 1;
        self.slots.clear();
        self.slots.resize(mask + 1, EMPTY);
        self.hashes.clear();
        let mut found = Texts::default();
        let mut wide = Vec::new();
        let columns = rows
            .chunks_mut(BLOCK_SIZE)
            .zip(depths.chunks_mut(BLOCK_SIZE));
        for (block_id, (rows, depths)) in (start..end).zip(columns) {
            let raw = segment
                .block_slice_in_run(start, block_id, &self.blocks)
                .filter(|raw| raw.get(..2) == Some(&(rows.len() as u16).to_le_bytes()[..]))
                .ok_or(io::ErrorKind::InvalidData)?;
            let mut nested = true;
            let flow = self.scan.all(block_id, raw, &mut |row| {
                let at = row.row_id as usize % BLOCK_SIZE;
                let (code, depth) = (&mut rows[at], &mut depths[at]);
                *depth = row.depth().try_into().unwrap_or(0);
                nested &= *depth != 0 && (at == 0 || row.nested);
                if row.wide() {
                    *code = EMPTY;
                    if wide.last() != Some(&(block_id as u32)) {
                        wide.push(block_id as u32);
                    }
                    return Ok(ControlFlow::<()>::Continue(()));
                }
                let name = row.bytes();
                let hash = hash(name);
                let mut slot = hash as usize & mask;
                let id = loop {
                    let id = self.slots[slot];
                    if id == EMPTY {
                        let id = found.len() as u32;
                        std::str::from_utf8(name).map_err(|_| io::ErrorKind::InvalidData)?;
                        found.push(name)?;
                        self.hashes.push(hash);
                        self.slots[slot] = id;
                        break id;
                    }
                    if self.hashes[id as usize] == hash && found.get(id as usize) == name {
                        break id;
                    }
                    slot = (slot + 1) & mask;
                };
                *code = id * KINDS + u32::from(row.directory);
                Ok(ControlFlow::Continue(()))
            })?;
            debug_assert!(flow.is_continue());
            if !nested {
                depths.fill(0);
            }
        }

        // Put the names in order and renumber the rows.
        let mut order: Vec<(u64, u32)> = (0..found.len())
            .map(|id| (head(found.get(id)), id as u32))
            .collect();
        order.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| found.get(a.1 as usize).cmp(found.get(b.1 as usize)))
        });
        let mut texts = Texts {
            bytes: Vec::with_capacity(found.bytes.len()),
            ends: Vec::with_capacity(found.len()),
        };
        // The hashes are done with.
        let place = &mut self.hashes;
        for (i, (_, id)) in order.iter().enumerate() {
            place[*id as usize] = i as u32;
            texts.push(found.get(*id as usize))?;
        }
        for code in rows {
            if *code != EMPTY {
                *code = place[(*code / KINDS) as usize] * KINDS + *code % KINDS;
            }
        }
        Ok(Local { texts, wide })
    }
}

fn hash(name: &[u8]) -> u32 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mix = |h: u64, word: u64| (h ^ word).wrapping_mul(K).rotate_left(29);
    let (words, rest) = name.as_chunks::<8>();
    let mut tail = [0; 8];
    tail[..rest.len()].copy_from_slice(rest);
    let h = words.iter().fold(name.len() as u64, |h, word| {
        mix(h, u64::from_le_bytes(*word))
    });
    let h = mix(h, u64::from_le_bytes(tail)).wrapping_mul(K);
    (h >> 32) as u32
}

/// Names that split all runs together into parts of similar size.
fn bounds(locals: &[Local]) -> Vec<&[u8]> {
    const STEP: usize = PART / 64;
    let total: usize = locals.iter().map(|l| l.texts.len()).sum();
    let mut samples: Vec<&[u8]> = locals
        .iter()
        .flat_map(|l| {
            (STEP / 2..l.texts.len())
                .step_by(STEP)
                .map(|i| l.texts.get(i))
        })
        .collect();
    samples.sort_unstable();
    let parts = total.div_ceil(PART).max(1);
    let mut bounds: Vec<_> = (1..parts)
        .filter_map(|i| samples.get(i * samples.len() / parts).copied())
        .collect();
    bounds.dedup();
    bounds
}

/// The distinct names of one part, and the number of each name of each run.
fn merge(locals: &[Local], cuts: &[Vec<usize>], part: usize) -> io::Result<(Texts, Vec<u32>)> {
    let mut items: Vec<(u64, u32, u32, u32)> = Vec::new();
    for (run, (local, cuts)) in locals.iter().zip(cuts).enumerate() {
        for i in cuts[part]..cuts[part + 1] {
            let place = items.len() as u32;
            items.push((head(local.texts.get(i)), run as u32, i as u32, place));
        }
    }
    let name = |item: &(u64, u32, u32, u32)| locals[item.1 as usize].texts.get(item.2 as usize);
    // The stable sort recognizes that each run is sorted already.
    items.sort_by(|a, b| match a.0.cmp(&b.0) {
        Ordering::Equal => name(a).cmp(name(b)),
        order => order,
    });
    let mut texts = Texts::default();
    let mut ids = vec![0; items.len()];
    let mut last: Option<&[u8]> = None;
    for item in &items {
        let name = name(item);
        if last != Some(name) {
            texts.push(name)?;
            last = Some(name);
        }
        ids[item.3 as usize] = texts.len() as u32 - 1;
    }
    texts.shrink();
    Ok((texts, ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Entry, disk::SegmentWriter};
    use std::{collections::BTreeSet, os::windows::ffi::OsStringExt, path::Path, sync::Arc};

    /// Drops the segment before its directory.
    struct Fixture {
        segment: Option<Arc<DiskSegment>>,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(rows: &[(PathBuf, bool, u64)]) -> Self {
            let id = flowgo_core::diagnostics::Operation::begin().id();
            let dir = std::env::temp_dir().join(id);
            std::fs::create_dir(&dir).unwrap();
            let mut writer = SegmentWriter::create(dir.join("names.seg"), 16 << 20).unwrap();
            for (path, directory, size) in rows {
                let entry = Entry {
                    number: None,
                    directory: *directory,
                    size: *size,
                    modified: None,
                    created: None,
                    attributes: 0,
                };
                writer.push_path(path, &entry).unwrap();
            }
            Self {
                segment: Some(writer.finish(None).unwrap()),
                dir,
            }
        }

        fn segment(&self) -> &DiskSegment {
            self.segment.as_ref().unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.segment = None;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// A tree with all of its directories, in the order of a segment.
    fn tree() -> Vec<(PathBuf, bool, u64)> {
        let mut rows = Vec::new();
        for a in 0..9u64 {
            let top = PathBuf::from(format!("top{a}"));
            rows.push((top.clone(), true, 0));
            for b in 0..30 {
                let sub = top.join(
                    ["src", "docs", "项目"][b as usize % 3].to_owned() + &format!("{:02}", b / 3),
                );
                rows.push((sub.clone(), true, 0));
                for c in 0..40 {
                    let name = match c % 4 {
                        0 => "index.js".to_owned() + &"x".repeat(c as usize),
                        1 => format!("Unique-{a}-{b}-{c}"),
                        2 => format!("é{c}"),
                        // Files and directories with the same name.
                        _ => format!("src{:02}", c % 10),
                    };
                    rows.push((sub.join(name), c % 8 == 3, a * b * c));
                }
            }
        }
        rows.sort_by(|a, b| crate::disk::cmp_paths(&a.0, &b.0));
        rows.dedup_by(|a, b| a.0 == b.0);
        rows
    }

    #[test]
    fn rows_lead_to_their_name_kind_size_and_path() {
        let rows = tree();
        let fixture = Fixture::new(&rows);
        let segment = fixture.segment();
        let names = segment.names().unwrap();
        // Several runs and parts have been merged.
        assert!(segment.block_count() > 2 * RUN && names.parts() > 2);
        let mut last: Option<(u32, &[u8])> = None;
        for (id, (path, directory, size)) in rows.iter().enumerate() {
            let (block, at) = (id / BLOCK_SIZE, id % BLOCK_SIZE);
            let code = names.codes(block).unwrap()[at];
            let name = path.file_name().unwrap().as_encoded_bytes();
            assert_eq!(names.name(code), name);
            assert_eq!(names.of_row(id as u32).unwrap().as_bytes(), name);
            assert_eq!(!code.is_multiple_of(KINDS), *directory);
            assert_eq!(
                names.folders(block)[at / 64] >> (at % 64) & 1 != 0,
                *directory
            );
            let expected = if *directory {
                DIRECTORY
            } else {
                size_code(*size)
            };
            assert_eq!(names.sizes(block)[at], expected);
            assert_eq!(names.path(segment, id as u32).as_ref(), Some(path));
            // Numbers compare like names, and equal names share one.
            if let Some((other, text)) = last {
                assert_eq!(Names::place(code).cmp(&Names::place(other)), name.cmp(text));
            }
            last = Some((code, name));
        }
    }

    #[test]
    fn paths_are_not_guessed_in_blocks_with_gaps_or_wide_names() {
        // A block of plain rows, one that omits directories, and one with a
        // name that is not Unicode.
        let wide = std::ffi::OsString::from_wide(&[0xd800, 0x61]);
        let mut rows = vec![(PathBuf::from("a"), true, 0)];
        for i in 1..BLOCK_SIZE {
            rows.push((Path::new("a").join(format!("{i:04}")), false, 0));
        }
        for i in 0..BLOCK_SIZE {
            rows.push((PathBuf::from(format!(r"b{i:04}\omitted\x")), false, 0));
        }
        rows.push((PathBuf::from("c"), true, 0));
        for i in 2..BLOCK_SIZE {
            rows.push((Path::new("c").join(format!("{i:04}")), false, 0));
        }
        rows.push((Path::new("c").join(&wide), true, 0));
        // Below it, only the first path of the block has the wide name.
        for i in 0..5 {
            rows.push((Path::new("c").join(&wide).join(format!("{i}")), false, 0));
        }
        let fixture = Fixture::new(&rows);
        let segment = fixture.segment();
        let names = segment.names().unwrap();
        assert_eq!(names.wide, [2]);
        for (id, (path, ..)) in rows.iter().enumerate() {
            let expected = match id / BLOCK_SIZE {
                1 | 2 => None,
                _ => Some(path),
            };
            assert_eq!(names.path(segment, id as u32).as_ref(), expected, "{id}");
        }
        assert!(names.codes(2).is_none() && names.of_row(2 * BLOCK_SIZE as u32).is_none());
        assert_eq!(names.path(segment, rows.len() as u32), None);
    }

    #[test]
    fn only_names_that_contain_a_needle_are_selected() {
        let rows = tree();
        let fixture = Fixture::new(&rows);
        let names = fixture.segment().names().unwrap();
        let all: BTreeSet<_> = rows
            .iter()
            .map(|(path, directory, _)| (path.file_name().unwrap().to_str().unwrap(), *directory))
            .collect();
        // `c0`, `js` and `é1` end or start names. `sdo` and `9inde` only
        // occur across the end of one. A search can get the bits of another.
        let bits: Vec<_> = (0..names.words()).map(|_| AtomicU64::new(!0)).collect();
        for needle in [
            "src", "c0", "index", "xx", "js", "unique-8", "sdo", "9inde", "é", "目0",
        ] {
            for folders in [false, true] {
                let needles = Needles::new(&[needle], false);
                let mut lower = Vec::new();
                for part in 0..names.parts() {
                    names.select(
                        part,
                        folders,
                        Some(&needles),
                        &mut lower,
                        &bits,
                        |raw, low, hit| {
                            assert!(raw.eq_ignore_ascii_case(low));
                            if hit { 0b11 } else { 0 }
                        },
                    );
                }
                let mut found = BTreeSet::new();
                for (id, (_, directory, _)) in rows.iter().enumerate() {
                    let code = names.rows[id];
                    let hit = bits[code as usize / 64].load(AtomicOrdering::Relaxed);
                    if hit >> (code % 64) & 1 != 0 && (!folders || *directory) {
                        found.insert((names.of_row(id as u32).unwrap(), *directory));
                    }
                }
                let matches = |name: &str| name.to_ascii_lowercase().contains(needle);
                let expected: BTreeSet<_> = all
                    .iter()
                    .copied()
                    .filter(|(name, directory)| matches(name) && (!folders || *directory))
                    .collect();
                assert_eq!(found, expected, "{needle} {folders}");
            }
        }
    }

    #[test]
    fn size_codes_keep_the_order_and_know_when_they_are_exact() {
        let mut sizes = vec![0, 1, 2, 3, 1000, 1023, 1025, u64::MAX - 1, u64::MAX];
        for shift in 9..64 {
            for near in [
                (1u64 << shift) - 1,
                1 << shift,
                (1 << shift) + 1,
                3 << (shift - 1),
            ] {
                sizes.push(near);
            }
        }
        sizes.sort_unstable();
        sizes.dedup();
        assert!(sizes.is_sorted_by_key(|size| size_code(*size)));
        assert!(size_code(u64::MAX) < DIRECTORY);
        for (i, &low) in sizes.iter().enumerate() {
            for &high in &sizes[i..] {
                let (codes, exact) = size_codes(low, high);
                for size in &sizes {
                    let inside = (low..=high).contains(size);
                    let found = codes.contains(&size_code(*size));
                    assert!(found || !inside, "{low}..={high} {size}");
                    assert!(!exact || found == inside, "{low}..={high} {size}");
                }
            }
        }
        // Filters like `size:>1gb` need no records.
        assert!(size_codes((1 << 30) + 1, u64::MAX).1);
        assert!(size_codes(0, 1023).1 && size_codes(1 << 20, u64::MAX).1);
        assert!(!size_codes(123_457, u64::MAX).1);
    }

    #[test]
    fn first_pages_hold_the_rows_of_the_file() {
        for rows in [tree(), uneven()] {
            let fixture = Fixture::new(&rows);
            let segment = fixture.segment();
            let mut kinds = [0, 0];
            for row in 0..rows.len() {
                let Some((path, entry)) = segment.shown(row) else {
                    continue;
                };
                let (found, read) = segment.nth(row).unwrap().unwrap();
                assert_eq!(path, found);
                assert_eq!(*entry, read);
                kinds[usize::from(entry.directory)] += 1;
            }
            // At least the first and the last by name.
            assert!(kinds.iter().all(|&count| count >= 6), "{kinds:?}");
            assert!(segment.shown(0).is_some() && segment.shown(rows.len() - 1).is_some());
            assert!(segment.shown(rows.len()).is_none());
        }
    }

    #[test]
    fn edits_find_their_place_between_the_rows() {
        let rows = tree();
        let fixture = Fixture::new(&rows);
        let segment = fixture.segment();
        for (id, (path, ..)) in rows.iter().enumerate().step_by(7) {
            assert_eq!(segment.lower_bound(path).unwrap(), id);
            let after = path.join("\u{1}");
            assert_eq!(segment.lower_bound(&after).unwrap(), id + 1);
        }
        assert_eq!(segment.row_of(&rows[7].0).unwrap(), Some(7));
        assert_eq!(segment.row_of(&rows[7].0.join("\u{1}")).unwrap(), None);
        assert_eq!(segment.lower_bound(Path::new("a")).unwrap(), 0);
        assert_eq!(segment.lower_bound(Path::new("z")).unwrap(), rows.len());
    }

    /// Blocks of plain rows, of rows without their directories and with a
    /// name that is not Unicode.
    fn uneven() -> Vec<(PathBuf, bool, u64)> {
        let wide = std::ffi::OsString::from_wide(&[0xd800, 0x61]);
        let mut rows = tree();
        for i in 0..BLOCK_SIZE * 3 {
            rows.push((
                PathBuf::from(format!(r"u{}\omitted\{i:05}", i / 100)),
                false,
                1,
            ));
        }
        rows.push((PathBuf::from("v"), true, 0));
        rows.push((Path::new("v").join(&wide), true, 0));
        for i in 0..BLOCK_SIZE {
            let name = format!("{i:05}");
            rows.push((Path::new("v").join(&wide).join(name), i % 50 == 0, 1));
        }
        rows.sort_by(|a, b| crate::disk::cmp_paths(&a.0, &b.0));
        rows
    }

    #[test]
    fn edits_hide_exactly_the_rows_they_override() {
        let rows = uneven();
        let fixture = Fixture::new(&rows);
        let segment = fixture.segment.as_ref().unwrap();
        let snapshot = || crate::tree::DiskSnapshot::from_segment(segment.clone());
        let check = |disk: &crate::tree::DiskSnapshot| -> usize {
            let mut hidden = 0;
            for (id, (path, ..)) in rows.iter().enumerate() {
                let (block, at) = (id / BLOCK_SIZE, id % BLOCK_SIZE);
                let found = disk
                    .delta
                    .hidden(block)
                    .is_some_and(|rows| rows[at / 64] >> (at % 64) & 1 != 0);
                assert_eq!(found, disk.delta.override_for(path).is_some(), "{path:?}");
                hidden += usize::from(found);
            }
            hidden
        };
        let entry = |size| Entry {
            number: None,
            directory: false,
            size,
            modified: None,
            created: None,
            attributes: 0,
        };
        for seed in 1..5u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut next = |limit: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % limit as u64) as usize
            };
            let mut disk = snapshot();
            assert_eq!(check(&disk), 0);
            let mut before = (disk.clone(), 0);
            for step in 0..160 {
                let path = &rows[next(rows.len())].0;
                match next(8) {
                    0..=2 => drop(disk.insert(path, entry(step))),
                    3 => drop(disk.insert(&path.join("new"), entry(step))),
                    4..=5 => drop(disk.remove(path)),
                    // Also of files, and of what an earlier edit removed.
                    6 => drop(disk.remove_subtree(path.parent().unwrap())),
                    _ => {
                        disk.remove_subtree(path);
                        disk.insert(path, entry(step));
                    }
                }
                if step % 20 == 19 {
                    let hidden = check(&disk);
                    // A search may still use the snapshot from before.
                    assert_eq!(check(&before.0), before.1);
                    assert!(hidden > before.1);
                    before = (disk.clone(), hidden);
                }
            }
        }
    }
}

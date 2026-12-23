//! Concurrent, zero-unsafe reader for v2 per-volume immutable disk segments.
use super::format::{
    BLOCK_SIZE, DIR_NUM_RECORD_SIZE, FENCE_STRIDE, HEADER_SIZE, MAGIC, META_RECORD_SIZE,
    TRIGRAM_DIR_RECORD_SIZE, VERSION, cmp_encoded_key_with_comps, cmp_paths, decode_component,
    read_u16, read_u32, read_u64, read_varint,
};
use super::names::Names;
use super::scan::RowScan;
use super::shown::Shown;
use super::zones::{Zone, Zones};
use crate::{Entry, tree::unpack_time};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::{HashMap, VecDeque},
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    num::NonZeroU64,
    ops::{ControlFlow, Range},
    os::windows::fs::FileExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
    },
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct SegmentHeader {
    pub version: u32,
    pub block_size: u32,
    pub row_count: u32,
    pub block_count: u32,
    pub dir_num_count: u32,
    pub trigram_count: u32,
    pub blocks_offset: u64,
    pub first_keys_offset: u64,
    pub meta_offset: u64,
    pub dir_num_offset: u64,
    pub trigram_dir_offset: u64,
    pub trigram_postings_offset: u64,
    pub content_sha256: [u8; 32],
}

impl SegmentHeader {
    pub fn encode(&self) -> [u8; HEADER_SIZE] {
        let mut buf = [0u8; HEADER_SIZE];
        buf[0..8].copy_from_slice(MAGIC);
        buf[8..12].copy_from_slice(&self.version.to_le_bytes());
        buf[12..16].copy_from_slice(&self.block_size.to_le_bytes());
        buf[16..20].copy_from_slice(&self.row_count.to_le_bytes());
        buf[20..24].copy_from_slice(&self.block_count.to_le_bytes());
        buf[24..28].copy_from_slice(&self.dir_num_count.to_le_bytes());
        buf[28..32].copy_from_slice(&self.trigram_count.to_le_bytes());
        buf[32..40].copy_from_slice(&self.blocks_offset.to_le_bytes());
        buf[40..48].copy_from_slice(&self.first_keys_offset.to_le_bytes());
        buf[48..56].copy_from_slice(&self.meta_offset.to_le_bytes());
        buf[56..64].copy_from_slice(&self.dir_num_offset.to_le_bytes());
        buf[64..72].copy_from_slice(&self.trigram_dir_offset.to_le_bytes());
        buf[72..80].copy_from_slice(&self.trigram_postings_offset.to_le_bytes());
        buf[80..112].copy_from_slice(&self.content_sha256);
        buf
    }

    pub fn decode(buf: &[u8; HEADER_SIZE], file_len: u64) -> io::Result<Self> {
        if &buf[0..8] != MAGIC {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut pos = 8;
        let version = read_u32(buf, &mut pos)?;
        let block_size = read_u32(buf, &mut pos)?;
        let row_count = read_u32(buf, &mut pos)?;
        let block_count = read_u32(buf, &mut pos)?;
        let dir_num_count = read_u32(buf, &mut pos)?;
        let trigram_count = read_u32(buf, &mut pos)?;
        let blocks_offset = read_u64(buf, &mut pos)?;
        let first_keys_offset = read_u64(buf, &mut pos)?;
        let meta_offset = read_u64(buf, &mut pos)?;
        let dir_num_offset = read_u64(buf, &mut pos)?;
        let trigram_dir_offset = read_u64(buf, &mut pos)?;
        let trigram_postings_offset = read_u64(buf, &mut pos)?;
        let mut content_sha256 = [0u8; 32];
        content_sha256.copy_from_slice(&buf[80..112]);

        if version != VERSION || block_size as usize != BLOCK_SIZE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let expected_blocks = row_count.div_ceil(block_size);
        if block_count != expected_blocks {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if blocks_offset != HEADER_SIZE as u64
            || blocks_offset > first_keys_offset
            || first_keys_offset > meta_offset
            || meta_offset > dir_num_offset
            || dir_num_offset > trigram_dir_offset
            || trigram_dir_offset > trigram_postings_offset
            || trigram_postings_offset > file_len
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let expected_meta_len = u64::from(row_count) * (META_RECORD_SIZE as u64);
        if dir_num_offset - meta_offset != expected_meta_len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let expected_dir_len = u64::from(dir_num_count) * (DIR_NUM_RECORD_SIZE as u64);
        if trigram_dir_offset - dir_num_offset != expected_dir_len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let expected_tg_dir_len = u64::from(trigram_count) * (TRIGRAM_DIR_RECORD_SIZE as u64);
        if trigram_postings_offset - trigram_dir_offset != expected_tg_dir_len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            version,
            block_size,
            row_count,
            block_count,
            dir_num_count,
            trigram_count,
            blocks_offset,
            first_keys_offset,
            meta_offset,
            dir_num_offset,
            trigram_dir_offset,
            trigram_postings_offset,
            content_sha256,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BlockEntry {
    pub offset: u64,
    pub len: u32,
    pub key_start: u32,
    pub key_end: u32,
}

pub(crate) struct DecodedRow<'a> {
    pub row_id: u32,
    pub path: &'a Path,
    pub name: &'a OsStr,
    pub text: Option<&'a str>,
    pub depth: usize,
    pub directory: bool,
}

const BLOCK_CACHE_CAP: usize = 32;

#[derive(Default)]
pub(crate) struct BlockCache {
    pub(crate) entries: HashMap<usize, Arc<[u8]>>,
    order: VecDeque<usize>,
}

/// Windows runs the reads of a synchronous handle one after another, so
/// threads that scan together need one each. Opened along with the names, or
/// on first use without those.
#[derive(Default)]
pub(super) struct ScanHandles([OnceLock<Option<File>>; 16]);

impl ScanHandles {
    /// The handle of the calling thread. With more threads than handles some
    /// take turns, which only costs time.
    fn get(&self, open: impl FnOnce() -> io::Result<File>) -> Option<&File> {
        static THREADS: AtomicUsize = AtomicUsize::new(0);
        thread_local! {
            static SLOT: usize = THREADS.fetch_add(1, AtomicOrdering::Relaxed);
        }
        self.0[SLOT.with(|slot| slot % self.0.len())]
            .get_or_init(|| open().ok())
            .as_ref()
    }
}

pub(crate) struct DiskSegment {
    // Fields drop in declaration order. Scoped Windows handles must close
    // before the last reader can unlink a retired segment.
    pub(super) file: File,
    pub(super) scan_handles: ScanHandles,
    pub(super) cleanup: SegmentCleanup,
    pub(super) header: SegmentHeader,
    pub(super) block_index: Vec<BlockEntry>,
    pub(super) first_keys_arena: Box<[u8]>,
    pub(super) dir_num_fence: Box<[u64]>,
    pub(super) trigram_fence: Box<[u32]>,
    pub(super) trigram_cache: Mutex<HashMap<u32, Arc<[u32]>>>,
    pub(crate) block_cache: Mutex<BlockCache>,
    pub(super) zones: Zones,
    pub(super) names: OnceLock<Names>,
    pub(super) shown: OnceLock<Shown>,
    pub(crate) columns: crate::query::columns::Cache,
}

pub(super) struct SegmentCleanup {
    path: PathBuf,
    persisted: AtomicBool,
}

impl SegmentCleanup {
    pub(super) fn pending(path: PathBuf) -> Self {
        Self {
            path,
            persisted: AtomicBool::new(false),
        }
    }
}

impl Drop for SegmentCleanup {
    fn drop(&mut self) {
        if !self.persisted.load(AtomicOrdering::Acquire) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl DiskSegment {
    pub fn open_file(file: File, path: PathBuf) -> io::Result<Arc<Self>> {
        let file_len = file.metadata()?.len();
        if file_len < HEADER_SIZE as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut hdr_buf = [0u8; HEADER_SIZE];
        read_exact_from(&file, 0, &mut hdr_buf)?;
        let header = SegmentHeader::decode(&hdr_buf, file_len)?;

        // Read block index and first-key arena.
        let fk_total = usize::try_from(header.meta_offset - header.first_keys_offset)
            .map_err(|_| io::ErrorKind::FileTooLarge)?;
        let idx_bytes = (header.block_count as usize)
            .checked_mul(16)
            .ok_or(io::ErrorKind::InvalidData)?;
        if fk_total < idx_bytes {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut idx_raw = vec![0u8; idx_bytes];
        read_exact_from(&file, header.first_keys_offset, &mut idx_raw)?;
        let arena_len = fk_total - idx_bytes;
        let mut arena = vec![0u8; arena_len];
        read_exact_from(
            &file,
            header.first_keys_offset + idx_bytes as u64,
            &mut arena,
        )?;

        let mut block_index = Vec::with_capacity(header.block_count as usize);
        let mut pos = 0;
        let mut key_pos = 0u32;
        for _ in 0..header.block_count {
            let offset = read_u64(&idx_raw, &mut pos)?;
            let len = read_u32(&idx_raw, &mut pos)?;
            let key_len = read_u32(&idx_raw, &mut pos)?;
            let key_end = key_pos
                .checked_add(key_len)
                .ok_or(io::ErrorKind::InvalidData)?;
            if key_end as usize > arena.len()
                || offset < header.blocks_offset
                || offset + u64::from(len) > header.first_keys_offset
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            block_index.push(BlockEntry {
                offset,
                len,
                key_start: key_pos,
                key_end,
            });
            key_pos = key_end;
        }
        if key_pos as usize != arena.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }

        // Build 1-in-256 sparse fence vectors for dir_num and trigram_dir.
        let dir_fence_count = (header.dir_num_count as usize).div_ceil(FENCE_STRIDE);
        let mut dir_num_fence = Vec::with_capacity(dir_fence_count);
        for i in 0..dir_fence_count {
            let entry_idx = i * FENCE_STRIDE;
            let off = header.dir_num_offset + (entry_idx as u64) * (DIR_NUM_RECORD_SIZE as u64);
            let mut b = [0u8; 8];
            read_exact_from(&file, off, &mut b)?;
            dir_num_fence.push(u64::from_le_bytes(b));
        }

        let tg_fence_count = (header.trigram_count as usize).div_ceil(FENCE_STRIDE);
        let mut trigram_fence = Vec::with_capacity(tg_fence_count);
        for i in 0..tg_fence_count {
            let entry_idx = i * FENCE_STRIDE;
            let off =
                header.trigram_dir_offset + (entry_idx as u64) * (TRIGRAM_DIR_RECORD_SIZE as u64);
            let mut b = [0u8; 4];
            read_exact_from(&file, off, &mut b)?;
            trigram_fence.push(u32::from_le_bytes(b));
        }

        Ok(Arc::new(Self {
            file,
            scan_handles: ScanHandles::default(),
            cleanup: SegmentCleanup {
                path,
                persisted: AtomicBool::new(true),
            },
            header,
            block_index,
            first_keys_arena: arena.into_boxed_slice(),
            dir_num_fence: dir_num_fence.into_boxed_slice(),
            trigram_fence: trigram_fence.into_boxed_slice(),
            trigram_cache: Mutex::new(HashMap::new()),
            block_cache: Mutex::new(BlockCache::default()),
            zones: Zones::default(),
            names: OnceLock::new(),
            shown: OnceLock::new(),
            columns: Default::default(),
        }))
    }

    pub fn set_persisted(&self, persisted: bool) {
        self.cleanup
            .persisted
            .store(persisted, AtomicOrdering::Release);
    }

    pub fn path(&self) -> &Path {
        &self.cleanup.path
    }

    pub fn file_name(&self) -> Option<&str> {
        self.path().file_name().and_then(|n| n.to_str())
    }

    pub fn row_count(&self) -> usize {
        self.header.row_count as usize
    }

    pub(crate) fn has_parent_index(&self) -> io::Result<bool> {
        let marker = self.query_trigram_blocks_cached(super::format::HAS_PARENTS)?;
        Ok(!marker.is_empty())
    }

    pub fn block_count(&self) -> usize {
        self.header.block_count as usize
    }

    pub fn content_sha256(&self) -> [u8; 32] {
        self.header.content_sha256
    }

    /// Check the content against its digest. Also learns the names, which
    /// takes no longer than the digest does.
    pub fn verify_sha256(&self) -> io::Result<bool> {
        std::thread::scope(|scope| {
            let names = scope.spawn(|| Names::read(self));
            if self.digest()? != self.header.content_sha256 {
                return Ok(false);
            }
            // Only publish derived data on success.
            if let Ok(Ok(read)) = names.join() {
                self.install(read);
            }
            Ok(true)
        })
    }

    /// Searches read the blocks instead if this fails.
    pub fn load_names(&self) {
        if let Ok(read) = Names::read(self) {
            self.install(read);
        }
    }

    fn install(&self, (names, zones): (Names, Zones)) {
        self.zones.install(zones);
        let names = self.names.get_or_init(|| names);
        self.columns.prepare(names);
        // Opening a file can take longer than a whole search, so the first
        // one should not have to.
        crate::query::prepare();
        for slot in &self.scan_handles.0 {
            slot.get_or_init(|| self.open_scan_file().ok());
        }
        self.shown
            .get_or_init(|| Shown::read(self, names).unwrap_or_default());
    }

    /// The path and the record of a row that is on the first page of many
    /// searches.
    pub fn shown(&self, row: usize) -> Option<(&Path, &Entry)> {
        self.shown.get()?.get(row as u32)
    }

    pub fn names(&self) -> Option<&Names> {
        self.names.get()
    }

    fn digest(&self) -> io::Result<[u8; 32]> {
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut pos = HEADER_SIZE as u64;
        let len = self.file.metadata()?.len();
        while pos < len {
            let n = (len - pos).min(buf.len() as u64) as usize;
            read_exact_from(&self.file, pos, &mut buf[..n])?;
            hasher.update(&buf[..n]);
            pos += n as u64;
        }
        Ok(hasher.finalize().into())
    }

    pub fn read_block(&self, block_id: usize, buf: &mut Vec<u8>) -> io::Result<()> {
        let entry = self
            .block_index
            .get(block_id)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let len = entry.len as usize;
        buf.resize(len, 0);
        read_exact_from(&self.file, entry.offset, buf)
    }

    pub fn read_block_cached(&self, block_id: usize) -> io::Result<Arc<[u8]>> {
        if let Some(hit) = self
            .block_cache
            .lock()
            .unwrap()
            .entries
            .get(&block_id)
            .cloned()
        {
            return Ok(hit);
        }
        let entry = self
            .block_index
            .get(block_id)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut buf = vec![0u8; entry.len as usize];
        read_exact_from(&self.file, entry.offset, &mut buf)?;
        let arc: Arc<[u8]> = Arc::from(buf);
        let mut cache = self.block_cache.lock().unwrap();
        if let Some(hit) = cache.entries.get(&block_id).cloned() {
            return Ok(hit);
        }
        if cache.entries.len() >= BLOCK_CACHE_CAP
            && let Some(old) = cache.order.pop_front()
        {
            cache.entries.remove(&old);
        }
        cache.order.push_back(block_id);
        cache.entries.insert(block_id, arc.clone());
        Ok(arc)
    }

    /// Read `count` contiguous blocks starting at `start_block` in a single syscall.
    pub fn read_block_run(
        &self,
        start_block: usize,
        count: usize,
        buf: &mut Vec<u8>,
    ) -> io::Result<()> {
        if count == 0 || start_block + count > self.block_index.len() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let first = &self.block_index[start_block];
        let last = &self.block_index[start_block + count - 1];
        let total = usize::try_from((last.offset + u64::from(last.len)) - first.offset)
            .map_err(|_| io::ErrorKind::FileTooLarge)?;
        buf.resize(total, 0);
        read_exact_from(self.scan_file(), first.offset, buf)
    }

    /// A handle for the reads of a scan.
    fn scan_file(&self) -> &File {
        self.scan_handles
            .get(|| self.open_scan_file())
            .unwrap_or(&self.file)
    }

    fn open_scan_file(&self) -> io::Result<File> {
        let file = File::open(self.path())?;
        let mut header = [0u8; HEADER_SIZE];
        read_exact_from(&file, 0, &mut header)?;
        if header != self.header.encode() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(file)
    }

    pub fn block_slice_in_run<'a>(
        &self,
        start_block: usize,
        block_id: usize,
        run_buf: &'a [u8],
    ) -> Option<&'a [u8]> {
        let base_off = self.block_index.get(start_block)?.offset;
        let entry = self.block_index.get(block_id)?;
        let rel = usize::try_from(entry.offset.checked_sub(base_off)?).ok()?;
        let len = entry.len as usize;
        run_buf.get(rel..rel + len)
    }

    pub fn visit_block_rows<B>(
        &self,
        block_id: usize,
        mut f: impl FnMut(DecodedRow<'_>) -> ControlFlow<B>,
    ) -> io::Result<ControlFlow<B>> {
        let raw = self.read_block_cached(block_id)?;
        visit_raw_block(block_id, &raw, &mut f)
    }

    pub fn read_meta(&self, row_id: u32) -> io::Result<Entry> {
        if row_id >= self.header.row_count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let off = self.header.meta_offset + u64::from(row_id) * (META_RECORD_SIZE as u64);
        let mut raw = [0u8; META_RECORD_SIZE];
        read_exact_from(&self.file, off, &mut raw)?;
        decode_meta(&raw)
    }

    pub fn read_meta_range(
        &self,
        start_row: u32,
        count: usize,
        buf: &mut Vec<u8>,
    ) -> io::Result<()> {
        let end_row = start_row
            .checked_add(u32::try_from(count).map_err(|_| io::ErrorKind::InvalidInput)?)
            .ok_or(io::ErrorKind::InvalidInput)?;
        if end_row > self.header.row_count {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bytes = count * META_RECORD_SIZE;
        buf.resize(bytes, 0);
        let off = self.header.meta_offset + u64::from(start_row) * (META_RECORD_SIZE as u64);
        read_exact_from(self.scan_file(), off, buf)
    }

    /// Column bounds of a block, once a scan has seen them.
    pub fn zone(&self, block_id: usize) -> Option<&Zone> {
        self.zones.get(block_id)
    }

    /// `meta` holds the records of all rows of the block.
    pub fn learn_zone(&self, block_id: usize, meta: &[u8]) {
        self.zones.learn(self.block_count(), block_id, meta);
    }

    fn cmp_block_first_key(
        &self,
        block_id: usize,
        target: &[&OsStr],
        scratch: &mut OsString,
    ) -> io::Result<Ordering> {
        let entry = &self.block_index[block_id];
        let encoded = &self.first_keys_arena[entry.key_start as usize..entry.key_end as usize];
        cmp_encoded_key_with_comps(encoded, target, scratch)
    }

    fn block_starts_with_prefix(
        &self,
        block_id: usize,
        prefix: &[&OsStr],
        scratch: &mut OsString,
    ) -> io::Result<bool> {
        let entry = &self.block_index[block_id];
        let encoded = &self.first_keys_arena[entry.key_start as usize..entry.key_end as usize];
        let mut pos = 0;
        let count = read_u16(encoded, &mut pos)? as usize;
        if count < prefix.len() {
            return Ok(false);
        }
        for target_comp in prefix {
            let matches = match decode_component(encoded, &mut pos, scratch)? {
                Some(s) => s.as_bytes() == target_comp.as_encoded_bytes(),
                None => scratch.as_encoded_bytes() == target_comp.as_encoded_bytes(),
            };
            if !matches {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn first_key_component(&self, block_id: usize, depth: usize) -> Option<OsString> {
        let entry = self.block_index.get(block_id)?;
        let encoded = &self.first_keys_arena[entry.key_start as usize..entry.key_end as usize];
        let mut pos = 0;
        let count = read_u16(encoded, &mut pos).ok()? as usize;
        if depth >= count {
            return None;
        }
        let mut scratch = OsString::new();
        for k in 0..=depth {
            let text = decode_component(encoded, &mut pos, &mut scratch).ok()?;
            if k == depth {
                return Some(match text {
                    Some(s) => OsString::from(s),
                    None => scratch,
                });
            }
        }
        None
    }

    /// The first `depth` components of the path of the first row, which is
    /// kept in memory for every block.
    pub fn first_key_start(&self, block_id: usize, depth: usize) -> io::Result<PathBuf> {
        let entry = self
            .block_index
            .get(block_id)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let encoded = &self.first_keys_arena[entry.key_start as usize..entry.key_end as usize];
        let mut pos = 0;
        let mut scratch = OsString::new();
        let mut path = PathBuf::new();
        for _ in 0..depth.min(read_u16(encoded, &mut pos)?.into()) {
            match decode_component(encoded, &mut pos, &mut scratch)? {
                Some(text) => path.push(text),
                None => path.push(&scratch),
            }
        }
        Ok(path)
    }

    pub fn block_range_for_prefix(&self, prefix: &[&OsStr]) -> io::Result<Range<usize>> {
        let n = self.block_index.len();
        if n == 0 || prefix.is_empty() {
            return Ok(0..n);
        }
        let mut scratch = OsString::new();
        // Find first block whose first_key >= prefix.
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.cmp_block_first_key(mid, prefix, &mut scratch)? == Ordering::Less {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let start = lo.saturating_sub(1);
        // Advance end past all blocks starting with `prefix` (and at least `lo`).
        let mut end = lo;
        while end < n {
            if self.block_starts_with_prefix(end, prefix, &mut scratch)? {
                end += 1;
            } else {
                break;
            }
        }
        Ok(start..end)
    }

    pub fn locate_block_for_key(&self, target: &[&OsStr]) -> io::Result<Option<usize>> {
        let n = self.block_index.len();
        if n == 0 || target.is_empty() {
            return Ok(None);
        }
        let mut scratch = OsString::new();
        if self.cmp_block_first_key(0, target, &mut scratch)? == Ordering::Greater {
            return Ok(None);
        }
        let mut lo = 0usize;
        let mut hi = n;
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.cmp_block_first_key(mid, target, &mut scratch)? {
                Ordering::Greater => hi = mid,
                Ordering::Less | Ordering::Equal => lo = mid + 1,
            }
        }
        Ok(lo.checked_sub(1))
    }

    /// The row with this path.
    pub fn row_of(&self, path: &Path) -> io::Result<Option<u32>> {
        let (row, found) = self.seek(path)?;
        Ok(found.then_some(row as u32))
    }

    /// The first row whose path does not come before this one.
    pub fn lower_bound(&self, path: &Path) -> io::Result<usize> {
        Ok(self.seek(path)?.0)
    }

    /// `lower_bound`, and whether that row has the path.
    fn seek(&self, path: &Path) -> io::Result<(usize, bool)> {
        let components: Vec<_> = path.iter().collect();
        let Some(block_id) = self.locate_block_for_key(&components)? else {
            return Ok((0, false));
        };
        let start = block_id * BLOCK_SIZE;
        let end = (start + BLOCK_SIZE).min(self.row_count());
        // The names in memory lead to the few paths that this has to compare.
        let known = self.names().and_then(|names| {
            let (mut low, mut high) = (start, end);
            while low < high {
                let mid = (low + high) / 2;
                match cmp_paths(&names.path(self, mid as u32)?, path) {
                    Ordering::Less => low = mid + 1,
                    Ordering::Equal => return Some((mid, true)),
                    Ordering::Greater => high = mid,
                }
            }
            Some((low, false))
        });
        if let Some(known) = known {
            return Ok(known);
        }
        let flow = self.visit_block_rows(block_id, |row| match cmp_paths(row.path, path) {
            Ordering::Less => ControlFlow::Continue(()),
            order => ControlFlow::Break((row.row_id as usize, order.is_eq())),
        })?;
        Ok(flow.break_value().unwrap_or((end, false)))
    }

    pub fn nth(&self, index: usize) -> io::Result<Option<(PathBuf, Entry)>> {
        if index >= self.header.row_count as usize {
            return Ok(None);
        }
        let block_id = index / BLOCK_SIZE;
        let target_row_id = index as u32;
        let mut path_out = None;
        let _ = self.visit_block_rows(block_id, |row| {
            if row.row_id == target_row_id {
                path_out = Some(row.path.to_path_buf());
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        })?;
        let Some(path) = path_out else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let entry = self.read_meta(target_row_id)?;
        Ok(Some((path, entry)))
    }

    pub fn lookup_dir_number(&self, number: u64) -> io::Result<Option<PathBuf>> {
        let total = self.header.dir_num_count as usize;
        if total == 0 {
            return Ok(None);
        }
        let idx = self.dir_num_fence.partition_point(|&f| f <= number);
        if idx == 0 {
            return Ok(None);
        }
        let bucket = idx - 1;
        let start_idx = bucket * FENCE_STRIDE;
        let count = (total - start_idx).min(FENCE_STRIDE);
        let mut raw = vec![0u8; count * DIR_NUM_RECORD_SIZE];
        let off = self.header.dir_num_offset + (start_idx as u64) * (DIR_NUM_RECORD_SIZE as u64);
        read_exact_from(&self.file, off, &mut raw)?;

        let mut lo = 0usize;
        let mut hi = count;
        let mut found_row = None;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let base = mid * DIR_NUM_RECORD_SIZE;
            let val = u64::from_le_bytes(raw[base..base + 8].try_into().unwrap());
            match val.cmp(&number) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    found_row = Some(u32::from_le_bytes(
                        raw[base + 8..base + 12].try_into().unwrap(),
                    ));
                    break;
                }
            }
        }
        let Some(row_id) = found_row else {
            return Ok(None);
        };
        let block_id = (row_id as usize) / BLOCK_SIZE;
        let mut out = None;
        let _ = self.visit_block_rows(block_id, |row| {
            if row.row_id == row_id {
                out = Some(row.path.to_path_buf());
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        })?;
        Ok(out)
    }

    pub fn query_trigram_blocks(&self, trigram: u32) -> io::Result<Vec<u32>> {
        Ok(self.query_trigram_blocks_cached(trigram)?.to_vec())
    }

    pub fn query_trigram_blocks_cached(&self, trigram: u32) -> io::Result<Arc<[u32]>> {
        if let Some(hit) = self.trigram_cache.lock().unwrap().get(&trigram).cloned() {
            return Ok(hit);
        }
        let total = self.header.trigram_count as usize;
        if total == 0 {
            return Ok(Arc::from([]));
        }
        let idx = self.trigram_fence.partition_point(|&f| f <= trigram);
        if idx == 0 {
            return Ok(Arc::from([]));
        }
        let bucket = idx - 1;
        let start_idx = bucket * FENCE_STRIDE;
        let count = (total - start_idx).min(FENCE_STRIDE);
        let mut raw = vec![0u8; count * TRIGRAM_DIR_RECORD_SIZE];
        let off =
            self.header.trigram_dir_offset + (start_idx as u64) * (TRIGRAM_DIR_RECORD_SIZE as u64);
        read_exact_from(&self.file, off, &mut raw)?;

        let mut lo = 0usize;
        let mut hi = count;
        let mut posting_loc = None;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let base = mid * TRIGRAM_DIR_RECORD_SIZE;
            let val = u32::from_le_bytes(raw[base..base + 4].try_into().unwrap());
            match val.cmp(&trigram) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => {
                    let p_off = u64::from_le_bytes(raw[base + 4..base + 12].try_into().unwrap());
                    let p_len = u32::from_le_bytes(raw[base + 12..base + 16].try_into().unwrap());
                    posting_loc = Some((p_off, p_len));
                    break;
                }
            }
        }
        let Some((p_off, p_len)) = posting_loc else {
            let empty: Arc<[u32]> = Arc::from([]);
            let mut cache = self.trigram_cache.lock().unwrap();
            if cache.len() >= 512 {
                cache.clear();
            }
            cache.insert(trigram, empty.clone());
            return Ok(empty);
        };
        if p_off < self.header.trigram_postings_offset
            || p_off + u64::from(p_len) > self.file.metadata()?.len()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut encoded = vec![0u8; p_len as usize];
        read_exact_from(&self.file, p_off, &mut encoded)?;
        let mut out = Vec::new();
        let mut pos = 0;
        let mut prev = 0u32;
        while pos < encoded.len() {
            let v = read_varint(&encoded, &mut pos)?;
            let block_id = if out.is_empty() { v } else { prev + v };
            if block_id >= self.header.block_count {
                return Err(io::ErrorKind::InvalidData.into());
            }
            out.push(block_id);
            prev = block_id;
        }
        let arc: Arc<[u32]> = Arc::from(out);
        let mut cache = self.trigram_cache.lock().unwrap();
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(trigram, arc.clone());
        Ok(arc)
    }
}

/// Read just the required column from a validated metadata record.
pub(crate) fn meta_size(raw: &[u8]) -> u64 {
    u64::from_le_bytes(raw[..8].try_into().unwrap())
}

pub(crate) fn meta_date(raw: &[u8], created: bool) -> Option<std::time::SystemTime> {
    unpack_time(meta_raw_date(raw, created))
}

/// In the order of the times they stand for. Zero is `None`.
pub(crate) fn meta_raw_date(raw: &[u8], created: bool) -> u64 {
    let start = if created { 16 } else { 8 };
    u64::from_le_bytes(raw[start..start + 8].try_into().unwrap())
}

pub(crate) fn decode_meta(raw: &[u8]) -> io::Result<Entry> {
    if raw.len() < META_RECORD_SIZE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let size = meta_size(raw);
    let modified = meta_date(raw, false);
    let created = meta_date(raw, true);
    let number = NonZeroU64::new(u64::from_le_bytes(raw[24..32].try_into().unwrap()));
    let attributes = u32::from_le_bytes(raw[32..36].try_into().unwrap());
    let directory = raw[36] != 0;
    Ok(Entry {
        number,
        directory,
        size,
        modified,
        created,
        attributes,
    })
}

pub(crate) fn visit_raw_block<B>(
    block_id: usize,
    raw: &[u8],
    f: &mut impl FnMut(DecodedRow<'_>) -> ControlFlow<B>,
) -> io::Result<ControlFlow<B>> {
    RowScan::default().all(block_id, raw, &mut |mut row| {
        let (row_id, depth, directory) = (row.row_id, row.depth(), row.directory);
        let (name, text) = (row.name()?, row.text()?);
        Ok(f(DecodedRow {
            row_id,
            path: row.path()?,
            name: &name,
            text,
            depth,
            directory,
        }))
    })
}

fn read_exact_from(file: &File, mut offset: u64, mut dst: &mut [u8]) -> io::Result<()> {
    while !dst.is_empty() {
        match file.seek_read(dst, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                offset += n as u64;
                dst = &mut dst[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

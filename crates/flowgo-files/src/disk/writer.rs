//! Streaming writer for v2 per-volume immutable disk segments.
use super::{
    DiskSegment,
    format::{
        BLOCK_SIZE, DIR_NUM_RECORD_SIZE, FENCE_STRIDE, HAS_PARENTS, HEADER_SIZE, META_RECORD_SIZE,
        PARENT_TAG, ROW_FLAG_DIRECTORY, ROW_FLAG_NUMBERED, TRIGRAM_DIR_RECORD_SIZE, VERSION,
        cmp_components, collect_index_trigrams, encode_component, encode_key, split_normal_components,
        write_varint,
    },
    reader::{BlockEntry, SegmentHeader},
};
use crate::{Entry, tree::pack_time};
use flowgo_core::Ticket;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
};

struct TempCleanup {
    path: PathBuf,
    armed: bool,
}

impl TempCleanup {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempCleanup {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct HashedWriter {
    inner: BufWriter<File>,
    hasher: Sha256,
    pos: u64,
    limit: u64,
}

impl HashedWriter {
    fn new(file: File, start_pos: u64, limit: u64) -> Self {
        Self {
            inner: BufWriter::with_capacity(64 * 1024, file),
            hasher: Sha256::new(),
            pos: start_pos,
            limit,
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) -> io::Result<()> {
        let next = self
            .pos
            .checked_add(buf.len() as u64)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        if next > self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.inner.write_all(buf)?;
        self.hasher.update(buf);
        self.pos = next;
        Ok(())
    }
}

#[derive(Default)]
struct Posting {
    last_block: u32,
    has_any: bool,
    bytes: Vec<u8>,
}

impl Posting {
    fn push(&mut self, block_id: u32) {
        if !self.has_any {
            write_varint(block_id, &mut self.bytes);
            self.has_any = true;
        } else {
            let delta = block_id - self.last_block;
            write_varint(delta, &mut self.bytes);
        }
        self.last_block = block_id;
    }
}

pub(crate) struct SegmentWriter {
    final_path: PathBuf,
    seg_tmp_guard: TempCleanup,
    meta_tmp_guard: TempCleanup,
    seg_writer: HashedWriter,
    meta_writer: BufWriter<File>,
    meta_file_path: PathBuf,
    row_count: u32,
    block_count: u32,
    prev_comps: Vec<OsString>,
    block_prev_comps: Vec<OsString>,
    block_rows: usize,
    block_buf: Vec<u8>,
    block_trigrams: Vec<u32>,
    block_index: Vec<BlockEntry>,
    first_keys_arena: Vec<u8>,
    dir_nums: Vec<(u64, u32)>,
    postings: HashMap<u32, Posting>,
}

impl SegmentWriter {
    pub fn create(final_path: PathBuf, size_limit: u64) -> io::Result<Self> {
        let stamp = format!(
            "{}-{}",
            std::process::id(),
            flowgo_core::diagnostics::Operation::begin().id()
        );
        let parent = final_path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let stem = final_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("vol");
        let seg_tmp_path = parent.join(format!("{stem}.{stamp}.seg.tmp"));
        let meta_tmp_path = parent.join(format!("{stem}.{stamp}.meta.tmp"));

        let mut seg_file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&seg_tmp_path)?;
        let seg_tmp_guard = TempCleanup::new(seg_tmp_path);
        seg_file.write_all(&[0u8; HEADER_SIZE])?;

        let meta_file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&meta_tmp_path)?;
        let meta_tmp_guard = TempCleanup::new(meta_tmp_path.clone());

        Ok(Self {
            final_path,
            seg_tmp_guard,
            meta_tmp_guard,
            seg_writer: HashedWriter::new(seg_file, HEADER_SIZE as u64, size_limit),
            meta_writer: BufWriter::with_capacity(64 * 1024, meta_file),
            meta_file_path: meta_tmp_path,
            row_count: 0,
            block_count: 0,
            prev_comps: Vec::new(),
            block_prev_comps: Vec::new(),
            block_rows: 0,
            block_buf: Vec::with_capacity(32 * 1024),
            block_trigrams: Vec::new(),
            block_index: Vec::new(),
            first_keys_arena: Vec::new(),
            dir_nums: Vec::new(),
            postings: HashMap::new(),
        })
    }

    pub fn push_path(&mut self, path: &Path, entry: &Entry) -> io::Result<()> {
        let comps = split_normal_components(path).ok_or(io::ErrorKind::InvalidInput)?;
        if comps.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.push_components(&comps, entry)
    }

    pub fn push_components(&mut self, comps: &[&OsStr], entry: &Entry) -> io::Result<()> {
        if comps.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.row_count > 0 {
            let prev_refs: Vec<&OsStr> = self.prev_comps.iter().map(OsString::as_os_str).collect();
            if cmp_components(&prev_refs, comps) != Ordering::Less {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let row_id = self.row_count;
        self.row_count = self
            .row_count
            .checked_add(1)
            .ok_or(io::ErrorKind::FileTooLarge)?;

        if self.block_rows == 0 {
            self.block_buf.clear();
            self.block_buf.extend_from_slice(&0u16.to_le_bytes());
            self.block_prev_comps.clear();
            let key_start = u32::try_from(self.first_keys_arena.len())
                .map_err(|_| io::ErrorKind::FileTooLarge)?;
            encode_key(comps, &mut self.first_keys_arena)?;
            let key_end = u32::try_from(self.first_keys_arena.len())
                .map_err(|_| io::ErrorKind::FileTooLarge)?;
            self.block_index.push(BlockEntry {
                offset: 0,
                len: 0,
                key_start,
                key_end,
            });
        }

        let shared_depth = self
            .block_prev_comps
            .iter()
            .zip(comps.iter())
            .take_while(|(a, b)| a.as_os_str() == **b)
            .count();
        let added = comps.len() - shared_depth;
        let shared_u16 = u16::try_from(shared_depth).map_err(|_| io::ErrorKind::InvalidInput)?;
        let added_u16 = u16::try_from(added).map_err(|_| io::ErrorKind::InvalidInput)?;
        self.block_buf.extend_from_slice(&shared_u16.to_le_bytes());
        self.block_buf.extend_from_slice(&added_u16.to_le_bytes());
        for comp in &comps[shared_depth..] {
            encode_component(comp, &mut self.block_buf)?;
        }
        let mut row_flags = 0u8;
        if entry.directory {
            row_flags |= ROW_FLAG_DIRECTORY;
        }
        if entry.number.is_some() {
            row_flags |= ROW_FLAG_NUMBERED;
        }
        self.block_buf.push(row_flags);

        // Write 37-byte metadata record to sibling temp file.
        let mut meta = [0u8; META_RECORD_SIZE];
        meta[0..8].copy_from_slice(&entry.size.to_le_bytes());
        meta[8..16].copy_from_slice(&pack_time(entry.modified).to_le_bytes());
        meta[16..24].copy_from_slice(&pack_time(entry.created).to_le_bytes());
        meta[24..32].copy_from_slice(&entry.number.map_or(0, NonZeroU64::get).to_le_bytes());
        meta[32..36].copy_from_slice(&entry.attributes.to_le_bytes());
        meta[36] = u8::from(entry.directory);
        self.meta_writer.write_all(&meta)?;

        if entry.directory
            && let Some(num) = entry.number
        {
            self.dir_nums.push((num.get(), row_id));
        }

        // Index each shared parent once per block, including parents whose
        // own directory entry is absent or stored in an earlier block.
        let parents = &comps[..comps.len() - 1];
        let shared_parents = shared_depth.min(self.block_prev_comps.len().saturating_sub(1));
        let start = self.block_trigrams.len();
        for parent in &parents[shared_parents..] {
            collect_index_trigrams(&parent.to_string_lossy(), &mut self.block_trigrams);
        }
        for key in &mut self.block_trigrams[start..] {
            *key |= PARENT_TAG;
        }
        if let Some(name) = comps.last().and_then(|c| c.to_str()) {
            collect_index_trigrams(name, &mut self.block_trigrams);
        }

        self.prev_comps.truncate(shared_depth);
        for comp in &comps[shared_depth..] {
            self.prev_comps.push((*comp).to_owned());
        }
        self.block_prev_comps.truncate(shared_depth);
        for comp in &comps[shared_depth..] {
            self.block_prev_comps.push((*comp).to_owned());
        }

        self.block_rows += 1;
        if self.block_rows == BLOCK_SIZE {
            self.flush_block()?;
        }
        Ok(())
    }

    fn flush_block(&mut self) -> io::Result<()> {
        if self.block_rows == 0 {
            return Ok(());
        }
        let count = u16::try_from(self.block_rows).map_err(|_| io::ErrorKind::InvalidData)?;
        self.block_buf[0..2].copy_from_slice(&count.to_le_bytes());
        let block_offset = self.seg_writer.pos;
        let block_len =
            u32::try_from(self.block_buf.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
        self.seg_writer.write_bytes(&self.block_buf)?;

        let block_id = self.block_count;
        let entry = self
            .block_index
            .get_mut(block_id as usize)
            .ok_or(io::ErrorKind::InvalidData)?;
        entry.offset = block_offset;
        entry.len = block_len;

        if block_id == 0 {
            self.block_trigrams.push(HAS_PARENTS);
        }
        self.block_trigrams.sort_unstable();
        self.block_trigrams.dedup();
        for &tg in &self.block_trigrams {
            self.postings.entry(tg).or_default().push(block_id);
        }
        self.block_trigrams.clear();
        self.block_rows = 0;
        self.block_count = self
            .block_count
            .checked_add(1)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        Ok(())
    }

    pub fn finish(mut self, ticket: Option<&Ticket>) -> io::Result<Arc<DiskSegment>> {
        let check_ticket = || {
            if ticket.is_some_and(|t| !t.current()) {
                Err(io::Error::from(io::ErrorKind::ConnectionAborted))
            } else {
                Ok(())
            }
        };
        check_ticket()?;
        self.flush_block()?;

        let blocks_offset = HEADER_SIZE as u64;
        let first_keys_offset = self.seg_writer.pos;
        for entry in &self.block_index {
            let key_len = entry.key_end - entry.key_start;
            let mut rec = [0u8; 16];
            rec[0..8].copy_from_slice(&entry.offset.to_le_bytes());
            rec[8..12].copy_from_slice(&entry.len.to_le_bytes());
            rec[12..16].copy_from_slice(&key_len.to_le_bytes());
            self.seg_writer.write_bytes(&rec)?;
        }
        self.seg_writer.write_bytes(&self.first_keys_arena)?;

        // Append meta_tmp into segment file.
        let meta_offset = self.seg_writer.pos;
        let mut meta_file = self.meta_writer.into_inner().map_err(|e| e.into_error())?;
        meta_file.flush()?;
        meta_file.seek(SeekFrom::Start(0))?;
        let mut copy_buf = vec![0u8; 64 * 1024];
        loop {
            check_ticket()?;
            let n = meta_file.read(&mut copy_buf)?;
            if n == 0 {
                break;
            }
            self.seg_writer.write_bytes(&copy_buf[..n])?;
        }
        drop(meta_file);
        let _ = fs::remove_file(&self.meta_file_path);
        self.meta_tmp_guard.disarm();

        // Directory FRN table.
        check_ticket()?;
        let dir_num_offset = self.seg_writer.pos;
        self.dir_nums.sort_unstable();
        let dir_num_count =
            u32::try_from(self.dir_nums.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
        let mut dir_num_fence = Vec::with_capacity(self.dir_nums.len().div_ceil(FENCE_STRIDE));
        for (i, &(num, row_id)) in self.dir_nums.iter().enumerate() {
            if i % FENCE_STRIDE == 0 {
                dir_num_fence.push(num);
            }
            let mut rec = [0u8; DIR_NUM_RECORD_SIZE];
            rec[0..8].copy_from_slice(&num.to_le_bytes());
            rec[8..12].copy_from_slice(&row_id.to_le_bytes());
            self.seg_writer.write_bytes(&rec)?;
        }

        // Trigram directory + delta varint postings.
        check_ticket()?;
        let trigram_dir_offset = self.seg_writer.pos;
        let mut sorted_postings: Vec<(u32, Posting)> = self.postings.into_iter().collect();
        sorted_postings.sort_unstable_by_key(|(tg, _)| *tg);
        let trigram_count =
            u32::try_from(sorted_postings.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
        let trigram_postings_offset = trigram_dir_offset
            + (sorted_postings.len() as u64) * (TRIGRAM_DIR_RECORD_SIZE as u64);

        let mut trigram_fence = Vec::with_capacity(sorted_postings.len().div_ceil(FENCE_STRIDE));
        let mut cur_posting_off = trigram_postings_offset;
        for (i, (tg, posting)) in sorted_postings.iter().enumerate() {
            if i % FENCE_STRIDE == 0 {
                trigram_fence.push(*tg);
            }
            let len =
                u32::try_from(posting.bytes.len()).map_err(|_| io::ErrorKind::FileTooLarge)?;
            let mut rec = [0u8; TRIGRAM_DIR_RECORD_SIZE];
            rec[0..4].copy_from_slice(&tg.to_le_bytes());
            rec[4..12].copy_from_slice(&cur_posting_off.to_le_bytes());
            rec[12..16].copy_from_slice(&len.to_le_bytes());
            self.seg_writer.write_bytes(&rec)?;
            cur_posting_off += u64::from(len);
        }
        for (_, posting) in &sorted_postings {
            check_ticket()?;
            self.seg_writer.write_bytes(&posting.bytes)?;
        }

        let content_sha256: [u8; 32] = self.seg_writer.hasher.finalize().into();
        let header = SegmentHeader {
            version: VERSION,
            block_size: BLOCK_SIZE as u32,
            row_count: self.row_count,
            block_count: self.block_count,
            dir_num_count,
            trigram_count,
            blocks_offset,
            first_keys_offset,
            meta_offset,
            dir_num_offset,
            trigram_dir_offset,
            trigram_postings_offset,
            content_sha256,
        };
        let mut seg_file = self.seg_writer.inner.into_inner().map_err(|e| e.into_error())?;
        seg_file.seek(SeekFrom::Start(0))?;
        seg_file.write_all(&header.encode())?;
        seg_file.flush()?;
        seg_file.sync_all()?;
        drop(seg_file);

        fs::rename(&self.seg_tmp_guard.path, &self.final_path)?;
        self.seg_tmp_guard.disarm();

        let file = File::open(&self.final_path)?;
        Ok(Arc::new(DiskSegment {
            file,
            path: self.final_path,
            delete_on_drop: AtomicBool::new(false),
            header,
            block_index: self.block_index,
            first_keys_arena: self.first_keys_arena.into_boxed_slice(),
            dir_num_fence: dir_num_fence.into_boxed_slice(),
            trigram_fence: trigram_fence.into_boxed_slice(),
            trigram_cache: Mutex::new(HashMap::new()),
            block_cache: Mutex::new(Default::default()),
        }))
    }
}

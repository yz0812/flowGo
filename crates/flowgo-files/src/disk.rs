//! Per-volume immutable disk columnar segment and block-level trigram index.
pub(crate) mod format;
pub(crate) mod fronts;
pub(crate) mod names;
pub(crate) mod reader;
pub(crate) mod scan;
mod shown;
pub(crate) mod writer;
pub(crate) mod zones;

pub(crate) use format::{
    BLOCK_SIZE, META_RECORD_SIZE, OrderedPath, cmp_paths, collect_trigrams,
    split_normal_components,
};
pub(crate) use reader::{DiskSegment, decode_meta, visit_raw_block};
pub(crate) use writer::SegmentWriter;

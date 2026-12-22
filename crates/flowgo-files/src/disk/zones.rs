//! Bounds of the metadata columns of each block, so that scans skip blocks
//! out of range. Recorded when a segment is written or opened, or else by
//! the first scan that reads the columns.
use super::{
    format::META_RECORD_SIZE,
    reader::{meta_raw_date, meta_size},
};
use crate::tree::unpack_time;
use std::{sync::OnceLock, time::SystemTime};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Zone {
    pub(crate) largest: u64,
    /// First and last packed time. Out of order if no row has one.
    modified: [u64; 2],
    created: [u64; 2],
}

impl Zone {
    fn new(meta: &[u8]) -> Self {
        let mut zone = Self {
            largest: 0,
            modified: [u64::MAX, 0],
            created: [u64::MAX, 0],
        };
        for row in meta.as_chunks::<META_RECORD_SIZE>().0 {
            zone.largest = zone.largest.max(meta_size(row));
            for (column, created) in [(&mut zone.modified, false), (&mut zone.created, true)] {
                let time = meta_raw_date(row, created);
                if time != 0 {
                    *column = [column[0].min(time), column[1].max(time)];
                }
            }
        }
        zone
    }

    /// Whether a row can have a time that `overlaps` accepts, given the first
    /// and the last one.
    pub(crate) fn dated(
        &self,
        created: bool,
        overlaps: impl FnOnce(SystemTime, SystemTime) -> bool,
    ) -> bool {
        let [first, last] = if created { self.created } else { self.modified };
        first <= last
            && match (unpack_time(first), unpack_time(last)) {
                (Some(first), Some(last)) => overlaps(first, last),
                _ => true,
            }
    }
}

#[derive(Default)]
pub(super) struct Zones(OnceLock<Box<[OnceLock<Zone>]>>);

impl Zones {
    pub(super) fn install(&self, verified: Self) {
        if let Some(zones) = verified.0.into_inner() {
            let _ = self.0.set(zones);
        }
    }

    pub(super) fn get(&self, block_id: usize) -> Option<&Zone> {
        self.0.get()?.get(block_id)?.get()
    }

    /// `meta` holds the records of all rows of the block.
    pub(super) fn learn(&self, blocks: usize, block_id: usize, meta: &[u8]) {
        let zones = self
            .0
            .get_or_init(|| (0..blocks).map(|_| OnceLock::new()).collect());
        if let Some(zone) = zones.get(block_id) {
            zone.get_or_init(|| Zone::new(meta));
        }
    }
}

//! Measure the heap of a real index cache: `cargo run --release --example
//! memory_probe -- <file-index-v1.cache>`.
use flowgo_files::{FileView, Phase};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicIsize, AtomicUsize, Ordering},
    time::{Instant, SystemTime},
};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
static BLOCKS: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let n = LIVE.fetch_add(l.size() as isize, Ordering::Relaxed) + l.size() as isize;
        PEAK.fetch_max(n as usize, Ordering::Relaxed);
        BLOCKS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        BLOCKS.fetch_sub(1, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let d = n as isize - l.size() as isize;
        let v = LIVE.fetch_add(d, Ordering::Relaxed) + d;
        PEAK.fetch_max(v as usize, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static A: Counting = Counting;

fn mib(n: isize) -> String {
    format!("{:.1} MiB", n as f64 / 1048576.0)
}
fn mark(label: &str, base: (isize, isize)) -> (isize, isize) {
    let (l, b) = (LIVE.load(Ordering::Relaxed), BLOCKS.load(Ordering::Relaxed));
    print!(
        "{label:<22} heap {:>12}  blocks {:>10}",
        mib(l - base.0),
        b - base.1
    );
    if let Ok((ws, private)) = flowgo_platform::windows::process_memory() {
        print!(
            "  working set {}  private commit {}",
            mib(ws as isize),
            mib(private as isize)
        );
    }
    println!();
    (l, b)
}

#[derive(serde::Deserialize)]
struct Stored {
    view: FileView,
}

fn main() {
    let path = std::env::args().nth(1).expect("cache path");
    let zero = mark("start", (0, 0));
    let t = Instant::now();
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let json = std::io::BufReader::new(flate2::bufread::GzDecoder::new(file));
    let mut view = serde_json::from_reader::<_, Stored>(json).unwrap().view;
    println!(
        "decode {:?}, peak heap {}",
        t.elapsed(),
        mib(PEAK.load(Ordering::Relaxed) as isize)
    );
    for c in &mut view.coverage {
        c.verified = true;
        c.phase = Phase::Ready;
        println!("  root {:?} rows {}", c.root.path, c.entries.len());
    }
    let rows = view.count();
    let after = mark("snapshot", zero);
    println!(
        "  rows {rows}, per row {:.1} B",
        (after.0 - zero.0) as f64 / rows.max(1) as f64
    );
    let ticket = flowgo_core::Generation::default().begin();
    for term in [
        "flowgo",
        "*.rs",
        "path:windows\\system32 dll",
        "ext:jpg",
        "py:wj",
        "size:>1mb",
    ] {
        let t = Instant::now();
        let req = flowgo_files::query::Request {
            input: term.into(),
            limit: 50,
            ..Default::default()
        };
        match view.search(&req, SystemTime::now(), &ticket) {
            Ok(p) => println!("search {term:<28} {:>9} hits {:?}", p.total, t.elapsed()),
            Err(e) => println!("search {term:<28} error {e}"),
        }
    }
    let before = mark("after searches", zero);
    // Estimate the retained journal maps separately from the snapshot.
    // A volume without a checkpoint has no parent map to replay.
    let maps: Vec<std::collections::HashMap<u64, u64>> = view
        .coverage
        .iter()
        .filter(|c| view.journal_checkpoint(&c.root.identity).is_some())
        .map(|c| {
            let mut m = std::collections::HashMap::new();
            for (p, e) in c.entries.iter().filter(|(_, e)| e.directory) {
                let parent = p
                    .parent()
                    .and_then(|q| c.entries.get(q))
                    .and_then(|q| q.number)
                    .map_or(0, |n| n.get());
                if let Some(n) = e.number {
                    m.insert(n.get(), parent);
                }
            }
            m
        })
        .collect();
    let dirs: usize = maps.iter().map(|m| m.len()).sum();
    println!("directories with numbers {dirs}");
    mark("estimated parent maps", before);
    mark("snapshot + maps", zero);
    drop((maps, view));
    mark("after drop", zero);
}

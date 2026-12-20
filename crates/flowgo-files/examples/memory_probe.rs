//! Measure the heap and process memory of a v2 disk index (or convert a v1
//! cache first):
//! `cargo run --release -p flowgo-files --example memory_probe -- <v2-dir>`
//! `cargo run --release -p flowgo-files --example memory_probe -- --convert <v1.cache> <out-dir>`
//! Append query strings, "suggest:term" or "filtered:term" to override the default workload.
use flowgo_files::{Phase, convert_v1_cache_for_probe, open_v2_for_probe};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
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

fn main() {
    let mut args = std::env::args().skip(1);
    let first = args.next().expect("cache dir or --convert");
    let v2_dir = if first == "--convert" {
        let v1_path = args.next().expect("v1 cache path");
        let out_dir = args.next().expect("v2 output dir");
        let t = Instant::now();
        convert_v1_cache_for_probe(Path::new(&v1_path), Path::new(&out_dir)).unwrap();
        println!("converted v1 -> v2 in {:?}", t.elapsed());
        PEAK.store(
            LIVE.load(Ordering::Relaxed).max(0) as usize,
            Ordering::Relaxed,
        );
        out_dir
    } else {
        first
    };

    let zero = mark("start", (0, 0));
    let t = Instant::now();
    let mut view = open_v2_for_probe(Path::new(&v2_dir)).unwrap();
    println!(
        "open v2 {:?}, peak heap {}",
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
        "  rows {rows}, per row {:.2} B",
        (after.0 - zero.0) as f64 / rows.max(1) as f64
    );
    let ticket = flowgo_core::Generation::default().begin();
    let mut terms: Vec<_> = args.collect();
    if terms.is_empty() {
        terms.extend(
            [
                "flowgo",
                "*.rs",
                "path:windows\\system32 dll",
                "ext:jpg",
                "py:wj",
                "size:>1mb",
            ]
            .map(str::to_owned),
        );
    }
    for term in terms {
        PEAK.store(
            LIVE.load(Ordering::Relaxed).max(0) as usize,
            Ordering::Relaxed,
        );
        let t = Instant::now();
        let result = if let Some(input) = term.strip_prefix("suggest:") {
            view.suggest(
                input,
                &Default::default(),
                &ticket,
                std::time::Duration::MAX,
            )
        } else {
            let filtered = term.strip_prefix("filtered:");
            let req = flowgo_files::query::Request {
                input: filtered.unwrap_or(&term).to_owned(),
                limit: 50,
                ..Default::default()
            };
            if filtered.is_some() {
                view.search_filtered(&req, SystemTime::now(), &ticket, |_, _, _| Ok(true))
            } else {
                view.search(&req, SystemTime::now(), &ticket)
            }
        };
        let elapsed = t.elapsed();
        let peak = PEAK.load(Ordering::Relaxed) as isize;
        match result {
            Ok(p) => {
                // Compare ordered pages across builds without printing file names.
                let mut hash = DefaultHasher::new();
                for hit in &p.items {
                    hit.root.hash(&mut hash);
                    hit.path.hash(&mut hash);
                    hit.entry.directory.hash(&mut hash);
                    hit.entry.size.hash(&mut hash);
                    hit.entry.modified.hash(&mut hash);
                    hit.entry.created.hash(&mut hash);
                    hit.entry.number.hash(&mut hash);
                    hit.entry.attributes.hash(&mut hash);
                }
                println!(
                    "search {term:<28} {:>9} hits {elapsed:?} peak {} partial={} page={:016x}",
                    p.total,
                    mib(peak),
                    p.partial,
                    hash.finish()
                );
            }
            Err(e) => println!("search {term:<28} error {e}"),
        }
    }
    mark("after searches", zero);
    drop(view);
    mark("after drop", zero);
}

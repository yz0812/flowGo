//! Measure the heap and process memory of a v2 disk index (or convert a v1
//! cache first):
//! `cargo run --release -p flowgo-files --example memory_probe -- <v2-dir>`
//! `cargo run --release -p flowgo-files --example memory_probe -- --convert <v1.cache> <out-dir>`
//! Append query strings to override the default workload. "suggest:term" and
//! "filtered:term" take the other two paths; "by-size:term", "by-modified:term",
//! "by-created:term" and "by-path:term" change the order, largest first.
//! `--rounds N` repeats the workload and prints the first, median and slowest time of
//! each query. Heap accounting is off then, because its counters are shared by
//! all threads. `--delta N` first edits N evenly spaced entries in memory, the
//! state a live index is in between two merges.
use flowgo_files::{Phase, convert_v1_cache_for_probe, open_v2_for_probe};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime},
};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
static BLOCKS: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static COUNTED: AtomicBool = AtomicBool::new(true);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !COUNTED.load(Ordering::Relaxed) {
            return unsafe { System.alloc(l) };
        }
        let n = LIVE.fetch_add(l.size() as isize, Ordering::Relaxed) + l.size() as isize;
        PEAK.fetch_max(n as usize, Ordering::Relaxed);
        BLOCKS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if !COUNTED.load(Ordering::Relaxed) {
            return unsafe { System.dealloc(p, l) };
        }
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        BLOCKS.fetch_sub(1, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if !COUNTED.load(Ordering::Relaxed) {
            return unsafe { System.realloc(p, l, n) };
        }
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
    print!("{label:<22}");
    if COUNTED.load(Ordering::Relaxed) {
        print!(" heap {:>12}  blocks {:>10}", mib(l - base.0), b - base.1);
    }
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
    let mut rounds = 1usize;
    let mut edits = 0usize;
    let mut rest = Vec::new();
    let mut raw = std::env::args().skip(1);
    while let Some(arg) = raw.next() {
        let mut number = || raw.next().and_then(|n| n.parse().ok()).expect("a number");
        match arg.as_str() {
            "--rounds" => rounds = number(),
            "--delta" => edits = number(),
            _ => rest.push(arg),
        }
    }
    COUNTED.store(rounds == 1, Ordering::Relaxed);
    let mut args = rest.into_iter();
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
    if let Some(step) = rows.checked_div(edits) {
        let step = step.max(1);
        for c in &mut view.coverage {
            let picked: Vec<_> = (0..c.entries.len())
                .step_by(step)
                .filter_map(|i| c.entries.nth(i))
                .collect();
            let entries = std::sync::Arc::make_mut(&mut c.entries);
            for (path, mut entry) in picked {
                entry.size += 1;
                entries.insert(path, entry);
            }
        }
        println!("  edited one entry in {step}");
    }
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
    let mut seen = vec![(Vec::<Duration>::new(), String::new()); terms.len()];
    for _ in 0..rounds {
        for (term, (times, outcome)) in terms.iter().zip(&mut seen) {
            PEAK.store(
                LIVE.load(Ordering::Relaxed).max(0) as usize,
                Ordering::Relaxed,
            );
            let t = Instant::now();
            let result = run(&view, term, &ticket);
            times.push(t.elapsed());
            let peak = PEAK.load(Ordering::Relaxed) as isize;
            // Compare ordered pages across builds without printing file names.
            let summary = match result {
                Ok(p) => format!(
                    "{:>9} hits partial={} page={:016x}",
                    p.total,
                    p.partial,
                    digest(&p)
                ),
                Err(e) => format!("error {e}"),
            };
            if rounds == 1 {
                println!(
                    "search {term:<28} {summary} {:?} peak {}",
                    times[0],
                    mib(peak)
                );
            }
            assert!(
                outcome.is_empty() || *outcome == summary,
                "{term}: the result changed between rounds"
            );
            *outcome = summary;
        }
    }
    if rounds > 1 {
        for (term, (mut times, outcome)) in terms.into_iter().zip(seen) {
            let first = times[0];
            times.sort_unstable();
            println!(
                "search {term:<28} {outcome} median {:?} slowest {:?} first {first:?}",
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
    }
    mark("after searches", zero);
    drop(view);
    mark("after drop", zero);
}

fn run(
    view: &flowgo_files::FileView,
    term: &str,
    ticket: &flowgo_core::Ticket,
) -> Result<flowgo_files::query::Page, flowgo_files::query::Error> {
    use flowgo_files::query::{Request, Sort};
    if let Some(input) = term.strip_prefix("suggest:") {
        return view.suggest(input, &Default::default(), ticket, Duration::MAX);
    }
    let filtered = term.strip_prefix("filtered:");
    let (sort, input) = [
        ("by-size:", Sort::Size),
        ("by-modified:", Sort::Modified),
        ("by-created:", Sort::Created),
        ("by-path:", Sort::Path),
    ]
    .into_iter()
    .find_map(|(prefix, sort)| Some((sort, term.strip_prefix(prefix)?)))
    .unwrap_or((Sort::Name, filtered.unwrap_or(term)));
    let req = Request {
        input: input.to_owned(),
        limit: 50,
        sort,
        reverse: sort != Sort::Name,
        ..Default::default()
    };
    if filtered.is_some() {
        view.search_filtered(&req, SystemTime::now(), ticket, |_, _, _| Ok(true))
    } else {
        view.search(&req, SystemTime::now(), ticket)
    }
}

fn digest(page: &flowgo_files::query::Page) -> u64 {
    let mut hash = DefaultHasher::new();
    for hit in &page.items {
        hit.root.hash(&mut hash);
        hit.path.hash(&mut hash);
        hit.entry.directory.hash(&mut hash);
        hit.entry.size.hash(&mut hash);
        hit.entry.modified.hash(&mut hash);
        hit.entry.created.hash(&mut hash);
        hit.entry.number.hash(&mut hash);
        hit.entry.attributes.hash(&mut hash);
    }
    hash.finish()
}

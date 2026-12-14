//! Deterministic offline timing of the production query paths. No files are
//! created, no apps are enumerated and no results are executed.
//! cargo run --locked --release -p flowgo-app --example query_probe -- apps
//! cargo run --locked --release -p flowgo-app --example query_probe -- files 1000000 [sample]
#![forbid(unsafe_code)]
mod apps;
mod files;
mod render;

use flowgo_platform::windows::process_memory;
use std::{env, time::Instant};

const SEED: usize = 42;
const WARMUP: usize = 20;
const SAMPLES: usize = 200;
const ROUNDS: usize = 3;

fn memory(stage: &str, start: Instant) {
    let (working, commit) = process_memory().unwrap();
    println!(
        "stage={stage} elapsed_ms={} working_set_B={working} private_commit_B={commit}",
        start.elapsed().as_millis()
    );
}
fn report(round: usize, mut rows: Vec<u128>) {
    rows.sort_unstable();
    let pct = |v: usize| rows[(v * rows.len()).div_ceil(100) - 1];
    println!(
        "round={round} n={} p50_us={} p95_us={} p99_us={} peak_us={}",
        rows.len(),
        pct(50),
        pct(95),
        pct(99),
        pct(100)
    );
}

fn bench(cases: &[&str], sample: bool, mut query: impl FnMut(usize) -> (u128, usize)) {
    let counts: Vec<usize> = cases
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let (elapsed, count) = query(index);
            println!("first={name} us={elapsed} matches={count}");
            count
        })
        .collect();
    if sample {
        return;
    }
    for round in 1..=ROUNDS {
        let mut samples = Vec::with_capacity(SAMPLES);
        for i in 0..WARMUP + SAMPLES {
            let index = (SEED + i + round - 1) % cases.len();
            let (elapsed, count) = query(index);
            assert_eq!(count, counts[index]);
            if i >= WARMUP {
                samples.push(elapsed);
            }
        }
        report(round, samples);
    }
}

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    println!(
        "dataset=1 seed={SEED} os={} arch={} rounds={ROUNDS} warmup={WARMUP} samples={SAMPLES}",
        env::consts::OS,
        env::consts::ARCH
    );
    match args.as_slice() {
        [mode] if mode == "apps" => apps::run(),
        [mode] if mode == "render" => render::run(),
        [mode, n, rest @ ..] if mode == "files" && (rest.is_empty() || rest == ["sample"]) => {
            let count = n.parse().expect("number of paths");
            assert!(matches!(count, 10_000 | 100_000 | 1_000_000 | 10_000_000));
            files::run(count, !rest.is_empty());
        }
        _ => panic!("expected apps, render or files <10000|100000|1000000|10000000> [sample]"),
    }
}

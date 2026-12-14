use super::*;
use flowgo_core::{Generation, index::Root};
use flowgo_files::{Coverage, Entry, FileView, Phase, Snapshot, query::Request};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

fn path(i: usize) -> PathBuf {
    let name = if i.is_multiple_of(4) {
        "项目"
    } else {
        "record"
    };
    let code = if i % 10 < 2 {
        0
    } else {
        (i * 48271 + SEED) % 10_000_000 + 1
    };
    let ext = ["txt", "md", "rs", "pdf", "json"][i % 5];
    let shard = i / 1000 % 10;
    let group = i / 1000;
    let set = i / 10;
    format!(r"shard{shard:02}\group{group:05}\set{set:06}\{name}-{code:08}.{ext}").into()
}

fn fixture(count: usize) -> FileView {
    let mut entries = Snapshot::new();
    let stamp = UNIX_EPOCH + Duration::from_secs(1_797_000_000);
    for i in 0..count {
        let entry = Entry {
            number: None,
            directory: false,
            size: (i % 4096 + 1) as u64,
            modified: Some(stamp),
            created: None,
            attributes: 0,
        };
        assert!(entries.insert(path(i), entry).is_none());
    }
    let mut view = FileView::default();
    view.coverage.push(Coverage {
        root: Root {
            path: r"D:\Synthetic".into(),
            alias: "demo".into(),
            identity: "dir:mock".into(),
        },
        phase: Phase::Ready,
        watching: false,
        verified: true,
        visited: count,
        updated: 1,
        entries: Arc::new(entries),
    });
    view
}
fn queries(count: usize) -> Vec<(Request, usize)> {
    let one = path(42);
    let name = one.file_name().unwrap().to_str().unwrap();
    [
        (format!("wfn:{name}"), 1),
        ("missingzz".into(), 0),
        ("项目".into(), count / 4),
        ("pysx:xm".into(), count / 4),
        ("@demo path:shard07".into(), count / 10),
        ("ext:rs".into(), count / 5),
        ("00000000".into(), count / 5),
        ("record".into(), 3 * count / 4),
    ]
    .into_iter()
    .map(|(input, n)| {
        (
            Request {
                input,
                limit: 8,
                ..Default::default()
            },
            n,
        )
    })
    .collect()
}

pub(super) fn run(count: usize, sample: bool) {
    let clock = Instant::now();
    memory("initial", clock);
    let view = fixture(count);
    assert_eq!(view.count(), count);
    println!(
        "mode=files count={count} depth=3 chinese=25% repeated=20% scope=ordered_top8_and_total sample_only={sample}"
    );
    memory("snapshot", clock);
    view.prepare_names(&Generation::default().begin());
    memory("prepared", clock);
    println!("packed_names_B={}", view.name_bytes());
    let queries = queries(count);
    let generation = Generation::default();
    let mut expected = vec![None; queries.len()];
    let now = UNIX_EPOCH + Duration::from_secs(1_797_000_000);
    bench(
        &[
            "exact",
            "empty",
            "cjk",
            "pinyin",
            "path",
            "extension",
            "duplicates",
            "common",
        ],
        sample,
        |i| {
            let (request, total) = &queries[i];
            let start = Instant::now();
            let page = view.search(request, now, &generation.begin()).unwrap();
            let us = start.elapsed().as_micros();
            assert_eq!(page.total, *total);
            assert!(!page.partial);
            assert_eq!(page.items.len(), (*total).min(8));
            assert_eq!(
                page.items,
                *expected[i].get_or_insert_with(|| page.items.clone())
            );
            (us, page.total)
        },
    );
    println!("packed_total_B={}", view.name_bytes());
    memory("done", clock);
}

#[test]
fn synthetic_name_distribution_and_scopes_match_declared_counts() {
    run(10_000, true);
}

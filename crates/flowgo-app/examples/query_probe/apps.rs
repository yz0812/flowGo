use super::*;
use flowgo_core::{Destination, Glyph, Preferences, Target};
use flowgo_search::Catalog;
const COUNT: usize = 10_000;

pub(super) fn catalog() -> Catalog {
    Catalog::new((0..COUNT).map(|i| {
        let token = (i * 9973 + SEED) % COUNT;
        let family = match i % 4 {
            0 => "项目工作台",
            1 => "Workspace",
            2 => "Editor",
            _ => "Studio",
        };
        Target::new(
            format!("app:{i:040x}"),
            format!("{family} {token:04}"),
            Glyph::Application,
            Destination::Program(format!(r"D:\Synthetic\{token:04}\tool.exe").into()),
            "suite",
        )
    }))
}

pub(super) fn run() {
    let clock = Instant::now();
    memory("initial", clock);
    let catalog = catalog();
    assert_eq!(catalog.len(), COUNT);
    let mut prefs = Preferences::safe_start();
    let pinned = format!("app:{:040x}", 0);
    prefs.aliases.insert("xm42".into(), vec![pinned.clone()]);
    memory("catalog", clock);
    println!("mode=apps count={COUNT} chinese=25% duplicates=0 scope=all_ranked_matches");
    let queries = [
        "xm42",
        "项目 0042",
        "xm",
        "xiangmu",
        "workspace",
        "suite",
        "missingzz",
        "studio 2",
    ];
    bench(
        &[
            "alias", "mixed", "initials", "pinyin", "english", "all", "empty", "narrow",
        ],
        false,
        |i| {
            let start = Instant::now();
            let results = catalog.query(queries[i], &prefs, 1_797_000_000);
            let us = start.elapsed().as_micros();
            let n = results.items.len();
            match i {
                0 => {
                    assert!(results.exact_alias);
                    assert_eq!(results.items[0].id, pinned);
                }
                1 => assert_eq!(results.items[0].id, pinned),
                5 => assert_eq!(n, COUNT),
                6 => assert_eq!(n, 0),
                _ => assert!(n > 0),
            }
            (us, n)
        },
    );
    memory("done", clock);
}

#[test]
fn fixture_has_one_unique_target_per_record() {
    let c = catalog();
    assert_eq!(c.len(), COUNT);
    assert_eq!(
        c.get(&format!("app:{:040x}", 0)).unwrap().title,
        "项目工作台 0042"
    );
}

//! CPU-only CPUI frames for the production launcher and query engine. No
//! Windows input, desktop registration, native presentation or action dispatch.
use super::*;
use cpui::{App, Context, Key, Offscreen, Ui};
use flowgo_core::Preferences;
use flowgo_search::Catalog;
use flowgo_ui::{
    launcher::{Launcher, Results},
    palette,
};

const BROAD: &str = "项目 004";
const NARROW: &str = "项目 0042";
const LIST: &str = "suite";

struct Scene {
    catalog: Catalog,
    prefs: Preferences,
    launcher: Launcher,
}

fn results(catalog: &Catalog, prefs: &Preferences, query: &str) -> Results {
    let m = catalog.query_with_labels(query, prefs, 1_797_000_000, flowgo_ui::language::tr);
    Results {
        items: m.items,
        tiles: m.tiles,
        require_choice: m.require_choice,
        exact_alias: m.exact_alias,
        warning: m.warning.map(flowgo_ui::language::tr).map(str::to_owned),
        ..Default::default()
    }
}

impl App for Scene {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let intent = self
            .launcher
            .show(ui, &self.prefs, |q| results(&self.catalog, &self.prefs, q));
        assert!(intent.is_none());
    }
}

fn output_region(surface: &Offscreen) -> Vec<u32> {
    let frame = surface.snapshot();
    let width = frame.width as usize;
    // Exclude the edit and its blinking caret, and the footer.
    frame.pixels[110 * width..625 * width].to_vec()
}

fn exercise(scroll: bool, rounds: usize, warmup: usize, samples: usize) {
    let mut scene = Scene {
        catalog: apps::catalog(),
        prefs: Preferences::safe_start(),
        launcher: Launcher::default(),
    };
    let checks = [BROAD, NARROW].map(|q| results(&scene.catalog, &scene.prefs, q));
    assert!(checks[0].items.len() > checks[1].items.len() && !checks[1].items.is_empty());
    let list = results(&scene.catalog, &scene.prefs, LIST);
    assert_eq!(list.items.len(), scene.catalog.len());
    scene.launcher.resume(Instant::now());
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(720., 618., 1.25).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut scene);
    }
    ctx.input.text = if scroll { LIST } else { BROAD }.to_owned();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut scene);
    }
    assert_eq!(scene.launcher.query, if scroll { LIST } else { BROAD });
    let kind = if scroll { "scroll" } else { "input" };
    println!(
        "mode=render kind={kind} surface=720x618 scale=1.25 apps={} broad={} narrow={} list={}",
        scene.catalog.len(),
        checks[0].items.len(),
        checks[1].items.len(),
        list.items.len()
    );
    let mut step = 0;
    for round in 1..=rounds {
        let mut rows = Vec::with_capacity(samples);
        let mut previous = Vec::new();
        for i in 0..(warmup + samples) {
            step += 1;
            let start = Instant::now();
            if scroll {
                ctx.input.push_key(Key::Down);
            } else if step % 2 == 1 {
                ctx.input.text.push('2');
            } else {
                ctx.input.push_key(Key::Backspace);
            }
            let frame = ctx.frame(&mut surface, &mut scene);
            let elapsed = start.elapsed().as_micros();
            assert!(frame.drawn && frame.ime && frame.ime_area.is_some());
            let current = &scene.launcher;
            if scroll {
                assert_eq!(current.selected, step);
                assert_eq!(current.results.items[step].id, list.items[step].id);
            } else {
                assert_eq!(current.query, [BROAD, NARROW][step % 2]);
                let expected = &checks[step % 2].items;
                assert_eq!(current.results.items.len(), expected.len());
                assert!(
                    current
                        .results
                        .items
                        .iter()
                        .take(8)
                        .zip(expected)
                        .all(|(a, b)| a.id == b.id)
                );
            }
            // Check the measured draw itself after stopping the timer.
            // Include the point at which scrolling moves beyond the first page.
            if i + 2 == warmup + samples {
                previous = output_region(&surface);
            } else if i + 1 == warmup + samples {
                assert!(
                    previous != output_region(&surface),
                    "unchanged result pixels"
                );
            }
            if i >= warmup {
                rows.push(elapsed);
            }
        }
        let over = rows.iter().filter(|&&us| us * 60 > 1_000_000).count();
        let total: u128 = rows.iter().sum();
        println!(
            "over_60hz_budget={over} cpu_frames_per_s={:.1}",
            1e6 * samples as f64 / total as f64
        );
        report(round, rows);
    }
}
pub(super) fn run() {
    for scroll in [false, true] {
        exercise(scroll, ROUNDS, WARMUP, SAMPLES);
    }
}

#[test]
fn input_updates_results_and_scrolling_preserves_order() {
    for scroll in [false, true] {
        exercise(scroll, 1, 2, 10);
    }
}

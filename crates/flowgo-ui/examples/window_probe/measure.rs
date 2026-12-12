//! No native window, real CPU layout/input/rendering. No key registration here.
use super::*;
use cpui::{Context, Offscreen};
use std::{fs, time::Instant};

pub fn run() -> Result<(), Box<dyn Error>> {
    let output = std::path::Path::new("target/window-probe");
    fs::create_dir_all(output)?;
    for (scale, dark) in [(1.0, false), (1.5, true), (2.0, false)] {
        let mut target = Offscreen::new(WIDTH as f32, HEIGHT as f32, scale)?;
        let mut ctx = Context::new(palette(dark));
        let mut app = Probe::new();
        for _ in 0..5 {
            ctx.frame(&mut target, &mut app);
        }
        let snap = target.snapshot();
        let pixels: Vec<_> = snap
            .pixels
            .iter()
            .flat_map(|&p| {
                let [blue, green, red, _] = p.to_le_bytes();
                [red, green, blue, 255]
            })
            .collect();
        let file = output.join(format!("probe-{}.png", (scale * 100.0) as u32));
        fs::write(
            &file,
            cpui_render::png::encode(snap.width, snap.height, &pixels),
        )?;
        let mut samples = Vec::new();
        let mut peak_rows = 0;
        for _ in 0..120 {
            ctx.input.push_key(Key::Down);
            let start = Instant::now();
            let out = ctx.frame(&mut target, &mut app);
            samples.push(start.elapsed().as_micros());
            assert!(out.drawn && out.ime && out.ime_area.is_some());
            peak_rows = peak_rows.max(app.rows_built);
        }
        samples.sort_unstable();
        let (working, private) = flowgo_platform::windows::process_memory()?;
        println!(
            "scale={scale} dark={dark} n={} p50_us={} p95_us={} max_row_builds={} selection={} working_set_B={working} private_commit_B={private} {}",
            samples.len(),
            samples[59],
            samples[113],
            peak_rows,
            app.selected,
            file.display()
        );
        assert_eq!(app.selected, 120);
        assert!(peak_rows > 0 && peak_rows < 40);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (Context, Offscreen, Probe) {
        let mut surface = Offscreen::new(WIDTH as f32, HEIGHT as f32, 1.0).unwrap();
        let mut ctx = Context::new(palette(false));
        let mut app = Probe::new();
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        (ctx, surface, app)
    }
    #[test]
    fn composition_and_commit_never_accept_a_result() {
        let (mut ctx, mut surface, mut app) = setup();
        ctx.input.preedit = "xiangmu".into();
        for key in [Key::Down, Key::Enter, Key::Escape] {
            ctx.input.push_key(key);
            let out = ctx.frame(&mut surface, &mut app);
            let rect = out.ime_area.expect("candidate anchor");
            assert!(out.ime && rect.y >= 0.0 && rect.y < HEADER as f32 && !out.hide_window);
            assert_eq!((app.selected, app.sampled), (0, None));
            assert!(app.query.is_empty());
        }
        ctx.input.preedit.clear();
        ctx.input.text = "项目".into();
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.query, "项目");
        assert_eq!(app.matches.len(), 5000);
        assert_eq!(app.sampled, None);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.sampled, Some(0));
        ctx.input.push_key(Key::Escape);
        assert!(!ctx.frame(&mut surface, &mut app).hide_window);
        assert!(app.query.is_empty());
        ctx.input.push_key(Key::Escape);
        assert!(ctx.frame(&mut surface, &mut app).hide_window);
    }
    #[test]
    fn virtual_view_reaches_last_row_and_resets_when_filtered() {
        let (mut ctx, mut surface, mut app) = setup();
        assert_eq!(app.first_drawn, 0);
        assert!((1..40).contains(&app.rows_built));
        app.selected = COUNT - 2;
        ctx.input.push_key(Key::Down);
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(app.last_drawn, COUNT - 1);
        assert!((1..40).contains(&app.rows_built));
        ctx.input.text = "00001".into();
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(app.matches, [0]);
        assert_eq!((app.selected, app.first_drawn), (0, 0));
        ctx.input.text = "无匹配".into();
        ctx.frame(&mut surface, &mut app);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert!(app.matches.is_empty() && app.sampled.is_none());
    }
}

//! 无边框窗口的布局与交互；技术验证入口在 examples 下。
#![forbid(unsafe_code)]
pub mod batch;
pub mod browse;
mod contrast;
pub use contrast::{accent_themes, themes};
pub mod files;
pub mod language;
pub mod launcher;
pub mod preview;
pub mod settings;

use cpui::{Color, Theme};

fn app_initials(ui: &mut cpui::Ui<'_>, name: &str, size: i32) {
    let t = ui.theme();
    let initials = name
        .chars()
        .filter(char::is_ascii_uppercase)
        .take(2)
        .collect::<String>();
    let text = if initials.is_empty() {
        name.chars().take(1).collect()
    } else {
        initials
    };
    ui.column()
        .size(size, size)
        .rounded(9)
        .bg(t.accent)
        .center()
        .children(|ui| {
            ui.text(text)
                .text_size(14)
                .font_bold()
                .text_color(t.accent_foreground);
        });
}

pub const WIDTH: i32 = 720;
pub const HEADER: i32 = 64;
pub const FOOTER: i32 = 40;
pub const ROW: i32 = 48;
pub const ROWS: i32 = 8;
pub const HEIGHT: i32 = HEADER + FOOTER + ROWS * ROW;

/// Physical window bounds. Scale dimensions, never a secondary display's origin.
#[derive(Debug, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Fit the actual launcher (including a side preview) to a work area. The
/// origin is already in desktop coordinates, only dimensions need DPI scaling.
pub fn fit_launcher(
    area: flowgo_platform::windows::WorkArea,
    logical_width: i32,
    logical_height: i32,
) -> Option<Placement> {
    let flowgo_platform::windows::WorkArea {
        left,
        top,
        width,
        height,
        dpi,
    } = area;
    if width <= 0 || height <= 0 || logical_width <= 0 || logical_height <= 0 || dpi == 0 {
        return None;
    }
    let px = |v: i32| ((i64::from(v) * i64::from(dpi) + 48) / 96).clamp(1, i32::MAX as i64) as i32;
    let w = px(logical_width).min(width);
    let anchor = ((i64::from(height) * 22 + 50) / 100) as i32;
    let minimum = px(HEADER + FOOTER + ROW);
    let dy = anchor.min((height - minimum).max(0));
    // Keep the input in place as the preview grows to the right, moving it
    // left only as far as the edge of the work area requires.
    let dx = ((width - px(WIDTH)) / 2).clamp(0, width - w);
    let out = Placement {
        x: left.checked_add(dx)?,
        y: top.checked_add(dy)?,
        width: w,
        height: px(logical_height).min(height - dy),
    };
    out.x.checked_add(out.width)?;
    out.y.checked_add(out.height)?;
    Some(out)
}

pub fn placement(left: i32, top: i32, width: i32, height: i32, dpi: u32) -> Option<Placement> {
    let area = flowgo_platform::windows::WorkArea {
        left,
        top,
        width,
        height,
        dpi,
    };
    let mut bounds = fit_launcher(area, WIDTH, HEIGHT)?;
    // The probe has fixed rows. The product uses a scrollable dynamic layout.
    let px = |v: i32| ((i64::from(v) * i64::from(dpi) + 48) / 96).clamp(1, i32::MAX as i64) as i32;
    let rows = ((bounds.height - px(HEADER + FOOTER)) / px(ROW)).clamp(1, ROWS);
    bounds.height = bounds.height.min(px(HEADER + FOOTER + rows * ROW));
    Some(bounds)
}

/// Semantic colors from the existing Stitch FlowKit system. System fonts are used locally.
pub fn palette(dark: bool) -> Theme {
    let mut t = if dark { Theme::dark() } else { Theme::light() };
    let pair = |light, night| Color::hex(if dark { night } else { light });
    t.background = pair(0xfaf9f6, 0x121412);
    t.surface = pair(0xffffff, 0x1a1c1a);
    t.muted = pair(0xefeeeb, 0x1f201e);
    t.foreground = pair(0x1a1c1a, 0xe3e2e0);
    t.muted_foreground = pair(0x3f493f, 0xbecabc);
    t.accent = pair(0x00652c, 0x79db8d);
    t.accent_foreground = pair(0xffffff, 0x003916);
    t.ring = t.accent;
    t.secondary = pair(0xdae6d7, 0x3f493f);
    t.secondary_foreground = t.foreground;
    t.border = pair(0xbecabc, 0x3f493f);
    t.danger = pair(0xba1a1a, 0xffb4ab);
    contrast::interaction_colors(&mut t, dark);
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_origin_and_side_taskbar_survive_two_x_scaling() {
        let p = placement(-3760, -210, 3760, 2160, 192).unwrap();
        assert_eq!(
            p,
            Placement {
                x: -2600,
                y: 265,
                width: 1440,
                height: 976
            }
        );
    }
    #[test]
    fn active_launcher_clamps_expansion_and_preserves_anchor_at_mixed_dpi() {
        use flowgo_platform::windows::WorkArea;
        for dpi in [96, 120, 144, 192] {
            for (left, top, width, height) in [
                (-1880, -80, 1880, 1080),
                (0, 72, 3200, 1550),
                (-690, 32, 640, 1240),
                (20, -400, 420, 230),
                (0, 0, 128, 85),
            ] {
                let area = WorkArea {
                    left,
                    top,
                    width,
                    height,
                    dpi,
                };
                let base = fit_launcher(area, WIDTH, 66).unwrap();
                let list = fit_launcher(area, WIDTH, 650).unwrap();
                let preview = fit_launcher(area, 1040, 650).unwrap();
                for p in [&base, &list, &preview] {
                    assert!(p.width > 0 && p.height > 0);
                    assert!(p.x >= left && p.x + p.width <= left + width);
                    assert!(p.y >= top && p.y + p.height <= top + height);
                }
                assert_eq!((base.x, base.y), (list.x, list.y));
                assert_eq!(base.y, preview.y);
                assert_eq!(preview.x, base.x.min(left + width - preview.width));
                if height >= 1000 {
                    assert_eq!(list.y - top, (height as f32 * 0.22).round() as i32);
                }
                if height <= 230 {
                    assert!(list.height >= height.min((152 * dpi / 96) as i32));
                }
            }
        }
        assert!(placement(i32::MAX - 1, 0, 100, 700, 96).is_none());
        assert!(placement(0, i32::MAX - 1, 100, 700, 96).is_none());
    }

    #[test]
    fn portrait_and_short_displays_do_not_clip_chrome() {
        for (w, h, dpi) in [
            (600, 1200, 144),
            (768, 600, 120),
            (360, 230, 96),
            (320, 100, 144),
        ] {
            let p = placement(-w, 40, w, h, dpi).unwrap();
            assert!(p.x >= -w && p.x + p.width <= 0 && p.y >= 40 && p.y + p.height <= h + 40);
        }
        assert!(placement(0, 0, 0, 1200, 96).is_none());
    }
}

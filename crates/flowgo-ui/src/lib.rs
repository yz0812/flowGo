//! 无边框窗口的布局与交互；技术验证入口在 examples 下。
#![forbid(unsafe_code)]
pub mod batch;
pub mod browse;
mod contrast;
pub use contrast::themes;
pub mod files;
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

pub fn placement(left: i32, top: i32, width: i32, height: i32, dpi: u32) -> Option<Placement> {
    if width <= 0 || height <= 0 || dpi == 0 {
        return None;
    }
    let px = |logical: i32| ((i64::from(logical) * i64::from(dpi) + 48) / 96) as i32;
    let w = px(WIDTH).min(width);
    let chrome = px(HEADER + FOOTER);
    let anchor = (height as f64 * 0.22).round() as i32;
    // Keep the search field anchored when the list shrinks. Only move it up if
    // the work area cannot fit the input, footer and one item below the anchor.
    let offset = anchor.min((height - chrome - px(ROW)).max(0));
    let available = height - offset;
    let rows = ((available - chrome) / px(ROW).max(1)).clamp(1, ROWS);
    Some(Placement {
        x: left + (width - w) / 2,
        y: top + offset,
        width: w,
        height: px(HEADER + FOOTER + rows * ROW).min(available),
    })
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

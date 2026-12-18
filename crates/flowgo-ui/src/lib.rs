//! 无边框窗口的布局与交互；技术验证入口在 examples 下。
#![forbid(unsafe_code)]
pub mod batch;
pub mod browse;
mod contrast;
mod toggle;
pub use contrast::{accent_themes, themes};
pub mod files;
pub mod language;
pub mod launcher;
pub mod preview;
pub mod settings;

use cpui::{Color, Theme};

fn embedded_logo() -> &'static cpui::Bitmap {
    static LOGO: std::sync::OnceLock<cpui::Bitmap> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| {
        let pixels = image::ImageReader::with_format(
            std::io::Cursor::new(include_bytes!("../../flowgo-app/assets/flowgo.png")),
            image::ImageFormat::Png,
        )
        .decode()
        .expect("embedded flowGo logo")
        .into_rgba8();
        cpui::Bitmap::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
            .expect("valid logo dimensions")
    })
}

pub fn app_icon() -> cpui::Bitmap {
    embedded_logo().clone()
}

/// Inter (OFL), Latin subset at the text optical size, weights 400–700, gzip-compressed.
const LATIN_FONT_GZ: &[u8] = include_bytes!("../assets/fonts/Inter-flowgo.ttf.gz");
/// Noto Sans SC (OFL), subset to GB2312 plus every Han character in the sources and pinned
/// to weights 400–700; `assets/fonts/subset_chars.py` documents how it was built.
const CJK_FONT_GZ: &[u8] = include_bytes!("../assets/fonts/NotoSansSC-flowgo.ttf.gz");

fn inflate_font(compressed: &[u8], name: &str) -> Vec<u8> {
    use std::io::Read;
    let mut font = Vec::with_capacity(compressed.len() * 2);
    flate2::read::GzDecoder::new(compressed)
        .read_to_end(&mut font)
        .unwrap_or_else(|e| panic!("embedded {name} font is not valid gzip: {e}"));
    font
}

/// Fonts are decompressed once on first use; `FontSpec::Bytes` needs a `'static` slice.
fn latin_font() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| inflate_font(LATIN_FONT_GZ, "Inter"))
        .as_slice()
}

fn cjk_font() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| inflate_font(CJK_FONT_GZ, "Noto Sans SC"))
        .as_slice()
}

/// Interface fonts before the system fallbacks: user choices first, then the bundled Inter
/// for Latin and Noto Sans SC for Chinese. Characters outside both subsets still fall back
/// to Segoe UI and Microsoft YaHei.
pub fn ui_fonts(custom: &[&str]) -> Vec<cpui::FontSpec> {
    custom
        .iter()
        .filter(|name| !name.is_empty())
        .map(|name| cpui::FontSpec::Name((*name).to_owned()))
        .chain([
            cpui::FontSpec::Bytes(latin_font()),
            cpui::FontSpec::Bytes(cjk_font()),
        ])
        .collect()
}

fn logo(ui: &mut cpui::Ui<'_>, size: i32, private: bool) {
    let t = ui.theme();
    if private || contrast::active(t) {
        ui.icon(if private {
            cpui::IconName::Shield
        } else {
            cpui::IconName::Zap
        })
        .size(size)
        .text_color(t.accent);
        return;
    }
    ui.image(embedded_logo()).size(size, size);
}

pub fn window_bar(ui: &mut cpui::Ui<'_>, title: &str, subtitle: Option<&str>, show_tooltips: bool) {
    let t = ui.theme();
    let maximized = ui.window_maximized();
    let controls = cpui::Theme {
        control_height: 28.,
        ..t
    };
    let close_theme = cpui::Theme {
        control_height: 28.,
        muted: contrast::danger_surface(t).0,
        foreground: t.foreground,
        ..t
    };
    let bar_bg = if contrast::active(t) || !t.is_dark() {
        t.surface
    } else {
        Color::hex(0x13131a)
    };
    ui.column().w_fill().bg(bar_bg).children(|ui| {
        ui.row()
            .w_fill()
            .h(38)
            .pl(14)
            .pr(6)
            .gap(8)
            .items_center()
            .drag_window()
            .children(|ui| {
                logo(ui, 18, false);
                ui.text(title).text_size(13).font_semibold();
                if let Some(sub) = subtitle {
                    ui.text(sub).text_size(11).mono().muted();
                }
                ui.spacer();
                ui.row().gap(2).items_center().children(|ui| {
                    ui.with_theme(controls, |ui| {
                        let min_label = language::tr("最小化");
                        if ui
                            .button(min_label)
                            .icon(cpui::IconName::Minus)
                            .icon_only()
                            .ghost()
                            .when(show_tooltips, |b| b.tooltip(min_label))
                            .aria_label(min_label)
                            .clicked()
                        {
                            ui.minimize_window();
                        }
                        let max_label = if maximized {
                            language::tr("还原")
                        } else {
                            language::tr("最大化")
                        };
                        if ui
                            .button(max_label)
                            .icon(if maximized {
                                cpui::IconName::WindowRestore
                            } else {
                                cpui::IconName::WindowMaximize
                            })
                            .icon_only()
                            .ghost()
                            .when(show_tooltips, |b| b.tooltip(max_label))
                            .aria_label(max_label)
                            .maximize_button()
                            .clicked()
                        {
                            ui.set_window_maximized(!maximized);
                        }
                    });
                    ui.with_theme(close_theme, |ui| {
                        let close_label = language::tr("关闭");
                        if ui
                            .button(close_label)
                            .icon(cpui::IconName::Close)
                            .icon_only()
                            .ghost()
                            .when(show_tooltips, |b| b.tooltip(close_label))
                            .aria_label(close_label)
                            .clicked()
                        {
                            ui.request_close();
                        }
                    });
                });
            });
        ui.row()
            .w_fill()
            .h(1)
            .bg(contrast::hairline(t))
            .children(|_| {});
    });
}

mod native_icons;

pub const WIDTH: i32 = flowgo_core::HomeLayout::DEFAULT_WIDTH;
pub const PREVIEW_WIDTH: i32 = 400;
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
    base_width: i32,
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
    if width <= 0
        || height <= 0
        || base_width <= 0
        || logical_width <= 0
        || logical_height <= 0
        || dpi == 0
    {
        return None;
    }
    let px = |v: i32| ((i64::from(v) * i64::from(dpi) + 48) / 96).clamp(1, i32::MAX as i64) as i32;
    let w = px(logical_width).min(width);
    let anchor = ((i64::from(height) * 22 + 50) / 100) as i32;
    let minimum = px(HEADER + FOOTER + ROW);
    let dy = anchor.min((height - minimum).max(0));
    // Keep the input in place as the preview grows to the right, moving it
    // left only as far as the edge of the work area requires.
    let dx = ((width - px(base_width)) / 2).clamp(0, width - w);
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
    let mut bounds = fit_launcher(area, WIDTH, WIDTH, HEIGHT)?;
    // The probe has fixed rows. The product uses a scrollable dynamic layout.
    let px = |v: i32| ((i64::from(v) * i64::from(dpi) + 48) / 96).clamp(1, i32::MAX as i64) as i32;
    let rows = ((bounds.height - px(HEADER + FOOTER)) / px(ROW)).clamp(1, ROWS);
    bounds.height = bounds.height.min(px(HEADER + FOOTER + rows * ROW));
    Some(bounds)
}

const GREEN: u32 = 0x07c160;
const DARK_GREEN: u32 = 0x029e74;

// Small labels need more contrast than filled controls on light surfaces.
pub fn accent_text(t: Theme) -> Color {
    if !contrast::active(t)
        && ((t.is_dark() && t.accent == Color::hex(DARK_GREEN))
            || (!t.is_dark() && t.accent == Color::hex(GREEN)))
    {
        Color::hex(if t.is_dark() { 0x10b989 } else { 0x047236 })
    } else {
        t.accent
    }
}

/// Semantic colors from the existing Stitch FlowKit system. System fonts are used locally.
pub fn palette(dark: bool) -> Theme {
    let mut t = if dark { Theme::dark() } else { Theme::light() };
    let pair = |light, night| Color::hex(if dark { night } else { light });
    // Dark: cool graphite steps (canvas < surface < muted < selected) rather than
    // inverted light grays, so layers separate without a purple cast.
    t.background = pair(0xffffff, 0x16171b);
    t.surface = pair(0xffffff, 0x1c1d22);
    t.muted = pair(0xf2f4f7, 0x24252b);
    t.foreground = pair(0x272b34, 0xdde0e6);
    t.muted_foreground = pair(0x646b78, 0x959aa5);
    t.accent = pair(GREEN, DARK_GREEN);
    t.accent_foreground = Color::hex(0xffffff);
    t.secondary = pair(0xf0faf4, 0x2a2c33);
    t.secondary_foreground = t.foreground;
    t.border = pair(0xe5e7eb, 0x2e3038);
    t.danger = pair(0xcf2e30, 0xf08b8b);
    contrast::interaction_colors(&mut t, dark);
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_fonts_inflate_once_to_ttf() {
        for (font, compressed) in [(latin_font(), LATIN_FONT_GZ), (cjk_font(), CJK_FONT_GZ)] {
            assert_eq!(&font[..4], b"\x00\x01\x00\x00");
            assert!(font.len() > compressed.len());
        }
        assert_eq!(latin_font().as_ptr(), latin_font().as_ptr());
        assert_eq!(cjk_font().as_ptr(), cjk_font().as_ptr());
    }
    #[test]
    fn physical_origin_and_side_taskbar_survive_two_x_scaling() {
        let p = placement(-3760, -210, 3760, 2160, 192).unwrap();
        assert_eq!(
            p,
            Placement {
                x: -2440,
                y: 265,
                width: 1120,
                height: 976
            }
        );
    }
    #[test]
    fn custom_width_centers_the_input_and_keeps_it_fixed_for_preview() {
        let area = flowgo_platform::windows::WorkArea {
            left: -3000,
            top: 0,
            width: 3000,
            height: 1600,
            dpi: 144,
        };
        for width in [480, WIDTH, 640, 960] {
            let base = fit_launcher(area, width, width, 66).unwrap();
            let expanded = fit_launcher(area, width, width + PREVIEW_WIDTH, 500).unwrap();
            assert_eq!(base.width, width * 3 / 2);
            assert_eq!(2 * base.x + base.width, -3000);
            assert_eq!(base.x, expanded.x);
        }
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
                let base = fit_launcher(area, WIDTH, WIDTH, 66).unwrap();
                let list = fit_launcher(area, WIDTH, WIDTH, 650).unwrap();
                let preview = fit_launcher(area, WIDTH, WIDTH + PREVIEW_WIDTH, 650).unwrap();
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

//! Use the user's high contrast palette for both appearances without persisting it.
use cpui::{Color, Theme};
use flowgo_core::Accent;
use flowgo_platform::windows::{SystemColors, VisualSettings};

fn luminance(c: Color) -> f32 {
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}
fn ratio(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn tint(base: Color, ink: Color, weight: f32) -> Color {
    let mix = |a: f32, b: f32| a + (b - a) * weight;
    Color {
        r: mix(base.r, ink.r),
        g: mix(base.g, ink.g),
        b: mix(base.b, ink.b),
        a: 1.,
    }
}
pub(crate) fn readable(bg: Color, ink: Color) -> Color {
    if ratio(bg, ink) >= 4.5 {
        ink
    } else if luminance(bg) > 0.179 {
        Color::hex(0)
    } else {
        Color::hex(0xffffff)
    }
}

fn system(colors: SystemColors) -> Theme {
    let bg = Color::hex(colors.background);
    let fg = readable(bg, Color::hex(colors.text));
    let highlight = Color::hex(colors.highlight);
    let accent = if ratio(bg, highlight) >= 4.5 {
        highlight
    } else {
        fg
    };
    let selected = readable(accent, Color::hex(colors.selected_text));
    let link = Color::hex(colors.link);
    let ring = if ratio(bg, link) >= 3. { link } else { fg };
    // CPUI draws ordinary text selections behind the existing foreground.
    let subtle = |ink, weight| {
        let color = tint(bg, ink, weight);
        if ratio(color, fg) >= 4.5 { color } else { bg }
    };
    Theme {
        background: bg,
        foreground: fg,
        surface: bg,
        muted: subtle(fg, 0.08),
        muted_foreground: fg,
        border: fg,
        border_strong: fg,
        ring,
        accent,
        accent_hover: accent,
        accent_active: accent,
        accent_foreground: selected,
        secondary: subtle(fg, 0.17),
        secondary_foreground: fg,
        danger: fg,
        danger_hover: fg,
        danger_active: fg,
        danger_foreground: bg,
        success: fg,
        success_foreground: bg,
        warning: fg,
        warning_foreground: bg,
        shadow: bg.alpha(0.),
        scrim: bg.alpha(0.7),
        tooltip: fg,
        tooltip_foreground: bg,
        selection: subtle(accent, 0.33),
        motion: 0.,
        disabled_opacity: 0.72,
        ..super::palette(luminance(bg) < 0.179)
    }
}

pub fn themes(settings: VisualSettings) -> [Theme; 2] {
    accent_themes(settings, Accent::Green)
}

pub(crate) fn source_rgb(accent: Accent, windows: Option<u32>) -> u32 {
    match accent {
        Accent::Green => 0x00652c,
        Accent::Indigo => 0x3857c8,
        Accent::Violet => 0x7b42bc,
        Accent::Amber => 0xb26a00,
        Accent::Windows => windows.unwrap_or(0x00652c),
        Accent::Custom([r, g, b]) => u32::from_be_bytes([0, r, g, b]),
    }
}

pub(super) fn interaction_colors(t: &mut Theme, dark: bool) {
    let towards = Color::hex(if dark { 0xffffff } else { 0 });
    t.ring = t.accent;
    t.accent_hover = tint(t.accent, towards, 0.09);
    t.accent_active = tint(t.accent, towards, 0.17);
    t.selection = tint(t.surface, t.accent, 0.22);
}

fn apply_accent(t: &mut Theme, dark: bool, source: Accent, windows: Option<u32>) {
    if source == Accent::Green || (source == Accent::Windows && windows.is_none()) {
        return;
    }
    let raw = match (source, dark) {
        (Accent::Indigo, true) => 0x9fb5ff,
        _ => source_rgb(source, windows),
    };
    let ink = Color::hex(raw);
    let toward = Color::hex(if dark { 0xffffff } else { 0 });
    // Text also appears on selected rows. Adjust the displayed color only.
    for step in 0..=100 {
        let color = tint(ink, toward, step as f32 / 100.);
        let selected = tint(t.surface, color, if dark { 0.12 } else { 0.09 });
        if [t.surface, t.background, t.muted, selected]
            .into_iter()
            .all(|bg| ratio(bg, color) >= 4.5)
        {
            t.accent = color;
            t.secondary = selected;
            t.accent_foreground = readable(color, t.surface);
            interaction_colors(t, dark);
            break;
        }
    }
}

pub fn accent_themes(settings: VisualSettings, source: Accent) -> [Theme; 2] {
    if let Some(colors) = settings.contrast {
        return [system(colors); 2];
    }
    [false, true].map(|dark| {
        let mut t = super::palette(dark);
        apply_accent(&mut t, dark, source, settings.accent);
        if settings.reduce_motion {
            t.motion = 0.;
        }
        t
    })
}

// The contrast palette always uses solid text-colored borders and flat surfaces.
// This also works for nested UI scopes and offscreen frames without global state.
pub(crate) fn active(t: Theme) -> bool {
    t.border == t.foreground && t.background == t.surface && t.motion == 0.
}

pub(crate) fn selected(t: Theme, on: bool) -> Theme {
    if !on || !active(t) {
        return t;
    }
    let fg = t.accent_foreground;
    let bg = t.accent;
    Theme {
        background: bg,
        surface: bg,
        secondary: bg,
        muted: bg,
        foreground: fg,
        muted_foreground: fg,
        secondary_foreground: fg,
        border: fg,
        border_strong: fg,
        ring: fg,
        accent: fg,
        accent_hover: fg,
        accent_active: fg,
        accent_foreground: bg,
        danger: fg,
        danger_hover: fg,
        danger_active: fg,
        danger_foreground: bg,
        ..t
    }
}

pub(crate) fn caution(t: Theme) -> (Color, Color, Color) {
    if active(t) {
        return (t.surface, t.foreground, t.border);
    }
    let [bg, fg, edge] = (if t.is_dark() {
        [0x422f14, 0xffda94, 0x835e24]
    } else {
        [0xfff4e0, 0x894509, 0xecd0a0]
    })
    .map(Color::hex);
    (bg, fg, edge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_keep_text_and_actions_readable_in_both_modes() {
        let settings = VisualSettings::default();
        assert_eq!(accent_themes(settings, Accent::Windows), themes(settings));
        for source in [
            Accent::Green,
            Accent::Indigo,
            Accent::Amber,
            Accent::Violet,
            Accent::Custom([255; 3]),
            Accent::Custom([0; 3]),
            Accent::Custom([255, 255, 0]),
            Accent::Custom([86, 85, 91]),
            Accent::Windows,
        ] {
            for t in accent_themes(
                VisualSettings {
                    accent: Some(0xff00ff),
                    ..settings
                },
                source,
            ) {
                for bg in [t.background, t.muted, t.surface, t.secondary] {
                    assert!(ratio(bg, t.accent) >= 4.5, "{source:?} on {bg:?}");
                }
                for bg in [t.accent, t.accent_hover, t.accent_active] {
                    assert!(
                        ratio(bg, t.accent_foreground) >= 4.5,
                        "{source:?} on {bg:?}"
                    );
                }
                assert!(ratio(t.selection, t.foreground) >= 4.5);
                assert_eq!(t.danger, super::super::palette(t.is_dark()).danger);
            }
        }
    }

    #[test]
    fn high_contrast_overrides_both_modes_and_keeps_readable_selection() {
        for (background, text, highlight, selected_text, link) in [
            (0, 0xffffff, 0x00ffff, 0, 0xffff00),
            (0xffffff, 0, 0x000080, 0xffffff, 0x000080),
            (0x120f10, 0xffff00, 0xf7de47, 0x181213, 0xffffff),
            (0x222222, 0x222222, 0x222222, 0x222222, 0x222222),
        ] {
            let settings = VisualSettings {
                contrast: Some(SystemColors {
                    background,
                    text,
                    highlight,
                    selected_text,
                    link,
                }),
                reduce_motion: false,
                accent: None,
            };
            let [t, dark] = themes(settings);
            assert_eq!(accent_themes(settings, Accent::Amber), [t, dark]);
            assert_eq!(t, dark);
            assert!(active(t));
            for (a, b) in [
                (t.background, t.foreground),
                (t.muted, t.muted_foreground),
                (t.secondary, t.foreground),
                (t.accent, t.accent_foreground),
                (t.danger, t.danger_foreground),
                (t.selection, t.foreground),
            ] {
                assert!(ratio(a, b) >= 4.5);
            }
            assert!(ratio(t.ring, t.background) >= 3.);
            let row = selected(t, true);
            assert_eq!(row.background, t.accent);
            assert!(ratio(row.secondary, row.foreground) >= 4.5);
            assert_eq!(selected(t, false), t);
        }
    }

    #[test]
    fn exiting_contrast_restores_user_themes_and_respects_reduced_motion() {
        let normal = [super::super::palette(false), super::super::palette(true)];
        assert_eq!(themes(VisualSettings::default()), normal);
        let reduced = themes(VisualSettings {
            reduce_motion: true,
            ..Default::default()
        });
        assert_eq!(reduced, normal.map(|t| Theme { motion: 0., ..t }));
        assert!(!active(reduced[0]) && !active(reduced[1]));
    }
}

//! Use the user's high contrast palette for both appearances without persisting it.
use cpui::{Color, Theme};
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
fn readable(bg: Color, ink: Color) -> Color {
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
    if let Some(colors) = settings.contrast {
        return [system(colors); 2];
    }
    [false, true].map(|dark| {
        let mut t = super::palette(dark);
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
            };
            let [t, dark] = themes(settings);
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

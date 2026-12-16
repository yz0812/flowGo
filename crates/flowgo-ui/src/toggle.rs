//! A Windows 11 style switch: an outlined track with a small knob when off, a filled accent
//! track with a larger knob when on. High contrast keeps the CPUI switch and its system colors.
use cpui::{Color, Key, Rect, Response, Ui, accesskit::Role};
use std::fmt::Display;

const W: f32 = 40.;
const H: f32 = 20.;
/// Room around the track for the keyboard focus ring.
const PAD: f32 = 2.;

pub struct Toggle<'u, 'a> {
    ui: &'u mut Ui<'a>,
    on: &'u mut bool,
    label: String,
    disabled: bool,
    result: Option<(Response, bool)>,
}

/// Same chain as `ui.switch(on, "")`: `.aria_label`, `.disabled`, then optionally
/// `.changed()` or `.response()`; dropping it draws it too.
pub fn switch<'u, 'a>(ui: &'u mut Ui<'a>, on: &'u mut bool) -> Toggle<'u, 'a> {
    Toggle {
        ui,
        on,
        label: String::new(),
        disabled: false,
        result: None,
    }
}

impl Toggle<'_, '_> {
    pub fn aria_label(mut self, label: impl Display) -> Self {
        self.label = label.to_string();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn changed(mut self) -> bool {
        self.finish().1
    }

    pub fn response(mut self) -> Response {
        self.finish().0
    }

    fn finish(&mut self) -> (Response, bool) {
        if let Some(done) = self.result {
            return done;
        }
        let t = self.ui.theme();
        let (on, label, disabled) = (&mut *self.on, self.label.as_str(), self.disabled);
        let done = if crate::contrast::active(t) {
            let response = self
                .ui
                .switch(on, "")
                .aria_label(label)
                .disabled(disabled)
                .response();
            (response, response.changed())
        } else {
            let ui = &mut *self.ui;
            let mut out = None;
            ui.row().disabled(disabled).children(|ui| {
                let level = ui.animate(("flowgo-toggle", label), *on as u8 as f32);
                let response = ui
                    .canvas(W + PAD * 2., H + PAD * 2.)
                    .keys(&[Key::Space, Key::Enter])
                    .aria_role(Role::Switch)
                    .aria_label(label)
                    .aria_value(if *on { "on" } else { "off" })
                    .paint(|p| paint(p, level, disabled));
                let flip = !disabled
                    && (response.clicked()
                        || ui.key_pressed_on(&response, Key::Space)
                        || ui.key_pressed_on(&response, Key::Enter));
                if flip {
                    *on = !*on;
                }
                out = Some((response, flip));
            });
            out.expect("toggle row always runs its children")
        };
        self.result = Some(done);
        done
    }
}

impl Drop for Toggle<'_, '_> {
    fn drop(&mut self) {
        self.finish();
    }
}

fn mix(a: Color, b: Color, k: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * k;
    Color {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: m(a.a, b.a),
    }
}

fn paint(p: &mut cpui::Painter<'_>, on: f32, disabled: bool) {
    let t = *p.theme();
    let response = p.response();
    let hover = if response.hovered() && !disabled {
        1.
    } else {
        0.
    };
    let fade = if disabled { t.disabled_opacity } else { 1. };
    let track = Rect::new(PAD, PAD, W, H);
    let ring = response.focus_ring();
    if ring > 0. {
        p.rounded(
            Rect::new(0., 0., W + PAD * 2., H + PAD * 2.),
            H / 2. + PAD,
            t.ring.alpha(ring * fade),
        );
        p.rounded(
            Rect::new(PAD - 0.5, PAD - 0.5, W + 1., H + 1.),
            H / 2. + 0.5,
            t.background,
        );
    }
    // Off: a 1px outline around the surface. On: the accent fills it.
    let outline = mix(t.muted_foreground, t.foreground, 0.35 * hover);
    let fill = if t.is_dark() {
        mix(t.surface, t.muted, hover)
    } else {
        mix(t.surface, t.muted, hover * 0.8)
    };
    let accent = mix(t.accent, t.accent_hover, hover);
    p.rounded(track, H / 2., mix(outline, accent, on).alpha(fade));
    let inner = Rect::new(PAD + 1., PAD + 1., W - 2., H - 2.);
    p.rounded(inner, H / 2. - 1., mix(fill, accent, on).alpha(fade));
    // The knob grows when on and slightly under the pointer, as on Windows 11.
    let d = 12. + 2. * on + hover;
    let x = PAD + 4. + (W - 8. - d) * on;
    let y = PAD + (H - d) / 2.;
    let knob = mix(outline, t.accent_foreground, on);
    p.rounded(Rect::new(x, y, d, d), d / 2., knob.alpha(fade));
}

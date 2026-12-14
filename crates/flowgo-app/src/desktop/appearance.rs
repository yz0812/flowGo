use super::*;
use windows::VisualSettings;

pub(super) struct AppearanceState {
    system: VisualSettings,
    themes: [cpui::Theme; 2],
    changed: bool,
}
impl Default for AppearanceState {
    fn default() -> Self {
        let system = VisualSettings::read().unwrap_or_default();
        Self {
            system,
            themes: flowgo_ui::themes(system),
            changed: false,
        }
    }
}

impl AppearanceState {
    pub(super) fn refresh(&mut self) {
        if let Ok(next) = VisualSettings::read()
            && next != self.system
        {
            self.system = next;
            self.themes = flowgo_ui::themes(next);
            self.changed = true;
        }
    }
    fn mode(&self, p: &Preferences) -> cpui::Appearance {
        if self.system.contrast.is_some() {
            if self.themes[0].is_dark() {
                cpui::Appearance::Dark
            } else {
                cpui::Appearance::Light
            }
        } else {
            match p.appearance {
                Appearance::System => cpui::Appearance::System,
                Appearance::Light => cpui::Appearance::Light,
                Appearance::Dark => cpui::Appearance::Dark,
            }
        }
    }
    pub(super) fn apply(&mut self, ui: &mut Ui<'_>, p: &Preferences) {
        if std::mem::take(&mut self.changed) {
            ui.set_themes(self.themes[0], self.themes[1]);
        }
        ui.set_appearance(self.mode(p));
    }
}

impl Desktop {
    pub(super) fn window(&self, title: &str, w: i32, h: i32) -> Options {
        let [light, dark] = self.appearance.themes;
        Options::new(title)
            .size(w, h)
            .themes(light, dark)
            .appearance(self.appearance.mode(&self.prefs))
    }
}

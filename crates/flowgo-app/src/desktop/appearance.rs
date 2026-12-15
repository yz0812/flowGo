use super::*;
use flowgo_core::Accent;
use flowgo_ui::language;
use windows::VisualSettings;

pub(super) struct AppearanceState {
    system: VisualSettings,
    themes: [cpui::Theme; 2],
    source: Accent,
    changed: bool,
    material: Option<(NonZeroIsize, u8)>,
}
impl Default for AppearanceState {
    fn default() -> Self {
        let system = VisualSettings::read().unwrap_or_default();
        Self {
            system,
            themes: flowgo_ui::themes(system),
            source: Accent::Green,
            changed: false,
            material: None,
        }
    }
}

impl AppearanceState {
    pub(super) fn refresh(&mut self) {
        if let Ok(next) = VisualSettings::read()
            && next != self.system
        {
            self.system = next;
            self.themes = flowgo_ui::accent_themes(next, self.source);
            self.changed = true;
            self.material = None;
        }
    }
    fn mode(&self, mode: Appearance) -> cpui::Appearance {
        if self.system.contrast.is_some() {
            if self.themes[0].is_dark() {
                cpui::Appearance::Dark
            } else {
                cpui::Appearance::Light
            }
        } else {
            match mode {
                Appearance::System => cpui::Appearance::System,
                Appearance::Light => cpui::Appearance::Light,
                Appearance::Dark => cpui::Appearance::Dark,
            }
        }
    }
    pub(super) fn colors(&self, source: Accent) -> [cpui::Theme; 2] {
        if self.source == source {
            self.themes
        } else {
            flowgo_ui::accent_themes(self.system, source)
        }
    }
}

impl Desktop {
    pub(super) fn sync_language(&self) -> bool {
        let next = self.prefs.language.english(windows::english_ui());
        let changed = language::english() != next;
        language::set_english(next);
        changed
    }

    fn effective_appearance(&self) -> (Appearance, Accent) {
        self.settings
            .appearance_preview()
            .unwrap_or((self.prefs.appearance, self.prefs.accent))
    }

    pub(super) fn apply_appearance(&mut self, ui: &mut Ui<'_>) {
        let locale = language::locale();
        if ui.locale() != locale {
            ui.set_locale(locale);
        }
        let window = ui.window();
        if window == settings_window() {
            ui.set_title(language::tr("flowGo 设置"));
        } else if window == file_window() {
            ui.set_title(language::tr("flowGo 文件搜索"));
        } else if window == guide_window() {
            ui.set_title(language::tr("flowGo · 首次引导"));
        }
        let (mode, source) = self.effective_appearance();
        let state = &mut self.appearance;
        if window == Window::MAIN
            && let Some(id) = handle(ui)
        {
            let choice = if self.read_only
                || self.prefs.private
                || state.system.contrast.is_some()
                || state.system.reduce_motion
            {
                0
            } else {
                self.prefs.layout.backdrop
            };
            if state.material != Some((id, choice)) {
                self.launcher.system_backdrop = windows::set_system_backdrop(id, choice);
                state.material = Some((id, choice));
            }
        }
        self.settings.windows_accent = state.system.accent;
        // CPUI propagates the themes to every window after the frame.
        if std::mem::take(&mut state.changed) || state.source != source {
            state.themes = state.colors(source);
            state.source = source;
            ui.set_themes(state.themes[0], state.themes[1]);
        }
        ui.set_appearance(state.mode(mode));
    }

    pub(super) fn window(&self, title: &'static str, w: i32, h: i32) -> Options {
        let (mode, source) = self.effective_appearance();
        let [light, dark] = self.appearance.colors(source);
        let mut fonts = cpui::FontSet::default();
        let style = &self.prefs.layout.style;
        let custom = style.valid() && !self.read_only;
        let names: Vec<&str> = if custom {
            vec![style.latin.as_str(), style.cjk.as_str()]
        } else {
            Vec::new()
        };
        fonts.ui = flowgo_ui::ui_fonts(&names);
        if custom && !style.mono.is_empty() {
            fonts.mono.push(cpui::FontSpec::Name(style.mono.clone()));
        }
        Options::new(language::tr(title))
            .icon(flowgo_ui::app_icon())
            .fonts(fonts)
            .locale(language::locale())
            .size(w, h)
            .themes(light, dark)
            .appearance(self.appearance.mode(mode))
    }
}

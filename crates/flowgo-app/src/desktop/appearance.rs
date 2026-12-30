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
    wallpaper_key: Option<windows::WallpaperKey>,
    wallpaper_loading: bool,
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
            wallpaper_key: None,
            wallpaper_loading: false,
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

    pub(super) fn refresh_wallpaper(&mut self) {
        if self.appearance.wallpaper_loading {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let previous = self.appearance.wallpaper_key.clone();
        self.appearance.wallpaper_loading = true;
        std::thread::spawn(move || {
            let key = windows::desktop_wallpaper_key();
            if previous.as_ref() == Some(&key) {
                port.send(Message::Wallpaper {
                    key,
                    changed: false,
                    data: None,
                });
                return;
            }
            let (key, data) = windows::read_desktop_wallpaper();
            port.send(Message::Wallpaper {
                key,
                changed: true,
                data,
            });
        });
    }

    pub(super) fn apply_wallpaper(
        &mut self,
        key: windows::WallpaperKey,
        changed: bool,
        data: Option<windows::DesktopWallpaper>,
    ) {
        self.appearance.wallpaper_loading = false;
        self.appearance.wallpaper_key = Some(key);
        if !changed {
            return;
        }
        self.settings.wallpaper = match data {
            Some(windows::DesktopWallpaper::Image {
                width,
                height,
                rgba,
            }) => cpui::Bitmap::from_rgba(width, height, rgba)
                .map(flowgo_ui::settings::StageWallpaper::Image),
            Some(windows::DesktopWallpaper::Solid(rgb)) => {
                Some(flowgo_ui::settings::StageWallpaper::Solid(rgb))
            }
            None => None,
        };
    }

    fn effective_appearance(&self) -> flowgo_ui::settings::AppearancePatch {
        self.settings
            .appearance_preview()
            .unwrap_or_else(|| flowgo_ui::settings::AppearancePatch::from_prefs(&self.prefs))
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
        let preview = self.settings.appearance_preview();
        self.launcher.preview_look = preview.map(|p| (p.style, p.backdrop));
        let eff = preview
            .unwrap_or_else(|| flowgo_ui::settings::AppearancePatch::from_prefs(&self.prefs));
        let state = &mut self.appearance;
        self.settings.windows_accent = state.system.accent;
        self.settings.system_reduce_motion = state.system.reduce_motion;
        if window == Window::MAIN
            && let Some(id) = handle(ui)
        {
            let restricted = self.read_only
                || self.prefs.private
                || state.system.contrast.is_some()
                || state.system.reduce_motion;
            let choice = if restricted { 0 } else { eff.backdrop };
            if state.material != Some((id, choice)) {
                let ok = windows::set_system_backdrop(id, choice);
                self.launcher.system_backdrop = ok;
                self.settings.backdrop_failed_for = (choice >= 3 && !ok).then_some(choice);
                state.material = Some((id, choice));
            }
        }
        // CPUI propagates the themes to every window after the frame.
        if std::mem::take(&mut state.changed) || state.source != eff.accent {
            state.themes = state.colors(eff.accent);
            state.source = eff.accent;
            ui.set_themes(state.themes[0], state.themes[1]);
        }
        ui.set_appearance(state.mode(eff.appearance));
    }

    pub(super) fn window(&self, title: &'static str, w: i32, h: i32) -> Options {
        let eff = self.effective_appearance();
        let [light, dark] = self.appearance.colors(eff.accent);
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
            .appearance(self.appearance.mode(eff.appearance))
    }
}

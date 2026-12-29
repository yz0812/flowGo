//! Domain types shared by the native desktop and local providers.
#![forbid(unsafe_code)]
pub mod applications;
pub mod bookmarks;
pub mod clipboard;
pub mod diagnostics;
pub mod favorites;
pub mod hotkeys;
pub mod index;
pub mod launch;
pub mod parameters;
pub mod portable;
pub mod quick;
pub mod recovery;
pub mod search;
pub mod update;
pub mod workspace;
pub mod plugins;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Home {
    #[default]
    Grid,
    List,
    Minimal,
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Language {
    #[default]
    System,
    SimplifiedChinese,
    English,
}

impl Language {
    pub fn english(self, system_english: bool) -> bool {
        match self {
            Self::System => system_english,
            Self::SimplifiedChinese => false,
            Self::English => true,
        }
    }
}

/// Store the source, never the OS color or a contrast-adjusted rendering.
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Green,
    Indigo,
    Violet,
    Amber,
    Windows,
    Custom([u8; 3]),
}

impl Accent {
    pub fn parse_hex(value: &str) -> Option<Self> {
        let digits = value.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self::Custom([r, g, b]))
    }
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Discovery {
    #[default]
    Basic,
    Smart,
    Review,
    Custom,
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Shortcut {
    #[default]
    AltSpace,
    CtrlSpace,
    CtrlShiftSpace,
    AltQ,
}

impl Shortcut {
    pub fn label(self) -> &'static str {
        match self {
            Self::AltSpace => "Alt + Space",
            Self::CtrlSpace => "Ctrl + Space",
            Self::CtrlShiftSpace => "Ctrl + Shift + Space",
            Self::AltQ => "Alt + Q",
        }
    }

    pub const fn chord(self) -> hotkeys::HotkeyChord {
        match self {
            Self::AltSpace => hotkeys::HotkeyChord::new(false, true, false, hotkeys::VK_SPACE),
            Self::CtrlSpace => hotkeys::HotkeyChord::new(true, false, false, hotkeys::VK_SPACE),
            Self::CtrlShiftSpace => hotkeys::HotkeyChord::new(true, false, true, hotkeys::VK_SPACE),
            Self::AltQ => hotkeys::HotkeyChord::new(false, true, false, b'Q' as u16),
        }
    }

    pub fn from_chord(chord: hotkeys::HotkeyChord) -> Option<Self> {
        [
            Self::AltSpace,
            Self::CtrlSpace,
            Self::CtrlShiftSpace,
            Self::AltQ,
        ]
        .into_iter()
        .find(|preset| preset.chord() == chord)
    }
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WindowMonitor {
    RememberLast,
    #[default]
    Cursor,
    Focused,
    Primary,
    Custom,
}

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WindowAnchor {
    Center,
    #[default]
    TopCenter,
    TopLeft,
    TopRight,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct WindowPosition {
    pub monitor: WindowMonitor,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_monitor: String,
    pub anchor: WindowAnchor,
    pub custom_x: i32,
    pub custom_y: i32,
}

impl Default for WindowPosition {
    fn default() -> Self {
        Self {
            monitor: WindowMonitor::Cursor,
            custom_monitor: String::new(),
            anchor: WindowAnchor::TopCenter,
            custom_x: 0,
            custom_y: 0,
        }
    }
}

impl WindowPosition {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn valid(&self) -> bool {
        self.custom_monitor.len() <= 128
            && !self.custom_monitor.chars().any(char::is_control)
            && (-100_000..=100_000).contains(&self.custom_x)
            && (-100_000..=100_000).contains(&self.custom_y)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    pub id: String,
    pub last: u64,
    pub count: u32,
}

/// Local font family names only. No paths or embedded font programs in profiles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LauncherStyle {
    pub latin: String,
    pub cjk: String,
    pub mono: String,
    pub input_size: i32,
    pub title_size: i32,
    pub weight: u16,
    pub mono_paths: bool,
    pub radius: i32,
}
impl Default for LauncherStyle {
    fn default() -> Self {
        Self {
            latin: String::new(),
            cjk: String::new(),
            mono: String::new(),
            input_size: 18,
            title_size: 15,
            weight: 600,
            mono_paths: false,
            radius: 12,
        }
    }
}
impl LauncherStyle {
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
    pub fn valid(&self) -> bool {
        (16..=21).contains(&self.input_size)
            && (14..=17).contains(&self.title_size)
            && matches!(self.weight, 400 | 500 | 600 | 700)
            && matches!(self.radius, 0 | 4 | 8 | 12 | 16)
            && [&self.latin, &self.cjk, &self.mono].iter().all(|s| {
                s.trim() == s.as_str()
                    && s.chars().count() <= 64
                    && (s.is_empty() || s.chars().next().is_some_and(char::is_alphanumeric))
                    && s.chars().all(|c| {
                        c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')')
                    })
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct HomeLayout {
    pub width: i32,
    #[serde(skip_serializing_if = "LauncherStyle::is_default")]
    pub style: LauncherStyle,
    pub icons: String,
    pub backdrop: u8,
    pub columns: usize,
    pub recent: usize,
    pub frequent: bool,
    pub hide_favorites: bool,
    pub no_history: bool,
}
impl Default for HomeLayout {
    fn default() -> Self {
        Self {
            width: Self::DEFAULT_WIDTH,
            icons: String::new(),
            style: LauncherStyle::default(),
            backdrop: 0,
            columns: 6,
            recent: 3,
            frequent: false,
            hide_favorites: false,
            no_history: false,
        }
    }
}
impl HomeLayout {
    pub const DEFAULT_WIDTH: i32 = 560;
    pub const MIN_WIDTH: i32 = 480;
    pub const MAX_WIDTH: i32 = 960;

    pub fn valid(&self) -> bool {
        (Self::MIN_WIDTH..=Self::MAX_WIDTH).contains(&self.width)
            && (4..=7).contains(&self.columns)
            && self.recent <= 10
            && self.icons.len() <= 32
            && !self.icons.chars().any(char::is_control)
            && self.backdrop <= 4
            && self.style.valid()
    }
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub onboarded: bool,
    pub shortcut: Shortcut,
    #[serde(skip_serializing_if = "hotkeys::HotkeySettings::is_default")]
    pub hotkeys: hotkeys::HotkeySettings,
    #[serde(skip_serializing_if = "is_false")]
    pub hotkeys_paused: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub index_paused: bool,
    pub appearance: Appearance,
    pub language: Language,
    pub accent: Accent,
    pub home: Home,
    #[serde(skip_serializing_if = "HomeLayout::is_default")]
    pub layout: HomeLayout,
    pub discovery: Discovery,
    pub autostart: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub run_as_admin: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_silent_update: bool,
    pub hide_on_blur: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hide_tray_icon: bool,
    #[serde(skip_serializing_if = "WindowPosition::is_default")]
    pub window_position: WindowPosition,
    pub private: bool,
    pub errors: bool,
    pub shortcuts: bool,
    #[serde(skip_serializing_if = "search::SearchOptions::is_default")]
    pub search: search::SearchOptions,
    #[serde(skip_serializing_if = "search::Modules::is_default")]
    pub modules: search::Modules,
    #[serde(skip_serializing_if = "plugins::PluginSettings::is_default")]
    pub plugins: plugins::PluginSettings,
    #[serde(skip_serializing_if = "bookmarks::Bookmarks::is_default")]
    pub bookmarks: bookmarks::Bookmarks,
    #[serde(skip_serializing_if = "clipboard::Clipboard::is_default")]
    pub clipboard: clipboard::Clipboard,
    #[serde(default)]
    pub source_options: applications::SourceOptions,
    /// Separate consent to reuse file-index entries as portable app candidates.
    pub indexed_apps: bool,
    pub folder_rules: BTreeMap<PathBuf, applications::FolderRule>,
    pub folders: Vec<PathBuf>,
    pub favorites: Vec<String>,
    #[serde(skip_serializing_if = "favorites::Collection::is_empty")]
    pub collection: favorites::Collection,
    pub history: Vec<Usage>,
    /// Ordered targets. Multiple bindings require a choice unless a default was confirmed.
    pub alias_defaults: BTreeMap<String, String>,
    pub aliases: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub quick_aliases: BTreeMap<String, quick::Grant>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_aliases: BTreeMap<String, String>,
    pub launch_profiles: BTreeMap<String, launch::LaunchProfile>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub environment_groups: BTreeMap<String, launch::EnvironmentGroup>,
    pub arguments: BTreeMap<String, Vec<String>>,
    pub hidden_apps: BTreeSet<String>,
    pub approved_apps: BTreeSet<String>,
    pub display_rules: applications::DisplayRules,
    /// Display overrides only. They never change a launch target or its bindings.
    pub app_names: BTreeMap<String, String>,
    /// Existing configurations predate persistent split decisions.
    #[serde(default)]
    pub auto_versions: bool,
    pub separate_versions: BTreeSet<String>,
    /// The key is the explicit preferred entry and is also in the member set.
    pub version_groups: BTreeMap<String, BTreeSet<String>>,
    /// Application identity to a fingerprint of one of its existing durable sources.
    pub primary_sources: BTreeMap<String, String>,
    /// Individual files explicitly re-located by the owner, never directory grants.
    pub manual_apps: BTreeMap<String, PathBuf>,
    pub files: index::IndexSettings,
    pub saved_searches: Vec<index::Request>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            onboarded: false,
            shortcut: Shortcut::default(),
            hotkeys: Default::default(),
            hotkeys_paused: false,
            index_paused: false,
            appearance: Appearance::System,
            language: Language::System,
            accent: Accent::default(),
            home: Home::Grid,
            layout: Default::default(),
            discovery: Discovery::Basic,
            autostart: false,
            run_as_admin: false,
            auto_silent_update: false,
            hide_on_blur: true,
            hide_tray_icon: false,
            window_position: Default::default(),
            private: false,
            errors: true,
            shortcuts: true,
            search: Default::default(),
            modules: Default::default(),
            plugins: Default::default(),
            bookmarks: Default::default(),
            clipboard: Default::default(),
            source_options: applications::SourceOptions::fresh(),
            indexed_apps: false,
            folder_rules: BTreeMap::new(),
            folders: vec![],
            collection: Default::default(),
            favorites: [
                "explorer",
                "terminal",
                "notepad",
                "calculator",
                "paint",
                "settings",
            ]
            .map(str::to_owned)
            .to_vec(),
            history: vec![],
            aliases: BTreeMap::new(),
            quick_aliases: BTreeMap::new(),
            parameter_aliases: BTreeMap::new(),
            alias_defaults: BTreeMap::new(),
            launch_profiles: BTreeMap::new(),
            environment_groups: BTreeMap::new(),
            arguments: BTreeMap::new(),
            hidden_apps: BTreeSet::new(),
            approved_apps: BTreeSet::new(),
            display_rules: Default::default(),
            app_names: BTreeMap::new(),
            auto_versions: true,
            separate_versions: BTreeSet::new(),
            version_groups: BTreeMap::new(),
            primary_sources: BTreeMap::new(),
            manual_apps: BTreeMap::new(),
            files: Default::default(),
            saved_searches: vec![],
        }
    }
}
impl Preferences {
    pub fn launcher_hotkey(&self) -> hotkeys::HotkeyChord {
        self.hotkeys
            .launcher
            .unwrap_or_else(|| self.shortcut.chord())
    }

    pub fn launcher_hotkey_label(&self) -> String {
        self.launcher_hotkey().label()
    }

    pub fn hotkey_chord(&self, slot: hotkeys::HotkeySlot) -> Option<hotkeys::HotkeyChord> {
        self.hotkeys.chord(self.shortcut, slot)
    }

    pub fn set_hotkey_chord(
        &mut self,
        slot: hotkeys::HotkeySlot,
        chord: Option<hotkeys::HotkeyChord>,
    ) {
        let changed = self.hotkey_chord(slot) != chord;
        match slot {
            hotkeys::HotkeySlot::Launcher => {
                if let Some(chord) = chord {
                    if let Some(preset) = Shortcut::from_chord(chord) {
                        self.shortcut = preset;
                        self.hotkeys.launcher = None;
                    } else {
                        self.hotkeys.launcher = Some(chord);
                    }
                }
                if changed {
                    self.hotkeys.launcher_override = false;
                }
            }
            hotkeys::HotkeySlot::Files => {
                self.hotkeys.files = chord;
                if changed || chord.is_none() {
                    self.hotkeys.files_override = false;
                }
            }
            hotkeys::HotkeySlot::Clipboard => {
                self.hotkeys.clipboard = chord;
                if changed || chord.is_none() {
                    self.hotkeys.clipboard_override = false;
                }
            }
        }
    }

    pub fn conflicting_hotkey_slot(
        &self,
        target: hotkeys::HotkeySlot,
        chord: hotkeys::HotkeyChord,
    ) -> Option<hotkeys::HotkeySlot> {
        hotkeys::HotkeySlot::ALL
            .into_iter()
            .find(|&slot| slot != target && self.hotkey_chord(slot) == Some(chord))
    }

    pub fn alias_default(&self, name: &str) -> Option<&str> {
        let ids = self.aliases.get(name)?;
        let first = ids.first()?;
        (ids.len() == 1 || self.alias_defaults.get(name) == Some(first)).then_some(first.as_str())
    }
    pub fn prune_alias_defaults(&mut self) {
        self.prune_quick();
        self.alias_defaults.retain(|name, id| {
            self.aliases
                .get(name)
                .is_some_and(|ids| ids.len() > 1 && ids.first() == Some(id))
        });
    }
    pub fn favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|x| x == id)
    }
    pub fn toggle_favorite(&mut self, id: &str) {
        if self.favorite(id) {
            self.favorites.retain(|x| x != id);
            self.collection.labels.remove(id);
        } else {
            self.favorites.push(id.to_owned())
        }
    }
    pub fn record_success(&mut self, id: &str, at: u64) {
        if self.layout.no_history {
            return;
        }
        if self.private {
            return;
        }
        self.history
            .retain(|x| at.saturating_sub(x.last) < 30 * 86400);
        let count = self
            .history
            .iter()
            .find(|u| u.id == id)
            .map_or(1, |u| u.count.saturating_add(1));
        self.history.retain(|x| x.id != id);
        self.history.insert(
            0,
            Usage {
                id: id.to_owned(),
                last: at,
                count,
            },
        );
        self.history.truncate(200);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Folder,
    Terminal,
    Pen,
    Calculator,
    Palette,
    Settings,
    File,
    Application,
    Search,
    Download,
    Scissors,
    Globe,
    Plugin,
    Clock,
    Network,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// In-memory window reference. Only the verified session may activate it.
    Window,
    /// Redacted, transient entry. Only the owner can resolve its current URL.
    Bookmark,
    Clip {
        favorite: bool,
    },
    Tool,
    Settings,
    WindowsSettings,
    ThisPc,
    RecycleBin,
    SystemAction(&'static str),
    Program(PathBuf),
    Packaged(String),
    Link(PathBuf),
    Folder(PathBuf),
    Document(PathBuf),
    Website(String),
    Copy(String),
    /// Transient plugin result. The registry resolves the action again before running it.
    Plugin(Box<PluginTarget>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginTarget {
    pub plugin: String,
    pub feature: String,
    pub action: PluginAction,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginAction {
    Paste(String),
    /// Ask the plugin to run one of its own actions.
    Callback { id: String, value: String },
}
impl Destination {
    pub fn is_clip(&self) -> bool {
        matches!(self, Self::Clip { .. })
    }
    pub fn path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Program(p) | Self::Link(p) | Self::Folder(p) | Self::Document(p) => Some(p),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::ThisPc | Self::RecycleBin => "文件夹",
            Self::SystemAction(_) => "系统操作",
            Self::Window => "窗口",
            Self::Bookmark => "书签",
            Self::Clip { .. } => "剪贴板",
            Self::Tool => "本地工具",
            Self::Settings | Self::WindowsSettings => "设置",
            Self::Program(_) | Self::Link(_) => "应用",
            Self::Packaged(_) => "打包应用",
            Self::Folder(_) => "文件夹",
            Self::Document(_) => "文件",
            Self::Website(_) => "网页",
            Self::Copy(_) => "计算结果",
            Self::Plugin(_) => "插件",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub title: String,
    pub glyph: Glyph,
    /// This entry was verified as a direct executable in an enabled PATH directory.
    pub path_command: bool,
    pub app_source: Option<applications::SourceKind>,
    /// Search hint for a verified plain shortcut. Never used to launch a program.
    pub shortcut_program: Option<PathBuf>,
    /// Display hint only. Launch still requires a fresh owner and identity check.
    pub configurable: bool,
    /// Display name of the owner for a launch profile, never used as its identity.
    pub profile_owner: Option<String>,
    pub folder_weight: applications::FolderWeight,
    pub destination: Destination,
    pub keywords: String,
}
impl Target {
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        glyph: Glyph,
        destination: Destination,
        keywords: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            glyph,
            path_command: false,
            app_source: None,
            shortcut_program: None,
            configurable: false,
            profile_owner: None,
            folder_weight: Default::default(),
            destination,
            keywords: keywords.into(),
        }
    }
    pub fn search_program(&self) -> Option<&std::path::Path> {
        match &self.destination {
            Destination::Program(path) => Some(path),
            Destination::Link(_) => self.shortcut_program.as_deref(),
            _ => None,
        }
    }
    pub fn persistent(&self) -> bool {
        !matches!(
            self.destination,
            Destination::Copy(_)
                | Destination::Website(_)
                | Destination::Window
                | Destination::Bookmark
                | Destination::Clip { .. }
                | Destination::Tool
                | Destination::Plugin(_)
        ) && !self.id.starts_with("temporary:")
    }
}

#[derive(Default)]
pub struct Generation(Arc<AtomicU64>);
#[derive(Clone)]
pub struct Ticket {
    generation: Arc<AtomicU64>,
    deadline: Option<Instant>,
    pub id: u64,
}
impl Generation {
    pub fn begin(&self) -> Ticket {
        Ticket {
            generation: self.0.clone(),
            deadline: None,
            id: self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1),
        }
    }
    pub fn cancel(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}
impl Ticket {
    pub fn until(mut self, deadline: Instant) -> Self {
        self.deadline = Some(self.deadline.map_or(deadline, |d| d.min(deadline)));
        self
    }
    pub fn current(&self) -> bool {
        self.generation.load(Ordering::Acquire) == self.id
            && self.deadline.is_none_or(|end| Instant::now() < end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_settings_default_to_running_and_round_trip_independently() {
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        assert!(!prefs.hotkeys_paused && !prefs.index_paused);
        for (hotkeys, index) in [(true, false), (false, true), (true, true), (false, false)] {
            prefs.hotkeys_paused = hotkeys;
            prefs.index_paused = index;
            let saved = serde_json::to_string(&prefs).unwrap();
            assert_eq!(serde_json::from_str::<Preferences>(&saved).unwrap(), prefs);
        }
    }

    #[test]
    fn home_width_defaults_for_existing_layouts_and_round_trips() {
        let mut layout: HomeLayout = serde_json::from_str(r#"{"columns":5}"#).unwrap();
        assert_eq!(layout.width, 560);
        assert_eq!(layout.columns, 5);
        for width in [480, 640, 960] {
            layout.width = width;
            assert!(layout.valid());
            let saved = serde_json::to_string(&layout).unwrap();
            assert_eq!(serde_json::from_str::<HomeLayout>(&saved).unwrap(), layout);
        }
        for width in [479, 961] {
            layout.width = width;
            assert!(!layout.valid());
        }
    }

    #[test]
    fn late_results_cannot_replace_new_queries() {
        let g = Generation::default();
        let slow = g.begin();
        let fast = g.begin();
        assert!(!fast.clone().until(Instant::now()).current());
        assert!(!slow.current() && fast.current());
        g.cancel();
        assert!(!fast.current());
    }
    #[test]
    fn history_is_bounded_and_private() {
        let mut p = Preferences::default();
        p.record_success("one", 0);
        p.record_success("one", 1);
        assert_eq!(p.history[0].count, 2);
        p.private = true;
        p.record_success("private", 2);
        assert_eq!(p.history.len(), 1);
        p.private = false;
        p.record_success("two", 30 * 86400 + 1);
        assert_eq!(p.history.len(), 1);
        assert_eq!(p.history[0].id, "two");
    }

    #[test]
    fn auto_silent_update_defaults_off_and_roundtrips() {
        let mut p = Preferences::default();
        assert!(!p.auto_silent_update);
        let serialized = serde_json::to_string(&p).unwrap();
        assert!(!serialized.contains("auto_silent_update"));
        let decoded: Preferences = serde_json::from_str(&serialized).unwrap();
        assert!(!decoded.auto_silent_update);
        p.auto_silent_update = true;
        let saved = serde_json::to_string(&p).unwrap();
        assert!(
            serde_json::from_str::<Preferences>(&saved)
                .unwrap()
                .auto_silent_update
        );
    }

    #[test]
    fn hide_tray_icon_defaults_off_and_roundtrips() {
        let mut p = Preferences::default();
        assert!(!p.hide_tray_icon);
        let serialized = serde_json::to_string(&p).unwrap();
        assert!(!serialized.contains("hide_tray_icon"));
        let decoded: Preferences = serde_json::from_str(&serialized).unwrap();
        assert!(!decoded.hide_tray_icon);
        p.hide_tray_icon = true;
        let saved = serde_json::to_string(&p).unwrap();
        assert!(
            serde_json::from_str::<Preferences>(&saved)
                .unwrap()
                .hide_tray_icon
        );
    }

    #[test]
    fn window_position_defaults_omits_default_and_validates_bounds() {
        let mut p = Preferences::default();
        assert_eq!(p.window_position.monitor, WindowMonitor::Cursor);
        assert_eq!(p.window_position.anchor, WindowAnchor::TopCenter);
        assert!(p.window_position.valid());
        let serialized = serde_json::to_string(&p).unwrap();
        assert!(!serialized.contains("window_position"));

        p.window_position = WindowPosition {
            monitor: WindowMonitor::Custom,
            custom_monitor: r"\\.\DISPLAY2".into(),
            anchor: WindowAnchor::Custom,
            custom_x: 120,
            custom_y: 80,
        };
        assert!(p.window_position.valid());
        let saved = serde_json::to_string(&p).unwrap();
        assert_eq!(
            serde_json::from_str::<Preferences>(&saved)
                .unwrap()
                .window_position,
            p.window_position
        );

        let mut bad = p.window_position.clone();
        bad.custom_x = 100_001;
        assert!(!bad.valid());
        let mut bad = p.window_position.clone();
        bad.custom_y = -100_001;
        assert!(!bad.valid());
        let mut bad = p.window_position.clone();
        bad.custom_monitor = "bad\nname".into();
        assert!(!bad.valid());
        let mut bad = p.window_position;
        bad.custom_monitor = "x".repeat(129);
        assert!(!bad.valid());
    }
}

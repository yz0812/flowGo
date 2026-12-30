//! UI02–04. Only the desktop coordinator can dispatch an intent to the OS.
use crate::browse::{self, Location, Navigation};
use crate::language::{self, tr};
use cpui::{Color, IconName as Icon, Key, Place, Response, Shortcut, Ui};
use flowgo_core::search::path_input;
use flowgo_core::{Destination, Glyph, Home, Preferences, Target};
use std::borrow::Cow;
use std::time::{Duration, Instant};

const WINDOW_FILTER: usize = 4;
const HOME_VISIBLE_ROWS: usize = 8;
const DEFAULT_CANDIDATE_ROWS: usize = 5;
const FILTERS: [(&str, &str); 6] = [
    ("全部", ""),
    ("应用", "app "),
    ("文件夹", "d "),
    ("文件", "f "),
    ("窗口", "w "),
    ("设置", "set "),
];

fn filter_visible(index: usize, windows: bool) -> bool {
    index != WINDOW_FILTER || windows
}

pub use flowgo_actions::Action;
type WindowIcons = std::collections::HashMap<String, Destination>;
mod skin;
use skin::Skin;
pub use skin::{ICON_SLOTS, IconPack, PreviewScene, StylePatch, StylePreset, theme_preview, theme_preview_stage};
mod clipboard;
pub use clipboard::{ClipAction, clip_targets};
mod directory;
mod favorites;
mod parameters;
mod quick;
use flowgo_platform::windows::KeyboardFrame;
pub use quick::QuickRequest;
use quick::{Edit, Quick};
pub mod tools;
mod windows;
pub use directory::Directory;
pub use windows::{PickerMode, WindowAction, WindowRow};

#[derive(Debug, PartialEq, Eq)]
pub enum Intent {
    ManageFavorites,
    Category(flowgo_core::favorites::Filter),
    MoveFavorite(String, String),
    AssignFavorite(String, String),
    Clip(ClipAction),
    Tool(usize),
    SaveCode(std::path::PathBuf, Vec<u8>),
    Navigate(Navigation),
    Batch(flowgo_actions::batch::Operation),
    Files,
    FileSettings,
    Hide,
    Pin,
    Settings,
    TrayMenu,
    Act(Action, usize),
    Quick(Box<QuickRequest>),
    Window(WindowAction),
    Run(usize, String, bool),
    LaunchProfile(String),
    ManageProfiles(usize, Option<String>),
}
#[derive(Default)]
pub struct Results {
    /// Display-only mapping for the current window search, never used to launch.
    pub window_icons: WindowIcons,
    pub items: Vec<Target>,
    pub groups: Vec<flowgo_core::search::Group>,
    pub source: Option<&'static str>,
    pub directory: Option<Directory>,
    pub require_choice: bool,
    pub exact_alias: bool,
    pub tiles: usize,
    pub warning: Option<String>,
}

#[derive(Default)]
struct Menu {
    query: String,
    index: usize,
    args: Option<String>,
    temporary: Option<String>,
    profiles: Option<usize>,
    focus: bool,
}

#[derive(Default)]
pub struct Launcher {
    pub system_backdrop: bool,
    pub preview_look: Option<(StylePatch, u8)>,
    pub wallpaper: Option<cpui::Bitmap>,
    pub icons: IconPack,
    pub category: flowgo_core::favorites::Filter,
    pub query: String,
    pub selected: usize,
    pub pinned: bool,
    pub results: Results,
    pub notice: Option<String>,
    pub preview: crate::preview::Pane,
    pub batch: crate::batch::Selection,
    pub location: Option<Location>,
    pub origin: Option<(String, Option<std::path::PathBuf>)>,
    quick: Quick,
    tools: Option<tools::Panel>,
    pub tool_size: tools::ToolSize,
    clip_suggestion: Option<clipboard::Suggestion>,
    selection: Option<std::ops::Range<usize>>,
    /// The search box as of its last frame without a right click.
    search_box: Option<Response>,
    menu: Option<Menu>,
    picker: Option<windows::Picker>,
    user_selected: bool,
    composing: bool,
    focus: bool,
    select_all: bool,
    cursor_end: bool,
    pending_path_tab: bool,
    hidden: Option<Instant>,
    scroll: bool,
    pointer: Option<(f32, f32)>,
    tile_rects: Vec<(usize, cpui::Rect)>,
    row_rects: Vec<(usize, cpui::Rect)>,
    list_rect: Option<cpui::Rect>,
    list_scroll: f32,
    row_rects_scroll: f32,
    columns: Option<usize>,
    filter: usize,
    page: usize,
    first_row: usize,
}

fn same_result(a: &Target, b: &Target) -> bool {
    // A favorite toggle can reorder a clip without changing its identity.
    a.id == b.id
        && (a.destination == b.destination || (a.destination.is_clip() && b.destination.is_clip()))
}

impl Launcher {
    pub(crate) fn effective_style(&self, p: &Preferences) -> StylePatch {
        self.preview_look
            .map_or_else(|| StylePatch::from_style(&p.layout.style), |(s, _)| s)
    }
    pub(crate) fn effective_backdrop(&self, p: &Preferences) -> u8 {
        self.preview_look.map_or(p.layout.backdrop, |(_, b)| b)
    }
    pub fn effective_query(&self) -> Cow<'_, str> {
        if self.location.is_some() {
            Cow::Owned(format!("es {}", self.query))
        } else if self.filter == 0 {
            Cow::Borrowed(&self.query)
        } else {
            let rest = self
                .query
                .split_once(' ')
                .filter(|(key, _)| {
                    matches!(
                        key.to_ascii_lowercase().as_str(),
                        "f" | "d" | "es" | "app" | "set" | "w" | "bm" | "tab" | "clip"
                    )
                })
                .map_or(self.query.as_str(), |(_, q)| q);
            Cow::Owned(format!("{}{}", FILTERS[self.filter].1, rest))
        }
    }
    pub fn selected_text(&self) -> Option<&str> {
        self.query
            .get(self.selection.clone()?)
            .filter(|s| !s.is_empty())
    }
    fn tab(&mut self, reverse: bool, windows: bool) -> bool {
        if reverse || self.filter != 0 || !path_input(&self.query) {
            let step = if reverse { FILTERS.len() - 1 } else { 1 };
            loop {
                self.filter = (self.filter + step) % FILTERS.len();
                if filter_visible(self.filter, windows) {
                    break;
                }
            }
            self.focus = true;
            return true;
        }
        self.complete_path()
    }

    fn complete_path(&mut self) -> bool {
        if self.results.items.is_empty() {
            // A fast Tab may reach the editor before the worker replies.
            self.pending_path_tab = true;
            return false;
        }
        // Row zero is the typed directory itself after a separator. Enter
        // opens it, while Tab descends into its first child by default.
        let index = if self.selected == 0
            && !self.user_selected
            && self.query.trim_end_matches('"').ends_with(['\\', '/'])
            && self.results.items.len() > 1
        {
            1
        } else {
            self.selected
        };
        let Some(item) = self
            .results
            .items
            .get(index)
            .filter(|t| t.id.starts_with("temporary:path:"))
        else {
            return false;
        };
        let Some(path) = item.destination.path().and_then(|p| p.to_str()) else {
            return false;
        };
        let mut next = path.to_owned();
        if matches!(item.destination, Destination::Folder(_)) && !next.ends_with('\\') {
            next.push('\\');
        }
        if next == self.query || next.chars().count() > 1024 {
            return false;
        }
        self.query = next;
        self.selection = None;
        self.focus = true;
        self.select_all = false;
        self.cursor_end = true;
        self.interrupt_quick();
        true
    }
    /// The desktop checked the generation and query. Return true when a queued
    /// Tab changed the input and the next directory needs a fresh lookup.
    pub fn accept_path_results(&mut self, results: Results) -> bool {
        let complete = self.pending_path_tab && !self.composing && !results.items.is_empty();
        self.replace(results, false);
        complete && self.complete_path()
    }
    fn clear_hit_cache(&mut self) {
        self.tile_rects.clear();
        self.row_rects.clear();
        self.list_rect = None;
        self.list_scroll = 0.0;
        self.row_rects_scroll = 0.0;
    }
    pub fn prefill(&mut self, q: String) {
        self.pending_path_tab = false;
        self.tools = None;
        self.clear_clip_suggestion();
        self.location = None;
        self.origin = None;
        self.selection = None;
        self.interrupt_quick();
        self.filter = 0;
        self.query = q;
        self.focus = true;
        self.select_all = true;
        self.close_menu();
        self.clear_hit_cache();
    }
    fn home(&self) -> bool {
        self.location.is_none() && self.filter == 0 && self.query.is_empty()
    }
    fn recommended_rows(&self, p: &Preferences) -> usize {
        if self.home() || self.batch.active() {
            return 0;
        }
        if !self.results.groups.is_empty() {
            return self
                .results
                .groups
                .first()
                .filter(|g| g.start == 0 && g.label == "最佳匹配")
                .map_or(0, |g| g.count);
        }
        if self.results.require_choice
            || self.location.is_some()
            || self.results.directory.is_some()
            || self.parameter_input(p).is_some()
        {
            return 0;
        }
        let Some(first) = self.results.items.first() else {
            return 0;
        };
        if first.id.starts_with("temporary:suggest:") {
            return 1;
        }
        let is_plain_best = first.id != "temporary:web"
            && first.destination != Destination::Window
            && !first.id.starts_with("temporary:file:")
            && !first.id.starts_with("temporary:path:")
            && !first.destination.is_clip()
            && first.destination != Destination::Bookmark;
        usize::from(is_plain_best)
    }
    fn visible_row_limit(&self, p: &Preferences) -> usize {
        if self.home() {
            HOME_VISIBLE_ROWS
        } else {
            self.recommended_rows(p) + DEFAULT_CANDIDATE_ROWS
        }
    }
    fn visible_index(&self, p: &Preferences, slot: usize) -> Option<usize> {
        let tiles = self.results.tiles;
        let start = self.page * self.columns.unwrap_or(6);
        let shown = tiles.saturating_sub(start).min(self.columns.unwrap_or(6));
        let i = if slot < shown {
            start + slot
        } else {
            tiles + self.first_row + slot - shown
        };
        (i < self.results.items.len() && slot < shown + self.visible_row_limit(p)).then_some(i)
    }
    pub fn replace(&mut self, results: Results, preserve: bool) {
        self.interrupt_quick();
        self.set_results(results, preserve);
    }
    fn set_results(&mut self, results: Results, preserve: bool) {
        self.pending_path_tab = false;
        self.preview.clear();
        if preserve {
            self.batch.retain(&self.results.items, &results.items);
        } else {
            self.batch.clear();
        }
        let selected = self.results.items.get(self.selected);
        let stable = selected
            .filter(|_| {
                preserve
                    && (!results.exact_alias || (self.results.exact_alias && self.user_selected))
            })
            .and_then(|old| results.items.iter().position(|x| same_result(x, old)));
        // An app-provider refresh may arrive just before or after the file
        // watcher. Neither may silently clear the need for another selection.
        let invalidated = preserve
            && !results.exact_alias
            && !self.home()
            && ((self.results.require_choice && !self.results.exact_alias && !self.user_selected)
                || (self.results.source.is_some()
                    && stable.is_none()
                    && selected.is_some_and(|old| {
                        // A browser navigation may leave an empty snapshot before
                        // another tab matches. Even the default row must be reselected.
                        old.id.starts_with("temporary:tab:")
                            || self.user_selected
                            || self.preview.open
                            || self.menu.is_some()
                            || self.batch.active()
                    })));
        if stable.is_none() {
            self.user_selected = false;
            self.close_menu();
        }
        self.selected = stable.unwrap_or(0);
        if self.selected < results.tiles {
            self.page = self.selected / self.columns.unwrap_or(6);
        } else {
            self.page = self
                .page
                .min(results.tiles.saturating_sub(1) / self.columns.unwrap_or(6));
        }
        if !preserve {
            self.first_row = 0;
        }
        self.results = results;
        if invalidated {
            self.require_reselection();
        }
        self.clear_hit_cache();
        self.scroll = true;
    }
    /// Late sources share the current query. Preserve explicit choices,
    /// overlays and the quick-alias timer, but allow a better default match.
    pub fn supplement(&mut self, mut results: Results, previous: Option<&std::path::Path>) {
        if self.results.require_choice && !self.results.exact_alias {
            results.require_choice = true;
            results.warning.clone_from(&self.results.warning);
        }
        let locked = self.user_selected
            || self.menu.is_some()
            || self.preview.open
            || self.batch.active()
            || self.quick.waiting()
            || self.results.exact_alias;
        let old = self.results.items.get(self.selected);
        let same = old.and_then(|t| {
            results.items.iter().position(|n| {
                same_result(n, t) && (n.destination != Destination::Window || n.title == t.title)
            })
        });
        let restored = previous.and_then(|path| {
            results
                .items
                .iter()
                .position(|t| t.destination.path() == Some(path))
        });
        let index = if locked { same } else { restored }.unwrap_or(0);
        if locked && old.is_some() && same.is_none() {
            self.close_menu();
            self.interrupt_quick();
            self.user_selected = false;
            results.require_choice = true;
            results.warning = Some(tr("刚才选择的目标已失效，请重新选择。").into());
        }
        if same != Some(index) {
            self.preview.clear();
        }
        self.batch.retain(&self.results.items, &results.items);
        self.scroll |= self.selected != index || self.results.groups != results.groups;
        self.selected = index;
        self.results = results;
        self.clear_hit_cache();
    }
    pub fn require_reselection(&mut self) {
        self.close_menu();
        self.interrupt_quick();
        self.user_selected = false;
        self.results.require_choice = true;
        // Keep recovery instructions (e.g. reconnecting a browser) when empty.
        if !self.results.items.is_empty() || self.results.warning.is_none() {
            self.results.warning = Some(tr("所选目标已变化，请重新选择。").into());
        }
    }
    fn has_suggestion(&self) -> bool {
        !self.batch.active()
            && self
                .results
                .items
                .first()
                .is_some_and(|t| t.id.starts_with("temporary:suggest:"))
    }
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
    pub fn composing(&self) -> bool {
        self.composing
    }
    pub fn close_menu(&mut self) {
        self.menu = None;
        self.focus = true;
    }
    fn waiting_for_choice(&self) -> bool {
        self.results.require_choice && !self.user_selected
    }
    fn open_menu(&mut self, p: &Preferences) {
        if self.waiting_for_choice() {
            return;
        }
        if self.results.items.get(self.selected).is_some() {
            self.menu = Some(Menu {
                temporary: match self.parameter_input(p) {
                    Some(scope) => scope.arguments().map(str::to_owned),
                    None => self.query.split_once(" -- ").map(|(_, v)| v.to_owned()),
                },
                focus: true,
                ..Default::default()
            });
        }
    }
    pub fn suspend(&mut self, at: Instant, restore: bool) {
        self.pending_path_tab = false;
        self.interrupt_quick();
        self.picker = None;
        self.clear_clip_suggestion();
        let used_tools = self.tools.take().is_some();
        if self.location.take().is_some()
            || used_tools
            || self
                .results
                .items
                .iter()
                .any(|t| t.id.starts_with("temporary:suggest:"))
        {
            self.query.clear();
        }
        self.origin = None;
        self.preview = Default::default();
        self.batch = Default::default();
        self.close_menu();
        self.pinned = false;
        if self.filter == WINDOW_FILTER
            || self
                .query
                .trim_start()
                .get(..4)
                .is_some_and(|s| s.eq_ignore_ascii_case("tab "))
            || self
                .query
                .trim_start()
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("clip "))
            || self
                .query
                .trim_start()
                .get(..3)
                .is_some_and(|s| s.eq_ignore_ascii_case("bm "))
            || self
                .query
                .trim_start()
                .get(..2)
                .is_some_and(|key| key.eq_ignore_ascii_case("w "))
        {
            self.query.clear();
        }
        self.filter = 0;
        self.page = 0;
        self.notice = None;
        self.composing = false;
        self.results = Results::default();
        self.user_selected = false;
        self.selection = None;
        self.clear_hit_cache();
        self.hidden = Some(at);
        if !restore
            || path_input(&self.query)
            || self.query.contains(" -- ")
            || self.query.trim_start().starts_with(['>', '?', '=', ':'])
            || self.query.contains("://")
            || self.query.contains(['\\', '/', '@', '\n'])
        {
            self.query.clear();
        }
    }
    pub fn resume(&mut self, at: Instant) {
        self.interrupt_quick();
        if self
            .hidden
            .take()
            .is_some_and(|t| at.saturating_duration_since(t) > Duration::from_secs(30))
        {
            self.query.clear();
        }
        self.focus = true;
        self.select_all = !self.query.is_empty();
    }
    pub fn width(&self, p: &Preferences, available: f32) -> i32 {
        if self.tools.is_some() {
            return self.tool_size.width.min(available as i32);
        }
        let expanded = p.layout.width + crate::PREVIEW_WIDTH;
        if self.preview.open && available >= expanded as f32 {
            expanded
        } else {
            p.layout.width
        }
    }
    pub fn height(&self, p: &Preferences) -> i32 {
        self.height_for(p, p.layout.width)
    }
    fn split_header(&self, parameters: bool) -> bool {
        // Independent of the action menu: hiding this row would move the results
        // under the pointer as the menu opens.
        self.location.is_none()
            && ((!self.home() && !parameters)
                || self.results.require_choice
                || self.results.source.is_some()
                || self.quick.waiting()
                || self.batch.active())
    }
    pub fn height_for(&self, p: &Preferences, width: i32) -> i32 {
        if self.tools.is_some() {
            return self.tool_size.height;
        }
        if self.picker.is_some() || self.batch.plan.is_some() {
            return 442;
        }
        let n = self.results.items.len();
        let tiles = self.results.tiles.min(n);
        let rows = (n - tiles).min(self.visible_row_limit(p)) as i32;
        let home = self.home();
        if home && p.home == Home::Minimal && self.notice.is_none() {
            return 66;
        }
        // Header (64 + borders) and content padding; the footer is gone and
        // only a notice line takes space at the bottom.
        let mut h = 66 + 32;
        if self.notice.is_some() {
            h += NOTICE_HEIGHT;
        }
        if self.has_clip_suggestion() {
            h += 76;
        }
        if self.has_suggestion() {
            h += 48;
        }
        let parameters = self.parameter_input(p);
        // The countdown already reserves room for its two-row header.
        if self.split_header(parameters.is_some())
            && (!self.quick.waiting() || self.results.source.is_some())
        {
            h += 16;
        }
        if self.quick.waiting() {
            h += 66;
        }
        if tiles > 0 {
            // Favorites header, gap, tiles and the layered panel padding.
            h += 36 + TILE_HEIGHT + 20;
        } else if home && p.home != Home::Minimal {
            h += 44;
        }
        if rows > 0 {
            if tiles > 0 {
                h += 16;
            }
            if !self.results.groups.is_empty() && !self.batch.active() {
                h += 26
                    * self
                        .results
                        .groups
                        .iter()
                        .filter(|g| g.start < rows as usize)
                        .count() as i32;
            } else if home
                || self
                    .results
                    .items
                    .first()
                    .is_some_and(|t| t.id.starts_with("temporary:file:"))
            {
                h += 24;
            }
            if home {
                // Layered panel padding around the suggestion list.
                h += 24 + (HOME_ROW + 4) * rows - 4;
            } else {
                h += 52 * rows - 4;
            }
        }
        if n == 0 {
            h += 96;
        }
        if self.results.warning.is_some() {
            h += 32;
        }
        if let Some(scope) = &self.results.directory {
            h = match scope {
                Directory::Unavailable(_) => 236,
                Directory::Open(_) => 228,
                Directory::Search(_) => {
                    150 + 60 * rows.max(2)
                        + if self.results.warning.is_some() {
                            32
                        } else {
                            0
                        }
                }
            };
        }
        if self.location.is_some() {
            h = (198 + rows * 52).max(370);
        }
        if let Some(scope) = parameters {
            h = if scope.target.is_none() { 442 } else { h + 32 };
        }
        if self.menu.is_some() {
            let extended = self
                .results
                .items
                .get(self.selected)
                .is_some_and(|t| t.configurable);
            h = h.max(if extended { 460 } else { 358 });
        }
        if self.batch.active() {
            h = h.max(442);
        }
        if self.preview.open {
            if width >= p.layout.width + crate::PREVIEW_WIDTH {
                h.max(442)
            } else {
                (h + 220).max(440)
            }
        } else {
            h
        }
    }

    fn move_by(&mut self, by: isize) {
        if self.results.items.is_empty() {
            return;
        }
        let last = self.results.items.len() - 1;
        self.selected = if self.waiting_for_choice() {
            if by < 0 { last } else { 0 }
        } else {
            self.selected.saturating_add_signed(by).min(last)
        };
        self.user_selected = true;
        if self.selected < self.results.tiles {
            self.page = self.selected / self.columns.unwrap_or(6);
        }
        self.scroll = true;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
        refresh: impl FnOnce(&str) -> Results,
    ) -> Option<Intent> {
        self.show_with_keyboard(ui, p, KeyboardFrame::Interrupted, refresh)
    }

    pub fn show_with_keyboard(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
        keyboard: KeyboardFrame,
        refresh: impl FnOnce(&str) -> Results,
    ) -> Option<Intent> {
        self.show_with_apps(ui, p, keyboard, &[], refresh)
    }

    pub fn show_with_apps(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
        keyboard: KeyboardFrame,
        apps: &[flowgo_core::applications::Application],
        refresh: impl FnOnce(&str) -> Results,
    ) -> Option<Intent> {
        let columns = p.layout.columns.clamp(4, 7);
        if self.columns != Some(columns) {
            self.columns = Some(columns);
            self.page = self.selected.min(self.results.tiles.saturating_sub(1)) / columns
        }
        let theme = ui.theme();
        let now = ui.input().time.unwrap_or_else(Instant::now);
        let edit = if p.quick_aliases.is_empty() || !self.quick.has_prefix(&self.query) {
            Edit::Interrupt
        } else {
            Edit::read(ui.input(), keyboard, self.composing)
        };
        let mut search_focused = false;
        let mut intent = None;
        let preedit = !ui.input().preedit.is_empty();
        let ime = self.composing || preedit;
        let gated = ime || !ui.input().text.is_empty();
        self.composing = preedit;
        if self.tools.is_some() {
            self.clear_hit_cache();
        }
        if let Some(panel) = &mut self.tools {
            let result = if p.modules.tools {
                panel.render(ui, gated)
            } else {
                None
            };
            if panel.back || !p.modules.tools {
                self.tools = None;
                self.focus = true;
                self.select_all = true;
                ui.request_repaint();
            }
            return result;
        }
        let mut keys = Keys::read(ui, gated);
        if keys.escape && !ui.input().shift && self.quick.waiting() {
            self.interrupt_quick();
            keys.escape = false;
        }
        if matches!(edit, Edit::Interrupt) || self.menu.is_some() || self.picker.is_some() {
            self.interrupt_quick();
        }
        if self.picker.is_some() {
            self.clear_hit_cache();
        }
        if let Some(picker) = &mut self.picker {
            return picker.show(ui, keys, gated, p.private, self.notice.as_deref());
        }
        if self.batch.plan.is_some() {
            self.clear_hit_cache();
            if keys.escape && ui.input().shift {
                return Some(Intent::Hide);
            }
            self.batch.review(ui, gated, keys.escape);
            return None;
        }
        let mut changed = !filter_visible(self.filter, p.search.windows);
        if changed {
            self.filter = 0;
            self.close_menu();
        }
        if keys.enter && ui.input().command && ui.input().shift && !changed {
            if self.batch.active() {
                return None;
            }
            keys.enter = false;
            if !self.waiting_for_choice()
                && self
                    .menu
                    .as_ref()
                    .is_none_or(|m| m.profiles.is_none() && m.args.is_none())
                && let Some(item) = self.results.items.get(self.selected)
            {
                if item.configurable && matches!(item.destination, Destination::Program(_)) {
                    return Some(Intent::Act(Action::Administrator, self.selected));
                }
                self.notice = Some(tr("该目标不支持管理员启动。").into());
            }
        }
        let menu_at_start = self.menu.is_some();
        let can_select = !menu_at_start
            && self.parameter_input(p).is_none()
            && !(self.filter == 0 && self.location.is_none() && path_input(&self.query))
            && !self.results.require_choice
            && !self.results.items.is_empty()
            && !self.home();
        if can_select && keys.manage {
            self.batch.toggle(self.selected);
            self.interrupt_quick();
            self.preview = Default::default();
        }
        if self.batch.active() && !gated && ui.take_key(Key::SelectAll) {
            self.batch.rows = (0..self.results.items.len()).collect();
        }
        let mut selected_text = false;
        // CPUI supplies pasted text alongside Ctrl+Shift+V and reserves it for
        // the text editor. In history only, handle that single chord before the
        // editor, with no composition, additional command, menu or pending choice.
        if !ime
            && !menu_at_start
            && !self.batch.active()
            && !self.waiting_for_choice()
            && ui.input().keys.is_empty()
            && ui.input().shortcuts.as_slice() == [Shortcut::command('v').shift()]
            && self
                .results
                .items
                .get(self.selected)
                .is_some_and(|v| v.destination.is_clip())
        {
            return Some(Intent::Clip(ClipAction::Paste(self.selected)));
        }
        if !gated {
            if !menu_at_start
                && !self.batch.active()
                && crate::preview::pressed(ui, p)
                && (self.preview.open || self.results.items.get(self.selected).is_some())
            {
                self.interrupt_quick();
                self.preview.toggle();
                self.focus = true;
            }
            if !menu_at_start
                && !self.batch.active()
                && browse::enter_key(ui)
                && self.results.items.get(self.selected).is_some_and(|t| {
                    matches!(t.destination, Destination::Folder(_))
                        && (t.id.starts_with("temporary:file:")
                            || t.id.starts_with("temporary:directory:"))
                })
            {
                return Some(Intent::Navigate(Navigation::Enter(self.selected)));
            }
            if !menu_at_start
                && self.location.is_none()
                && self.parameter_input(p).is_none()
                && ui.take_key(Key::Tab)
            {
                changed |= self.tab(ui.input().shift, p.search.windows);
            }
            if !menu_at_start
                && let Some(header) = self.parameter_header(p)
                && self.parameter_input(p).is_some_and(|v| v.text.is_empty())
                && ui.take_key(Key::Backspace)
            {
                self.leave_parameters(&header);
                changed = true;
            }
            if self.filter != 0
                && !menu_at_start
                && self.query.is_empty()
                && ui.take_key(Key::Backspace)
            {
                self.filter = 0;
                changed = true;
            }
            if keys.escape && ui.input().shift {
                return Some(Intent::Hide);
            }
            if keys.menu {
                if self.batch.active() {
                    self.batch.menu = !self.batch.menu;
                } else if menu_at_start {
                    self.close_menu()
                } else {
                    self.open_menu(p)
                }
            } else if keys.escape {
                if self
                    .menu
                    .as_mut()
                    .is_some_and(|m| m.args.take().is_some() || m.profiles.take().is_some())
                {
                    self.menu.as_mut().unwrap().focus = true;
                } else if menu_at_start {
                    self.close_menu()
                } else if self.preview.open {
                    self.preview.toggle();
                    self.focus = true;
                } else if self.batch.active() {
                    self.batch.escape();
                } else if self.location.is_some() {
                    return Some(Intent::Navigate(Navigation::Up));
                } else if self.notice.take().is_some() {
                } else if !self.home() {
                    self.query.clear();
                    self.filter = 0;
                    changed = true;
                    self.focus = true;
                } else {
                    return Some(Intent::Hide);
                }
            }
            if ui.shortcut_pressed(Shortcut::command(',')) {
                return Some(Intent::Settings);
            }
            if !menu_at_start && ui.shortcut_pressed(Shortcut::command('f')) {
                return Some(Intent::Files);
            }
            if ui.shortcut_pressed(Shortcut::command('p')) {
                return Some(Intent::Pin);
            }
        }
        let parameters = self.parameter_header(p);
        let split_header = self.split_header(parameters.is_some());
        let side = self.preview.open
            && ui.window_size().0 >= (p.layout.width + crate::PREVIEW_WIDTH) as f32 - 1.;
        let inline = self.preview.open && !side;
        let compact_header = split_header
            || (self.menu.is_some()
                && self
                    .results
                    .items
                    .get(self.selected)
                    .is_some_and(|v| v.configurable));
        let pointer_moved = self.pointer.is_some() && self.pointer != ui.input().pointer;
        self.pointer = ui.input().pointer;
        let mut input_secondary = false;
        let mut item_secondary = false;
        let style = self.effective_style(p);
        let backdrop_choice = self.effective_backdrop(p);
        let (_, root_response) = ui.row()
            .fill()
            .bg(if self.system_backdrop
                && backdrop_choice >= 3
                && !p.private
                && !crate::contrast::active(theme)
            {
                theme.background.alpha(0.78)
            } else {
                skin::backdrop_color(theme, backdrop_choice)
            })
            .rounded(skin::SHELL_RADIUS)
            .border(1, theme.border)
            .p(1)
            .overflow_hidden()
            .children_with_response(|ui| {
                ui.column().fill().overflow_hidden().children(|ui| {
                    ui.row()
                        .w_fill()
                        .h(if split_header {
                            52
                        } else if self.results.directory.is_some() {
                            58
                        } else if self.home() && self.menu.is_none() {
                            64
                        } else {
                            skin::SEARCH_HEADER_HEIGHT
                        })
                        .gap(12)
                        .px(16)
                        .bg(theme.surface)
                        .rounded_t(skin::HEADER_INNER_RADIUS)
                        .items_center()
                        .drag_window()
                        .children(|ui| {
                            ui.icon(Icon::Search).size(22).text_color(theme.accent);
                            if let Some(loc) = &self.location {
                                loc.chip(ui);
                            }
                            let (focused, edited, right_clicked) = self.search_input(
                                ui,
                                parameters.as_ref(),
                                style.input_size,
                            );
                            search_focused = focused;
                            input_secondary = right_clicked;
                            selected_text = self.selected_text().is_some();
                            changed |= edited;
                            ui.row().gap(6).items_center().children(|ui| {
                                if compact_header
                                    && tool_button(ui, Icon::Close, tr("清空搜索"), false)
                                {
                                    self.query.clear();
                                    self.focus = true;
                                    self.filter = 0;
                                    changed = true;
                                }
                                if tool_button(
                                    ui,
                                    Icon::Pin,
                                    if self.pinned {
                                        tr("取消固定")
                                    } else {
                                        tr("固定窗口")
                                    },
                                    self.pinned,
                                ) {
                                    intent = Some(Intent::Pin);
                                }
                                if tool_button(ui, Icon::Gear, tr("设置"), false) {
                                    intent = Some(Intent::Settings);
                                }
                            });
                        });
                    if !split_header && self.home() && self.menu.is_none() {
                        ui.row().w_fill().h(1).bg(theme.border).children(|_| {});
                    }
                    if split_header {
                        ui.row()
                            .w_fill()
                            .h(32)
                            .px(18)
                            .items_center()
                            .bg(theme.surface)
                            .children(|ui| {
                                if matches!(
                                    flowgo_core::search::route(&self.effective_query(), p),
                                    flowgo_core::search::Route::Clipboard(_)
                                ) && !self.batch.active()
                                {
                                    if let Some(button) =
                                        clipboard::header(ui, p, &self.results, gated || changed)
                                    {
                                        intent = Some(button);
                                    }
                                    return;
                                }
                                if matches!(
                                    flowgo_core::search::route(&self.effective_query(), p),
                                    flowgo_core::search::Route::Bookmarks(_)
                                        | flowgo_core::search::Route::Tabs(_)
                                ) && !self.batch.active()
                                {
                                    let scope = if matches!(
                                        flowgo_core::search::route(&self.effective_query(), p),
                                        flowgo_core::search::Route::Tabs(_)
                                    ) {
                                        tr("浏览器标签页")
                                    } else {
                                        tr("书签范围")
                                    };
                                    ui.text(self.results.source.unwrap_or(scope))
                                        .text_size(12)
                                        .text_color(crate::accent_text(theme))
                                        .w_fill()
                                        .truncate();
                                    ui.text(language::matches(self.results.items.len()))
                                        .text_size(12)
                                        .muted();
                                    return;
                                }
                                let before = self.filter;
                                filter_bar(ui, &mut self.filter, p.search.windows);
                                changed |= self.filter != before;
                                if self.batch.active() && ui.window_size().0 >= 690. {
                                    ui.spacer();
                                    ui.text(tr("Shift+↑↓ 扩选 · Ctrl+单击切换"))
                                        .muted()
                                        .text_size(12);
                                } else if let Some(source) = self.results.source {
                                    // Fill the remainder so long hints stay inside the padding.
                                    ui.row().w_fill().pl(16).justify_end().overflow_hidden().children(
                                        |ui| {
                                            ui.text(source)
                                                .text_color(crate::accent_text(theme))
                                                .text_size(12)
                                                .truncate()
                                                .tooltip(source);
                                        },
                                    );
                                }
                            });
                    }
                    if changed {
                        self.notice = None;
                        self.quick.changed();
                        if let Some(location) = &mut self.location {
                            location.offset = 0;
                            location.total = 0;
                        }
                        self.set_results(refresh(&self.effective_query()), false);
                    }
                    if menu_at_start
                        || self.preview.open
                        || self.batch.active()
                        || self.location.is_some()
                        || self.menu.is_some()
                        || !search_focused
                        || selected_text
                        || intent.is_some()
                        || self.filter != 0
                        || self.parameter_input(p).is_some()
                        || (changed != matches!(edit, Edit::Typed(_)))
                    {
                        self.interrupt_quick();
                    } else if let Some(request) = self.advance_quick(p, edit, now) {
                        intent = Some(Intent::Quick(request));
                    }
                    if self.home() && p.home == Home::Minimal && self.notice.is_none() {
                        return;
                    }
                    let blocked = menu_at_start || self.menu.is_some() || changed || gated;
                    if !blocked {
                        let tiles = self.results.tiles;
                        let grid = tiles > 0 && self.selected < tiles;
                        let previous = self.selected;
                        if keys.down {
                            self.move_by(if grid { columns as _ } else { 1 });
                        }
                        if keys.up {
                            self.move_by(if (grid || self.selected == tiles) && tiles > 0 {
                                -(columns as isize)
                            } else {
                                -1
                            });
                        }
                        if self.query.is_empty() && grid {
                            if ui.take_key(Key::Left) {
                                self.move_by(-1)
                            }
                            if ui.take_key(Key::Right) {
                                self.move_by(1)
                            }
                        }
                        let page_step = self.visible_row_limit(p) as isize;
                        if ui.take_key(Key::PageDown) {
                            self.move_by(page_step)
                        }
                        if ui.take_key(Key::PageUp) {
                            self.move_by(-page_step)
                        }
                        if can_select && ui.input().shift && (keys.up || keys.down) {
                            self.batch.extend(previous, self.selected);
                            self.preview = Default::default();
                            self.interrupt_quick();
                        }
                        if keys.enter && !self.waiting_for_choice() && !self.batch.active() {
                            intent = Some(Intent::Act(
                                if ui.input().command {
                                    Action::Locate
                                } else {
                                    Action::Open
                                },
                                self.selected,
                            ));
                        }
                        for i in 1..=9 {
                            if !self.batch.active()
                                && ui.shortcut_pressed(Shortcut::new(char::from(b'0' + i)).alt())
                                && let Some(index) = self.visible_index(p, (i - 1) as usize)
                            {
                                if self.waiting_for_choice() {
                                    self.selected = index;
                                    self.user_selected = true;
                                } else {
                                    intent = Some(Intent::Act(Action::Open, index));
                                }
                            }
                        }
                    }
                    if !gated && !changed && !self.waiting_for_choice() && !self.batch.active() {
                        if !selected_text
                            && self.menu.is_none()
                            && self
                                .results
                                .items
                                .get(self.selected)
                                .is_some_and(|t| t.destination.is_clip())
                            && ui.take_key(Key::Delete)
                        {
                            intent = Some(Intent::Clip(ClipAction::Delete(self.selected)));
                        }
                        if ui.shortcut_pressed(Shortcut::command('d')) {
                            intent = Some(Intent::Act(Action::Favorite, self.selected));
                        }
                        if ui.shortcut_pressed(Shortcut::command('c').shift())
                            || (!selected_text && self.menu.is_none() && ui.take_key(Key::Copy))
                        {
                            intent = Some(Intent::Act(Action::Copy, self.selected));
                        }
                    }
                    let mut pick = None;
                    let home = self.home();
                    let files = matches!(
                        flowgo_core::search::route(&self.effective_query(), p),
                        flowgo_core::search::Route::File(_)
                    );
                    let tiles = self.results.tiles.min(self.results.items.len());
                    let n = self.results.items.len();
                    let choosing = self.menu.as_ref().is_some_and(|m| m.profiles.is_some());
                    let scroll = std::mem::take(&mut self.scroll);
                    let mut hover = None;
                    let suggestion = self.has_suggestion();
                    let hover_selects = !blocked && !self.batch.active() && !self.results.exact_alias;
                    let hoverable = hover_selects && pointer_moved;
                    let hover_preview =
                        !blocked && (self.batch.active() || self.results.exact_alias);
                    if hoverable
                        && !favorites::dragging(ui)
                        && let Some((px, py)) = ui.input().pointer
                    {
                        let hit_tile = self
                            .tile_rects
                            .iter()
                            .find(|&&(index, rect)| index < tiles && rect.contains(px, py))
                            .map(|&(index, _)| index);
                        let hit_row = if hit_tile.is_none()
                            && (self.row_rects_scroll - self.list_scroll).abs() <= 0.5
                            && self.list_rect.is_some_and(|clip| clip.contains(px, py))
                        {
                            self.row_rects
                                .iter()
                                .find(|&&(index, rect)| {
                                    index >= tiles && index < n && rect.contains(px, py)
                                })
                                .map(|&(index, _)| index)
                        } else {
                            None
                        };
                        if let Some(index) = hit_tile.or(hit_row) {
                            self.user_selected = true;
                            self.selected = index;
                        }
                    }
                    let mut next_tile_rects = Vec::new();
                    let mut next_row_rects = Vec::new();
                    let mut respond = |index: usize, r: Response| {
                        if blocked {
                            return;
                        }
                        if r.secondary_clicked() {
                            item_secondary = true;
                            pick = Some((index, true));
                        } else if r.clicked() {
                            pick = Some((index, false));
                        } else if hoverable && r.hovered() {
                            hover = Some(index);
                        }
                    };
                    let pending = self.waiting_for_choice();
                    if self.results.require_choice {
                        ui.row()
                            .w_fill()
                            .h(32)
                            .px(18)
                            .gap(7)
                            .bg(theme.muted)
                            .items_center()
                            .children(|ui| {
                                ui.icon(Icon::Info).size(15).text_color(theme.accent);
                                let note = if pending {
                                    self.results
                                        .warning
                                        .as_deref()
                                        .unwrap_or(tr("请先选择目标。"))
                                } else if choosing {
                                    tr("请选择启动配置。")
                                } else if self.menu.is_some() {
                                    tr("请选择操作。")
                                } else {
                                    tr("已选择目标，按回车打开。")
                                };
                                ui.text(note)
                                    .text_size(12)
                                    .w_fill()
                                    .truncate()
                                    .tooltip(note);
                            });
                    }
                    if self.menu.is_none()
                        && let Some(header) = &parameters
                    {
                        header.hint(ui);
                    }
                    if let Some(location) = &self.location {
                        if let Some(nav) = browse::path(
                            ui,
                            Some(&location.root),
                            &location.folder,
                            Some((location.offset, location.total)),
                        ) && !blocked
                        {
                            intent = Some(Intent::Navigate(nav));
                        }
                    } else if let Some(directory) = &self.results.directory {
                        directory.hint(ui);
                    }
                    // A fixed identity keeps the scroll offset when rows above come and go.
                    ui.key("launcher-results", |ui| ui.column()
                        .fill()
                        .px(16)
                        .py(if compact_header {
                            6
                        } else if self.results.directory.is_some() {
                            11
                        } else {
                            16
                        })
                        .gap(16)
                        .children(|ui| {
                            if let Some(Directory::Unavailable(message)) = &self.results.directory {
                                if directory::problem(ui, message) {
                                    intent = Some(Intent::FileSettings);
                                }
                                return;
                            }
                            if !self.results.require_choice
                                && let Some(warning) = &self.results.warning
                            {
                                ui.text(warning)
                                    .text_size(12)
                                    .text_color(theme.danger)
                                    .truncate()
                                    .w_fill();
                            }
                            if home
                                && let Some(s) = &self.clip_suggestion
                                && let Some(action) = clipboard::card(ui, s, blocked)
                            {
                                intent = Some(action);
                            }
                            if home
                                && p.home != Home::Minimal
                                && tiles == 0
                                && let Some(action) = favorites::header(ui, self, p, blocked)
                            {
                                intent = Some(action);
                            }
                            if n == 0 {
                                self.clear_hit_cache();
                                ui.column().fill().center().gap(8).children(|ui| {
                                    ui.icon(if home { Icon::Star } else { Icon::Search })
                                        .size(24)
                                        .text_color(theme.muted_foreground);
                                    if files && (!p.files.enabled || p.files.roots.is_empty()) {
                                        if ui.button(tr("前往文件索引设置")).primary().clicked()
                                        {
                                            intent = Some(Intent::FileSettings);
                                        }
                                    } else if files && self.results.warning.is_some() {
                                        if ui.button(tr("查看全部 · Ctrl F")).outline().clicked()
                                        {
                                            intent = Some(Intent::Files);
                                        }
                                    } else {
                                        ui.text(
                                            if self.location.is_some() && self.query.is_empty() {
                                                tr("当前目录没有可显示的子项")
                                            } else if home && self.category != Default::default() {
                                                tr("这个分类暂无可用收藏，可切换分类或前往管理")
                                            } else if home {
                                                tr("暂无收藏，搜索后按 Ctrl+D 添加")
                                            } else {
                                                tr("没有找到匹配的结果")
                                            },
                                        )
                                        .muted();
                                    }
                                });
                                return;
                            }
                            if tiles > 0 {
                                ui.column()
                                    .w_fill()
                                    .gap(8)
                                    .when(layered(theme), |c| {
                                        c.p(10).rounded(14).bg(panel_bg(theme))
                                    })
                                    .children(|ui| {
                                    if let Some(action) = favorites::header(ui, self, p, blocked) {
                                        intent = Some(action);
                                    }
                                    let start = self.page * columns;
                                    ui.stack()
                                        .w_fill()
                                        .h(TILE_HEIGHT)
                                        .rounded(10)
                                        .overflow_hidden()
                                        .children(|ui| {
                                            if !p.private
                                                && !crate::contrast::active(theme)
                                                && let Some(image) = &self.wallpaper
                                            {
                                                ui.image(image).w(cpui::Sizing::FILL).h(TILE_HEIGHT);
                                            }
                                            ui.grid_cols(columns as _)
                                                .w_fill()
                                                .gap(8)
                                                .h(TILE_HEIGHT)
                                                .children(|ui| {
                                                    for i in start..(start + columns).min(tiles) {
                                                        let item = &self.results.items[i];
                                                        let icon = p.layout.icons.chars().nth(
                                                            i % p
                                                                .layout
                                                                .icons
                                                                .chars()
                                                                .count()
                                                                .max(1),
                                                        );
                                                        let r = tile(
                                                            ui,
                                                            item,
                                                            self.selected == i,
                                                            hover_preview,
                                                            icon,
                                                            Skin::with_style(p, style, &self.icons, &self.results.window_icons),
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_tile_rects.push((i, rect));
                                                        }
                                                        if let Some(action) = favorites::tile_drag(
                                                            ui, &r, item, blocked,
                                                        ) {
                                                            intent = Some(action);
                                                        } else if !favorites::dragging(ui) {
                                                            respond(i, r);
                                                        }
                                                    }
                                                });
                                        });
                                });
                            }
                            self.tile_rects = next_tile_rects;
                            if tiles < n {
                                ui.column()
                                    .fill()
                                    .gap(8)
                                    .when(home && layered(theme), |c| {
                                        c.px(10).pt(10).pb(6).rounded(14).bg(panel_bg(theme))
                                    })
                                    .children(|ui| {
                                    if files
                                        && self.results.directory.is_none()
                                        && self.location.is_none()
                                    {
                                        heading(ui, tr("快捷文件与目录结果"));
                                    }
                                    if home {
                                        heading(
                                            ui,
                                            if p.home == Home::List {
                                                tr("命令列表")
                                            } else {
                                                tr("智能推荐")
                                            },
                                        );
                                    }
                                    let grouped =
                                        !self.results.groups.is_empty() && !self.batch.active();
                                    let list = ui
                                        .list(n - tiles)
                                        .fill()
                                        .scrollbar(cpui::Scrollbar::Scroll)
                                        .scrollbar_gutter();
                                    let list = if suggestion {
                                        list.estimated_row_height(60)
                                    } else if grouped {
                                        list.estimated_row_height(52)
                                    } else if home {
                                        // Bookmark rows keep their full height.
                                        list.estimated_row_height(HOME_ROW + 4)
                                    } else {
                                        list.row_height(if self.results.directory.is_some() {
                                            60
                                        } else {
                                            52
                                        })
                                    };
                                    let list = list
                                        .row_key(|i| {
                                            (
                                                &self.results.items[tiles + i].id,
                                                grouped
                                                    && self
                                                        .results
                                                        .groups
                                                        .iter()
                                                        .any(|g| g.start == tiles + i),
                                            )
                                        })
                                        .show(|ui, i| {
                                            let index = tiles + i;
                                            let item = &self.results.items[index];
                                            ui.column()
                                                .w_fill()
                                                .when(grouped || home, |b| b.pb(4))
                                                .children(|ui| {
                                                    if grouped
                                                        && let Some(group) = self
                                                            .results
                                                            .groups
                                                            .iter()
                                                            .find(|g| g.start == index)
                                                    {
                                                        ui.row()
                                                            .w_fill()
                                                            .h(26)
                                                            .px(6)
                                                            .items_center()
                                                            .children(|ui| {
                                                                ui.text(tr(group.label))
                                                                    .text_size(12)
                                                                    .muted()
                                                                    .font_semibold();
                                                                ui.spacer();
                                                                ui.text(language::group_count(
                                                                    group.count,
                                                                ))
                                                                .text_size(12)
                                                                .muted();
                                                            });
                                                    }
                                                    if self.batch.active() {
                                                        let r = crate::batch::row(
                                                            ui,
                                                            item,
                                                            self.selected == index,
                                                            self.batch.rows.contains(&index),
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_row_rects.push((index, rect));
                                                        }
                                                        respond(index, r);
                                                        return;
                                                    }
                                                    if item.destination.is_clip() {
                                                        let (r, action) = clipboard::row(
                                                            ui,
                                                            item,
                                                            !pending && self.selected == index,
                                                            blocked
                                                                || ui.input().command
                                                                || ui.input().shift,
                                                            index,
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_row_rects.push((index, rect));
                                                        }
                                                        if action.is_some() {
                                                            intent = action;
                                                        } else {
                                                            respond(index, r);
                                                        }
                                                        return;
                                                    }
                                                    if item.destination == Destination::Bookmark {
                                                        let (r, action) = bookmark_row(
                                                            ui,
                                                            item,
                                                            !pending && self.selected == index,
                                                            hover_preview,
                                                            blocked
                                                                || ui.input().command
                                                                || ui.input().shift
                                                                || self.menu.is_some(),
                                                            index,
                                                            Skin::with_style(p, style, &self.icons, &self.results.window_icons),
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_row_rects.push((index, rect));
                                                        }
                                                        if action.is_some() {
                                                            intent = action;
                                                        } else {
                                                            respond(index, r);
                                                        }
                                                        return;
                                                    }
                                                    if item.id.starts_with("temporary:suggest:") {
                                                        let (r, action) = tools::suggestion(
                                                            ui,
                                                            item,
                                                            self.selected == index,
                                                            blocked
                                                                || ui.input().command
                                                                || ui.input().shift,
                                                            index,
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_row_rects.push((index, rect));
                                                        }
                                                        if action.is_some() {
                                                            intent = action;
                                                        } else {
                                                            respond(index, r);
                                                        }
                                                        return;
                                                    }
                                                    if let Some(dir) = &self.results.directory {
                                                        let r = dir.row(
                                                            ui,
                                                            item,
                                                            self.selected == index,
                                                            hover_preview,
                                                        );
                                                        let rect = r.rect();
                                                        if rect.w > 0.0 && rect.h > 0.0 {
                                                            next_row_rects.push((index, rect));
                                                        }
                                                        respond(index, r);
                                                        return;
                                                    }
                                                    let r = result_row(
                                                        ui,
                                                        item,
                                                        RowState {active:!pending && self.selected==index, search:!home,best:i==0 && !self.results.require_choice && parameters.is_none(), choosing, hover_preview, quick:self.quick.name()},
                                                        Skin::with_style(p, style, &self.icons, &self.results.window_icons),
                                                    );
                                                    let rect = r.rect();
                                                    if rect.w > 0.0 && rect.h > 0.0 {
                                                        next_row_rects.push((index, rect));
                                                    }
                                                    if home
                                                        && p.favorite(&item.id)
                                                        && let Some(action) = favorites::tile_drag(
                                                            ui, &r, item, blocked,
                                                        )
                                                    {
                                                        intent = Some(action);
                                                    } else if !favorites::dragging(ui) {
                                                        respond(index, r);
                                                    }
                                                });
                                        });
                                    let rect = list.rect();
                                    self.list_rect = (rect.w > 0.0 && rect.h > 0.0).then_some(rect);
                                    self.row_rects_scroll = self.list_scroll;
                                    self.list_scroll = ui.scroll_offset(&list);
                                    self.row_rects = next_row_rects;
                                    if scroll && self.selected >= tiles {
                                        ui.scroll_to_row(&list, self.selected - tiles);
                                    }
                                    self.first_row = ui.top_row(&list).0;
                                });
                            } else {
                                self.row_rects.clear();
                                self.list_rect = None;
                                self.list_scroll = 0.0;
                                self.row_rects_scroll = 0.0;
                            }
                        }));
                    if let Some(i) = hover {
                        self.user_selected = true;
                        if self.selected != i {
                            self.selected = i;
                            ui.request_repaint();
                        }
                    }
                    if let Some((i, menu)) = pick
                        && !matches!(
                            intent,
                            Some(
                                Intent::MoveFavorite(..)
                                    | Intent::AssignFavorite(..)
                                    | Intent::Category(_)
                            )
                        )
                    {
                        let pending = self.waiting_for_choice();
                        let previous = self.selected;
                        self.selected = i;
                        self.user_selected = true;
                        if menu && self.batch.active() {
                            self.batch.menu = true;
                        } else if menu {
                            self.open_menu(p)
                        } else if ui.input().shift || ui.input().command || self.batch.active() {
                            if can_select {
                                if ui.input().shift {
                                    self.batch.extend(previous, i);
                                } else {
                                    self.batch.toggle(i);
                                }
                                self.preview = Default::default();
                                self.interrupt_quick();
                                ui.request_repaint();
                            }
                        } else if !pending {
                            intent = Some(Intent::Act(Action::Open, i));
                        }
                    }
                    if self.batch.active() {
                        let rows = &self.batch.rows;
                        let supported = [
                            flowgo_actions::batch::Operation::Open,
                            flowgo_actions::batch::Operation::CopyPaths,
                            flowgo_actions::batch::Operation::Favorite,
                        ]
                        .map(|op| {
                            (
                                op,
                                rows.iter().all(|&i| {
                                    self.results
                                        .items
                                        .get(i)
                                        .is_some_and(|v| op.supports_many(v))
                                }),
                            )
                        });
                        if let Some(op) = self.batch.bar(
                            ui,
                            |op| supported.contains(&(op, true)),
                            gated,
                            keys.enter && !ui.input().command,
                        ) {
                            intent = Some(Intent::Batch(op));
                        }
                        return;
                    }
                    self.quick.render(ui, now);
                    if inline {
                        let h = (ui.window_size().1 - 234.).clamp(88., 220.);
                        ui.row().w_fill().h(1).bg(theme.border).children(|_| {});
                        ui.column()
                            .w_fill()
                            .h(h)
                            .bg(theme.surface)
                            .overflow_hidden()
                            .children(|ui| {
                                self.preview.launcher(
                                    ui,
                                    self.results.items.get(self.selected),
                                    p,
                                    apps,
                                    true,
                                );
                            });
                    }
                    if let Some(msg) = self.notice.as_deref() {
                        notice_line(ui, msg);
                    }
                });
                if side {
                    ui.column().w(1).h_fill().bg(theme.border).children(|_| {});
                    ui.column()
                        .w(319)
                        .h_fill()
                        .bg(theme.surface)
                        .overflow_hidden()
                        .children(|ui| {
                            self.preview.launcher(
                                ui,
                                self.results.items.get(self.selected),
                                p,
                                apps,
                                false,
                            );
                        });
                }
            });
        if p.hide_tray_icon
            && !gated
            && !menu_at_start
            && self.menu.is_none()
            && self.picker.is_none()
            && self.tools.is_none()
            && intent.is_none()
            && !item_secondary
            && (input_secondary || root_response.secondary_clicked())
        {
            intent = Some(Intent::TrayMenu);
        }
        if let Some(m) = &mut self.menu
            && let Some(item) = self.results.items.get(self.selected)
            && let Some(output) = action_menu(ui, m, item, self.selected, p, &keys)
        {
            intent = Some(output);
        }
        if self.menu.is_some()
            || self.user_selected
            || (intent.is_some() && !matches!(intent, Some(Intent::Quick(_))))
        {
            self.interrupt_quick();
        }
        if matches!(intent, Some(Intent::Act(..))) && self.results.items.is_empty() {
            intent = None;
        }
        intent
    }
}

struct Keys {
    down: bool,
    up: bool,
    enter: bool,
    escape: bool,
    menu: bool,
    manage: bool,
    save: bool,
}
impl Keys {
    fn read(ui: &mut Ui<'_>, gated: bool) -> Self {
        Self {
            down: !gated && ui.take_key(Key::Down),
            up: !gated && ui.take_key(Key::Up),
            enter: !gated && ui.take_key(Key::Enter),
            escape: !gated && ui.take_key(Key::Escape),
            menu: !gated && ui.shortcut_pressed(Shortcut::command('k')),
            manage: !gated && ui.shortcut_pressed(Shortcut::command('m')),
            save: !gated && ui.shortcut_pressed(Shortcut::command('s')),
        }
    }
}

mod parts;
pub(crate) use parts::favorite_icon;
mod path_line;
use path_line::path_line;
mod profiles;
use parts::*;

#[cfg(test)]
mod path_tests {
    use super::*;

    fn folder(path: &str) -> Target {
        Target::new(
            "temporary:path:dir",
            path,
            Glyph::Folder,
            Destination::Folder(path.into()),
            "",
        )
    }

    #[test]
    fn tab_completes_one_level_or_the_selected_file_and_keeps_the_caret_at_the_end() {
        let mut launcher = Launcher::default();
        launcher.prefill(r"%USERPROFILE%\Do".into());
        launcher.results.items = vec![folder(r"C:\Users\me\Documents")];
        assert!(launcher.tab(false, false));
        assert_eq!(launcher.query, r"C:\Users\me\Documents\");
        assert!(launcher.cursor_end && launcher.focus && !launcher.select_all);
        launcher
            .results
            .items
            .push(folder(r"C:\Users\me\Documents\项目 甲"));
        launcher.results.items.push(Target::new(
            "temporary:path:file",
            "notes.txt",
            Glyph::File,
            Destination::Document(r"C:\Users\me\Documents\notes.txt".into()),
            "",
        ));
        assert!(launcher.tab(false, false));
        assert_eq!(launcher.query, r"C:\Users\me\Documents\项目 甲\");
        launcher.query = r"C:\Users\me\Documents\".into();
        launcher.selected = 2;
        assert!(launcher.tab(false, false));
        assert_eq!(launcher.query, r"C:\Users\me\Documents\notes.txt");
        assert_eq!(launcher.filter, 0);
    }

    #[test]
    fn early_tab_is_consumed_once_and_cancelled_by_edits() {
        let mut launcher = Launcher::default();
        let results = || Results {
            items: vec![folder(r"C:\Windows")],
            ..Default::default()
        };
        launcher.prefill("C:/Win".into());
        assert!(!launcher.tab(false, false));
        assert!(launcher.accept_path_results(results()));
        assert_eq!(launcher.query, r"C:\Windows\");
        assert!(!launcher.accept_path_results(results()));
        launcher.replace(Results::default(), false);
        assert!(!launcher.tab(false, false));
        launcher.query = "C:/Wind".into();
        launcher.set_results(Results::default(), false);
        assert!(!launcher.accept_path_results(results()));
        assert_eq!(launcher.query, "C:/Wind");
    }

    #[test]
    fn tab_never_uses_unrelated_results_or_changes_scope_while_loading_a_path() {
        let mut launcher = Launcher::default();
        launcher.prefill("shell:startup".into());
        assert!(!launcher.tab(false, false));
        let mut unrelated = folder(r"C:\other");
        unrelated.id = "temporary:file:other".into();
        launcher.results.items.push(unrelated);
        assert!(!launcher.tab(false, false));
        assert_eq!(launcher.filter, 0);
        assert_eq!(launcher.query, "shell:startup");
        launcher.suspend(Instant::now(), true);
        assert!(launcher.query.is_empty());
        launcher.prefill("普通搜索".into());
        assert!(launcher.tab(false, false));
        assert_eq!(launcher.effective_query(), "app 普通搜索");
        assert!(launcher.tab(true, false));
        assert_eq!(launcher.effective_query(), "普通搜索");
    }
}

#[cfg(test)]
mod row_limit_tests {
    use super::*;
    use flowgo_core::search::Group;

    fn app(id: &str) -> Target {
        Target::new(
            id,
            id,
            Glyph::Application,
            Destination::Program(format!(r"C:\Apps\{id}.exe").into()),
            "",
        )
    }

    fn grouped_results(best_count: usize, total: usize) -> Results {
        let items = (0..total).map(|i| app(&format!("app-{i}"))).collect();
        let groups = vec![
            Group {
                start: 0,
                count: best_count,
                label: "最佳匹配",
            },
            Group {
                start: best_count,
                count: total - best_count,
                label: "应用",
            },
        ];
        Results {
            items,
            groups,
            source: Some("普通搜索就绪"),
            ..Default::default()
        }
    }

    #[test]
    fn grouped_search_limits_default_rows_to_best_plus_five() {
        let prefs = Preferences::default();
        for best in 1..=3 {
            let mut launcher = Launcher::default();
            launcher.prefill("xt".into());
            launcher.replace(grouped_results(best, best + 24), false);
            assert_eq!(launcher.visible_row_limit(&prefs), best + 5);
            for slot in 0..(best + 5) {
                assert_eq!(launcher.visible_index(&prefs, slot), Some(slot));
            }
            assert_eq!(launcher.visible_index(&prefs, best + 5), None);

            let mut exact = Launcher::default();
            exact.prefill("xt".into());
            exact.replace(grouped_results(best, best + 5), false);
            assert_eq!(launcher.height(&prefs), exact.height(&prefs));

            let mut taller = Launcher::default();
            taller.prefill("xt".into());
            taller.replace(grouped_results(best, best + 7), false);
            assert_eq!(launcher.height(&prefs), taller.height(&prefs));
            assert!(launcher.height(&prefs) < 66 + 32 + 16 + 2 * 26 + 52 * (best as i32 + 7) - 4);
        }
    }

    #[test]
    fn ungrouped_search_and_home_use_matching_row_limits() {
        let prefs = Preferences::default();
        let mut launcher = Launcher::default();
        assert_eq!(launcher.visible_row_limit(&prefs), 8);

        launcher.prefill("xt".into());
        launcher.replace(
            Results {
                items: (0..10).map(|i| app(&format!("app-{i}"))).collect(),
                ..Default::default()
            },
            false,
        );
        assert_eq!(launcher.visible_row_limit(&prefs), 6);

        let mut suggest_items: Vec<_> = (0..10).map(|i| app(&format!("app-{i}"))).collect();
        suggest_items[0].id = "temporary:suggest:tool".into();
        launcher.replace(
            Results {
                items: suggest_items,
                ..Default::default()
            },
            false,
        );
        assert_eq!(launcher.visible_row_limit(&prefs), 6);

        let non_best = [
            Target::new(
                "temporary:file:1",
                "a.txt",
                Glyph::File,
                Destination::Document("a.txt".into()),
                "",
            ),
            Target::new("w1", "win", Glyph::Application, Destination::Window, ""),
            Target::new("b1", "bm", Glyph::Globe, Destination::Bookmark, ""),
            Target::new(
                "c1",
                "clip",
                Glyph::File,
                Destination::Clip { favorite: false },
                "",
            ),
        ];
        for item in non_best {
            let items: Vec<_> = std::iter::once(item)
                .chain((0..10).map(|i| app(&format!("app-{i}"))))
                .collect();
            launcher.replace(
                Results {
                    items,
                    ..Default::default()
                },
                false,
            );
            assert_eq!(launcher.visible_row_limit(&prefs), 5);
        }

        launcher.replace(
            Results {
                items: (0..10).map(|i| app(&format!("app-{i}"))).collect(),
                require_choice: true,
                ..Default::default()
            },
            false,
        );
        assert_eq!(launcher.visible_row_limit(&prefs), 5);
    }
}

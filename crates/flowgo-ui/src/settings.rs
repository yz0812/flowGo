//! Native settings and first-run wizard. Changes are applied by the desktop coordinator.
use crate::language::{self, tr};
use cpui::{Color, FileDialog, IconName as Icon, Key, Ui};
use flowgo_core::diagnostics::Level;
use flowgo_core::{Appearance, Discovery, Home, Preferences, Shortcut};
use std::{path::PathBuf, time::Duration};

mod appearance;
pub use appearance::{AppearancePatch, PreviewScene, StageWallpaper, StylePatch, StylePreset};
mod bindings;
mod bookmarks;
mod clipboard;
pub use bookmarks::BookmarkEvent;
pub use clipboard::ClipboardEvent;
mod diagnostics;
pub use diagnostics::RuntimeSnapshot;
mod favorites;
mod guide;
mod hotkeys;
mod index;
mod manager;
mod mcp;
mod sources;
mod version;
pub use mcp::McpPage;
pub use version::{DisplayAction, OnlineUpdate, UpdateAction};
mod modules;
mod plugins;
pub use plugins::{FeatureInfo, PluginInfo};
mod recovery;
pub use recovery::Choice as RecoveryChoice;
mod repair;
mod results;
pub use guide::Guide;
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaunchTab {
    Basic,
    Environment,
    Policy,
}

pub const PAGE_HOTKEYS: usize = 11;

const HOTKEYS: [(Shortcut, &str); 4] = [
    (Shortcut::AltSpace, "Alt + Space"),
    (Shortcut::CtrlSpace, "Ctrl + Space"),
    (Shortcut::CtrlShiftSpace, "Ctrl + Shift + Space"),
    (Shortcut::AltQ, "Alt + Q"),
];
const HOMES: [(Home, &str, &str); 3] = [
    (Home::Grid, "收藏宫格（推荐）", "六列固定收藏和智能推荐"),
    (Home::List, "命令列表", "单列展示应用、命令和最近项目"),
    (Home::Minimal, "极简空框", "只显示搜索框，输入后展开结果"),
];
const PAGES: [(&str, &str, &str); 12] = [
    (
        "常规",
        "管理语言、开机启动与窗口行为",
        "kjqd 开机自启动 启动与唤醒 隐藏 失去焦点 引导 恢复默认 界面语言 简体中文 英文 英语 language english chinese yuyan 管理员 权限 admin elevated uac ntfs mft 任务栏图标 托盘图标 隐藏托盘 tray taskbar icon 位置 显示器 居中 左上 右上 自定义 全屏 游戏 忽略热键 monitor position fullscreen",
    ),
    (
        "外观",
        "设置启动器外壳、主题色与排版样式",
        "theme accent hex 颜色 自定义 主题色 强调色 黑色 深色 浅色 窗口 主题 跟随系统 外壳 外观 样式 材质 字号 圆角 appearance style backdrop",
    ),
    (
        "首页布局",
        "选择打开启动器时的首页形态",
        "home width 宽度 搜索框 窗口 收藏 收藏管理 命名收藏 分类 排序 编辑 修复 宫格 命令 列表 极简 favorite",
    ),
    (
        "搜索与启动",
        "管理应用来源、手动目录、单个程序、别名与启动参数",
        "应用 开始菜单 别名 alias 文件 目录 参数 搜索 来源 来源状态 重新扫描 识别 规则 path 固定项 folder rules source status single program add a program rescan",
    ),
    (
        "隐私与诊断",
        "控制本地记录、历史和排障日志",
        "log 日志 隐私 诊断 开发者 脱敏报告 操作 ID 筛选 清理缓存 按卷重建 CPU 内存 清空数据 历史 详细 备份 bfen 导出 恢复上一版 恢复点 修复 配置损坏 只读 安全模式",
    ),
    (
        "应用管理",
        "查看来源、确认新应用或修复失效绑定",
        "待确认 失效 修复 已隐藏 已收录 刷新 程序 展示规则 白名单 使用与占用 版本分组",
    ),
    (
        "文件索引",
        "按目录建立本机文件索引",
        "索引范围 暂停 排除项 变更历史 index",
    ),
    (
        "MCP",
        "连接本机客户端与管理授权",
        "mcp http stdio 授权 客户端 端口 凭据 agent 软件管理 设置权限",
    ),
    (
        "搜索结果",
        "调整主搜索的匹配模式、来源和排列方式",
        "普通搜索 混合搜索 匹配模式 严格匹配 宽松匹配 模糊匹配 窗口检索 窗口标题 检索范围 已收录应用 当前用户 结果排列 分组 混排 match mode strict relaxed window w results",
    ),
    (
        "插件与模块",
        "管理内置功能、外部插件、网页搜索、片段与工作空间",
        "插件 plugin 计算器 计算 时间 时区 now ip mac 网页搜索 片段 工作空间 workspace snippet 结束进程 kill uuid md5 hash wasm node python 安装插件 标签页 配对 本地工具 工具箱 模块 智能建议 二维码 时间戳 单位换算 颜色 JSON URL Base64 文本 tools 浏览器 书签 收藏夹 授权 bm Chrome Edge 剪贴板 剪贴板历史 复制 排除 clip clipboard",
    ),
    (
        "查看版本",
        "当前版本、更新校验与便携显示设置",
        "GitHub 更新 升级 签名 检查更新 便携模式 便携版 便携显示设置 version portable update installer verification package signature 空闲 自动更新 静默更新 silent auto",
    ),
    (
        "快捷键",
        "统一管理全局唤醒热键、冲突覆盖与常用快捷键",
        "快捷键 热键 唤醒 冲突 覆盖 全局快捷键 录键 hotkey shortcut keybinding override 全屏 游戏 忽略热键 fullscreen",
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingEvent {
    TabPairing,
    PluginInstall(PathBuf),
    PluginUninstall(String),
    PluginReload,
    Display(DisplayAction),
    Update(UpdateAction),
    Bookmark(BookmarkEvent),
    Clipboard(ClipboardEvent),
    ReplaceFavorite(String, String, String),
    McpStart {
        port: Option<u16>,
        stdio: bool,
    },
    McpStop,
    IndexExclude(Vec<PathBuf>),
    IndexRun(bool),
    LocateApp(PathBuf),
    InspectSingle(PathBuf),
    AddSingle {
        id: String,
        path: PathBuf,
    },
    Rebind {
        old: String,
        candidate: String,
        manual: Option<PathBuf>,
        arguments: String,
    },
    CancelRepair,
    MeasureApp(String),
    OpenWindowsApps,
    Rescan,
    RescanSource(flowgo_core::applications::SourceKey),
    PrimarySource {
        id: String,
        source: Option<flowgo_core::applications::Source>,
    },
    Approve(String),
    Save,
    RetryHotkey(flowgo_core::hotkeys::HotkeySlot),
    OverrideHotkey(flowgo_core::hotkeys::HotkeySlot),
    DisableOverride(flowgo_core::hotkeys::HotkeySlot),
    RevertHotkey(flowgo_core::hotkeys::HotkeySlot),
    TogglePauseHotkeys,
    SaveAppearance {
        baseline: AppearancePatch,
        values: AppearancePatch,
    },
    SaveFolder,
    SaveBindings,
    SaveLaunch,
    SaveEnvironmentGroup,
    DeleteEnvironmentGroup,
    TestLaunch,
    DeleteLaunch,
    CancelLaunch,
    SaveDisplayRules,
    CancelDisplayRules,
    SaveVersions,
    CancelVersions,
    Guide,
    ClearCaches,
    RebuildVolume(u8),
    ReadLogs(flowgo_core::diagnostics::report::Filter),
    SaveReport(PathBuf),
    OpenLogs,
    ClearLogs,
    Detail(Option<Level>),
    Export(PathBuf),
    OpenRecovery,
    Restore(RecoveryChoice),
    ReadOnly(bool),
    RestartElevated,
    Quit,
}
#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    Reset,
    History,
    Logs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HotkeyStatus {
    Unbound,
    Active,
    ActiveOverride,
    Unavailable,
    Paused,
    ResumeFailed,
}

impl HotkeyStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Active | Self::ActiveOverride)
    }

    fn pause_notice(self) -> Option<&'static str> {
        match self {
            Self::Paused => Some(tr("快捷键已暂停，请从托盘恢复")),
            Self::ResumeFailed => Some(tr("恢复失败，快捷键仍暂停。请改键或从托盘重试。")),
            _ => None,
        }
    }
}

pub struct Status<'a> {
    pub bookmarks: &'a [flowgo_core::bookmarks::State],
    pub clipboard: flowgo_core::clipboard::Status,
    pub mcp: &'a flowgo_mcp::Registry,
    pub server: Option<&'a flowgo_mcp::Server>,
    pub index_error: Option<&'a str>,
    pub files: &'a flowgo_files::FileView,
    pub paused: bool,
    pub count: usize,
    pub detail: Duration,
    pub log_failed: bool,
    pub dropped: u64,
    pub hotkey: HotkeyStatus,
    pub hotkey_slots: [HotkeyStatus; 3],
    pub elevated: bool,
    pub read_only: bool,
    pub damaged: bool,
    pub level: Option<Level>,
    pub programs: &'a [(String, String)],
    pub favorite_target: &'a dyn Fn(&str) -> Option<&'a flowgo_core::Target>,
    pub applications: &'a [flowgo_core::applications::Application],
    pub reports: &'a [flowgo_core::applications::SourceReport],
    pub scanning: bool,
    pub rescanning: Option<&'a flowgo_core::applications::SourceKey>,
    pub indexed_busy: bool,
    pub plugins: &'a [PluginInfo],
    pub plugin_problems: &'a [(PathBuf, String)],
    pub monitors: &'a [(String, String)],
}

#[derive(Default)]
pub struct Settings {
    pub portable: bool,
    pub publisher_pinned: bool,
    version: version::Version,
    pub draft: Preferences,
    pub windows_accent: Option<u32>,
    pub system_reduce_motion: bool,
    pub backdrop_failed_for: Option<u8>,
    pub wallpaper: Option<StageWallpaper>,
    look: Option<appearance::Editor>,
    pub error: Option<String>,
    pub filter: String,
    pub page: usize,
    pub saved: bool,
    language_collapsed: bool,
    pub feedback: Option<String>,
    confirm: Option<Confirm>,
    alias: String,
    target: String,
    sources: sources::Sources,
    manager: manager::Manager,
    repair: Option<repair::Repair>,
    index: index::Editor,
    mcp: mcp::Editor,
    bookmarks: Option<bookmarks::Editor>,
    clipboard: Option<bool>,
    log_view: Option<diagnostics::Logs>,
    overview: Option<diagnostics::Overview>,
    points: Option<recovery::Points>,
    favorites: Option<favorites::Manager>,
    hotkeys: hotkeys::Editor,
    plugins: plugins::Editor,
}
pub fn brand(ui: &mut Ui<'_>, name: &str, size: i32) {
    ui.row().items_center().gap(8).children(|ui| {
        crate::logo(ui, size, false);
        ui.text(name).text_size(14).font_semibold();
    });
}
fn divider(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.row()
        .w_fill()
        .h(1)
        .bg(crate::contrast::hairline(t))
        .children(|_| {});
}
fn group(ui: &mut Ui<'_>, name: &str, body: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(8).children(|ui| {
        ui.text(name).text_size(13).font_semibold().muted();
        card(ui, body);
    });
}
fn card(ui: &mut Ui<'_>, body: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.surface)
        .border(1, t.border)
        .rounded(10)
        .p(1)
        .children(body);
}
fn row(ui: &mut Ui<'_>, label: &str, desc: &str, body: impl FnOnce(&mut Ui<'_>)) {
    settings_row(ui, label, desc, 72, body);
}
fn settings_row(
    ui: &mut Ui<'_>,
    label: &str,
    desc: &str,
    height: i32,
    body: impl FnOnce(&mut Ui<'_>),
) {
    settings_row_with_icon(ui, label, desc, height, None, body);
}

fn settings_row_with_icon(
    ui: &mut Ui<'_>,
    label: &str,
    desc: &str,
    height: i32,
    icon: Option<&cpui::Bitmap>,
    body: impl FnOnce(&mut Ui<'_>),
) {
    ui.row()
        .w_fill()
        .min_h(height)
        .items_center()
        .px(16)
        .py(if height < 60 { 6 } else { 12 })
        .gap(12)
        .children(|ui| {
            if let Some(icon) = icon {
                ui.image(icon).size(30, 30);
            }
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text(label)
                    .font_medium()
                    .text_size(14)
                    .w_fill()
                    .truncate();
                if !desc.is_empty() {
                    ui.text(desc).text_size(12).muted().w_fill().line_clamp(2);
                }
            });
            body(ui);
        });
}
fn launcher_width(ui: &mut Ui<'_>, width: &mut i32) {
    use flowgo_core::HomeLayout;
    row(
        ui,
        tr("搜索框宽度"),
        tr("首页和搜索结果共用此宽度，随系统缩放。"),
        |ui| {
            if ui
                .button("−")
                .outline()
                .aria_label(tr("减小宽度"))
                .disabled(*width <= HomeLayout::MIN_WIDTH)
                .clicked()
            {
                *width = (*width - 20).max(HomeLayout::MIN_WIDTH);
            }
            ui.text(&format!("{width} px")).mono().text_size(13);
            if ui
                .button("+")
                .outline()
                .aria_label(tr("增大宽度"))
                .disabled(*width >= HomeLayout::MAX_WIDTH)
                .clicked()
            {
                *width = (*width + 20).min(HomeLayout::MAX_WIDTH);
            }
            if ui
                .button(tr("恢复默认"))
                .ghost()
                .disabled(*width == HomeLayout::DEFAULT_WIDTH)
                .clicked()
            {
                *width = HomeLayout::DEFAULT_WIDTH;
            }
        },
    );
}
fn toggle(ui: &mut Ui<'_>, label: &str, desc: &str, on: &mut bool) {
    row(ui, label, desc, |ui| {
        crate::toggle::switch(ui, on).aria_label(label);
    });
}
fn options<T: Copy + PartialEq>(
    ui: &mut Ui<'_>,
    value: &mut T,
    items: &[(T, &'static str, &'static str)],
) {
    for (i, &(opt, name, subtitle)) in items.iter().enumerate() {
        if i != 0 {
            divider(ui);
        }
        let label = tr(name);
        let (_, response) = ui
            .row()
            .w_fill()
            .min_h(72)
            .items_center()
            .px(16)
            .py(12)
            .gap(12)
            .children_with_response(|ui| {
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(label)
                        .font_medium()
                        .text_size(14)
                        .w_fill()
                        .truncate();
                    ui.text(tr(subtitle))
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .line_clamp(2);
                });
                ui.radio(value, opt, "").aria_label(label);
            });
        if response.clicked() {
            *value = opt;
        }
    }
}
const PAGE_ICONS: [Icon; 12] = [
    Icon::Gear,
    Icon::Palette,
    Icon::Home,
    Icon::Rocket,
    Icon::ShieldCheck,
    Icon::Package,
    Icon::Folder,
    Icon::Server,
    Icon::List,
    Icon::Modules,
    Icon::Info,
    Icon::Keyboard,
];
const SIDEBAR_ORDER: [usize; 12] = [0, PAGE_HOTKEYS, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
fn find_page(term: &str) -> Option<usize> {
    let term = term.trim().to_lowercase();
    PAGES.iter().position(|(title, sub, keys)| {
        title.contains(&term)
            || sub.contains(&term)
            || keys.contains(&term)
            || language::translated(title).to_lowercase().contains(&term)
            || language::translated(sub).to_lowercase().contains(&term)
    })
}
impl Settings {
    /// A remote commit would replace the draft or navigate away for approval.
    pub fn editing_preferences(&self, prefs: &Preferences) -> bool {
        self.draft != *prefs
            || self.look.is_some()
            || self.favorites.is_some()
            || self.manager.bindings.is_some()
            || self.manager.grouping.is_some()
            || self.manager.profiles.is_some()
            || self.manager.filters.is_some()
            || self.repair.is_some()
            || self.confirm.is_some()
            || self.hotkeys.recording.is_some()
            || self.hotkeys.internal_conflict.is_some()
            || self.page == 5
            || (self.page == 7
                && (self.mcp.auth_open || self.mcp.page == McpPage::Install))
            || !self.alias.is_empty()
    }
    pub fn for_prefs(p: &Preferences) -> Self {
        Self {
            draft: p.clone(),
            ..Default::default()
        }
    }
    pub fn show(&mut self, ui: &mut Ui<'_>, status: Status<'_>) -> Option<SettingEvent> {
        if self.page != 6 {
            self.index.close_suggestions();
        }
        if self.page != 5 {
            self.close_app_usage();
        }
        if self.page == 7 && self.mcp.page == McpPage::Install {
            self.mcp.install_page(ui, &status);
            self.mcp.authorize(ui, &status, &self.draft.files);
            return None;
        }
        if let Some(repair) = &mut self.repair {
            let event = repair.show(ui, &status, &self.draft);
            if event == Some(SettingEvent::CancelRepair) {
                self.repair = None;
                return None;
            }
            return event;
        }
        let mut event = None;
        if let Some(path) = ui
            .file_dialog_result("export")
            .and_then(|items| items.first())
        {
            event = Some(SettingEvent::Export(path.clone()));
        }
        let t = ui.theme();
        let before = self.draft.clone();
        if ui.input().preedit.is_empty()
            && !(self.page == PAGE_HOTKEYS && self.hotkeys.recording.is_some())
            && self.confirm.take().is_none()
        {
            // On the appearance page, let open select popups handle Escape before closing the editor or window.
            let escape = if self.page == 1 {
                ui.key_pressed(Key::Escape) && ui.take_key(Key::Escape)
            } else {
                ui.take_key(Key::Escape)
            };
            if escape {
                if self.page == PAGE_HOTKEYS && self.hotkeys.internal_conflict.take().is_some() {
                    return None;
                }
                if self.reviewing_update() {
                    return Some(SettingEvent::Update(UpdateAction::Cancel));
                }
                if self.reviewing_display() {
                    return Some(SettingEvent::Display(DisplayAction::Cancel));
                }
                if self.page == 1 && self.close_appearance_editor() {
                    return None;
                }
                if self.index.close_suggestions()
                    || self.back_from_logs()
                    || self.back_from_recovery()
                    || self.back_from_overview()
                    || self.cancel_favorite_edit()
                    || self.cancel_clear_clipboard()
                    || self.cancel_revoke()
                    || self.leave_subpage()
                {
                    return None;
                }
                if self.filter.is_empty() {
                    self.cancel_appearance();
                    ui.close_window();
                    return None;
                } else {
                    self.filter.clear();
                }
            }
        }
        ui.row().fill().bg(t.background).children(|ui| {
            ui.column()
                .w(if language::english() { 239 } else { 212 })
                .h_fill()
                .px(12)
                .py(16)
                .gap(10)
                .bg(crate::contrast::panel(t))
                .children(|ui| {
                    if ui
                        .text_input(&mut self.filter)
                        .aria_label(tr("搜索设置"))
                        .w_fill()
                        .placeholder(tr("搜索设置项…"))
                        .icon(Icon::Search)
                        .clearable()
                        .changed()
                    {
                        self.leave_subpage();
                        self.hotkeys.clear_transient();
                        self.page = find_page(&self.filter).unwrap_or(PAGES.len());
                        if self.page == 0 {
                            self.language_collapsed = false;
                        }
                        self.confirm = None;
                    }
                    ui.scroll().fill().children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            for &i in &SIDEBAR_ORDER {
                                let (name, _, _) = PAGES[i];
                                let active = i == self.page;
                                let t = crate::contrast::selected(t, active);
                                let contrast = crate::contrast::active(t);
                                let (clicked, response) = ui
                                    .row()
                                    .w_fill()
                                    .h(38)
                                    .rounded(6)
                                    .items_center()
                                    .when(active && contrast, |c| {
                                        c.bg(t.secondary)
                                            .border(1, crate::contrast::selected_border(t))
                                    })
                                    .when(active && !contrast, |c| {
                                        c.bg(crate::contrast::nav_selected(t))
                                    })
                                    .when(!active, |c| c.hover(|s| s.bg(t.muted)))
                                    .when(!active && contrast, |c| {
                                        c.hover(|s| s.border(1, t.border))
                                    })
                                    .children_with_response(|ui| {
                                        ui.column()
                                            .size(3, 16)
                                            .rounded(2)
                                            .bg(if active && !contrast {
                                                t.accent
                                            } else {
                                                t.accent.alpha(0.)
                                            })
                                            .children(|_| {});
                                        ui.with_theme(
                                            cpui::Theme {
                                                control_height: 38.,
                                                muted: t.muted.alpha(0.),
                                                foreground: t.foreground,
                                                ..t
                                            },
                                            |ui| {
                                                let clicked = ui
                                                    .button(tr(name))
                                                    .ghost()
                                                    .icon(PAGE_ICONS[i % PAGE_ICONS.len()])
                                                    .clicked();
                                                if i == 10 && self.has_available_update() {
                                                    ui.spacer();
                                                    ui.column()
                                                        .size(6, 6)
                                                        .rounded(3)
                                                        .bg(t.accent)
                                                        .mr(8)
                                                        .children(|_| {});
                                                }
                                                clicked
                                            },
                                        )
                                    });
                                if clicked || response.clicked() {
                                    self.leave_subpage();
                                    self.hotkeys.clear_transient();
                                    self.close_overview();
                                    self.close_recovery();
                                    self.page = i;
                                    self.mcp.reset();
                                    self.filter.clear();
                                    self.confirm = None;
                                }
                            }
                        });
                    });
                    let manager_detail = self.page == 5
                        && (self.manager.bindings.is_some()
                            || self.manager.profiles.is_some()
                            || self.manager.filters.is_some()
                            || self.manager.usage.is_some()
                            || self.manager.evidence.is_some()
                            || self.manager.grouping.is_some());
                    if self.page != 3 && !manager_detail {
                        return;
                    }
                    ui.column()
                        .w_fill()
                        .p(10)
                        .gap(4)
                        .bg(t.surface)
                        .rounded(10)
                        .border(1, t.border)
                        .children(|ui| {
                            if let Some(bindings) = &self.manager.bindings {
                                ui.text(tr("别名与参数")).text_size(12).font_semibold();
                                ui.text(bindings.section()).text_size(12).muted();
                                return;
                            }
                            if self.page == 3 {
                                self.sources.summary(ui, &mut self.draft, status.reports);
                                return;
                            }
                            ui.text(if let Some(page) = &self.manager.profiles {
                                page.section()
                            } else if self.manager.filters.is_some() {
                                tr("展示规则")
                            } else if self.manager.usage.is_some() {
                                tr("使用与占用")
                            } else if self.manager.grouping.is_some() {
                                tr("版本分组")
                            } else {
                                tr("来源与版本")
                            })
                            .text_size(12)
                            .font_semibold();
                            ui.text(tr("应用管理 · 二级详情")).text_size(12).muted();
                        });
                });
            ui.column()
                .w(1)
                .h_fill()
                .bg(crate::contrast::hairline(t))
                .children(|_| {});
            if self.page == 1 {
                event = self.appearance_page(ui, status.read_only);
                return;
            }
            self.cancel_appearance();
            if self.manager.bindings.is_some() && matches!(self.page, 3 | 5) {
                ui.column().fill().children(|ui| {
                    event = self.bindings_page(ui, &status);
                });
                return;
            }
            if self.page == 4 && self.log_view.is_some() {
                event = self.logs_page(ui, &status);
                return;
            }
            if self.recovery_open() {
                event = self.recovery_page(ui, &status);
                return;
            }
            if self.overview_visible() {
                event = self.overview_page(ui, &status);
                return;
            }
            if self.page == 2 && self.favorites.is_some() {
                event = self.favorites_page(ui, &status);
                return;
            }
            if self.page == 3 {
                event = self.sources_page(ui, &status);
                return;
            }
            if self.page == 9 && self.clipboard.is_some() {
                event = self.clipboard_page(ui, &status);
                return;
            }
            if self.page == 9 && self.bookmarks.is_some() {
                event = self.bookmarks_page(ui, &status);
                return;
            }
            if self.version_open() {
                event = self.version_page(ui, &status);
                return;
            }
            if self.page == 7 {
                event = self.mcp.show(ui, &status);
                self.mcp.authorize(ui, &status, &self.draft.files);
                return;
            }
            if self.page == 6 {
                event = self.index.show(
                    ui,
                    &status,
                    &mut self.draft,
                    self.error.as_deref().or(status.index_error),
                );
                return;
            }
            if self.page == 5 {
                ui.column().fill().children(|ui| {
                    if let Some(problem) = &self.error {
                        ui.text(problem).w_fill().text_color(t.danger).line_clamp(2);
                    }
                    event = self.manager.show(ui, &status, &mut self.draft, self.saved);
                    if event == Some(SettingEvent::SaveLaunch) && self.stage_launch_conflicts() {
                        event = None;
                    }
                    if matches!(
                        event,
                        Some(
                            SettingEvent::CancelLaunch
                                | SettingEvent::CancelDisplayRules
                                | SettingEvent::CancelVersions
                        )
                    ) {
                        self.leave_subpage();
                        event = None;
                    }
                    if let Some(id) = self.manager.repair.take() {
                        self.start_repair(&id);
                    }
                });
                return;
            }
            ui.column().fill().children(|ui| {
                let (name, description, _) = PAGES.get(self.page).copied().unwrap_or((
                    "搜索设置",
                    "没有找到匹配的设置项",
                    "",
                ));
                let expanded = self.page == 0 && !self.language_collapsed;
                let (padding, gap) = (20, 16);
                ui.row()
                    .w_fill()
                    .h(84)
                    .px(28)
                    .items_center()
                    .gap(10)
                    .children(|ui| {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(tr(name)).text_size(20).font_semibold();
                            ui.text(tr(description))
                                .text_size(13)
                                .muted()
                                .w_fill()
                                .line_clamp(2);
                        });
                        if self.page == 0 {
                            let label = if expanded {
                                tr("收起语言选项")
                            } else {
                                tr("界面语言 / Language")
                            };
                            if ui.button(label).ghost().clicked() {
                                self.language_collapsed = expanded;
                            }
                        }
                        if self.saved {
                            ui.text(tr("已保存"))
                                .text_color(crate::accent_text(t))
                                .text_size(12);
                        }
                        if ui
                            .button(if self.error.is_some() {
                                tr("重试保存")
                            } else {
                                tr("保存更改")
                            })
                            .disabled(status.read_only)
                            .primary()
                            .clicked()
                        {
                            event = Some(SettingEvent::Save);
                        }
                    });
                divider(ui);
                ui.key((self.page, expanded), |ui| {
                    ui.scroll().fill().children(|ui| {
                        ui.column()
                            .w_fill()
                            .px(28)
                            .pt(padding)
                            .pb(20)
                            .gap(gap)
                            .children(|ui| {
                                if let Some(err) = &self.error {
                                    ui.text(err).text_color(t.danger).w_fill();
                                }
                                if let Some(note) = &self.feedback {
                                    ui.text(note).text_color(crate::accent_text(t)).w_fill();
                                }
                                if status.read_only {
                                    ui.text(tr("只读安全模式已开启，配置与历史暂停写入。"))
                                        .text_color(t.danger);
                                }
                                if let Some(confirm) = self.confirm {
                                    let msg = match confirm {
                                        Confirm::Reset => {
                                            tr("恢复默认设置？保留收藏、别名和历史。")
                                        }
                                        Confirm::History => {
                                            tr("清空本地使用历史？收藏不会被删除。")
                                        }
                                        Confirm::Logs => tr("仅清空 flowGo 诊断日志？"),
                                    };
                                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                                        ui.text(msg).w_fill().text_color(t.danger);
                                        if ui.button(tr("取消")).outline().clicked() {
                                            self.confirm = None;
                                        }
                                        if ui.button(tr("确认")).danger().clicked() {
                                            match confirm {
                                                Confirm::Reset => {
                                                    self.draft = Preferences {
                                                        onboarded: true,
                                                        favorites: self.draft.favorites.clone(),
                                                        collection: self.draft.collection.clone(),
                                                        aliases: self.draft.aliases.clone(),
                                                        alias_defaults: self
                                                            .draft
                                                            .alias_defaults
                                                            .clone(),
                                                        arguments: self.draft.arguments.clone(),
                                                        environment_groups: self
                                                            .draft
                                                            .environment_groups
                                                            .clone(),
                                                        launch_profiles: self
                                                            .draft
                                                            .launch_profiles
                                                            .clone(),
                                                        hidden_apps: self.draft.hidden_apps.clone(),
                                                        approved_apps: self
                                                            .draft
                                                            .approved_apps
                                                            .clone(),
                                                        display_rules: self
                                                            .draft
                                                            .display_rules
                                                            .clone(),
                                                        history: self.draft.history.clone(),
                                                        ..Default::default()
                                                    };
                                                }
                                                Confirm::History => self.draft.history.clear(),
                                                Confirm::Logs => {
                                                    event = Some(SettingEvent::ClearLogs)
                                                }
                                            }
                                            self.confirm = None;
                                        }
                                    });
                                }
                                match self.page {
                                    0 => self.general(ui, &status, expanded, &mut event),
                                    PAGE_HOTKEYS => self.hotkeys_page(ui, &status, &mut event),
                                    2 => {
                                        group(ui, tr("默认打开时的首页形态"), |ui| {
                                            options(ui, &mut self.draft.home, &HOMES)
                                        });
                                        group(ui, tr("窗口尺寸"), |ui| {
                                            launcher_width(ui, &mut self.draft.layout.width);
                                        });
                                        group(ui, tr("固定收藏与分类"), |ui| {
                                            row(
                                                ui,
                                                tr("收藏管理"),
                                                tr("自定义收藏显示名、分类、排序和失效目标。"),
                                                |ui| {
                                                    if ui.button(tr("管理收藏")).outline().clicked()
                                                    {
                                                        self.open_favorites(None);
                                                    }
                                                },
                                            );
                                        });
                                    }
                                    8 => results::show(ui, &mut self.draft),
                                    9 => {
                                        if let Some(e) =
                                            self.plugins.show(ui, &mut self.draft, &status)
                                        {
                                            event = Some(e);
                                        }
                                        modules::show(ui, &mut self.draft);
                                        match modules::sources(ui, &self.draft, &status) {
                                            Some(modules::Page::Bookmarks) => self.open_bookmarks(),
                                            Some(modules::Page::Clipboard) => {
                                                self.open_clipboard(false)
                                            }
                                            None => {}
                                        }
                                    }
                                    4 => {
                                        group(ui, tr("本机排障"), |ui| {
                                            row(
                                                ui,
                                                tr("开发者诊断"),
                                                tr("进程、响应耗时、来源及缓存维护"),
                                                |ui| {
                                                    if ui.button(tr("本机诊断")).outline().clicked()
                                                    {
                                                        self.open_overview();
                                                    }
                                                },
                                            );
                                            divider(ui);
                                            row(
                                                ui,
                                                tr("日志筛选与脱敏报告"),
                                                tr("预览后保存到本机，不自动上传"),
                                                |ui| {
                                                    if ui
                                                        .button(tr("打开本机日志"))
                                                        .primary()
                                                        .clicked()
                                                    {
                                                        event = Some(self.open_logs());
                                                    }
                                                },
                                            );
                                        });
                                        self.recovery(ui, &status, &mut event);
                                        group(ui, tr("历史与隐私"), |ui| {
                                            toggle(
                                                ui,
                                                tr("不记录使用历史"),
                                                tr("仅显示固定收藏，不新增最近打开记录"),
                                                &mut self.draft.private,
                                            );
                                            divider(ui);
                                            row(
                                                ui,
                                                tr("清空本地历史"),
                                                tr("仅移除最近启动记录"),
                                                |ui| {
                                                    if ui.button(tr("清空历史")).outline().clicked()
                                                    {
                                                        self.confirm = Some(Confirm::History);
                                                    }
                                                },
                                            );
                                        });
                                        group(ui, tr("诊断日志"), |ui| {
                                            toggle(
                                                ui,
                                                tr("仅错误日志"),
                                                tr("关闭后不再记录，隐私模式下暂停写入"),
                                                &mut self.draft.errors,
                                            );
                                            divider(ui);
                                            let remaining = status.detail.as_secs();
                                            let label = if remaining > 0 {
                                                language::log_time(remaining / 60, remaining % 60)
                                            } else {
                                                tr("临时记录详细信息，15 分钟后自动恢复").to_owned()
                                            };
                                            if remaining > 0 {
                                                ui.request_repaint_after(Duration::from_secs(1));
                                            }
                                            row(ui, tr("临时日志级别"), &label, |ui| {
                                                for (level, name) in [
                                                    (Level::Warn, "WARN"),
                                                    (Level::Info, "INFO"),
                                                    (Level::Debug, "DEBUG"),
                                                ] {
                                                    let active = status.level == Some(level);
                                                    if ui
                                                        .button(name)
                                                        .small()
                                                        .when(active, |b| b.primary())
                                                        .when(!active, |b| b.outline())
                                                        .disabled(
                                                            self.draft.private || status.read_only,
                                                        )
                                                        .clicked()
                                                    {
                                                        event = Some(SettingEvent::Detail(
                                                            (!active).then_some(level),
                                                        ));
                                                    }
                                                }
                                            });
                                            divider(ui);
                                            let msg = language::log_status(
                                                if status.log_failed {
                                                    tr("写入失败")
                                                } else {
                                                    tr("仅保存在本机")
                                                },
                                                status.dropped,
                                            );
                                            row(ui, tr("本地日志目录"), &msg, |ui| {
                                                if ui.button(tr("打开日志目录")).outline().clicked()
                                                {
                                                    event = Some(SettingEvent::OpenLogs);
                                                }
                                                if ui.button(tr("清空日志")).outline().clicked()
                                                {
                                                    self.confirm = Some(Confirm::Logs);
                                                }
                                            });
                                        });
                                    }
                                    _ => {
                                        ui.text(tr("请尝试搜索“热键”、“外观”或“日志”。")).muted();
                                    }
                                }
                            });
                    })
                });
            });
        });
        if self.draft != before {
            if status.read_only {
                self.draft = before;
                return None;
            }
            self.saved = false;
            self.feedback = None;
            event = Some(SettingEvent::Save);
        }
        event
    }

    fn general(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
        expanded: bool,
        event: &mut Option<SettingEvent>,
    ) {
        let height = if expanded { 62 } else { 72 };
        let mut restart_elevated = false;
        let mut startup = |ui: &mut Ui<'_>| {
            version::startup(
                ui,
                self.portable,
                &mut self.draft.autostart,
                tr("登录后静默驻留后台，随时按下快捷键即可唤醒"),
                height,
            );
            divider(ui);
            let admin_label = tr("管理员权限（极速 NTFS 索引）");
            let admin_desc = if status.elevated {
                tr(
                    "当前已以管理员身份运行，已启用 MFT 极速建库与直读 USN 增量；注意：极速执行、标签页扩展安装与正文沙盒检索在管理员模式下不可用。",
                )
            } else {
                tr(
                    "启用后可直接读取 NTFS MFT 与完整 USN 日志，大幅降低扫描耗时与 CPU；开启后需以管理员身份重启生效。",
                )
            };
            settings_row(ui, admin_label, admin_desc, height, |ui| {
                ui.row().gap(10).items_center().children(|ui| {
                    if status.elevated {
                        ui.text(tr("已获取权限")).muted().text_size(12);
                    } else if !status.read_only
                        && ui.button(tr("以管理员身份重启")).outline().clicked()
                    {
                        restart_elevated = true;
                    }
                    crate::toggle::switch(ui, &mut self.draft.run_as_admin).aria_label(admin_label);
                });
            });
            divider(ui);
            let label = tr("失去焦点时自动隐藏");
            settings_row(
                ui,
                label,
                tr("点击桌面其他窗口时自动收起启动器"),
                height,
                |ui| {
                    crate::toggle::switch(ui, &mut self.draft.hide_on_blur).aria_label(label);
                },
            );
            divider(ui);
            let tray_label = tr("隐藏任务栏图标");
            settings_row(
                ui,
                tray_label,
                tr("任务栏图标被隐藏时，右键点击搜索窗口即可打开设置菜单。"),
                height,
                |ui| {
                    crate::toggle::switch(ui, &mut self.draft.hide_tray_icon)
                        .aria_label(tray_label);
                },
            );
            divider(ui);
            let monitor_options = [
                (
                    flowgo_core::WindowMonitor::RememberLast,
                    tr("记住上次的位置"),
                ),
                (
                    flowgo_core::WindowMonitor::Cursor,
                    tr("鼠标光标所在显示器"),
                ),
                (
                    flowgo_core::WindowMonitor::Focused,
                    tr("聚焦窗口所在显示器"),
                ),
                (flowgo_core::WindowMonitor::Primary, tr("主显示器")),
                (flowgo_core::WindowMonitor::Custom, tr("自定义显示器")),
            ];
            let pos_label = tr("搜索窗口位置");
            settings_row(ui, pos_label, "", height, |ui| {
                ui.select(&mut self.draft.window_position.monitor, &monitor_options)
                    .w(210)
                    .disabled(status.read_only)
                    .aria_label(pos_label);
            });
            if self.draft.window_position.monitor == flowgo_core::WindowMonitor::Custom {
                divider(ui);
                let mut custom_options: Vec<(String, String)> = status.monitors.to_vec();
                let saved_device = self.draft.window_position.custom_monitor.clone();
                if !saved_device.is_empty()
                    && !custom_options.iter().any(|(id, _)| id == &saved_device)
                {
                    custom_options.push((
                        saved_device,
                        tr("已断开的显示器（将回退主显示器）").to_owned(),
                    ));
                }
                if self.draft.window_position.custom_monitor.is_empty()
                    && let Some((first, _)) = custom_options.first()
                {
                    self.draft.window_position.custom_monitor = first.clone();
                }
                let pick_label = tr("选择自定义显示器");
                settings_row(
                    ui,
                    pick_label,
                    tr("当前显示器已断开时将自动回退至主显示器"),
                    height,
                    |ui| {
                        ui.select(
                            &mut self.draft.window_position.custom_monitor,
                            &custom_options,
                        )
                        .w(240)
                        .disabled(status.read_only || custom_options.is_empty())
                        .aria_label(pick_label);
                    },
                );
            }
            divider(ui);
            let anchor_options = [
                (flowgo_core::WindowAnchor::Center, tr("中央")),
                (flowgo_core::WindowAnchor::TopCenter, tr("顶部居中")),
                (flowgo_core::WindowAnchor::TopLeft, tr("左上")),
                (flowgo_core::WindowAnchor::TopRight, tr("右上")),
                (flowgo_core::WindowAnchor::Custom, tr("自定义位置")),
            ];
            let anchor_label = tr("搜索窗口在显示器上的位置");
            let anchor_desc =
                if self.draft.window_position.monitor == flowgo_core::WindowMonitor::RememberLast {
                    tr("尚无上次位置记录或原显示器断开时的默认位置")
                } else {
                    ""
                };
            settings_row(ui, anchor_label, anchor_desc, height, |ui| {
                ui.select(&mut self.draft.window_position.anchor, &anchor_options)
                    .w(180)
                    .disabled(status.read_only)
                    .aria_label(anchor_label);
            });
            if self.draft.window_position.anchor == flowgo_core::WindowAnchor::Custom {
                divider(ui);
                let offset_label = tr("自定义坐标偏移");
                settings_row(
                    ui,
                    offset_label,
                    tr("相对目标显示器工作区左上角的逻辑像素偏移"),
                    height,
                    |ui| {
                        ui.row().gap(8).items_center().children(|ui| {
                            ui.text("X").text_size(12).muted();
                            ui.number_input(&mut self.draft.window_position.custom_x, 0..=10000)
                                .step(10)
                                .small()
                                .w(60)
                                .disabled(status.read_only)
                                .aria_label("X");
                            ui.text("px").text_size(12).muted();
                            ui.text("Y").text_size(12).muted();
                            ui.number_input(&mut self.draft.window_position.custom_y, 0..=10000)
                                .step(10)
                                .small()
                                .w(60)
                                .disabled(status.read_only)
                                .aria_label("Y");
                            ui.text("px").text_size(12).muted();
                        });
                    },
                );
            }
            divider(ui);
            let fs_label = tr("全屏模式下忽略热键");
            settings_row(
                ui,
                fs_label,
                tr("当全屏应用程序激活时禁用快捷键（建议游戏时打开）。"),
                height,
                |ui| {
                    ui.row().gap(10).items_center().children(|ui| {
                        ui.text(if self.draft.hotkeys.ignore_in_fullscreen {
                            tr("启用")
                        } else {
                            tr("禁用")
                        })
                        .text_size(13)
                        .muted();
                        crate::toggle::switch(ui, &mut self.draft.hotkeys.ignore_in_fullscreen)
                            .aria_label(fs_label)
                            .disabled(status.read_only);
                    });
                },
            );
        };
        let mut guide = |ui: &mut Ui<'_>| {
            settings_row(
                ui,
                tr("重新进入首次引导"),
                tr("重新配置热键与发现范围"),
                height,
                |ui| {
                    if ui.button(tr("打开引导")).outline().clicked() {
                        *event = Some(SettingEvent::Guide);
                    }
                },
            );
            divider(ui);
            settings_row(
                ui,
                tr("恢复默认设置"),
                tr("重置热键、布局、应用来源与隐私选项"),
                height,
                |ui| {
                    if ui.button(tr("恢复默认")).outline().clicked() {
                        self.confirm = Some(Confirm::Reset);
                    }
                },
            );
            if expanded {
                divider(ui);
                settings_row(
                    ui,
                    tr("彻底退出"),
                    tr("退出后将停止后台运行并释放快捷键。"),
                    height,
                    |ui| {
                        if quit_button(ui) {
                            *event = Some(SettingEvent::Quit);
                        }
                    },
                );
            }
        };
        if expanded {
            language_picker(ui, &mut self.draft.language, status.read_only);
            card(ui, |ui| {
                startup(ui);
                divider(ui);
                guide(ui);
            });
        } else {
            group(ui, tr("启动与唤醒"), startup);
            group(ui, tr("引导与重置"), guide);
            if quit_button(ui) {
                *event = Some(SettingEvent::Quit);
            }
        }
        if restart_elevated {
            *event = Some(SettingEvent::RestartElevated);
        }
    }

    fn aliases(&mut self, ui: &mut Ui<'_>, status: &Status<'_>) {
        group(ui, tr("别名与启动参数"), |ui| {
            let mut remove = None;
            let mut manage = None;
            for (alias, ids) in &self.draft.aliases {
                let names: Vec<_> = ids
                    .iter()
                    .map(|id| {
                        status
                            .programs
                            .iter()
                            .find(|x| &x.0 == id)
                            .map_or(tr("目标不可用"), |x| x.1.as_str())
                    })
                    .collect();
                row(
                    ui,
                    &format!("{alias}  →  {}", names.join(tr("、"))),
                    if let Some(grant) = self.draft.quick_aliases.get(alias) {
                        match grant.trigger {
                            flowgo_core::quick::Trigger::Immediate => tr("立即执行"),
                            flowgo_core::quick::Trigger::Delay(_) => tr("延迟执行"),
                        }
                    } else if self.draft.parameter_aliases.contains_key(alias) {
                        tr("空格传参 · 手动回车")
                    } else if ids.len() == 1 {
                        tr("手动回车")
                    } else if self.draft.alias_default(alias).is_some() {
                        tr("首项优先")
                    } else {
                        tr("手动选择")
                    },
                    |ui| {
                        if ui.button(tr("管理绑定")).outline().clicked() {
                            manage = Some((alias.clone(), None));
                        }
                        if ui.button(tr("移除")).outline().clicked() {
                            remove = Some(alias.clone());
                        }
                    },
                );
            }
            if let Some(name) = remove {
                self.draft.aliases.remove(&name);
                self.draft.prune_alias_defaults();
            }
            ui.row()
                .w_fill()
                .p(16)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text_input(&mut self.alias)
                        .aria_label(tr("输入别名"))
                        .w_fill()
                        .placeholder(tr("输入别名"))
                        .max_length(32);
                    ui.select(&mut self.target, status.programs)
                        .w(200)
                        .aria_label(tr("目标应用"));
                    let alias = self.alias.trim().to_lowercase();
                    let invalid = !manager::valid_alias(&alias) || self.target.is_empty();
                    let exists = self.draft.aliases.contains_key(&alias);
                    if ui
                        .button(if exists {
                            tr("管理冲突")
                        } else {
                            tr("添加")
                        })
                        .disabled(invalid)
                        .primary()
                        .clicked()
                    {
                        if exists {
                            manage = Some((alias, Some(self.target.clone())));
                        } else if status.programs.iter().any(|(id, _)| id == &self.target) {
                            self.draft.aliases.insert(alias, vec![self.target.clone()]);
                            self.alias.clear();
                        }
                    }
                });
            if let Some((name, added)) = manage {
                self.open_alias_bindings(&name, added.as_deref());
            }
            let mut cleared = None;
            for (id, args) in &self.draft.arguments {
                let name = status
                    .programs
                    .iter()
                    .find(|x| &x.0 == id)
                    .map_or(tr("目标不可用"), |x| x.1.as_str());
                row(ui, name, &language::saved_args(args.len()), |ui| {
                    if ui.button(tr("移除参数")).outline().clicked() {
                        cleared = Some(id.clone());
                    }
                });
            }
            if let Some(id) = cleared {
                self.draft.arguments.remove(&id);
            }
            ui.row().px(16).pb(12).children(|ui| {
                ui.text(tr("在搜索结果中按 Ctrl+K，选择「启动参数」可编辑配置。"))
                    .text_size(12)
                    .muted();
            });
        });
    }
}
#[test]
fn search_keys() {
    assert_eq!(find_page("language"), Some(0));
    assert_eq!(find_page("界面语言"), Some(0));
    assert_eq!(find_page("Appearance"), Some(1));
    for query in ["Folder rules", "Single program", "Source status", "PATH"] {
        assert_eq!(find_page(query), Some(3));
    }
    assert_eq!(find_page("installer"), Some(10));
    assert_eq!(find_page("kjqd"), Some(0));
    assert_eq!(find_page("hotkey"), Some(PAGE_HOTKEYS));
    assert_eq!(find_page("快捷键"), Some(PAGE_HOTKEYS));
    assert_eq!(find_page("覆盖"), Some(PAGE_HOTKEYS));
    assert_eq!(find_page("黑色"), Some(1));
    assert_eq!(find_page("missing"), None);
    assert_eq!(find_page("便携模式"), Some(10));
}

fn quit_button(ui: &mut Ui<'_>) -> bool {
    let t = ui.theme();
    let danger = if crate::contrast::active(t) {
        t
    } else {
        cpui::Theme {
            foreground: t.danger,
            border: crate::contrast::danger_surface(t).1,
            ..t
        }
    };
    ui.with_theme(danger, |ui| {
        ui.button(tr("彻底退出 flowGo"))
            .outline()
            .icon(Icon::Power)
            .clicked()
    })
}

fn language_picker(ui: &mut Ui<'_>, choice: &mut flowgo_core::Language, read_only: bool) {
    use flowgo_core::Language;
    let t = ui.theme();
    group(ui, tr("界面语言 / Language"), |ui| {
        ui.column().w_fill().px(12).py(8).gap(6).children(|ui| {
            ui.row().w_fill().gap(6).children(|ui| {
                for (value, name) in [
                    (Language::System, tr("跟随系统")),
                    (Language::SimplifiedChinese, "简体中文"),
                    (Language::English, "English"),
                ] {
                    let on = *choice == value;
                    let (_, response) = ui
                        .row()
                        .w_fill()
                        .h(36)
                        .items_center()
                        .px(8)
                        .rounded(8)
                        .bg(if on { t.secondary } else { t.background })
                        .border(
                            1,
                            if on {
                                crate::contrast::selected_border(t)
                            } else {
                                t.border
                            },
                        )
                        .focus_within(|s| s.border(2, t.ring))
                        .children_with_response(|ui| {
                            ui.radio(choice, value, name).disabled(read_only);
                        });
                    if response.clicked() && !read_only {
                        *choice = value;
                    }
                }
            });
            if !read_only {
                ui.text(tr("立即保存并刷新所有窗口与托盘菜单。"))
                    .text_size(12)
                    .muted()
                    .w_fill();
            }
        });
    });
}

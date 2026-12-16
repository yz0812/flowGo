use super::*;

pub(super) fn filter_bar(ui: &mut Ui<'_>, active: &mut usize) {
    let t = ui.theme();
    if ui.window_size().0 < crate::WIDTH as f32 {
        ui.select(
            active,
            &[
                (0, tr("全部")),
                (1, tr("应用")),
                (2, tr("文件夹")),
                (3, tr("文件")),
                (4, tr("窗口")),
                (5, tr("设置")),
            ],
        )
        .w(96)
        .aria_label(tr("筛选结果"));
    } else {
        ui.row().gap(3).items_center().children(|ui| {
            for (i, (title, _)) in FILTERS.iter().enumerate() {
                let picked = *active == i;
                let t = crate::contrast::selected(t, picked);
                let (_, r) =
                    ui.row()
                        .h(26)
                        .px(9)
                        .items_center()
                        .rounded(13)
                        .when(picked, |c| c.bg(t.secondary).border(1, t.border))
                        .when(!picked, |c| c.hover(|s| s.bg(t.muted)))
                        .children_with_response(|ui| {
                            ui.text(tr(title)).font_semibold().text_size(12).text_color(
                                if picked {
                                    crate::accent_text(t)
                                } else {
                                    t.muted_foreground
                                },
                            );
                        });
                if r.clicked() {
                    *active = i;
                }
            }
        });
    }
}

pub(super) fn tool_button(ui: &mut Ui<'_>, icon: Icon, title: &str, active: bool) -> bool {
    let t = cpui::Theme {
        control_height: 28.,
        ..ui.theme()
    };
    ui.column()
        .size(t.control_height, t.control_height)
        .rounded(8)
        .when(active, |c| c.bg(t.secondary))
        .center()
        .children(|ui| {
            ui.with_theme(t, |ui| {
                ui.button(title)
                    .icon(icon)
                    .icon_only()
                    .ghost()
                    .tooltip(title)
                    .aria_label(title)
                    .clicked()
            })
        })
}

pub(super) fn heading(ui: &mut Ui<'_>, label: &str) {
    let t = ui.theme();
    ui.row().px(2).h(18).gap(7).items_center().children(|ui| {
        ui.row().w(3).h(12).rounded(2).bg(t.accent).children(|_| {});
        ui.text(label).text_size(13).line_height(18).font_semibold();
    });
}

/// Home layering: chrome < tinted section panel < raised cards.
/// Light themes tint the panel; dark themes step up graphite tones instead.
pub(super) fn panel_bg(t: cpui::Theme) -> Color {
    if t.is_dark() {
        t.surface
    } else {
        t.muted.alpha(0.62)
    }
}

fn card_bg(t: cpui::Theme) -> Color {
    if t.is_dark() { t.muted } else { t.surface }
}

fn card_hover(t: cpui::Theme) -> Color {
    if t.is_dark() { t.secondary } else { t.muted }
}

/// Whether home sections are drawn as layered panels (off in high contrast).
pub(super) fn layered(t: cpui::Theme) -> bool {
    !crate::contrast::active(t)
}

const TILE_ICON_SIZE: i32 = 28;

impl Launcher {
    pub fn prefetch_home_icons(&self, p: &Preferences, theme: cpui::Theme, scale: f32) {
        let skin = Skin::new(p, &self.icons, &self.results.window_icons);
        let count = self.results.tiles.min(p.layout.columns.clamp(4, 7));
        for item in self.results.items.iter().take(count) {
            if !p.layout.icons.is_empty() && skin.icon(item.glyph, theme).is_none() {
                continue;
            }
            let dest = self
                .results
                .window_icons
                .get(&item.id)
                .unwrap_or(&item.destination);
            crate::native_icons::prefetch_at(theme, scale, dest, TILE_ICON_SIZE);
        }
    }
}

fn badge(ui: &mut Ui<'_>, item: &Target, small: bool, skin: Skin<'_>) {
    let t = ui.theme();
    let glyph = item.glyph;
    let side = if small { 24 } else { TILE_ICON_SIZE };
    if let Some(windows) = skin.native {
        let dest = windows.get(&item.id).unwrap_or(&item.destination);
        if small && crate::native_icons::destination(ui, dest, side) {
            return;
        }
        if !small && let Some(image) = crate::native_icons::tile_image(ui, dest, side) {
            ui.image(&image).size(side, side);
            return;
        }
    }
    if let Some(image) = skin.icon(glyph, t) {
        ui.image(image).size(side, side);
        return;
    }
    let (icon, bg, fg) = match glyph {
        Glyph::Folder | Glyph::Download => (
            if glyph == Glyph::Folder {
                Icon::Folder
            } else {
                Icon::Download
            },
            0xfa9d3b,
            0xffffff,
        ),
        Glyph::Terminal => (Icon::Terminal, 0x2e2e2e, 0xf5f5f5),
        Glyph::Pen => (Icon::Edit, 0x06ad56, 0xffffff),
        Glyph::Calculator => (Icon::Table, crate::GREEN, 0xffffff),
        Glyph::Palette | Glyph::Scissors => (
            if glyph == Glyph::Palette {
                Icon::Palette
            } else {
                Icon::Scissors
            },
            0xb64c62,
            0xffffff,
        ),
        Glyph::Settings => (Icon::Gear, 0xf2f4f7, 0x1d2129),
        Glyph::File => (Icon::FileText, 0xf0faf4, 0x047236),
        Glyph::Application => (Icon::Modules, 0x06ad56, 0xffffff),
        Glyph::Search | Glyph::Globe => (Icon::Globe, 0xf0faf4, 0x047236),
    };
    let (icon, bg, fg) = if item.destination == Destination::Bookmark {
        (Icon::Bookmark, t.secondary, t.accent)
    } else if item.id.starts_with("temporary:tab:") {
        (Icon::Globe, t.secondary, t.accent)
    } else if item.destination == Destination::Window {
        (Icon::WindowRestore, t.secondary, t.accent)
    } else if item.profile_owner.is_some() {
        (Icon::Terminal, t.secondary, t.accent)
    } else if glyph == Glyph::Settings && t.is_dark() {
        (icon, t.muted, t.foreground)
    } else {
        (icon, Color::hex(bg), Color::hex(fg))
    };
    let (bg, fg) = if crate::contrast::active(t) {
        (t.surface, t.foreground)
    } else {
        (bg, fg)
    };
    ui.column()
        .size(side, side)
        .when(crate::contrast::active(t), |c| c.border(1, t.border))
        .center()
        .rounded(if small { 6 } else { 8 })
        .bg(bg)
        .children(|ui| {
            ui.icon(icon)
                .size(if small { 14 } else { 16 })
                .text_color(fg);
        });
}

pub(super) fn tile(
    ui: &mut Ui<'_>,
    item: &Target,
    active: bool,
    icon: Option<char>,
    skin: Skin<'_>,
) -> Response {
    let t = crate::contrast::selected(ui.theme(), active);
    ui.column()
        .w_fill()
        .h(76)
        .rounded(skin.style.radius)
        .gap(6)
        .center()
        .when(active, |c| c.bg(t.secondary).border(2, t.accent))
        .when(!active && layered(t), |c| {
            c.bg(card_bg(t).alpha(0.92))
                .border(1, t.border)
                .hover(|s| s.bg(card_hover(t)))
        })
        .when(!active && !layered(t), |c| {
            c.hover(|s| s.bg(t.muted).border(1, t.border))
        })
        .children_with_response(|ui| {
            ui.with_theme(t, |ui| {
                if let Some(symbol) = icon
                    && !crate::contrast::active(t)
                    && skin.icon(item.glyph, t).is_none()
                {
                    ui.text(symbol.to_string()).text_size(22);
                } else {
                    badge(ui, item, false, skin);
                }
                ui.text(&item.title)
                    .text_size(skin.style.title_size - 3)
                    .line_height(18)
                    .font_weight(cpui::FontWeight(skin.style.weight))
                    .truncate();
            })
        })
        .1
}

pub(super) fn bookmark_row(
    ui: &mut Ui<'_>,
    item: &Target,
    active: bool,
    blocked: bool,
    index: usize,
    skin: Skin<'_>,
) -> (Response, Option<Intent>) {
    let t = crate::contrast::selected(ui.theme(), active);
    let mut action = None;
    let (_, response) = ui
        .row()
        .w_fill()
        .h(48)
        .px(12)
        .gap(10)
        .items_center()
        .rounded(skin.style.radius.min(10))
        .when(active, |c| c.bg(t.secondary).border(1, t.accent))
        .when(!active, |c| {
            c.bg(t.surface).border(1, t.border).hover(|s| s.bg(t.muted))
        })
        .children_with_response(|ui| {
            ui.with_theme(t, |ui| {
                badge(ui, item, true, skin);
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(&item.title)
                        .text_size(skin.style.title_size - 1)
                        .font_weight(cpui::FontWeight(skin.style.weight))
                        .w_fill()
                        .truncate()
                        .tooltip(&item.title);
                    ui.text(&item.keywords)
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(&item.keywords);
                });
                if active {
                    if ui
                        .button(if ui.window_size().0 < 620. {
                            tr("打开")
                        } else {
                            tr("默认浏览器打开")
                        })
                        .primary()
                        .small()
                        .disabled(blocked)
                        .clicked()
                    {
                        action = Some(Intent::Act(Action::Open, index));
                    }
                    if ui
                        .button(tr("复制地址"))
                        .outline()
                        .small()
                        .disabled(blocked)
                        .clicked()
                    {
                        action = Some(Intent::Act(Action::Copy, index));
                    }
                } else {
                    ui.text(tr("书签")).text_size(12).muted();
                }
            })
        });
    (response, action)
}

#[derive(Default)]
pub(super) struct RowState<'a> {
    pub active: bool,
    pub search: bool,
    pub best: bool,
    pub choosing: bool,
    pub quick: Option<&'a str>,
}

fn is_system_shortcut(item: &Target) -> bool {
    use flowgo_core::applications::SourceKind as K;
    matches!(item.destination, Destination::Link(_))
        && matches!(item.app_source, Some(K::Shortcuts | K::Pinned))
}

fn app_source_label(item: &Target) -> Option<&'static str> {
    use flowgo_core::applications::SourceKind as K;
    if item.profile_owner.is_some() {
        return None;
    }
    match (&item.destination, item.app_source) {
        _ if is_system_shortcut(item) => Some("系统快捷方式"),
        (Destination::Link(_), _) => Some("快捷方式"),
        (Destination::Program(_), _) if item.path_command && item.glyph == Glyph::Terminal => {
            Some("命令")
        }
        (
            Destination::Program(_),
            Some(K::ProgramFiles | K::UserPrograms | K::Folder | K::Indexed),
        ) => Some("应用文件夹"),
        (Destination::Program(_), Some(K::Legacy)) => None,
        (Destination::Program(_), Some(kind)) => Some(kind.label()),
        _ => None,
    }
}

#[test]
fn search_labels_follow_the_selected_entry() {
    use flowgo_core::applications::SourceKind as K;
    let mut item = Target::new(
        "mica",
        "Mica",
        Glyph::Application,
        Destination::Link("Mica.lnk".into()),
        "",
    );
    for source in [K::Shortcuts, K::Pinned] {
        item.app_source = Some(source);
        assert!(is_system_shortcut(&item));
        assert_eq!(app_source_label(&item), Some("系统快捷方式"));
    }
    item.app_source = Some(K::Folder);
    assert!(!is_system_shortcut(&item));
    assert_eq!(app_source_label(&item), Some("快捷方式"));
    item.destination = Destination::Program("Mica.exe".into());
    assert_eq!(app_source_label(&item), Some("应用文件夹"));
    item.app_source = Some(K::Registered);
    assert_eq!(app_source_label(&item), Some("安装记录"));
}

pub(super) fn result_row(
    ui: &mut Ui<'_>,
    item: &Target,
    row: RowState<'_>,
    skin: Skin<'_>,
) -> Response {
    let RowState {
        active,
        search,
        best,
        choosing,
        quick,
    } = row;
    let t = crate::contrast::selected(ui.theme(), active);
    ui.row()
        .w_fill()
        .h(48)
        .rounded(skin.style.radius)
        .px(13)
        .gap(12)
        .items_center()
        .when(active, |c| c.bg(t.secondary).border(1, t.accent))
        // Home rows sit on a tinted panel, so they are raised as cards.
        .when(!active && !search && layered(t), |c| {
            c.bg(card_bg(t))
                .border(1, t.border)
                .hover(|s| s.bg(card_hover(t)))
        })
        .when(!active && (search || !layered(t)), |c| {
            c.hover(|s| s.bg(t.muted))
        })
        .when(!active && crate::contrast::active(t), |c| {
            c.hover(|s| s.border(1, t.border))
        })
        .children_with_response(|ui| {
            ui.with_theme(t, |ui| {
                badge(ui, item, true, skin);
                if item.id == "temporary:web"
                    && let Destination::Website(url) = &item.destination
                    && url.starts_with("https://github.com/search?")
                {
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(tr("搜索 GitHub"))
                            .text_size(skin.style.title_size - 1)
                            .font_weight(cpui::FontWeight(skin.style.weight));
                        ui.text(url)
                            .mono()
                            .text_size(12)
                            .w_fill()
                            .truncate()
                            .tooltip(url);
                    });
                    ui.text(tr("网页搜索"))
                        .text_size(12)
                        .text_color(crate::accent_text(t));
                    if active {
                        keycap(ui, "Enter");
                    }
                    return;
                }
                if item.destination == Destination::Window {
                    let tab = item.id.starts_with("temporary:tab:");
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(&item.title)
                            .w_fill()
                            .truncate()
                            .font_weight(cpui::FontWeight(skin.style.weight))
                            .text_size(skin.style.title_size - 1)
                            .tooltip(&item.title);
                        ui.text(if tab {
                            item.keywords.as_str()
                        } else {
                            item.keywords.split_whitespace().next().unwrap_or("")
                        })
                        .muted()
                        .text_size(12)
                        .truncate()
                        .w_fill();
                    });
                    ui.text(tr("运行中"))
                        .text_size(12)
                        .text_color(crate::accent_text(t));
                    ui.text(tr(if tab {
                        "切换标签页"
                    } else {
                        "切换窗口"
                    }))
                    .text_size(12)
                    .muted();
                    if active {
                        keycap(ui, "Enter");
                    }
                    return;
                }
                if item.id.starts_with("temporary:file:") {
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(&item.title)
                            .text_size(skin.style.title_size - 1)
                            .font_weight(cpui::FontWeight(skin.style.weight))
                            .truncate()
                            .w_fill();
                        if active
                            && let Some(parent) = item.destination.path().and_then(|p| p.parent())
                        {
                            path_line(ui, parent, skin.path());
                        }
                    });
                    let kind = item
                        .destination
                        .path()
                        .filter(|_| matches!(item.destination, Destination::Document(_)))
                        .and_then(|p| p.extension())
                        .and_then(|e| e.to_str())
                        .map(|e| language::extension(&e.to_uppercase()));
                    ui.text(
                        kind.as_deref()
                            .unwrap_or_else(|| tr(item.destination.label())),
                    )
                    .text_size(12)
                    .muted()
                    .truncate();
                    return;
                }
                let path = item.destination.path().filter(|_| search);
                let source = app_source_label(item);
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(12)
                    .overflow_hidden()
                    .children(|ui| {
                        ui.text(&item.title)
                            .text_size(skin.style.title_size)
                            .line_height(22)
                            .font_weight(cpui::FontWeight(skin.style.weight))
                            .truncate();
                        if let Some(owner) = &item.profile_owner
                            && search
                        {
                            let label = language::owner(owner);
                            ui.text(&label)
                                .text_size(12)
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(&label);
                        } else if let Some(path) = path {
                            if best && let Some(label) = source {
                                ui.text(tr(label)).text_size(12).muted();
                            }
                            if !is_system_shortcut(item) {
                                path_line(ui, path, skin.path());
                            }
                        }
                    });
                if choosing {
                    return;
                }
                if best && let Some(name) = quick {
                    ui.row()
                        .rounded(6)
                        .bg(t.surface)
                        .px(8)
                        .py(4)
                        .children(|ui| {
                            ui.text(language::alias(name))
                                .text_size(12)
                                .font_semibold()
                                .text_color(crate::accent_text(t))
                                .truncate();
                        });
                    return;
                }
                if search && best {
                    ui.text(tr(
                        if matches!(item.destination, Destination::SystemAction(_)) {
                            "系统操作"
                        } else {
                            "最佳匹配"
                        },
                    ))
                    .text_size(12)
                    .font_semibold()
                    .text_color(crate::accent_text(t));
                } else {
                    ui.text(if item.profile_owner.is_some() {
                        tr("启动配置")
                    } else if search && let Some(label) = source {
                        tr(label)
                    } else if item.path_command && item.glyph == Glyph::Terminal {
                        tr("命令")
                    } else {
                        tr(item.destination.label())
                    })
                    .text_size(12)
                    .muted();
                }
                if search && active {
                    keycap(ui, "Enter");
                }
            })
        })
        .1
}

pub(super) fn keycap(ui: &mut Ui<'_>, key: &str) {
    let t = ui.theme();
    ui.row()
        .h(22)
        .px(8)
        .items_center()
        .bg(crate::contrast::panel(t))
        .border(1, t.border)
        .rounded(6)
        .children(|ui| {
            ui.text(key).mono().text_size(12).font_medium();
        });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterMode {
    Standard,
    Files,
    Choose,
    Countdown,
}

pub(super) fn footer(
    ui: &mut Ui<'_>,
    p: &Preferences,
    notice: Option<&str>,
    enabled: bool,
    action: Option<&str>,
    mode: FooterMode,
) -> (bool, bool, bool, bool) {
    let private = p.private;
    let t = ui.theme();
    ui.column()
        .w_fill()
        .h(40)
        .bg(t.surface)
        .rounded_b(19)
        .children(|ui| {
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            ui.row()
                .fill()
                .items_center()
                .px(16)
                .gap(22)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        crate::logo(ui, 18, private);
                        if let Some(msg) = notice {
                            ui.text(msg)
                                .text_color(t.danger)
                                .text_size(12)
                                .truncate()
                                .w_fill()
                                .tooltip(msg);
                        } else {
                            ui.text(if private {
                                tr("隐私模式")
                            } else {
                                "flowGo"
                            })
                            .text_size(13)
                            .font_semibold();
                        }
                    });
                    if !enabled {
                        if mode == FooterMode::Files && action.is_none() {
                            ui.row().items_center().gap(4).children(|ui| {
                                ui.text(tr("清除输入")).text_size(12).muted();
                                keycap(ui, "Esc");
                            });
                        }
                        return (false, false, false, false);
                    }
                    let Some(action) = action else {
                        ui.row().gap(6).items_center().children(|ui| {
                            ui.text(tr("选择目标")).text_size(12).muted();
                            keycap(ui, "↑");
                            keycap(ui, "↓");
                        });
                        return (false, false, false, false);
                    };
                    let mut hint = |label: &str, key: &str| {
                        let (clicked, area) =
                            ui.row().items_center().gap(2).children_with_response(|ui| {
                                let pressed = ui.button(label).small().ghost().clicked();
                                keycap(ui, key);
                                pressed
                            });
                        clicked || area.clicked()
                    };
                    let preview = matches!(mode, FooterMode::Standard | FooterMode::Files)
                        && hint(tr("预览"), crate::preview::hotkey(p));
                    let open = hint(action, "Enter");
                    let more = if mode == FooterMode::Choose {
                        hint(tr("返回操作"), "Esc")
                    } else {
                        mode == FooterMode::Files && hint(tr("查看全部"), "Ctrl F")
                    };
                    let menu = hint(tr("操作"), "Ctrl K");
                    if mode == FooterMode::Countdown {
                        ui.row().items_center().gap(4).children(|ui| {
                            ui.text(tr("返回")).text_size(12).muted();
                            keycap(ui, "Esc");
                        });
                    }
                    (open, menu, more, preview)
                })
        })
}

pub(super) fn action_menu(
    ui: &mut Ui<'_>,
    m: &mut Menu,
    item: &Target,
    index: usize,
    p: &Preferences,
    keys: &Keys,
) -> Option<Intent> {
    let t = ui.theme();
    let (w, h) = ui.window_size();
    if m.profiles.is_some() {
        return super::profiles::choose(ui, m, item, index, p, keys);
    }
    let mut actions = vec![(
        Action::Open,
        if item.id.starts_with("temporary:tab:") {
            "切换标签页"
        } else if item.destination == Destination::Window {
            "切换窗口"
        } else if matches!(item.destination, Destination::SystemAction(_)) {
            "执行系统操作"
        } else if item.destination == Destination::Bookmark {
            "默认浏览器打开"
        } else if item.destination.is_clip() {
            "复制到剪贴板"
        } else if matches!(item.destination, Destination::Copy(_)) {
            "复制结果"
        } else {
            "打开"
        },
        "Enter",
        Icon::ExternalLink,
        "dk open",
    )];
    if item.destination.is_clip() {
        actions.push((
            Action::Favorite,
            if matches!(item.destination, Destination::Clip { favorite: true }) {
                "取消收藏"
            } else {
                "收藏"
            },
            "Ctrl+D",
            Icon::Star,
            "shoucang favorite",
        ));
    }
    if item.destination == Destination::Bookmark {
        actions.push((
            Action::Copy,
            "复制地址",
            "Ctrl+C",
            Icon::Copy,
            "fzdz copy url",
        ));
    }
    if item.configurable {
        actions.push((
            Action::Profiles,
            "启动配置",
            "›",
            Icon::Edit,
            "qdpz launch profiles",
        ));
        actions.push((
            Action::Windows,
            "选择已有窗口",
            "",
            Icon::WindowRestore,
            "xzyyck windows switch",
        ));
        actions.push((
            Action::NewWindow,
            "新建窗口",
            "",
            Icon::Plus,
            "xjck new window",
        ));
        if matches!(item.destination, Destination::Program(_)) {
            actions.push((
                Action::Administrator,
                "以管理员身份启动",
                "Ctrl+Shift+Enter",
                Icon::Shield,
                "gly runas administrator",
            ));
        }
    }
    if matches!(item.destination, Destination::Packaged(_)) {
        actions.push((
            Action::Copy,
            "复制应用标识",
            "Ctrl+Shift+C",
            Icon::Copy,
            "fzyybs copy",
        ));
    }
    if item.destination.path().is_some() {
        actions.push((
            Action::Locate,
            "打开文件位置",
            "Ctrl+Enter",
            Icon::FolderOpen,
            "dkwjwz locate",
        ));
        actions.push((
            Action::Copy,
            "复制路径",
            "Ctrl+Shift+C",
            Icon::Copy,
            "fzlj copy",
        ));
    }
    if item.persistent() {
        actions.push((
            Action::Favorite,
            if p.favorite(&item.id) {
                "取消收藏"
            } else {
                "添加收藏"
            },
            "Ctrl+D",
            Icon::Star,
            "qxsc tjsc favorite",
        ));
    }
    if matches!(item.destination, Destination::Program(_)) {
        actions.push((
            Action::Arguments,
            "启动参数",
            "",
            Icon::Terminal,
            "qdcs arguments",
        ));
    }
    if item.persistent() && p.favorite(&item.id) {
        actions.push((
            Action::EditFavorite,
            "编辑收藏",
            "",
            Icon::Star,
            "bjsc edit favorite",
        ));
    }
    let mut output = None;
    let find = m.query.trim().to_lowercase();
    actions.retain(|(_, title, _, _, keywords)| {
        title.contains(&find)
            || keywords.contains(&find)
            || language::translated(title).to_lowercase().contains(&find)
    });
    let count = actions.len();
    let menu_height = if m.args.is_some() {
        142.0
    } else {
        48.0 + 36.0 * count.max(1) as f32
    };
    let y = (h - menu_height - 48.).max(0.);
    // Reserve room for the full action name and Ctrl+Shift+Enter.
    let width = (if language::english() {
        344_f32
    } else {
        280_f32
    })
    .min(w);
    ui.overlay(Place::At((w - width - 16.).max(0.), y))
        .w(width)
        .max_h((h - 48.).max(80.))
        .rounded(12)
        .bg(t.surface)
        .border(1, t.border)
        .shadow_lg()
        .p(4)
        .children(|ui| {
            if let Some(args) = &mut m.args {
                ui.column().w_fill().gap(10).p(10).children(|ui| {
                    ui.text(tr("启动参数")).font_semibold();
                    let r = ui
                        .text_input(args)
                        .aria_label(tr("启动参数"))
                        .w_fill()
                        .max_length(8192)
                        .placeholder(tr("输入参数，用空格分隔"))
                        .response();
                    if m.focus {
                        ui.focus(&r);
                        m.focus = false;
                    }
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        let profile = p.launch_profiles.contains_key(&item.id);
                        if item.configurable
                            && (ui.button(tr("另存配置")).small().clicked() || keys.save)
                        {
                            output = Some(Intent::ManageProfiles(index, Some(args.clone())));
                        }
                        let save = !profile
                            && (ui.button(tr("保存参数")).small().clicked()
                                || (!item.configurable && keys.save));
                        ui.spacer();
                        if ui.button(tr("启动")).primary().small().clicked() || keys.enter || save
                        {
                            output = Some(Intent::Run(index, args.clone(), save));
                        }
                    });
                });
                return;
            }
            ui.row()
                .h(36)
                .px(8)
                .gap(8)
                .items_center()
                .w_fill()
                .children(|ui| {
                    ui.icon(Icon::Search)
                        .size(16)
                        .text_color(t.muted_foreground);
                    let r = ui
                        .text_input(&mut m.query)
                        .aria_label(tr("搜索操作"))
                        .small()
                        .placeholder(tr("搜索操作"))
                        .unframed()
                        .w_fill()
                        .response();
                    if m.focus {
                        ui.focus(&r);
                        m.focus = false;
                    }
                    if r.changed() {
                        m.index = 0;
                        ui.request_repaint();
                    }
                });
            ui.row().w_fill().h(1).bg(t.muted).children(|_| {});
            if count == 0 {
                ui.text(tr("没有匹配的操作")).muted();
                return;
            }
            if keys.down {
                m.index = (m.index + 1).min(count - 1);
            }
            if keys.up {
                m.index = m.index.saturating_sub(1);
            }
            m.index = m.index.min(count - 1);
            let height = (36. * count as f32).min((h - 96.).max(36.));
            ui.column().w_fill().h(height).children(|ui| {
                let list = ui.list(count).fill().row_height(36).show(|ui, i| {
                    let (action, title, key, icon, _) = &actions[i];
                    let active = m.index == i;
                    let t = crate::contrast::selected(t, active);
                    let (_, r) = ui
                        .row()
                        .h(36)
                        .w_fill()
                        .items_center()
                        .px(10)
                        .rounded(8)
                        .gap(8)
                        .when(active, |c| c.bg(t.secondary))
                        .when(!active, |c| c.hover(|s| s.bg(t.muted)))
                        .when(!active && crate::contrast::active(t), |c| {
                            c.hover(|s| s.border(1, t.border))
                        })
                        .children_with_response(|ui| {
                            ui.with_theme(t, |ui| {
                                ui.icon(*icon).size(16).text_color(if active {
                                    crate::accent_text(t)
                                } else {
                                    t.muted_foreground
                                });
                                ui.text(tr(title)).text_size(13).font_medium();
                                ui.spacer();
                                ui.text(key).text_size(11).mono().muted();
                            })
                        });
                    if r.clicked() || (active && keys.enter) {
                        if *action == Action::Profiles {
                            m.profiles = Some(0);
                            ui.request_repaint();
                        } else if *action == Action::Arguments {
                            let saved = p
                                .launch_profiles
                                .get(&item.id)
                                .map(|v| &v.arguments)
                                .or_else(|| p.arguments.get(&item.id));
                            m.args = Some(m.temporary.clone().unwrap_or_else(|| {
                                saved.map_or_else(String::new, |v| {
                                    flowgo_actions::display_arguments(v)
                                })
                            }));
                            m.focus = true;
                            ui.request_repaint();
                        } else {
                            output = Some(Intent::Act(*action, index));
                        }
                    }
                });
                if keys.up || keys.down {
                    ui.scroll_to_row(&list, m.index);
                }
            });
        });
    output
}

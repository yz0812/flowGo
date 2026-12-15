use super::{FileDialog, SettingEvent, Settings, Status, Ui, divider, group, row};
use crate::language::{self, tr};
use flowgo_core::bookmarks::{Bookmarks, Browser, Grant, State};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarkEvent {
    Enable(bool),
    Authorize(Browser, String, PathBuf),
    Refresh(Grant),
    Revoke(Grant),
}

#[derive(Default)]
pub(super) struct Editor {
    browser: Browser,
    profile: String,
    path: Option<PathBuf>,
    revoke: Option<Grant>,
}

impl Settings {
    pub fn open_bookmarks(&mut self) {
        self.page = 9;
        self.close_favorites();
        self.close_clipboard();
        self.saved = false;
        self.bookmarks = Some(Editor::default());
    }
    pub fn clear_bookmark_form(&mut self) {
        if let Some(form) = &mut self.bookmarks {
            form.path = None;
            form.profile.clear();
            form.revoke = None;
        }
    }
    pub fn close_bookmarks(&mut self) {
        self.bookmarks = None;
    }
    pub(super) fn cancel_revoke(&mut self) -> bool {
        self.bookmarks
            .as_mut()
            .and_then(|f| f.revoke.take())
            .is_some()
    }
    pub(super) fn bookmarks_page(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
    ) -> Option<SettingEvent> {
        let page = self.bookmarks.as_mut()?;
        let config = &self.draft.bookmarks;
        let active = config.enabled && !self.draft.private && !status.read_only;
        let busy = status.bookmarks.contains(&State::Loading);
        let mut event = None;
        let mut back = false;
        let t = ui.theme();
        if let Some(path) = ui
            .file_dialog_result("bookmark-file")
            .and_then(|p| p.first())
            && active
        {
            page.path = Some(path.clone());
            page.revoke = None;
        }
        ui.column().fill().children(|ui| {
            ui.row().w_fill().h(70).px(22).gap(12).items_center().children(|ui| {
                if ui.button(tr("返回")).outline().clicked() { back = true; }
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(tr("功能模块 · 本机书签来源")).muted().text_size(12);
                    ui.text(tr("浏览器书签")).font_semibold().text_size(20);
                });
                ui.text(if status.read_only {tr("只读暂停")} else if self.draft.private {tr("隐私暂停")} else if active {tr("已启用")} else {tr("默认关闭")}).text_size(12).text_color(crate::accent_text(t));
                let mut on = config.enabled;
                if crate::toggle::switch(ui, &mut on).aria_label(tr("启用浏览器书签")).disabled(status.read_only).changed() {
                    event = Some(BookmarkEvent::Enable(on));
                    page.revoke = None;
                }
            });
            divider(ui);
            ui.key("bookmark-sources", |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(22).py(16).gap(14).children(|ui| {
                        if let Some(error) = &self.error {
                            ui.text(error).w_fill().text_color(t.danger);
                        }
                        if !active {
                            ui.text(if status.read_only {tr("只读模式暂停读取和授权。")} else if self.draft.private {tr("隐私模式暂停读取和检索，退出隐私模式后恢复。")} else {tr("开启后，手动选择并授权一个本机 Bookmarks 文件。")}).w_fill().muted().text_size(13);
                        }
                        group(ui,tr("添加书签来源"), |ui| {
                            ui.column().w_fill().p(14).gap(8).children(|ui| {
                                ui.row().w_fill().items_center().gap(14).children(|ui| {
                                    ui.column().w(175).gap(5).children(|ui| {
                                        ui.text(tr("浏览器类型")).text_size(12).font_semibold();
                                        ui.row().h(34).gap(12).items_center().children(|ui| {
                                            for browser in [Browser::Edge, Browser::Chrome] {
                                                ui.radio(&mut page.browser, browser, browser.name()).disabled(!active);
                                            }
                                        });
                                    });
                                    ui.column().w_fill().gap(5).children(|ui| {
                                        ui.text(tr("配置显示名")).text_size(12).font_semibold();
                                        ui.text_input(&mut page.profile).aria_label(tr("配置显示名")).placeholder(tr("工作账号 · Profile 1")).w_fill().disabled(!active);
                                    });
                                });
                                ui.text(tr("本机 Bookmarks 文件路径（仅支持手动选择）")).text_size(12).font_semibold();
                                ui.row().w_fill().gap(8).items_center().children(|ui| {
                                    let path = page.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| tr("尚未选择文件").into());
                                    ui.column().w_fill().bg(t.muted).rounded(8).p(9).children(|ui| {
                                        ui.text(&path).mono().text_size(12).w_fill().truncate().tooltip(&path);
                                    });
                                    if ui.button(tr("选择书签文件")).outline().disabled(!active).clicked() {
                                        ui.show_file_dialog("bookmark-file", FileDialog::open_file());
                                    }
                                    if ui.button(tr("明确授权")).primary().disabled(!active || busy || page.profile.trim().is_empty() || page.path.is_none() || config.sources.len() >= Bookmarks::LIMIT).clicked()
                                        && let Some(path) = &page.path {
                                        event = Some(BookmarkEvent::Authorize(page.browser, page.profile.clone(), path.clone()));
                                    }
                                });
                            });
                        });
                        group(ui,&language::bookmark_sources(config.sources.len(), Bookmarks::LIMIT), |ui| {
                            if config.sources.is_empty() {
                                row(ui,tr("尚未授权来源"),tr("不会自动发现或读取浏览器配置。"), |_| {});
                            }
                            for (i, g) in config.sources.iter().enumerate() {
                                if i != 0 { divider(ui); }
                                ui.key(&g.directory, |ui| {
                                    let confirming = page.revoke.as_ref() == Some(g);
                                    let state = match status.bookmarks.get(i) {
                                        _ if !active => tr("已暂停").into(),
                                        Some(State::Ready(n)) => language::bookmark_ready(*n),
                                        Some(State::Loading) => tr("正在读取…").into(),
                                        Some(State::TooLarge) => tr("超过 4 MiB 或 2 万节点").into(),
                                        Some(State::Invalid) => tr("格式无效").into(),
                                        _ => tr("文件不可读，请重新选择").into(),
                                    };
                                    let label = format!("{} · {}　{}", g.browser.name(), g.profile, state);
                                    let path = g.path.display().to_string();
                                    let desc = if confirming { tr("撤销将清除此来源的本地检索数据，保留浏览器原文件。") } else { &path };
                                    row(ui,&label,desc,|ui| {
                                        if confirming {
                                            if ui.button(tr("取消")).outline().clicked() { page.revoke = None; }
                                            if ui.button(tr("确认撤销")).outline().disabled(status.read_only).clicked() {
                                                event = Some(BookmarkEvent::Revoke(g.clone()));
                                                page.revoke = None;
                                            }
                                        } else {
                                            if ui.button(tr("刷新")).outline().disabled(!active || busy).clicked() {
                                                event = Some(BookmarkEvent::Refresh(g.clone()));
                                            }
                                            if ui.button(tr("撤销")).outline().disabled(status.read_only).clicked() {
                                                page.revoke = Some(g.clone());
                                            }
                                        }
                                    });
                                });
                            }
                        });
                        ui.text(tr("输入 bm 加空格只查书签。普通搜索同时显示匹配项，网址参数默认隐藏。")).text_size(13).w_fill();
                        ui.text(tr("仅在本机处理已授权文件中的书签标题和网址，不读取浏览历史、密码或登录会话。打开时使用系统默认浏览器，复制时包含完整地址。")).muted().text_size(12).w_fill().line_clamp(3);
                    });
                });
            });
        });
        if back {
            self.leave_subpage();
        }
        event.map(SettingEvent::Bookmark)
    }
}

use super::{FileDialog, SettingEvent, Settings, Status, Ui, divider, group, row, settings_row};
use crate::language::{self, tr};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardEvent {
    Forget,
    Clear,
    Exclude(PathBuf),
}

impl Settings {
    pub fn open_clipboard(&mut self, clear: bool) {
        self.page = 9;
        self.clipboard = Some(clear);
        self.close_bookmarks();
        self.close_favorites();
        self.saved = false;
    }
    pub fn close_clipboard(&mut self) {
        self.clipboard = None;
    }
    pub(super) fn cancel_clear_clipboard(&mut self) -> bool {
        if self.clipboard == Some(true) {
            self.clipboard = Some(false);
            true
        } else {
            false
        }
    }
    pub(super) fn clipboard_page(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let snapshot = status.clipboard;
        let locked = status.read_only;
        let paused = self.draft.private || locked;
        let mut event = None;
        let mut back = false;
        let config = &mut self.draft.clipboard;
        let confirming = self.clipboard.as_mut()?;
        if let Some(path) = ui
            .file_dialog_result("exclude-clipboard")
            .and_then(|paths| paths.first())
            && !locked
        {
            event = Some(ClipboardEvent::Exclude(path.clone()));
        }
        ui.column().fill().children(|ui|{
            ui.row().w_fill().h(67).px(22).gap(12).items_center().children(|ui|{
                if ui.button(tr("返回")).outline().clicked(){back=true;}
                ui.column().w_fill().gap(2).children(|ui|{
                    ui.text(tr("功能模块 · 仅在本机处理")).muted().text_size(12);
                    ui.text(tr("剪贴板权限与保留")).font_semibold().text_size(20);
                });
                ui.text(if locked {tr("只读暂停")} else if self.draft.private {tr("隐私暂停")} else if snapshot.listening {tr("正在监听")} else {tr("未监听")}).text_size(12).text_color(crate::accent_text(t));
            });
            divider(ui);
            // Keep the confirmation visible even when opened from the launcher in a short window.
            let reviewing = *confirming;
            if reviewing {
                ui.column().w_fill().px(22).py(10).children(|ui| {
                    group(ui,tr("独立清理与二次确认"),|ui| {
                        ui.column().w_fill().p(14).gap(8).children(|ui| {
                            ui.text(tr("确认清空所有本机历史（含收藏）？")).w_fill().font_semibold();
                            ui.text(tr("操作无法撤销，系统当前剪贴板保持不变。")).w_fill().muted().text_size(12);
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.spacer();
                                if ui.button(tr("取消")).outline().clicked(){*confirming=false;}
                                if ui.button(tr("确认清空历史")).outline().disabled(paused).clicked(){
                                    event=Some(ClipboardEvent::Clear);
                                    *confirming=false;
                                }
                            });
                        });
                    });
                });
            }
            ui.key("clipboard-settings",|ui|{
                ui.scroll().fill().children(|ui|{
                    ui.column().w_fill().px(22).py(14).gap(12).children(|ui|{
                        if let Some(msg)=self.error.as_deref().or(snapshot.error){ui.text(msg).w_fill().text_color(t.danger);}
                        if paused {
                            ui.text(tr("当前已暂停读取和监听，不显示历史或内容建议。")).muted().text_size(12).w_fill();
                        }
                        group(ui,tr("剪贴板开关与读取方式 · 默认关闭"),|ui|{
                            settings_row(ui,tr("当前内容建议"),tr("唤醒空白首页时读取一次文本，使用本地工具，不写入历史。"),59,|ui|{
                                crate::toggle::switch(ui, &mut config.suggestions).aria_label(tr("当前内容建议")).disabled(locked);
                            });
                            divider(ui);
                            settings_row(ui,tr("剪贴板历史"),tr("监听新复制的内容，按当前用户加密保存在本机。输入 clip 加空格查看。"),64,|ui|{
                                if config.history && ui.button(if config.paused {tr("继续监听")} else {tr("暂停监听")}).outline().small().disabled(paused).clicked(){config.paused = !config.paused;}
                                if crate::toggle::switch(ui, &mut config.history).aria_label(tr("剪贴板历史")).disabled(locked).changed(){
                                    config.paused=false;
                                }
                            });
                        });
                        let wide=ui.window_size().0>=940.;
                        let content=|ui:&mut Ui<'_>|{
                            ui.column().w_fill().children(|ui|{
                                group(ui,tr("采集范围与保留上限"),|ui|{
                                    ui.column().p(12).gap(9).w_fill().children(|ui|{
                                        ui.row().gap(12).items_center().children(|ui|{
                                            for (label,flag) in [(tr("文本"),&mut config.text),(tr("图片"),&mut config.images),(tr("文件引用"),&mut config.files)]{
                                                ui.checkbox(flag,label).disabled(locked);
                                            }
                                        });
                                        ui.text(tr("跳过未知、浏览器、凭据及标记为不应记录的来源。敏感内容过滤可能遗漏，请按需排除应用。")).text_size(12).muted().w_fill().line_clamp(3);
                                        ui.text(tr("7 天 · 最多 200 条 · 图片共 64 MiB")).text_size(12).font_semibold().text_color(crate::accent_text(t));
                                    });
                                });
                            });
                            ui.column().w_fill().children(|ui|{
                                group(ui,tr("排除应用"),|ui|{
                                    ui.column().w_fill().p(12).gap(8).children(|ui|{
                                        ui.row().w_fill().items_center().gap(8).children(|ui|{
                                            ui.text(language::clip_excluded(config.excluded.len())).w_fill().text_size(12).muted();
                                            if ui.button(tr("选择程序")).small().outline().disabled(locked).clicked(){ui.show_file_dialog("exclude-clipboard",FileDialog::open_file().filter(tr("应用程序"),&["exe"]));}
                                        });
                                        let mut remove=None;
                                        for (i,path) in config.excluded.iter().enumerate() {
                                            ui.key(i,|ui|{
                                                ui.row().w_fill().gap(8).items_center().children(|ui|{
                                                    let label=path.display().to_string();
                                                    ui.text(&label).w_fill().text_size(12).truncate().tooltip(&label);
                                                    if ui.button(tr("移除")).small().outline().disabled(locked).clicked(){remove=Some(i);}
                                                });
                                            });
                                        }
                                        if let Some(i)=remove {config.excluded.remove(i);}
                                    });
                                });
                            });
                        };
                        if wide {ui.row().w_fill().gap(12).children(content);} else {ui.column().w_fill().gap(12).children(content);}
                        if !reviewing {
                            group(ui,tr("独立清理与二次确认"),|ui|{
                                row(ui,&language::clip_history(snapshot.count,snapshot.image_bytes as f32/1048576.),tr("收藏同样遵守保留期限，不参加设置备份。"),|ui|{
                                    if ui.button(tr("清除当前建议")).small().outline().disabled(!snapshot.suggestion).clicked(){event=Some(ClipboardEvent::Forget);}
                                    if ui.button(tr("清空历史")).small().outline().disabled(paused).clicked(){*confirming=true;}
                                });
                            });
                        }
                    });
                });
            });
        });
        if back {
            self.leave_subpage();
        }
        event.map(SettingEvent::Clipboard)
    }
}

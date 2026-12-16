use super::{FileDialog, Preferences, SettingEvent, Status, Ui, divider, row, toggle};
use crate::language::tr;
use flowgo_files::{ChangeKind, Phase};

mod suggestions;

#[derive(Default)]
pub(super) struct Editor {
    confirm_clear: bool,
    suggestions: Option<suggestions::Panel>,
}

pub(super) fn section(
    ui: &mut Ui<'_>,
    name: &str,
    action: impl FnOnce(&mut Ui<'_>),
    body: impl FnOnce(&mut Ui<'_>),
) {
    let t = ui.theme();
    ui.column().w_fill().gap(8).children(|ui| {
        ui.row()
            .w_fill()
            .min_h(26)
            .px(2)
            .items_center()
            .gap(8)
            .children(|ui| {
                ui.text(name)
                    .font_semibold()
                    .text_size(13)
                    .muted()
                    .w_fill()
                    .truncate();
                action(ui);
            });
        ui.column()
            .w_fill()
            .rounded(12)
            .border(1, t.border)
            .bg(t.surface)
            .p(1)
            .children(body);
    });
}
impl Editor {
    pub(super) fn close_suggestions(&mut self) -> bool {
        self.suggestions.take().is_some()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &mut Preferences,
        error: Option<&str>,
    ) -> Option<SettingEvent> {
        let mut event = None;
        if let Some(path) = ui
            .file_dialog_result("file-exclude")
            .and_then(|v| v.first())
        {
            event = Some(SettingEvent::IndexExclude(vec![path.clone()]));
        }
        let t = ui.theme();
        let f = &mut p.files;
        let running = f.enabled && !f.roots.is_empty();
        let label = if !f.enabled {
            tr("已关闭")
        } else if f.roots.is_empty() {
            tr("未发现可读磁盘")
        } else if s.paused {
            tr("已暂停")
        } else if s
            .files
            .coverage
            .iter()
            .any(|c| matches!(c.phase, Phase::Failed | Phase::Offline))
        {
            tr("部分范围不可用")
        } else if s
            .files
            .coverage
            .iter()
            .any(|c| c.phase == Phase::CatchingUp)
        {
            tr("正在追赶变更日志")
        } else if s.files.coverage.len() != f.roots.len()
            || s.files.coverage.iter().any(|c| c.phase != Phase::Ready)
        {
            tr("正在索引")
        } else {
            tr("已就绪")
        };
        ui.column().fill().children(|ui|{
            ui.row().w_fill().min_h(78).px(26).items_center().gap(12).children(|ui|{
                ui.column().w_fill().gap(3).children(|ui|{
                    ui.text(tr("文件索引设置")).font_semibold().text_size(20);
                    ui.text(tr("默认索引本机固定磁盘。可用时读取 NTFS 主文件表，否则遍历可访问目录。")).text_size(12).muted().w_fill();
                });
                ui.text(label).text_size(12).muted();
                crate::toggle::switch(ui, &mut f.enabled).aria_label(tr("启用本机文件索引"));
            });
            divider(ui);
            ui.scroll().fill().children(|ui|{
                ui.column().w_fill().px(26).py(14).gap(14).children(|ui| {
                    if let Some(e)=error {ui.text(e).text_color(t.danger).w_fill();}
                    if s.files.cache_failed {ui.text(tr("索引缓存无法写入或清理，请检查可用空间和目录权限。")).text_color(t.danger).w_fill();}
                    if s.read_only {ui.text(tr("只读模式下不能修改索引配置。")).text_color(t.danger);}
                    ui.row().w_fill().rounded(10).bg(t.secondary).border(1,t.border).p(11).gap(10).items_center().children(|ui|{
                        let msg=if !f.enabled {tr("索引已关闭，不会在后台扫描文件。").into()}
                            else if !running {tr("请检查本机固定磁盘及读取权限。").into()}
                            else {crate::language::index_scope(f.roots.len(),s.files.count())};
                        ui.text(msg).w_fill().text_size(13).text_color(crate::accent_text(t));
                        if !f.enabled && ui.button(tr("启用本机索引")).primary().disabled(s.read_only).clicked(){f.enabled=true;}
                    });
                    if running && !f.use_journal {
                        ui.row().w_fill().p(14).rounded(10).bg(t.muted).children(|ui| {
                            ui.text(tr("使用目录通知和定时对账，未读取卷日志。")).w_fill().text_size(12);
                        });
                    }
                    section(ui,tr("索引运行控制"),|ui|{ui.text(label).muted().text_size(12);},|ui| {
                        let journal_label = tr("使用 NTFS 增量日志");
                        super::settings_row(ui,journal_label,tr("读取所在卷的变更记录，仅索引授权目录。不可用时自动补扫，不申请提权。"),61,|ui| {
                            crate::toggle::switch(ui, &mut f.use_journal).aria_label(journal_label);
                        });
                        divider(ui);
                        super::settings_row(ui,tr("暂停、重建与清理"),tr("清理缓存会关闭索引并保留排除规则"),65,|ui|{
                            if ui.button(if s.paused {tr("继续索引")} else {tr("暂停索引")}).outline().disabled(!running || s.read_only).clicked(){
                                event=Some(SettingEvent::IndexRun(!s.paused));
                            }
                            if ui.button(tr("重建索引")).outline().disabled(!running || s.read_only).clicked(){
                                event=Some(SettingEvent::IndexRun(false));
                            }
                            if ui.button(tr("清理索引")).outline().disabled(s.read_only).clicked(){self.confirm_clear=true;}
                        });
                    });
                    if self.confirm_clear {
                        ui.row().w_fill().p(12).rounded(10).bg(t.surface).gap(8).items_center().children(|ui|{
                            ui.text(tr("清理本机索引缓存和变更历史并关闭索引？排除规则将保留。")).w_fill().text_size(13).text_color(t.danger);
                            if ui.button(tr("取消")).outline().clicked(){self.confirm_clear=false;}
                            if ui.button(tr("确认清理并关闭")).danger().disabled(s.read_only).clicked(){
                                if !f.enabled { event=Some(SettingEvent::IndexRun(false)); }
                                f.enabled=false;
                                self.confirm_clear=false;
                            }
                        });
                    }
                    let available = running && !s.read_only && s.files.coverage.iter().any(|c| c.visible());
                    if !available || self.suggestions.as_ref().is_some_and(|panel| &panel.scope != f) {
                        self.close_suggestions();
                    }
                    let mut open = false;
                    section(ui,tr("排除目录与规则"),|ui|{
                        open = ui.button(tr("建议排除项")).outline().small().disabled(!available).clicked();
                        if ui.button(tr("添加排除项")).outline().small().disabled(f.roots.is_empty() || s.read_only).clicked(){
                            ui.show_file_dialog("file-exclude",FileDialog::open_folder());
                        }
                    },|ui|{
                        if let Some(panel) = &mut self.suggestions {
                            if panel.show(ui, &mut event) {
                                self.close_suggestions();
                            }
                            if !f.excluded.is_empty() { divider(ui); }
                        }
                        let mut remove=None;
                        if !f.excluded.is_empty() {
                            const VISIBLE_ROWS: i32 = 5;
                            let list = if f.excluded.len() > VISIBLE_ROWS as usize {
                                // 每行 72，行间分隔线 1。
                                ui.scroll().h(VISIBLE_ROWS * 72 + VISIBLE_ROWS - 1)
                            } else {
                                ui.column()
                            };
                            list.w_fill().children(|ui| {
                                for (i,path) in f.excluded.iter().enumerate(){
                                    if i > 0 {
                                        divider(ui);
                                    }
                                    row(ui,&path.display().to_string(),tr("不索引此目录及其子目录"),|ui|{
                                        if ui.button(tr("移除排除")).outline().disabled(s.read_only).clicked(){remove=Some(i);}
                                    });
                                }
                            });
                        }
                        if let Some(i)=remove {f.excluded.remove(i);}
                        if f.excluded.is_empty() && self.suggestions.is_none() {ui.column().w_fill().min_h(56).px(16).py(12).center().children(|ui|{ui.text(tr("可排除索引磁盘上的子目录。")).text_size(12).muted();});}
                    });
                    if open && !self.close_suggestions() {
                        self.suggestions = Some(suggestions::Panel::start(s.files, f));
                        ui.request_repaint();
                    }
                    section(ui,tr("变更历史与覆盖缺口"),|_|{},|ui|{
                        toggle(ui,tr("保留文件变更历史"),tr("本机保留至多 7 天、4096 条。隐私模式下停止记录。"),&mut f.history);
                        if f.history && !p.private {
                            ui.column().w_fill().px(16).pb(14).gap(6).children(|ui| {
                                if s.files.gap {ui.text(tr("监听中断或记录已截断，历史可能不完整。")).text_color(t.danger).text_size(12);}
                                if s.files.changes.is_empty() {ui.text(tr("尚无变更记录")).muted().text_size(12);}
                                for change in s.files.changes.iter().take(12){
                                    let kind=match change.kind {ChangeKind::Added=>tr("新增"),ChangeKind::Removed=>tr("移除"),ChangeKind::Modified=>tr("修改"),ChangeKind::Renamed=>tr("重命名"),ChangeKind::Moved=>tr("移动")};
                                    ui.text(format!("#{:<4} {kind}   {}",change.sequence,change.path.display())).text_size(12).w_fill().truncate();
                                }
                            });
                        }
                    });
                });
            });
        });
        event
    }
}

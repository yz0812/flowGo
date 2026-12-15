use super::{FileDialog, Preferences, SettingEvent, Status, Ui, divider, row, toggle};
use crate::language::tr;
use flowgo_files::{ChangeKind, Phase};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<PathBuf>,
    alias: String,
    confirm: Option<String>,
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
                    .truncate()
                    .tooltip(name);
                action(ui);
            });
        ui.column()
            .w_fill()
            .rounded(12)
            .border(1, t.border)
            .bg(t.surface)
            .p(1)
            .overflow_hidden()
            .children(body);
    });
}
impl Editor {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &mut Preferences,
        error: Option<&str>,
    ) -> Option<SettingEvent> {
        let mut event = None;
        if let Some(path) = ui.file_dialog_result("file-root").and_then(|v| v.first()) {
            self.pending = Some(path.clone());
            self.alias = path
                .file_name()
                .or_else(|| path.components().next().map(|part| part.as_os_str()))
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                .take(64)
                .collect();
        }
        if let Some(path) = ui
            .file_dialog_result("file-exclude")
            .and_then(|v| v.first())
        {
            event = Some(SettingEvent::IndexExclude(path.clone()));
        }
        let t = ui.theme();
        let f = &mut p.files;
        let running = f.enabled && !f.roots.is_empty();
        let label = if !f.enabled {
            tr("已关闭")
        } else if f.roots.is_empty() {
            tr("待添加目录")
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
                    ui.text(tr("文件索引设置")).font_bold().text_size(20);
                    ui.text(tr("默认索引本机固定磁盘。可用时读取 NTFS 主文件表，否则遍历可访问目录。")).text_size(12).muted().w_fill();
                });
                ui.text(label).text_size(12).muted();
                ui.switch(&mut f.enabled,"").aria_label(tr("启用本机文件索引"));
            });
            divider(ui);
            ui.scroll().fill().children(|ui|{
                ui.column().w_fill().px(26).py(14).gap(14).children(|ui| {
                    if let Some(e)=error {ui.text(e).text_color(t.danger).w_fill();}
                    if s.files.cache_failed {ui.text(tr("索引缓存无法写入或清理，请检查可用空间和目录权限。")).text_color(t.danger).w_fill();}
                    if s.read_only {ui.text(tr("只读模式下不能修改索引配置。")).text_color(t.danger);}
                    ui.row().w_fill().rounded(10).bg(t.secondary).border(1,t.border).p(11).gap(10).items_center().children(|ui|{
                        let msg=if !f.enabled {tr("索引当前已关闭。仅保留目录配置，不会在后台扫描文件。").into()}
                            else if !running {tr("请添加本机目录。应用来源不会自动加入文件索引。").into()}
                            else {crate::language::index_scope(f.roots.len(),s.files.count())};
                        ui.text(msg).w_fill().text_size(13).text_color(crate::accent_text(t));
                        if !f.enabled && ui.button(tr("启用本机索引")).primary().disabled(s.read_only).clicked(){f.enabled=true;}
                    });
                    if running && !f.use_journal {
                        ui.row().w_fill().p(14).rounded(10).bg(t.muted).children(|ui| {
                            ui.text(tr("使用普通目录通知和定时对账，未读取卷日志。覆盖范围仅限下方授权目录。")).w_fill().text_size(12);
                        });
                    }
                    section(ui,tr("索引运行控制"),|ui|{ui.text(label).muted().text_size(12);},|ui| {
                        let journal_label = tr("使用 NTFS 增量日志");
                        super::settings_row(ui,journal_label,tr("读取所在卷的变更记录，仅索引授权目录。不可用时自动补扫，不申请提权。"),61,|ui| {
                            ui.switch(&mut f.use_journal,"").aria_label(journal_label);
                        });
                        divider(ui);
                        super::settings_row(ui,tr("暂停、重建与清理"),tr("清理缓存会同时关闭索引，保留目录配置"),65,|ui|{
                            if ui.button(if s.paused {tr("继续索引")} else {tr("暂停索引")}).outline().disabled(!running || s.read_only).clicked(){
                                event=Some(SettingEvent::IndexRun(!s.paused));
                            }
                            if ui.button(tr("重建索引")).outline().disabled(!running || s.read_only).clicked(){
                                event=Some(SettingEvent::IndexRun(false));
                            }
                            if ui.button(tr("清理索引")).outline().disabled(s.read_only).clicked(){self.confirm=Some(String::new());}
                        });
                    });
                    if let Some(id)=self.confirm.clone() {
                        let clear=id.is_empty();
                        let msg=if clear {tr("清理本机索引缓存及其变更历史并关闭索引？保留目录配置。").into()} else {
                            let dir=f.roots.iter().find(|r|r.identity==id).map(|r|r.path.display().to_string()).unwrap_or_default();
                            crate::language::index_revoke(&dir)
                        };
                        ui.row().w_fill().p(12).rounded(10).bg(t.surface).gap(8).items_center().children(|ui|{
                            ui.text(msg).w_fill().text_size(13).text_color(t.danger);
                            if ui.button(tr("取消")).outline().clicked(){self.confirm=None;}
                            if ui.button(if clear {tr("确认清理并关闭")} else {tr("确认撤销授权")}).danger().disabled(s.read_only).clicked(){
                                if clear {
                                    if !f.enabled { event=Some(SettingEvent::IndexRun(false)); }
                                    f.enabled=false;
                                } else {f.revoke(&id);}
                                self.confirm=None;
                            }
                        });
                    }
                    section(ui,tr("索引磁盘与目录"),|ui|{
                        if ui.button(tr("添加本机目录")).primary().small().disabled(s.read_only).clicked(){ui.show_file_dialog("file-root",FileDialog::open_folder());}
                    },|ui|{
                        if let Some(path)=self.pending.clone() {
                            ui.column().w_fill().p(14).gap(8).children(|ui|{
                                ui.text(path.display().to_string()).w_fill().line_clamp(2);
                                ui.row().w_fill().gap(8).items_center().children(|ui|{
                                    ui.text(tr("目录别名  @")).text_size(12);
                                    ui.text_input(&mut self.alias).aria_label(tr("目录别名")).max_length(64).w_fill().placeholder(tr("字母、数字、中文、短横线或下划线"));
                                    if ui.button(tr("取消")).outline().clicked(){self.pending=None;}
                                    if ui.button(tr("确认添加")).primary().disabled(self.alias.is_empty() || s.read_only).clicked(){
                                        event=Some(SettingEvent::IndexRoot(path,self.alias.clone()));self.pending=None;
                                    }
                                });
                            });
                        }
                        if f.roots.is_empty() && self.pending.is_none() {
                            ui.row().w_fill().min_h(56).px(16).py(12).items_center().children(|ui|{
                                ui.text(tr("未添加目录，当前没有文件访问范围。")).w_fill().text_size(12).muted();
                                if ui.button(tr("开启全盘扫描")).primary().small().disabled(s.read_only).clicked(){
                                    event=Some(SettingEvent::IndexAllDrives);
                                }
                            });
                        }
                        for (idx, root) in f.roots.iter().enumerate() {
                            if idx > 0 {
                                divider(ui);
                            }
                            let info=s.files.coverage.iter().find(|c|c.root.identity==root.identity);
                            let status=if let Some(c)=info{
                                if c.phase == Phase::CatchingUp {
                                    crate::language::journal_progress(c.visited)
                                } else if c.phase == Phase::Paused && !c.visible() {
                                    tr("已暂停，恢复索引并核对目录后再显示结果").into()
                                } else {
                                    let ready = c.phase == Phase::Ready;
                                    let mode = if ready && s.files.journal_checkpoint(&root.identity).is_some() {
                                        tr("USN 增量")
                                    } else if ready && f.use_journal {
                                        if c.watching { tr("USN 已回退到目录通知") } else { tr("USN 已回退到定时对账") }
                                    } else if c.watching {
                                        tr("目录通知")
                                    } else if ready {
                                        tr("定时对账")
                                    } else {
                                        tr("未监听")
                                    };
                                    crate::language::index_progress(tr(c.phase.label()),c.visited,mode)
                                }
                            } else {tr("未监听").into()};
                            row(ui,&root.path.display().to_string(),&format!("@{}  ·  {status}",root.alias),|ui|{
                                if ui.button(tr("撤销授权")).outline().disabled(s.read_only).clicked(){self.confirm=Some(root.identity.clone());}
                            });
                        }
                    });

                    section(ui,tr("排除目录与规则"),|ui|{
                        if ui.button(tr("添加排除项")).outline().small().disabled(f.roots.is_empty() || s.read_only).clicked(){
                            ui.show_file_dialog("file-exclude",FileDialog::open_folder());
                        }
                    },|ui|{
                        let mut remove=None;
                        for (i,path) in f.excluded.iter().enumerate(){
                            if i > 0 {
                                divider(ui);
                            }
                            row(ui,&path.display().to_string(),tr("不索引此目录及其子目录"),|ui|{
                                if ui.button(tr("移除排除")).outline().disabled(s.read_only).clicked(){remove=Some(i);}
                            });
                        }
                        if let Some(i)=remove {f.excluded.remove(i);}
                        if f.excluded.is_empty() {ui.column().w_fill().min_h(56).px(16).py(12).center().children(|ui|{ui.text(tr("仅可选择已授权目录内的子目录。")).text_size(12).muted();});}
                    });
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

//! A single file is a distinct source. Previewing it grants no access to its siblings.
use super::{
    Discovery, FileDialog, Preferences, SettingEvent, Settings, Status, Ui, divider, notice,
    section,
};
use crate::{
    language::{self, tr},
    settings::manager::field,
};
use flowgo_core::applications::{AppState, Application};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Single {
    path: String,
    checked: Option<Application>,
    problem: Option<String>,
}

impl Settings {
    pub fn open_single_app(&mut self) {
        self.page = 3;
        self.saved = false;
        self.error = None;
        self.sources.tab = 1;
        self.sources.edit = None;
        self.sources.single = Some(Single::default());
    }

    pub fn inspected_single(&mut self, result: Result<Application, String>) {
        if let Some(page) = &mut self.sources.single {
            page.checked = None;
            page.problem = None;
            match result {
                Ok(app) => {
                    page.path = app.program.display().to_string();
                    page.checked = Some(app);
                }
                Err(e) => page.problem = Some(e),
            }
        }
    }

    pub fn finish_single_app(&mut self, result: Result<(), String>) {
        self.saved = result.is_ok();
        if let Err(message) = result {
            self.inspected_single(Err(message));
        } else {
            self.sources.single = None;
            self.error = None;
        }
    }

    pub(super) fn single_app_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
    ) -> Option<SettingEvent> {
        let page = self.sources.single.as_mut()?;
        let mut back = false;
        let mut event = None;
        let t = ui.theme();
        if let Some(path) = ui
            .file_dialog_result("single-program")
            .and_then(|items| items.first())
        {
            page.path = path.display().to_string();
            page.checked = None;
            page.problem = None;
        }
        ui.row()
            .w_fill()
            .h(74)
            .px(22)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(tr("添加单个程序")).font_semibold().text_size(20);
                    ui.text(tr("搜索与启动 · 目录规则")).text_size(12).muted();
                });
                if ui.button(tr("返回应用来源")).outline().clicked() {
                    back = true;
                }
            });
        divider(ui);
        ui.key("add-single-program",|ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).pt(8).pb(14).gap(12).children(|ui| {
                    notice(ui,tr("只添加选中的文件，不扫描所在目录，也不授予文件索引或 MCP 权限。添加时不会运行程序。"));
                    section(ui,tr("程序文件"),tr("仅限本机固定磁盘上的 EXE 文件"),|ui| {
                        ui.row().w_fill().p(12).gap(8).items_center().children(|ui| {
                            if ui.text_input(&mut page.path).w_fill().aria_label(tr("程序文件路径"))
                                .placeholder(format!(r"D:\Tools\{}",tr("程序.exe"))).disabled(s.read_only).changed() {
                                page.checked = None;
                                page.problem = None;
                            }
                            if ui.button(tr("选择文件")).outline().disabled(s.read_only).clicked() {
                                ui.show_file_dialog("single-program", FileDialog::open_file().filter(tr("应用程序"), &["exe"]));
                            }
                            if ui.button(tr("核对程序")).primary().disabled(s.read_only || page.path.trim().is_empty()).clicked() {
                                page.checked = None;
                                page.problem = None;
                                event = Some(SettingEvent::InspectSingle(PathBuf::from(page.path.trim())));
                            }
                        });
                    });
                    if let Some(app) = page.selected() {
                        details(ui, app, s, &self.draft);
                    } else {
                        section(ui, tr("核对结果"), tr("等待核对"), |ui| {
                            ui.row().w_fill().p(14).children(|ui| {
                                ui.text(tr("选择或填写完整文件路径后，点击「核对程序」检查目标信息。"))
                                    .text_size(13).muted().w_fill().line_clamp(2);
                            });
                        });
                    }
                });
            });
        });
        divider(ui);
        let app = page.selected();
        let error = if s.read_only {
            Some(tr("只读模式，无法添加程序。"))
        } else {
            page.problem
                .as_deref()
                .or_else(|| app.and_then(|a| self.draft.manual_conflict(a).map(tr)))
        };
        ui.row()
            .w_fill()
            .min_h(55)
            .px(22)
            .py(9)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(error.unwrap_or(tr("确认时重新核对文件身份，不新增启动参数。")))
                    .text_size(12)
                    .w_fill()
                    .line_clamp(3)
                    .text_color(if error.is_some() {
                        t.danger
                    } else {
                        t.muted_foreground
                    });
                if ui.button(tr("取消")).outline().clicked() {
                    back = true;
                }
                if ui
                    .button(tr("确认添加"))
                    .primary()
                    .disabled(app.is_none() || error.is_some())
                    .clicked()
                    && let Some(app) = app
                {
                    event = Some(SettingEvent::AddSingle {
                        id: app.target.id.clone(),
                        path: app.program.clone(),
                    });
                }
            });
        if back {
            self.sources.single = None;
            return None;
        }
        event
    }
}

impl Single {
    fn selected(&self) -> Option<&Application> {
        self.checked
            .as_ref()
            .filter(|a| a.program == Path::new(self.path.trim()))
    }
}

fn details(ui: &mut Ui<'_>, app: &Application, s: &Status<'_>, p: &Preferences) {
    let id = &app.target.id;
    let existing = s.applications.iter().find(|a| a.target.id == *id);
    let status = if p.manual_apps.contains_key(id) {
        tr("已有手动来源")
    } else if existing.is_some_and(|a| a.state(p) == AppState::FileOnly) {
        tr("目前仅作为文件，添加后成为手动来源")
    } else if existing.is_some() {
        tr("已有来源，添加后合并同一程序的入口")
    } else {
        tr("尚无手动来源")
    };
    let mut review = !p.approved_apps.contains(id)
        && (p.discovery == Discovery::Review || existing.is_some_and(|a| a.changed || a.elevated));
    let mut hidden = p.hidden_apps.contains(id);
    let company = language::unchecked_company(metadata(&app.metadata.company));
    section(
        ui,
        tr("核对结果"),
        tr("已核对本机文件身份"),
        |ui| {
            ui.column().w_fill().p(14).gap(8).children(|ui| {
                field(ui, tr("程序名"), &app.target.title);
                field(ui, tr("实际目标"), &app.program.to_string_lossy());
                field(ui, tr("版本"), metadata(&app.metadata.version));
                field(ui, tr("公司"), &company);
                field(ui, tr("当前状态"), status);
                field(
                    ui,
                    tr("识别结果"),
                    tr("仅绑定所选文件，不自动改用同名程序。"),
                );
            });
            divider(ui);
            ui.row()
                .w_fill()
                .px(14)
                .py(10)
                .gap(12)
                .items_center()
                .children(|ui| {
                    ui.text(tr("沿用已有审核和隐藏设置"))
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .line_clamp(2);
                    ui.checkbox(&mut review, tr("必须审核")).disabled(true);
                    ui.checkbox(&mut hidden, tr("手动隐藏")).disabled(true);
                });
        },
    );
}

fn metadata(value: &str) -> &str {
    if value.trim().is_empty() {
        tr("未提供")
    } else {
        value
    }
}

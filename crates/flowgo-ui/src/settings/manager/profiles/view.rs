use super::{Application, Draft, Manager, Preferences, Profiles, arguments, display_arguments};
use crate::language::{self, tr};
use crate::settings::{LaunchTab, SettingEvent, Status, divider, manager::badge, sources::section};
use cpui::{FileDialog, Ui};
use flowgo_core::launch::template;

impl Manager {
    pub(in crate::settings::manager) fn profile_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
    ) -> Option<SettingEvent> {
        self.profiles.as_mut()?.show(ui, s, p)
    }
}

impl Profiles {
    fn list(&mut self, ui: &mut Ui<'_>, p: &Preferences, locked: bool, app: Option<&Application>) {
        let t = ui.theme();
        let owner = self.draft.profile.application.clone();
        let mut entries = p.profiles_for(&owner).collect::<Vec<_>>();
        entries.sort_by_key(|(id, v)| (!p.favorite(id), &v.name));
        let title = language::profile_list(entries.len());
        // Leave room for the variable editor while keeping both lines visible.
        let row_height = if self.tab == LaunchTab::Environment {
            46
        } else {
            54
        };
        section(
            ui,
            &title,
            tr("可为同一程序配置多组参数与触发别名"),
            |ui| {
                if entries.is_empty() {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(44)
                        .items_center()
                        .children(|ui| {
                            ui.text(tr("填写下方表单以创建首个配置。"))
                                .text_size(12)
                                .muted();
                        });
                    return;
                }
                ui.column()
                    .w_fill()
                    .h((entries.len().min(3) * row_height) as i32)
                    .children(|ui| {
                        ui.list(entries.len())
                            .fill()
                            .row_height(row_height as i32)
                            .show(|ui, i| {
                                let (id, v) = entries[i];
                                let editing = Some(id) == self.draft.id.as_deref();
                                let aliases = p.aliases_for(id).collect::<Vec<_>>().join(tr("、"));
                                let shared = v
                                    .environment
                                    .group
                                    .as_ref()
                                    .and_then(|id| p.environment_groups.get(id));
                                let label = shared.map_or_else(
                                    || language::args(v.arguments.len()),
                                    |g| language::group_reference(&g.name),
                                );
                                let detail = format!(
                                    "{} · {} · {}",
                                    label,
                                    if aliases.is_empty() {
                                        tr("无别名").into()
                                    } else {
                                        language::profile_aliases(&aliases)
                                    },
                                    if v.independent {
                                        tr("启动列表单独显示")
                                    } else {
                                        tr("可从操作菜单启动")
                                    }
                                );
                                ui.column().w_fill().children(|ui| {
                                    ui.row()
                                        .w_fill()
                                        .h(row_height as i32 - 1)
                                        .px(14)
                                        .gap(7)
                                        .items_center()
                                        .when(editing, |c| c.bg(t.secondary))
                                        .children(|ui| {
                                            crate::native_icons::application(
                                                ui,
                                                app.map(|a| &a.target.destination),
                                                36,
                                            );
                                            ui.column().w_fill().gap(3).children(|ui| {
                                                ui.row().w_fill().items_center().gap(6).children(
                                                    |ui| {
                                                        ui.text(&v.name)
                                                            .font_semibold()
                                                            .text_size(13)
                                                            .truncate()
                                                            .tooltip(&v.name);
                                                        if editing {
                                                            tag(ui, tr("正在编辑"));
                                                        }
                                                        if ui.window_size().0 >= 900. {
                                                            tag(
                                                                ui,
                                                                if v.independent {
                                                                    tr("单独显示")
                                                                } else {
                                                                    tr("不单独显示")
                                                                },
                                                            );
                                                            if p.favorite(id) {
                                                                tag(ui, tr("已收藏"));
                                                            }
                                                        }
                                                    },
                                                );
                                                ui.text(&detail)
                                                    .text_size(12)
                                                    .muted()
                                                    .w_fill()
                                                    .truncate()
                                                    .tooltip(&detail);
                                            });
                                            if ui.button(tr("编辑")).outline().clicked() {
                                                self.replace(Draft::edit(id, v, p, false));
                                            }
                                            if ui
                                                .button(tr("复制"))
                                                .outline()
                                                .disabled(locked)
                                                .clicked()
                                            {
                                                self.replace(Draft::edit(id, v, p, true));
                                            }
                                            if ui
                                                .button(tr("删除"))
                                                .outline()
                                                .disabled(locked)
                                                .clicked()
                                            {
                                                self.delete = Some(id.into());
                                                self.error = None;
                                            }
                                        });
                                    divider(ui);
                                });
                            });
                    });
            },
        );
    }

    fn show(&mut self, ui: &mut Ui<'_>, s: &Status<'_>, p: &Preferences) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut event = None;
        if let Some(page) = &mut self.group_editor {
            ui.key("environment-editor", |ui| {
                event = page.show(ui, p, s.read_only);
            });
            return event;
        }
        let before = (self.error.is_some() || self.note.is_some()).then(|| self.draft.clone());
        let app = s
            .applications
            .iter()
            .find(|a| self.draft.profile.matches(a));
        let locked = s.read_only || !app.is_some_and(|a| a.can_configure(p));
        ui.row()
            .w_fill()
            .h(64)
            .px(22)
            .gap(9)
            .items_center()
            .children(|ui| {
                if let Some(app) = app {
                    header(ui, app, p);
                } else {
                    ui.text(tr("应用已变化，请重新选择。"))
                        .w_fill()
                        .text_color(t.danger);
                }
                if ui.button(tr("返回应用管理")).outline().clicked() {
                    event = Some(SettingEvent::CancelLaunch);
                }
                if ui
                    .button(tr("新建配置"))
                    .primary()
                    .disabled(locked)
                    .clicked()
                    && let Some(app) = app
                {
                    self.replace(Draft::new(app, p));
                }
            });
        divider(ui);
        ui.key(("launch-page", self.tab, self.draft.id.clone()), |ui| {
            ui.scroll().fill().children(|ui| {
                let policy = self.tab == LaunchTab::Policy;
                ui.column()
                    .w_fill()
                    .px(22)
                    .py(if policy { 15 } else { 10 })
                    .gap(9)
                    .children(|ui| {
                        if self.tab != LaunchTab::Policy {
                            self.list(ui, p, s.read_only, app);
                        }
                        ui.column()
                            .w_fill()
                            .rounded(11)
                            .border(1, t.border)
                            .bg(t.surface)
                            .children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .h(45)
                                    .px(14)
                                    .bg(t.muted)
                                    .rounded(10)
                                    .items_center()
                                    .gap(8)
                                    .children(|ui| {
                                        let title = self
                                            .draft
                                            .id
                                            .as_ref()
                                            .and_then(|id| p.launch_profiles.get(id))
                                            .map_or_else(
                                                || tr("新建启动配置").into(),
                                                |v| language::edit_profile(&v.name),
                                            );
                                        ui.text(&title)
                                            .text_size(13)
                                            .font_semibold()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&title);
                                        ui.segmented(&mut self.tab)
                                            .aria_label(tr("启动配置选项"))
                                            .children(|g| {
                                                g.item(LaunchTab::Basic, tr("基本与参数"));
                                                g.item(LaunchTab::Environment, tr("进程环境"));
                                                g.item(LaunchTab::Policy, tr("窗口与权限"));
                                            });
                                    });
                                divider(ui);
                                match self.tab {
                                    LaunchTab::Basic => self.draft.basic(ui),
                                    LaunchTab::Environment => self.environment(ui, p),
                                    LaunchTab::Policy => self.draft.policy(ui),
                                }
                            });
                    });
            });
        });
        if before.as_ref().is_some_and(|draft| draft != &self.draft) {
            self.note = None;
            self.error = None;
        }
        divider(ui);
        ui.row()
            .w_fill()
            .h(52)
            .px(22)
            .items_center()
            .gap(8)
            .bg(t.muted)
            .children(|ui| {
                if let Some(v) = self
                    .delete
                    .as_ref()
                    .and_then(|id| p.launch_profiles.get(id))
                {
                    let warning = language::delete_profile(&v.name);
                    ui.text(self.error.as_ref().unwrap_or(&warning))
                        .w_fill()
                        .text_size(12)
                        .text_color(t.danger)
                        .line_clamp(2);
                    if ui.button(tr("取消删除")).outline().clicked() {
                        self.delete = None;
                        self.error = None;
                    }
                    if ui
                        .button(tr("确认删除"))
                        .danger()
                        .disabled(s.read_only)
                        .clicked()
                    {
                        event = Some(SettingEvent::DeleteLaunch);
                    }
                    return;
                }
                let note = if s.read_only {
                    tr("只读模式，无法保存或测试。")
                } else if locked {
                    tr("当前应用不可用，请重新核对来源。")
                } else {
                    tr("测试只运行本次草稿，不自动保存。")
                };
                let msg = self
                    .error
                    .as_deref()
                    .or(self.note.as_deref())
                    .unwrap_or(note);
                ui.text(msg)
                    .text_size(12)
                    .w_fill()
                    .line_clamp(2)
                    .text_color(if self.error.is_some() {
                        t.danger
                    } else {
                        crate::accent_text(t)
                    })
                    .tooltip(msg);
                if ui
                    .button(tr("测试启动"))
                    .outline()
                    .disabled(locked)
                    .clicked()
                {
                    event = Some(SettingEvent::TestLaunch);
                }
                if ui.button(tr("取消")).outline().clicked() {
                    event = Some(SettingEvent::CancelLaunch);
                }
                if ui.button(tr("保存")).primary().disabled(locked).clicked() {
                    event = Some(SettingEvent::SaveLaunch);
                }
            });
        event
    }
}
pub(super) fn tag(ui: &mut Ui<'_>, text: &str) {
    let t = ui.theme();
    ui.row()
        .bg(t.surface)
        .rounded(4)
        .px(5)
        .py(2)
        .children(|ui| {
            ui.text(text)
                .text_size(12)
                .text_color(crate::accent_text(t));
        });
}
fn header(ui: &mut Ui<'_>, app: &Application, p: &Preferences) {
    let name = app.display(p);
    badge(ui, app, 36);
    ui.column().w_fill().gap(3).children(|ui| {
        let title = language::profile_title(&name);
        ui.text(&title)
            .font_semibold()
            .text_size(20)
            .w_fill()
            .truncate()
            .tooltip(&title);
        let mut label = app.program.display().to_string();
        if !app.metadata.version.is_empty() {
            label.push_str(&language::profile_version(&app.metadata.version));
        }
        ui.text(&label)
            .mono()
            .text_size(12)
            .muted()
            .w_fill()
            .truncate()
            .tooltip(&label);
    });
}
fn warning(ui: &mut Ui<'_>, msg: &str) {
    let (bg, fg, edge) = crate::contrast::caution(ui.theme());
    ui.row()
        .w_fill()
        .rounded(9)
        .border(1, edge)
        .bg(bg)
        .px(13)
        .py(9)
        .children(|ui| {
            ui.text(msg).w_fill().text_size(12).text_color(fg);
        });
}

pub(super) fn input(ui: &mut Ui<'_>, label: &str, text: &mut String, hint: &str) {
    ui.column().w_fill().gap(4).children(|ui| {
        ui.text(label).text_size(12).muted();
        ui.text_input(text)
            .aria_label(label)
            .placeholder(hint)
            .w_fill();
    });
}
impl Draft {
    fn basic(&mut self, ui: &mut Ui<'_>) {
        if let Some(path) = ui
            .file_dialog_result("launch-working-dir")
            .and_then(|x| x.first())
        {
            self.cwd = path.to_string_lossy().into_owned();
        }
        let gap = if self.profile.dynamic { 6 } else { 8 };
        ui.column().w_fill().px(14).py(gap + 2).gap(gap).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                input(ui, tr("显示名称"), &mut self.profile.name, tr("例如 项目甲工作区"));
                input(
                    ui,
                    tr("触发别名"),
                    &mut self.aliases,
                    tr("可选，多个别名用逗号分隔"),
                );
            });
            ui.row().w_fill().gap(16).items_center().children(|ui| {
                ui.checkbox(&mut self.profile.independent, tr("在启动列表单独显示"));
                ui.checkbox(&mut self.favorite, tr("加入收藏"));
            });
            ui.column().w_fill().gap(4).children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(tr("启动参数")).text_size(12).muted().w_fill();
                    ui.checkbox(&mut self.profile.dynamic, tr("启用动态参数"));
                });
                ui.text_input(&mut self.args)
                    .aria_label(tr("启动参数"))
                    .placeholder(tr("可选，使用双引号保留空格"))
                    .w_fill();
            });
            preview(ui, self);
            if self.profile.dynamic && (self.args.contains("{clipboard}") || self.args.contains("{env:")) {
                warning(ui,tr("运行时会把值传给目标程序。请勿传入密码、令牌或其他敏感内容。隐私模式不读取剪贴板。"));
            }
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text(tr("工作目录（可选）")).text_size(12).muted();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text_input(&mut self.cwd)
                        .w_fill()
                        .aria_label(tr("工作目录"))
                        .placeholder(tr("选择本机目录"));
                    if ui.button(tr("浏览")).outline().clicked() {
                        ui.show_file_dialog("launch-working-dir", FileDialog::open_folder());
                    }
                });
            });
        });
    }
    fn policy(&mut self, ui: &mut Ui<'_>) {
        use crate::settings::settings_row;
        use flowgo_core::launch::{WindowMode, WindowState};
        let policy = &mut self.profile.policy;
        let help = match policy.mode {
            WindowMode::Smart => {
                tr("有参数、工作目录或环境设置时优先新开，配置归属不明时先选择窗口。")
            }
            WindowMode::New => tr("每次都请求新建窗口。部分应用可能会复用已有窗口。"),
            WindowMode::Recent => tr("优先切换到最近使用的匹配窗口。没有窗口时请求新建。"),
            WindowMode::Choose => tr("先显示窗口列表，可按标题或已知项目路径筛选。"),
            WindowMode::Only => tr("只切换已有窗口。没有窗口时停止，不启动新进程。"),
        };
        settings_row(ui, tr("已有窗口"), help, 69, |ui| {
            ui.select(
                &mut policy.mode,
                &[
                    (WindowMode::Smart, tr("智能（推荐）")),
                    (WindowMode::New, tr("始终尝试新建")),
                    (WindowMode::Recent, tr("优先激活最近窗口")),
                    (WindowMode::Choose, tr("显示窗口选择器")),
                    (WindowMode::Only, tr("仅激活")),
                ],
            )
            .w(210)
            .aria_label(tr("已有窗口"));
        });
        divider(ui);
        settings_row(
            ui,
            tr("新窗口状态"),
            tr("仅请求更改新窗口状态，实际表现由应用决定。"),
            71,
            |ui| {
                ui.segmented(&mut policy.state)
                    .aria_label(tr("窗口状态"))
                    .children(|g| {
                        g.item(WindowState::Default, tr("应用默认"));
                        g.item(WindowState::Minimized, tr("最小化"));
                        g.item(WindowState::Maximized, tr("最大化"));
                    });
            },
        );
        divider(ui);
        settings_row(
            ui,
            tr("启动权限"),
            tr("开启后将以管理员身份启动该配置对应的程序。"),
            65,
            |ui| {
                ui.text(tr("以管理员身份启动")).text_size(13).font_medium();
                crate::toggle::switch(ui, &mut policy.administrator)
                    .aria_label(tr("以管理员身份启动"));
            },
        );
        ui.column().px(16).w_fill().children(|ui| {
            warning(
                ui,
                policy
                    .validate(&self.profile.environment)
                    .err()
                    .map(tr)
                    .unwrap_or(tr(
                        "需经 Windows 确认，取消即停止。管理员启动不能覆盖进程环境。",
                    )),
            );
            ui.row().h(16).children(|_| {});
        });
    }
}

fn variables(ui: &mut Ui<'_>, draft: &mut Draft) {
    if !draft.profile.dynamic {
        return;
    }
    divider(ui);
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(tr("插入变量")).text_size(12).muted();
        let choices = template::VARIABLES
            .iter()
            .map(|&(key, label)| (key, tr(label)))
            .collect::<Vec<_>>();
        ui.select(&mut draft.variable, &choices)
            .w_fill()
            .aria_label(tr("插入变量"));
        if ui
            .button(tr("插入"))
            .outline()
            .tooltip(tr("追加为一个独立参数"))
            .clicked()
        {
            draft.insert_variable();
        }
    });
}
fn preview(ui: &mut Ui<'_>, draft: &mut Draft) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .bg(t.muted)
        .border(1, t.border)
        .rounded(8)
        .px(10)
        .py(8)
        .gap(5)
        .children(|ui| {
            let Ok(values) = arguments(&draft.args) else {
                ui.text(tr("参数无法解析，请检查长度和双引号。"))
                    .text_size(12)
                    .text_color(t.danger);
                return;
            };
            if draft.profile.dynamic {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text(language::dynamic_preview(values.len()))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    ui.text(tr("运行时按项替换一次，缺少值时停止。"))
                        .text_size(12)
                        .muted();
                });
                if let Err(hint) = template::validate(&values) {
                    ui.text(tr(hint))
                        .text_size(12)
                        .text_color(t.danger)
                        .w_fill();
                }
            } else {
                ui.text(language::argument_preview(values.len()))
                    .text_size(12)
                    .muted()
                    .w_fill();
            }
            if values.is_empty() {
                variables(ui, draft);
                return;
            }
            let available = (ui.window_size().0 as i32 - 330).max(360);
            let mut rows: Vec<Vec<(usize, String, i32)>> = vec![vec![]];
            let mut remaining = available;
            for (i, v) in values.iter().enumerate() {
                let arg = display_arguments(std::slice::from_ref(v));
                let width = (arg
                    .chars()
                    .map(|c| if c.is_ascii() { 7 } else { 13 })
                    .sum::<i32>()
                    + 42)
                    .min(available);
                if width > remaining {
                    rows.push(vec![]);
                    remaining = available;
                }
                rows.last_mut().unwrap().push((i + 1, arg, width));
                remaining -= width + 6;
            }
            ui.column()
                .w_fill()
                .h((rows.len().min(4) * 25) as i32)
                .children(|ui| {
                    ui.list(rows.len()).row_height(25).fill().show(|ui, i| {
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            for (n, arg, width) in &rows[i] {
                                ui.row()
                                    .w(*width)
                                    .h(22)
                                    .px(6)
                                    .items_center()
                                    .gap(5)
                                    .bg(t.surface)
                                    .rounded(6)
                                    .border(1, t.border)
                                    .children(|ui| {
                                        ui.text(n.to_string())
                                            .text_size(12)
                                            .text_color(crate::accent_text(t))
                                            .mono();
                                        ui.text(arg)
                                            .mono()
                                            .text_size(12)
                                            .w_fill()
                                            .truncate()
                                            .tooltip(arg);
                                    });
                            }
                        });
                    });
                });
            variables(ui, draft);
        });
}

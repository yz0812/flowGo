use super::{
    Application, Draft, Manager, Preferences, Profiles, Variable, arguments, display_arguments,
};
use crate::settings::{LaunchTab, SettingEvent, Status, divider, manager::badge, sources::section};
use cpui::{Color, FileDialog, Ui};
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
    fn list(&mut self, ui: &mut Ui<'_>, p: &Preferences, locked: bool) {
        let t = ui.theme();
        let owner = self.draft.profile.application.clone();
        let mut entries = p.profiles_for(&owner).collect::<Vec<_>>();
        entries.sort_by_key(|(id, v)| (!p.favorite(id), &v.name));
        let title = format!("独立启动配置（{} 项）", entries.len());
        section(
            ui,
            &title,
            "可为同一程序配置多组参数与触发别名",
            |ui| {
                if entries.is_empty() {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(44)
                        .items_center()
                        .children(|ui| {
                            ui.text("填写下方表单以创建首个配置。")
                                .text_size(12)
                                .muted();
                        });
                    return;
                }
                ui.column()
                    .w_fill()
                    .h((entries.len().min(3) * 54) as i32)
                    .children(|ui| {
                        ui.list(entries.len()).fill().row_height(54).show(|ui, i| {
                            let (id, v) = entries[i];
                            let editing = Some(id) == self.draft.id.as_deref();
                            let aliases = p.aliases_for(id).collect::<Vec<_>>().join("、");
                            let detail = format!(
                                "{} 个参数 · {} · {}",
                                v.arguments.len(),
                                if aliases.is_empty() {
                                    "无别名".into()
                                } else {
                                    format!("别名 {aliases}")
                                },
                                if v.independent {
                                    "启动列表单独显示"
                                } else {
                                    "可从操作菜单启动"
                                }
                            );
                            ui.column().w_fill().children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .h(53)
                                    .px(14)
                                    .gap(7)
                                    .items_center()
                                    .when(editing, |c| c.bg(t.secondary))
                                    .children(|ui| {
                                        ui.column().w_fill().gap(3).children(|ui| {
                                            ui.row().w_fill().items_center().gap(6).children(
                                                |ui| {
                                                    ui.text(&v.name)
                                                        .font_semibold()
                                                        .text_size(13)
                                                        .truncate()
                                                        .tooltip(&v.name);
                                                    if editing {
                                                        tag(ui, "正在编辑");
                                                    }
                                                    if ui.window_size().0 >= 900. {
                                                        tag(
                                                            ui,
                                                            if v.independent {
                                                                "单独显示"
                                                            } else {
                                                                "不单独显示"
                                                            },
                                                        );
                                                        if p.favorite(id) {
                                                            tag(ui, "已收藏");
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
                                        if ui.button("编辑").outline().clicked() {
                                            self.replace(Draft::edit(id, v, p, false));
                                        }
                                        if ui.button("复制").outline().disabled(locked).clicked()
                                        {
                                            self.replace(Draft::edit(id, v, p, true));
                                        }
                                        if ui.button("删除").outline().disabled(locked).clicked()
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
                    ui.text("应用已变化，请重新选择。")
                        .w_fill()
                        .text_color(t.danger);
                }
                if ui.button("返回应用管理").outline().clicked() {
                    event = Some(SettingEvent::CancelLaunch);
                }
                if ui.button("新建配置").primary().disabled(locked).clicked()
                    && let Some(app) = app
                {
                    self.replace(Draft::new(app, p));
                }
            });
        divider(ui);
        ui.key(("launch-page", self.tab, self.draft.id.clone()), |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(12).gap(11).children(|ui| {
                    if self.tab == LaunchTab::Basic {
                        self.list(ui, p, s.read_only);
                    } else if self.tab==LaunchTab::Environment {
                        warning(ui,"环境变量只对本次启动的新进程生效，不修改系统或用户环境。普通变量明文保存在本机，请勿填写密钥、令牌或密码。");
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
                                            || "新建启动配置".into(),
                                            |v| format!("编辑启动配置 · {}", v.name),
                                        );
                                    ui.text(&title)
                                        .text_size(13)
                                        .font_semibold()
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&title);
                                    ui.segmented(&mut self.tab).children(|g| {
                                        g.item(LaunchTab::Basic, "基本与参数");
                                        g.item(LaunchTab::Environment, "进程环境");
                                        g.item(LaunchTab::Policy,"窗口与权限");
                                    });
                                });
                            divider(ui);
                            match self.tab{
                                LaunchTab::Basic=>self.draft.basic(ui),LaunchTab::Environment=>self.draft.environment(ui),LaunchTab::Policy=>self.draft.policy(ui)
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
            .h(56)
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
                    let warning = format!("删除“{}”及其别名、收藏与历史？", v.name);
                    ui.text(self.error.as_ref().unwrap_or(&warning))
                        .w_fill()
                        .text_size(12)
                        .text_color(t.danger)
                        .line_clamp(2);
                    if ui.button("取消删除").outline().clicked() {
                        self.delete = None;
                        self.error = None;
                    }
                    if ui
                        .button("确认删除")
                        .danger()
                        .disabled(s.read_only)
                        .clicked()
                    {
                        event = Some(SettingEvent::DeleteLaunch);
                    }
                    return;
                }
                let note = if s.read_only {
                    "只读模式，无法保存或测试。"
                } else if locked {
                    "当前应用不可用，请重新核对来源。"
                } else {
                    "测试只运行本次草稿，不自动保存。"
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
                        t.accent
                    })
                    .tooltip(msg);
                if ui.button("测试启动").outline().disabled(locked).clicked() {
                    event = Some(SettingEvent::TestLaunch);
                }
                if ui.button("取消").outline().clicked() {
                    event = Some(SettingEvent::CancelLaunch);
                }
                if ui.button("保存").primary().disabled(locked).clicked() {
                    event = Some(SettingEvent::SaveLaunch);
                }
            });
        event
    }
}
fn tag(ui: &mut Ui<'_>, text: &str) {
    let t = ui.theme();
    ui.row()
        .bg(t.surface)
        .rounded(4)
        .px(5)
        .py(2)
        .children(|ui| {
            ui.text(text).text_size(11).text_color(t.accent);
        });
}
fn header(ui: &mut Ui<'_>, app: &Application, p: &Preferences) {
    let name = app.display(p);
    badge(ui, &name, 36);
    ui.column().w_fill().gap(3).children(|ui| {
        let title = format!("启动配置 · {name}");
        ui.text(&title)
            .font_bold()
            .text_size(17)
            .w_fill()
            .truncate()
            .tooltip(&title);
        let mut label = app.program.display().to_string();
        if !app.metadata.version.is_empty() {
            label.push_str(&format!(" · 版本 {}", app.metadata.version));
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
    let dark = ui.theme().is_dark();
    let (bg, fg, edge) = if dark {
        (0x422f14, 0xffda94, 0x835e24)
    } else {
        (0xfff4e0, 0x894509, 0xecd0a0)
    };
    ui.row()
        .w_fill()
        .rounded(9)
        .border(1, Color::hex(edge))
        .bg(Color::hex(bg))
        .px(13)
        .py(9)
        .children(|ui| {
            ui.text(msg)
                .w_fill()
                .text_size(12)
                .text_color(Color::hex(fg));
        });
}

fn input(ui: &mut Ui<'_>, label: &str, text: &mut String, hint: &str) {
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
        let gap = if self.profile.dynamic { 6 } else { 10 };
        ui.column().w_fill().px(14).py(gap + 2).gap(gap).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                input(ui, "显示名称", &mut self.profile.name, "例如 项目甲工作区");
                input(
                    ui,
                    "触发别名",
                    &mut self.aliases,
                    "可选，多个别名用逗号分隔",
                );
            });
            ui.row().w_fill().gap(16).items_center().children(|ui| {
                ui.checkbox(&mut self.profile.independent, "在启动列表单独显示");
                ui.checkbox(&mut self.favorite, "加入收藏");
            });
            ui.column().w_fill().gap(4).children(|ui| {
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text("启动参数").text_size(12).muted().w_fill();
                    ui.checkbox(&mut self.profile.dynamic, "启用动态参数");
                });
                ui.text_input(&mut self.args)
                    .aria_label("启动参数")
                    .placeholder("可选，使用双引号保留空格")
                    .w_fill();
            });
            preview(ui, self);
            if self.profile.dynamic && (self.args.contains("{clipboard}") || self.args.contains("{env:")) {
                warning(ui,"运行时会把值传给目标程序。请勿传入密码、令牌或其他敏感内容。隐私模式不读取剪贴板。");
            }
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text("工作目录（可选）").text_size(12).muted();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text_input(&mut self.cwd)
                        .w_fill()
                        .aria_label("工作目录")
                        .placeholder("选择本机目录");
                    if ui.button("浏览").outline().clicked() {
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
            WindowMode::Smart => "有参数、工作目录或环境设置时优先新开，配置归属不明时先选择窗口。",
            WindowMode::New => "每次都请求新建窗口。部分应用可能会复用已有窗口。",
            WindowMode::Recent => "优先切换到最近使用的匹配窗口。没有窗口时请求新建。",
            WindowMode::Choose => "先显示窗口列表，可按标题或已知项目路径筛选。",
            WindowMode::Only => "只切换已有窗口。没有窗口时停止，不启动新进程。",
        };
        settings_row(ui, "已有窗口", help, 71, |ui| {
            ui.select(
                &mut policy.mode,
                &[
                    (WindowMode::Smart, "智能（推荐）"),
                    (WindowMode::New, "始终尝试新建"),
                    (WindowMode::Recent, "优先激活最近窗口"),
                    (WindowMode::Choose, "显示窗口选择器"),
                    (WindowMode::Only, "仅激活"),
                ],
            )
            .w(210)
            .aria_label("已有窗口");
        });
        divider(ui);
        settings_row(
            ui,
            "新窗口状态",
            "仅请求更改新窗口状态，实际表现由应用决定。",
            71,
            |ui| {
                ui.segmented(&mut policy.state).children(|g| {
                    g.item(WindowState::Default, "应用默认");
                    g.item(WindowState::Minimized, "最小化");
                    g.item(WindowState::Maximized, "最大化");
                });
            },
        );
        divider(ui);
        settings_row(
            ui,
            "启动权限",
            "开启后将以管理员身份启动该配置对应的程序。",
            65,
            |ui| {
                ui.text("以管理员身份启动").text_size(13).font_medium();
                ui.switch(&mut policy.administrator, "")
                    .aria_label("以管理员身份启动");
            },
        );
        ui.column().px(16).w_fill().children(|ui| {
            warning(
                ui,
                policy
                    .validate(&self.profile.environment)
                    .err()
                    .unwrap_or("需经 Windows 确认，取消即停止。管理员启动不能覆盖进程环境。"),
            );
            ui.row().h(16).children(|_| {});
        });
    }

    fn environment(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let env = &mut self.profile.environment;
        ui.row()
            .w_fill()
            .px(14)
            .py(11)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text("继承父进程环境").text_size(13).font_semibold();
                    ui.text("先继承 flowGo 的环境，再应用以下覆盖和移除操作。")
                        .text_size(12)
                        .muted()
                        .w_fill();
                });
                ui.switch(&mut env.inherit, "").aria_label("继承父进程环境");
            });
        divider(ui);
        ui.column().w_fill().px(14).py(10).gap(7).children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text("普通变量（添加 / 覆盖 / 移除）")
                    .text_size(13)
                    .font_semibold();
                if ui.window_size().0 >= 900. {
                    ui.text("仅适合非敏感信息").text_size(12).muted();
                }
                ui.spacer();
                if ui
                    .button("添加变量")
                    .outline()
                    .disabled(env.variables.len() >= 64)
                    .clicked()
                {
                    env.variables.push(Variable {
                        name: String::new(),
                        value: Some(String::new()),
                    });
                }
            });
            let mut remove = None;
            for (i, var) in env.variables.iter_mut().enumerate() {
                ui.key(("launch-var", i), |ui| {
                    ui.row().w_fill().gap(7).items_center().children(|ui| {
                        let wide = ui.window_size().0 >= 900.;
                        ui.text_input(&mut var.name)
                            .placeholder("变量名")
                            .aria_label(format!("变量名 {}", i + 1))
                            .w(if wide { 174 } else { 109 });
                        if let Some(value) = &mut var.value {
                            ui.text_input(value)
                                .placeholder("变量值")
                                .aria_label(format!("变量值 {}", i + 1))
                                .w_fill();
                        } else {
                            ui.row()
                                .w_fill()
                                .h(30)
                                .px(8)
                                .bg(t.muted)
                                .rounded(6)
                                .items_center()
                                .children(|ui| {
                                    ui.text("从新进程环境中移除")
                                        .muted()
                                        .text_size(12)
                                        .w_fill()
                                        .truncate();
                                });
                        }
                        let mut unset = var.value.is_none();
                        ui.select(&mut unset, &[(false, "覆盖或新增"), (true, "移除变量")])
                            .w(140)
                            .aria_label(format!("变量操作 {}", i + 1));
                        if unset {
                            var.value = None;
                        } else {
                            var.value.get_or_insert_with(String::new);
                        }
                        if ui.button("删除").outline().clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                env.variables.remove(i);
            }
            if let Err(msg) = env.validate() {
                ui.text(msg).text_color(t.danger).text_size(12).w_fill();
            }
        });
        divider(ui);
        ui.column().w_fill().px(14).py(11).gap(7).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text("PATH 路径追加（可选）")
                    .font_semibold()
                    .text_size(13);
                ui.spacer();
                ui.text("多个本机目录用英文分号分隔").text_size(12).muted();
            });
            ui.row().w_fill().gap(12).children(|ui| {
                input(ui, "PATH 前置目录", &mut self.prepend, "可选");
                input(ui, "PATH 后置目录", &mut self.append, "可选");
            });
        });
    }
}

fn variables(ui: &mut Ui<'_>, draft: &mut Draft) {
    if !draft.profile.dynamic {
        return;
    }
    divider(ui);
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text("插入变量").text_size(12).muted();
        ui.select(&mut draft.variable, template::VARIABLES)
            .w_fill()
            .aria_label("插入变量");
        if ui
            .button("插入")
            .outline()
            .tooltip("追加为一个独立参数")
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
                ui.text("参数无法解析，请检查长度和双引号。")
                    .text_size(12)
                    .text_color(t.danger);
                return;
            };
            if draft.profile.dynamic {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    ui.text(format!("结构化参数预览（共 {} 项）", values.len()))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    ui.text("运行时按项替换一次，缺少值时停止。")
                        .text_size(12)
                        .muted();
                });
                if let Err(hint) = template::validate(&values) {
                    ui.text(hint).text_size(12).text_color(t.danger).w_fill();
                }
            } else {
                ui.text(format!(
                    "结构化参数预览（保留空格与引号路径，共 {} 项）",
                    values.len()
                ))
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
                                            .text_size(11)
                                            .text_color(t.accent)
                                            .mono();
                                        ui.text(arg)
                                            .mono()
                                            .text_size(11)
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

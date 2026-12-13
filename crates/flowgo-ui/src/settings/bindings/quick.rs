use super::{Application, Preferences};
use crate::settings::{divider, settings_row, sources::section};
use cpui::{Color, Ui};
use flowgo_core::quick::{Grant, QuickTarget, Trigger};

#[derive(PartialEq, Eq, Clone, Copy)]
enum Mode {
    Manual,
    Delay,
    Immediate,
}

pub(super) struct Options {
    original: Option<Grant>,
    previous_target: Option<String>,
    pub(super) parameters: bool,
    mode: Mode,
    delay: String,
    consent: Option<QuickTarget>,
}

impl Options {
    pub(super) fn new(saved: Option<&Grant>, target: Option<&String>) -> Self {
        let (mode, ms) = match saved.map(|v| v.trigger) {
            Some(Trigger::Immediate) => (Mode::Immediate, Trigger::DEFAULT_MS),
            Some(Trigger::Delay(ms)) => (Mode::Delay, ms),
            None => (Mode::Manual, Trigger::DEFAULT_MS),
        };
        Self {
            original: saved.cloned(),
            previous_target: target.cloned(),
            parameters: target.is_some(),
            mode,
            delay: ms.to_string(),
            consent: saved.map(|v| v.target.clone()),
        }
    }

    pub(super) fn apply(
        &self,
        name: &str,
        p: &mut Preferences,
        apps: &[Application],
    ) -> Result<(), String> {
        if p.quick_aliases.get(name) != self.original.as_ref() {
            return Err("极速执行授权已变化，请重新打开绑定。".into());
        }
        if p.parameter_aliases.get(name) != self.previous_target.as_ref() {
            return Err("空格传参设置已变化，请重新打开绑定。".into());
        }
        if self.parameters {
            let id = p.parameter_target(name, apps)?.to_owned();
            p.quick_aliases.remove(name);
            p.parameter_aliases.insert(name.into(), id);
            return Ok(());
        }
        p.parameter_aliases.remove(name);
        let trigger = match self.mode {
            Mode::Manual => {
                p.quick_aliases.remove(name);
                return Ok(());
            }
            Mode::Immediate => Trigger::Immediate,
            Mode::Delay => Trigger::Delay(
                self.delay
                    .parse::<u16>()
                    .ok()
                    .filter(|ms| Trigger::RANGE.contains(ms))
                    .ok_or("请输入 100 到 10000 之间的整数毫秒数。")?,
            ),
        };
        let target = p.quick_target(name, apps)?;
        if self.consent.as_ref() != Some(&target) {
            return Err("请核对目标并勾选自动执行授权。".into());
        }
        let grant = Grant { target, trigger };
        if !p.grant_valid(name, &grant) {
            return Err("存在前缀冲突，请选择延迟执行或手动回车。".into());
        }
        p.quick_aliases.insert(name.into(), grant);
        Ok(())
    }

    pub(super) fn fields(
        &mut self,
        ui: &mut Ui<'_>,
        name: &str,
        p: &Preferences,
        apps: &[Application],
    ) {
        let available = p.parameter_target(name, apps).is_ok();
        if available || self.previous_target.is_some() {
            section(ui, "空格传参", "单个别名的参数模式", |ui| {
                settings_row(
                    ui,
                    "空格后输入临时参数",
                    &format!("输入 {name} 加空格，按回车运行一次。"),
                    60,
                    |ui| {
                        let disabled = !available && !self.parameters;
                        ui.switch(&mut self.parameters, "")
                            .aria_label("空格后输入临时参数")
                            .disabled(disabled);
                    },
                );
                if self.parameters {
                    divider(ui);
                    hint(
                        ui,
                        if available {
                            "仅传给当前程序，不会自动启动。"
                        } else {
                            "目标已不可用，请关闭空格传参或重新核对绑定。"
                        },
                    );
                }
            });
        }
        let current = p.quick_target(name, apps);
        let longer = p.longer_alias(name);
        let blocked = self.parameters || current.is_err();
        if blocked
            || (self.mode == Mode::Immediate && longer.is_some())
            || self
                .consent
                .as_ref()
                .is_some_and(|t| current.as_ref().ok() != Some(t))
        {
            self.mode = Mode::Manual;
            self.consent = None;
        }
        let t = ui.theme();
        let narrow = ui.window_size().0 < 870.;
        let hint_text = if self.parameters {
            "空格传参需要手动确认"
        } else {
            "仅对当前别名生效"
        };
        section(ui, "极速执行", hint_text, |ui| {
            let before = self.mode;
            settings_row(
                ui,
                "触发方式",
                if narrow {
                    ""
                } else if self.parameters {
                    "空格传参开启时仅支持手动回车运行"
                } else {
                    "精确匹配唯一目标时的运行方式"
                },
                60,
                |ui| {
                    ui.segmented(&mut self.mode).children(|g| {
                        g.item(Mode::Manual, "手动回车");
                        g.item(Mode::Delay, "延迟执行").disabled(blocked);
                        g.item(Mode::Immediate, "立即执行")
                            .disabled(blocked || longer.is_some());
                    });
                },
            );
            if before != self.mode {
                self.consent = None;
            }
            if self.parameters {
                divider(ui);
                ui.row()
                    .w_fill()
                    .px(14)
                    .h(36)
                    .items_center()
                    .bg(t.muted)
                    .children(|ui| {
                        ui.text("关闭空格传参后可设置极速执行。")
                            .text_size(12)
                            .muted();
                    });
                return;
            }
            if let Err(reason) = current.as_ref() {
                hint(ui, reason);
            } else if let Some(alias) = longer {
                hint(ui, &format!("存在更长别名 {alias}，可使用延迟执行。"));
            }
            divider(ui);
            let manual = self.mode == Mode::Manual;
            settings_row(
                ui,
                "等待时间",
                "停止键入后等待 100 至 10000 毫秒再启动目标",
                54,
                |ui| {
                    ui.text_input(&mut self.delay)
                        .w(86)
                        .max_length(5)
                        .aria_label("等待时间（毫秒）")
                        .disabled(self.mode != Mode::Delay);
                    ui.text("毫秒").muted().text_size(12);
                },
            );
            divider(ui);
            settings_row(
                ui,
                "中断与取消",
                "输入其他字符、切换目标、失焦或按 Esc 可取消。",
                52,
                |_| {},
            );
            divider(ui);
            hint(
                ui,
                "仅限直接键入。粘贴、输入法组合、预填、带参数或提权的目标不会自动运行。",
            );
            ui.column().w_fill().px(14).pb(12).children(|ui| {
                ui.row()
                    .w_fill()
                    .min_h(38)
                    .items_center()
                    .gap(8)
                    .px(10)
                    .bg(t.muted)
                    .rounded(8)
                    .children(|ui| {
                        let mut allow = self.consent.is_some();
                        ui.checkbox(&mut allow, "允许此别名自动执行当前目标")
                            .disabled(manual);
                        self.consent = if allow && !manual { current.ok() } else { None };
                        if !narrow {
                            ui.spacer();
                            ui.text(if manual {
                                "手动回车无需自动执行授权"
                            } else {
                                "需明确勾选才可保存非手动模式"
                            })
                            .text_size(12)
                            .muted();
                        }
                    });
            });
        });
    }
}

fn hint(ui: &mut Ui<'_>, text: &str) {
    let (bg, fg, edge) = if ui.theme().is_dark() {
        (0x422f14, 0xffda94, 0x835e24)
    } else {
        (0xfff4e0, 0x894509, 0xecd0a0)
    };
    ui.column().w_fill().px(14).py(10).children(|ui| {
        ui.row()
            .w_fill()
            .px(11)
            .py(9)
            .gap(7)
            .rounded(8)
            .border(1, Color::hex(edge))
            .bg(Color::hex(bg))
            .items_center()
            .children(|ui| {
                ui.icon(cpui::IconName::Info)
                    .size(15)
                    .text_color(Color::hex(fg));
                ui.text(text)
                    .text_size(12)
                    .text_color(Color::hex(fg))
                    .w_fill()
                    .line_clamp(2);
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Destination, Glyph, Target, applications::Health};

    #[test]
    fn consent_is_bound_to_the_reviewed_target_and_cannot_overwrite_newer_edits() {
        let id = "app:sample";
        let path = std::path::PathBuf::from(r"C:\Samples\SynthTerm.exe");
        let mut apps = [Application {
            target: Target::new(
                id,
                "示例",
                Glyph::Application,
                Destination::Program(path.clone()),
                "",
            ),
            program_id: Some(id.into()),
            program: path,
            working_dir: Default::default(),
            arguments: String::new(),
            elevated: false,
            changed: false,
            recommended: true,
            sources: vec![],
            health: Health::Available,
            metadata: Default::default(),
        }];
        let mut p = Preferences::default();
        p.aliases.insert("vm".into(), vec![id.into()]);
        let mut options = Options::new(None, None);
        options.mode = Mode::Delay;
        assert!(options.apply("vm", &mut p, &apps).is_err());
        options.consent = p.quick_target("vm", &apps).ok();
        options.delay = "0".into();
        assert!(options.apply("vm", &mut p, &apps).is_err());
        options.delay = "400".into();
        apps[0].program.set_file_name("Other.exe");
        apps[0].target.destination = Destination::Program(apps[0].program.clone());
        assert!(options.apply("vm", &mut p, &apps).is_err());
        options.consent = p.quick_target("vm", &apps).ok();
        options.apply("vm", &mut p, &apps).unwrap();
        assert_eq!(p.quick_aliases["vm"].trigger, Trigger::Delay(400));
        assert!(options.apply("vm", &mut p, &apps).is_err());
        let mut edit = Options::new(p.quick_aliases.get("vm"), None);
        edit.mode = Mode::Manual;
        edit.apply("vm", &mut p, &apps).unwrap();
        assert!(p.quick_aliases.is_empty());
        let mut space = Options::new(None, None);
        space.parameters = true;
        space.apply("vm", &mut p, &apps).unwrap();
        assert_eq!(p.parameter_aliases["vm"], id);
        assert!(space.apply("vm", &mut p, &apps).is_err());
        let mut revoke = Options::new(None, p.parameter_aliases.get("vm"));
        revoke.parameters = false;
        revoke.apply("vm", &mut p, &apps).unwrap();
        assert!(p.parameter_aliases.is_empty());
    }
}

use super::{Application, DisplayRule, DisplayRules, Preferences, Ui, date};
use crate::language::{self, tr};
use chrono::{Local, NaiveDateTime, TimeZone};
use flowgo_core::applications::{CompiledRule, Condition, SourceKind, Visibility};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    App,
    Directory,
    Glob,
    Regex,
    Publisher,
    Source,
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Destination, Glyph, Target, applications::Health};

    #[test]
    fn expiry_requires_a_real_unambiguous_local_time() {
        let stamp = expiry("2031-04-05 10:25").unwrap();
        assert_eq!(date(stamp), "2031-04-05 10:25");
        assert!(expiry("2026-02-29 12:10").is_err());
        assert!(expiry("2028-12-21 24:00").is_err());
        assert!(expiry("2028-01-21").is_err());
    }

    #[test]
    fn preview_explains_overrides_and_does_not_apply_draft() {
        let app = Application {
            metadata: Default::default(),
            target: Target::new(
                "app:test",
                "演示",
                Glyph::Application,
                Destination::Program(r"C:\Test\demo.exe".into()),
                "",
            ),
            program: r"C:\Test\demo.exe".into(),
            program_id: Some("sample".into()),
            arguments: String::new(),
            working_dir: Default::default(),
            elevated: false,
            sources: vec![],
            health: Health::Available,
            recommended: true,
            changed: false,
        };
        let apps = &[app];
        let mut state = Preferences::default();
        let mut editor = Editor {
            name: "样本".into(),
            value: "*.exe".into(),
            ..Default::default()
        };
        assert!(
            editor
                .preview(apps, &state, 1)
                .unwrap()
                .reason
                .contains("隐藏 1 项")
        );
        assert!(state.display_rules.entries().is_empty());
        state.approved_apps.insert("app:test".into());
        let preview = editor.preview(apps, &state, 1).unwrap();
        assert!(preview.hits.contains("演示") && preview.reason.contains("隐藏 0 项"));
        editor.kind = Kind::Regex;
        editor.value = "(".into();
        assert!(editor.preview(apps, &state, 1).is_err());
        editor.kind = Kind::App;
        editor.value = "app:test".into();
        editor.enabled = false;
        assert!(
            editor
                .preview(apps, &state, 1)
                .unwrap()
                .reason
                .contains("已停用")
        );
    }
}

const TYPES: [(Kind, &str); 6] = [
    (Kind::App, "应用身份"),
    (Kind::Directory, "程序目录"),
    (Kind::Glob, "文件名通配符"),
    (Kind::Regex, "文件名正则"),
    (Kind::Publisher, "发布者（公司名称）"),
    (Kind::Source, "来源"),
];

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Editor {
    pub index: Option<usize>,
    pub enabled: bool,
    pub name: String,
    kind: Kind,
    value: String,
    source: SourceKind,
    action: Visibility,
    permanent: bool,
    expires: String,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            index: None,
            enabled: true,
            name: String::new(),
            kind: Kind::Glob,
            value: String::new(),
            source: SourceKind::Folder,
            action: Visibility::Hide,
            permanent: true,
            expires: String::new(),
        }
    }
}

fn parts(c: &Condition) -> (Kind, String) {
    match c {
        Condition::Application(id) => (Kind::App, id.clone()),
        Condition::Directory(dir) => (Kind::Directory, dir.display().to_string()),
        Condition::Wildcard(pattern) => (Kind::Glob, pattern.clone()),
        Condition::Regex(expr) => (Kind::Regex, expr.clone()),
        Condition::Publisher(name) => (Kind::Publisher, name.clone()),
        Condition::Source(kind) => (Kind::Source, tr(kind.label()).into()),
    }
}

fn app_label(app: &Application, p: &Preferences) -> String {
    let target = if app.program.as_os_str().is_empty() {
        app.target.id.clone()
    } else {
        app.program.display().to_string()
    };
    format!("{} · {target}", app.display(p))
}

pub(super) fn labels(
    c: &Condition,
    apps: &[Application],
    p: &Preferences,
) -> (&'static str, String) {
    let (kind, mut text) = parts(c);
    if kind == Kind::App
        && let Some(a) = apps.iter().find(|a| a.target.id == text)
    {
        text = app_label(a, p);
    }
    (tr(TYPES.iter().find(|t| t.0 == kind).unwrap().1), text)
}

pub(super) struct Preview {
    pub rules: DisplayRules,
    pub hits: String,
    pub reason: String,
    pub expires_at: Option<u64>,
}

fn expiry(text: &str) -> Result<u64, &'static str> {
    let error = tr("请输入有效的本地时间，格式为 YYYY-MM-DD HH:MM");
    let dt = NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M").map_err(|_| error)?;
    if dt.format("%Y-%m-%d %H:%M").to_string() != text.trim() {
        return Err(error);
    }
    let stamp = Local
        .from_local_datetime(&dt)
        .single()
        .ok_or(error)?
        .timestamp();
    stamp.try_into().map_err(|_| error)
}

impl Editor {
    pub fn load(index: usize, rule: &DisplayRule) -> Self {
        let (kind, value) = parts(&rule.condition);
        Self {
            index: Some(index),
            name: rule.name.clone(),
            enabled: rule.enabled,
            kind,
            value,
            action: rule.action,
            source: match rule.condition {
                Condition::Source(kind) => kind,
                _ => SourceKind::Folder,
            },
            permanent: rule.expires.is_none(),
            expires: rule.expires.map(date).unwrap_or_default(),
        }
    }

    pub fn preview(
        &self,
        apps: &[Application],
        p: &Preferences,
        stamp: u64,
    ) -> Result<Preview, &'static str> {
        let value = self.value.trim();
        let condition = match self.kind {
            Kind::App if value.is_empty() => return Err(tr("请选择应用")),
            Kind::App => Condition::Application(value.into()),
            Kind::Source => Condition::Source(self.source),
            Kind::Directory => Condition::Directory(value.into()),
            Kind::Glob => Condition::Wildcard(value.into()),
            Kind::Regex => Condition::Regex(value.into()),
            Kind::Publisher => Condition::Publisher(value.into()),
        };
        let expires = if self.permanent {
            None
        } else {
            Some(expiry(&self.expires)?)
        };
        let rule = CompiledRule::try_from(DisplayRule {
            name: self.name.trim().into(),
            condition,
            action: self.action,
            expires,
            enabled: self.enabled,
        })
        .map_err(tr)?;
        let index = self.index.unwrap_or(p.display_rules.entries().len());
        let mut next = p.clone();
        next.display_rules = p.display_rules.with_rule(self.index, rule).map_err(tr)?;
        let candidate = &next.display_rules.entries()[index];
        let mut matches = 0;
        let mut effective = 0;
        let mut examples = Vec::new();
        for app in apps.iter().filter(|a| candidate.matches(a)) {
            matches += 1;
            if app.decision(&next, stamp).1 == Some(index) {
                effective += 1;
            }
            if examples.len() < 4 {
                examples.push(app.display(p));
            }
        }
        let summary = if examples.is_empty() {
            tr("当前没有匹配项").into()
        } else {
            examples.join(" · ")
        };
        let reason = if expires.is_some_and(|end| end <= stamp) {
            tr("规则已到期，可修改到期时间或勾选永久有效。").to_owned()
        } else if !self.enabled {
            tr("规则已停用，启用后才会影响启动列表。").to_owned()
        } else {
            let verb = if self.action == Visibility::Hide {
                tr("隐藏")
            } else {
                tr("显示")
            };
            let kind = TYPES.iter().find(|t| t.0 == self.kind).unwrap().1;
            language::rule_effect(tr(kind), verb, effective)
        };
        Ok(Preview {
            expires_at: expires.filter(|&end| end > stamp),
            rules: next.display_rules,
            hits: language::rule_preview(matches, &summary),
            reason,
        })
    }

    fn target(&mut self, ui: &mut Ui<'_>, apps: &[Application], p: &Preferences) {
        match self.kind {
            Kind::App => {
                let mut choices = vec![(String::new(), tr("请选择应用").to_owned())];
                choices.extend(apps.iter().map(|a| (a.target.id.clone(), app_label(a, p))));
                if !choices.iter().any(|(id, _)| id == &self.value) {
                    choices.push((self.value.clone(), tr("原应用不在本机列表中").into()));
                }
                ui.select(&mut self.value, &choices)
                    .w_fill()
                    .aria_label(tr("匹配应用"));
            }
            Kind::Source => {
                let choices: Vec<_> = SourceKind::SWITCHES
                    .into_iter()
                    .filter(|k| !matches!(k, SourceKind::ControlPanel | SourceKind::System))
                    .chain([SourceKind::Folder, SourceKind::Manual, SourceKind::Legacy])
                    .map(|k| (k, tr(k.label())))
                    .collect();
                ui.select(&mut self.source, &choices)
                    .w_fill()
                    .aria_label(tr("匹配来源"));
            }
            _ => {
                let hint = match self.kind {
                    Kind::Directory => tr("D:\\Tools\\项目甲（含子目录）"),
                    Kind::Glob => "*_tmp.exe",
                    Kind::Regex => r"^tool_[0-9]+\.exe$",
                    _ => tr("文件中的公司名称，未经签名验证"),
                };
                ui.text_input(&mut self.value)
                    .w_fill()
                    .max_length(if self.kind == Kind::Directory {
                        1024
                    } else {
                        256
                    })
                    .placeholder(hint)
                    .aria_label(tr("匹配表达式"));
            }
        }
    }

    pub fn fields(&mut self, ui: &mut Ui<'_>, apps: &[Application], p: &Preferences) {
        ui.row().w_fill().gap(14).children(|ui| {
            field(ui, tr("规则名称"), |ui| {
                ui.text_input(&mut self.name)
                    .w_fill()
                    .max_length(48)
                    .placeholder(tr("例如 隐藏构建临时工具"))
                    .aria_label(tr("规则名称"));
            });
            field(ui, tr("规则类型"), |ui| {
                if ui
                    .select(&mut self.kind, &TYPES.map(|(key, label)| (key, tr(label))))
                    .w_fill()
                    .aria_label(tr("规则类型"))
                    .changed()
                {
                    self.value.clear();
                }
            });
        });
        ui.row().w_fill().gap(14).children(|ui| {
            field(ui, tr("匹配表达式 / 目标"), |ui| {
                ui.key(self.kind as usize, |ui| self.target(ui, apps, p));
            });
            field(ui, tr("规则操作"), |ui| {
                ui.select(
                    &mut self.action,
                    &[
                        (Visibility::Hide, tr("隐藏（从启动列表移除）")),
                        (Visibility::Show, tr("显示（仍需通过入口检查）")),
                    ],
                )
                .w_fill()
                .aria_label(tr("规则操作"));
            });
        });
        field(ui, tr("到期时间（本机时间）"), |ui| {
            ui.row().w_fill().gap(10).items_center().children(|ui| {
                ui.text_input(&mut self.expires)
                    .w_fill()
                    .max_length(16)
                    .placeholder("YYYY-MM-DD HH:MM")
                    .aria_label(tr("到期时间"))
                    .disabled(self.permanent);
                ui.checkbox(&mut self.permanent, tr("永久有效"));
            });
        });
    }
}

fn field(ui: &mut Ui<'_>, title: &str, body: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(3).children(|ui| {
        ui.text(title).text_size(12).font_semibold();
        body(ui);
    });
}

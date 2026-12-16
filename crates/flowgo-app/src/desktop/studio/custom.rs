//! Typed local actions. Saved templates cannot grant permissions or invoke other templates.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Destination {
    #[default]
    Clipboard,
    Rename,
    SmartPaste,
    Extension,
    Program,
    Command,
    Workflow,
    Open,
    Website,
    Insert,
    Shortcut,
    Keys,
}
impl Destination {
    fn label(self) -> &'static str {
        match self {
            Self::Clipboard => l("复制文本", "Copy text"),
            Self::Rename => l("改名草稿", "Rename draft"),
            Self::SmartPaste => l("智能粘贴原文", "Smart paste input"),
            Self::Program => l("程序 / 配置", "App / profile"),
            Self::Command => l("固定命令 / 脚本配置", "Fixed command / script profile"),
            Self::Workflow => l("工作空间", "Workspace"),
            Self::Open => l("打开文件或目录", "Open file or folder"),
            Self::Website => l("打开 HTTPS", "Open HTTPS"),
            Self::Insert => l("输入文本", "Insert text"),
            Self::Keys => l("模拟快捷键", "Send shortcut"),
            Self::Shortcut => l("编辑快捷键", "Edit shortcut"),
            Self::Extension => l("扩展输入", "Extension input"),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Action {
    template: String,
    target: Destination,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    dependency: String,
}
#[derive(PartialEq, Eq)]
pub(super) struct Preview {
    text: String,
    steps: Vec<Step>,
    command: Option<workspace::Launch>,
}
fn shortcut(key: &str) -> bool {
    matches!(key, "Ctrl+A" | "Ctrl+C" | "Ctrl+Home")
}
fn website(value: &str) -> R<String> {
    if value.len() > 4096
        || value.chars().any(char::is_control)
        || !value.starts_with("https://")
        || value.contains('\\')
    {
        return Err(bad());
    }
    let url = url::Url::parse(value).map_err(|_| bad())?;
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(bad());
    }
    Ok(url.to_string())
}

impl Action {
    pub(super) fn needs_chord(&self) -> bool {
        self.target == Destination::Keys
    }
    fn validate(&self) -> R<()> {
        if self.template.len() > 4096 || self.template.contains('\0') || self.dependency.len() > 512
        {
            return Err(bad());
        }
        if self.needs_chord() && windows::tasks::Chord::parse(&self.dependency).is_none() {
            return Err(l("请输入一组有效的快捷键，不能使用系统切换、关闭或连续按键。","Enter one valid shortcut. System switching, close shortcuts and sequences are unavailable.").into());
        }
        if self.target == Destination::Shortcut && !shortcut(&self.dependency) {
            return Err(bad());
        }
        if matches!(
            self.target,
            Destination::Command | Destination::Open | Destination::Shortcut | Destination::Keys
        ) {
            return self.template.is_empty().then_some(()).ok_or_else(bad);
        }
        if self.template.trim().is_empty()
            && !matches!(self.target, Destination::Workflow | Destination::Program)
        {
            return Err(bad());
        }
        let mut rest = self.template.as_str();
        while let Some((prefix, tail)) = rest.split_once('{') {
            let (key, next) = tail.split_once('}').ok_or_else(bad)?;
            if prefix.contains('}')
                || !matches!(
                    key,
                    "n" | "name"
                        | "filename"
                        | "stem"
                        | "path"
                        | "folder"
                        | "parent"
                        | "ext"
                        | "bytes"
                        | "text"
                        | "input"
                        | "selection"
                        | "query"
                        | "url"
                        | "date"
                        | "time"
                )
            {
                return Err(bad());
            }
            rest = next;
        }
        if rest.contains('}') {
            return Err(bad());
        }
        if self.target == Destination::Website {
            let host = self
                .template
                .strip_prefix("https://")
                .ok_or_else(bad)?
                .split(['/', '?', '#'])
                .next()
                .ok_or_else(bad)?;
            if host.is_empty() || host.contains(['{', '}', '@']) {
                return Err(bad());
            }
            website(&self.template)?;
        }
        Ok(())
    }
    fn expand(&self, hits: &[Hit], input: &str) -> R<String> {
        self.validate()?;
        if hits.len() > 250 || input.len() > 32768 {
            return Err(bad());
        }
        if self.target == Destination::Open {
            let [hit] = hits else { return Err(bad()) };
            return Ok(hit.path.to_str().ok_or_else(bad)?.to_owned());
        }
        if self.template.is_empty() {
            return Ok(String::new());
        }
        let missing = || {
            l(
                "请补充本次输入或重新选择文件。",
                "Supply text or select the required files.",
            )
            .to_string()
        };
        let mut out = String::new();
        let now = chrono::Local::now();
        for i in 0..hits.len().max(1) {
            if i != 0 {
                out.push('\n');
            }
            let hit = || hits.get(i).ok_or_else(missing);
            let mut rest = self.template.as_str();
            while let Some((prefix, tail)) = rest.split_once('{') {
                out.push_str(prefix);
                let (key, next) = tail.split_once('}').ok_or_else(bad)?;
                match key {
                    "text" | "input" | "selection" | "query" | "url" if input.trim().is_empty() => {
                        return Err(missing());
                    }
                    "text" | "input" | "selection" | "query" => out.push_str(input),
                    "url" => out.push_str(&flowgo_core::launch::template::url_component(input)),
                    "date" => out.push_str(&now.format("%Y-%m-%d").to_string()),
                    "time" => out.push_str(&now.format("%H:%M").to_string()),
                    "n" => out.push_str(&format!("{:02}", i + 1)),
                    "bytes" if !hit()?.entry.directory => {
                        out.push_str(&hit()?.entry.size.to_string())
                    }
                    "path" => out.push_str(hit()?.path.to_str().ok_or_else(bad)?),
                    "name" | "filename" => out.push_str(
                        hit()?
                            .path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .ok_or_else(bad)?,
                    ),
                    "stem" => out.push_str(
                        hit()?
                            .path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .ok_or_else(bad)?,
                    ),
                    "ext" => out.push_str(
                        hit()?
                            .path
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default(),
                    ),
                    "folder" | "parent" => out.push_str(
                        hit()?
                            .path
                            .parent()
                            .and_then(Path::to_str)
                            .ok_or_else(bad)?,
                    ),
                    _ => return Err(bad()),
                }
                if out.len() > 32768 {
                    return Err(bad());
                }
                rest = next;
            }
            out.push_str(rest);
            if out.len() > 32768 {
                return Err(bad());
            }
        }
        if out.trim().is_empty() {
            return Err(bad());
        }
        if self.target == Destination::Website {
            return website(&out);
        }
        if self.target == Destination::Rename {
            if hits.is_empty() {
                return Err(missing());
            }
            workspace::moves(
                &hits.iter().map(|h| h.path.clone()).collect::<Vec<_>>(),
                &out,
                None,
            )
            .map_err(|i| {
                format!(
                    "{} {i} · {}",
                    l("第", "Row"),
                    l("改名冲突或名称无效", "Invalid name or rename conflict")
                )
            })?;
        }
        Ok(out)
    }
}

fn chord_preview(program: &str, id: &str) -> R<String> {
    let label = format!("{program} · {id}");
    if program.chars().any(char::is_control)
        || !flowgo_core::clipboard::safe_text(&label)
        || library::redact(&label) != label
    {
        return Err(l(
            "无法完整显示目标，已禁用发送。",
            "Cannot display the full target. Sending disabled.",
        )
        .into());
    }
    Ok(label)
}

impl Studio {
    fn resolve_action(&self, d: &Desktop, action: &Action, run: bool) -> R<Preview> {
        action.validate()?;
        let id = &action.dependency;
        let mut steps = vec![];
        let mut command = None;
        match action.target {
            Destination::Keys => {
                let parsed = windows::tasks::Chord::parse(id);
                if parsed.is_some()
                    && flowgo_core::hotkeys::HotkeySlot::ALL
                        .into_iter()
                        .filter_map(|slot| d.prefs.hotkey_chord(slot))
                        .any(|chord| windows::tasks::Chord::parse(&chord.label()) == parsed)
                {
                    return Err(l(
                        "不能使用 flowGo 当前的唤醒快捷键。",
                        "Choose a different shortcut from the launcher hotkey.",
                    )
                    .into());
                }
                if run
                    && (self
                        .chord_target
                        .as_ref()
                        .is_none_or(|target| target.expired())
                        || d.hotkey.paused()
                        || d.read_only
                        || d.prefs.private)
                {
                    return Err(l(
                        "请先保存并绑定到手势，从原应用触发后再确认。",
                        "Save and bind to a gesture, then trigger from the original app.",
                    )
                    .into());
                }
            }
            Destination::Program => {
                let dynamic = !action.template.is_empty();
                d.workspace_template(id, dynamic).ok_or_else(bad)?;
                steps.push(Step {
                    id: id.clone(),
                    binding: if dynamic {
                        workspace::Binding::Input
                    } else {
                        workspace::Binding::None
                    },
                    ..Default::default()
                });
            }
            Destination::Command => command = Some(d.fixed_command(id).ok_or_else(bad)?),
            Destination::Workflow => {
                steps = self.data.flows.get(id).ok_or_else(bad)?.clone();
                workspace::validate(&steps).map_err(|_| bad())?;
                for step in &steps {
                    d.workspace_template(&step.id, step.binding != workspace::Binding::None)
                        .ok_or_else(bad)?;
                }
            }
            Destination::Extension if !id.is_empty() && !self.data.extensions.contains_key(id) => {
                return Err(bad());
            }
            _ => (),
        }
        let text = if run {
            let hits = if self.selection.is_empty() {
                vec![]
            } else {
                self.selection(d)?
            };
            if action.needs_chord() {
                let program = self
                    .chord_target
                    .as_ref()
                    .and_then(|v| v.program().file_name())
                    .and_then(|s| s.to_str())
                    .ok_or_else(bad)?;
                chord_preview(program, id)?
            } else {
                action.expand(&hits, &self.input)?
            }
        } else {
            String::new()
        };
        Ok(Preview {
            text,
            steps,
            command,
        })
    }
    pub(super) fn select_action(&mut self, name: &str) {
        if let Some(action) = self.data.actions.get(name) {
            self.chord_target = None;
            self.name = name.to_owned();
            self.value = action.template.clone();
            self.action_target = action.target;
            self.path = action.dependency.clone();
            self.action_preview = None;
        }
    }
    pub(super) fn custom(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        if let Some(id) = self.bound_favorite.clone() {
            if button(ui, "取消打开", "Cancel opening") {
                self.bound_favorite = None;
                return Ok(());
            }
            let target = d
                .catalog
                .get(&id)
                .cloned()
                .filter(|_| d.prefs.favorite(&id))
                .ok_or_else(bad)?;
            if ui
                .button(format!(
                    "{} · {}",
                    l("确认打开收藏", "Open favorite"),
                    target.title
                ))
                .primary()
                .clicked()
            {
                self.open_favorite(d, ui, &target)?;
                self.bound_favorite = None;
            }
            return Ok(());
        }
        hint(
            ui,
            l(
                "在专业搜索中打开文件工具，或拖入已索引的文件。每项展开一次，按行合并。不读取文件正文。",
                "Select items in Search or drop indexed files. One expansion per item, joined by newlines. No contents read.",
            ),
        );
        ui.text(format!(
            "{} · {}",
            l("选择", "Selected"),
            self.selection.len()
        ))
        .font_semibold();
        if let Some(h) = self.selection.first() {
            hint(ui, h.name());
        }
        for (name, action) in &self.data.actions {
            if ui
                .button(format!("{}  ·  {}", name, action.target.label()))
                .outline()
                .clicked()
            {
                self.chord_target = None;
                self.name = name.clone();
                self.value = action.template.clone();
                self.action_target = action.target;
                self.path = action.dependency.clone();
                self.action_preview = None;
            }
        }
        let mut changed = field(ui, l("动作名称", "Action name"), &mut self.name);
        hint(
            ui,
            l(
                "可用变量 {n} 序号、{name} 含扩展名、{stem} 不含扩展名、{path} 完整路径、{folder} 所在目录、{bytes} 字节数。最多 32 KiB。",
                "Use {n}, {name}, {stem}, {path}, {folder} or {bytes}. Up to 32 KiB.",
            ),
        );
        for group in [
            &[
                Destination::Clipboard,
                Destination::Rename,
                Destination::SmartPaste,
            ][..],
            &[Destination::Open, Destination::Website],
            &[
                Destination::Insert,
                Destination::Shortcut,
                Destination::Keys,
            ],
            &[
                Destination::Program,
                Destination::Command,
                Destination::Workflow,
                Destination::Extension,
            ],
        ] {
            ui.row().gap(6).children(|ui| {
                for &dst in group {
                    let btn = ui.button(dst.label());
                    if (if dst == self.action_target {
                        btn.primary()
                    } else {
                        btn.outline()
                    })
                    .clicked()
                        && self.action_target != dst
                    {
                        self.action_target = dst;
                        self.path.clear();
                        changed = true;
                    }
                }
            });
        }
        let dst = self.action_target;
        let no_template = matches!(
            dst,
            Destination::Open | Destination::Command | Destination::Shortcut | Destination::Keys
        );
        if dst == Destination::Keys {
            hint(
                ui,
                l(
                    "保存后绑定手势，从目标应用触发。确认会切回原应用并发送一次组合键，可能被系统全局快捷键接收。请在 90 秒内核对，勿切换窗口。",
                    "Bind to a gesture and trigger from the target app. Confirm within 90 seconds to return and send once. Global hotkeys may intercept input. Do not switch windows.",
                ),
            );
            hint(
                ui,
                l(
                    "Ctrl、Alt、Shift 可配字母、数字、方向键、Home、End、PageUp、PageDown 等，F1～F24 可单用。",
                    "Combine Ctrl, Alt or Shift with letters, digits or navigation keys. F1–F24 also work alone.",
                ),
            );
            changed |= field(ui, l("组合键", "Key combination"), &mut self.path);
            ui.row().gap(6).children(|ui| {
                for preset in ["Ctrl+F", "Ctrl+Shift+P", "Alt+Left", "F5"] {
                    if ui.button(preset).outline().clicked() {
                        self.path = preset.into();
                        changed = true;
                    }
                }
            });
        }
        if !no_template {
            hint(
                ui,
                l(
                    "本次输入可用 {text} 或 {url} 编码。支持 {date}、{time}、{ext}。无参数程序请留空模板。",
                    "Use {text}, encoded {url}, {date}, {time}, {ext}. Leave blank for apps without input.",
                ),
            );
            changed |= area(ui, l("模板", "Template"), &mut self.value);
            changed |= area(
                ui,
                l("本次输入（不保存）", "Input for this run only"),
                &mut self.input,
            );
        }
        if matches!(
            dst,
            Destination::Program
                | Destination::Command
                | Destination::Workflow
                | Destination::Extension
                | Destination::Shortcut
        ) {
            let choices: Vec<(String, String)> = match dst {
                Destination::Shortcut => ["Ctrl+A", "Ctrl+C", "Ctrl+Home"]
                    .into_iter()
                    .map(|k| (k.into(), k.into()))
                    .collect(),
                Destination::Extension => self
                    .data
                    .extensions
                    .keys()
                    .map(|k| (k.clone(), k.clone()))
                    .collect(),
                Destination::Workflow => self
                    .data
                    .flows
                    .keys()
                    .map(|k| (k.clone(), k.clone()))
                    .collect(),
                _ => d
                    .catalog
                    .targets()
                    .filter(|t| {
                        t.configurable
                            && (dst != Destination::Command
                                || flowgo_core::launch::is_profile(&t.id))
                    })
                    .map(|t| (t.id.clone(), t.title.clone()))
                    .collect(),
            };
            if dst == Destination::Command {
                hint(
                    ui,
                    l(
                        "仅限本机已有固定参数配置，禁止动态参数、提权和凭据。命令或脚本无法撤销。",
                        "Only fixed local profiles without elevation or credentials. Commands and scripts cannot be undone.",
                    ),
                );
            }
            changed |= field(ui, l("筛选目标", "Filter targets"), &mut self.output);
            let needle = self.output.to_lowercase();
            for (id, title) in choices
                .iter()
                .filter(|(_, t)| t.to_lowercase().contains(&needle))
                .take(12)
            {
                if ui.button(title).outline().clicked() {
                    self.path = id.clone();
                    changed = true;
                }
            }
            let chosen = choices.iter().find(|(id, _)| id == &self.path).map_or(
                l("未选择或已失效", "Unselected or unavailable"),
                |(_, v)| v.as_str(),
            );
            ui.text(format!("{} · {chosen}", l("当前目标", "Current target")))
                .w_fill();
        }
        if changed {
            self.chord_target = None;
            self.action_preview = None;
        }
        let action = Action {
            template: if no_template {
                String::new()
            } else {
                self.value.clone()
            },
            target: dst,
            dependency: self.path.clone(),
        };
        let label = if self.data.actions.contains_key(&self.name) {
            l("更新本机动作", "Update local action")
        } else {
            l("保存本机动作", "Save local action")
        };
        if ui.button(label).outline().clicked() {
            let name = self.name.clone();
            if !name_ok(&name) {
                return Err(bad());
            }
            self.resolve_action(d, &action, false)?;
            self.save(d, |s| {
                s.actions.insert(name, action.clone());
            })?;
        }
        if self.data.actions.contains_key(&self.name) && button(ui, "删除此动作", "Delete action")
        {
            let name = self.name.clone();
            self.save(d, |s| {
                s.actions.remove(&name);
            })?;
            self.name.clear();
            self.chord_target = None;
            self.action_preview = None;
        }
        if button(ui, "展开预览", "Preview expansion") {
            self.action_preview = None;
            self.action_preview = Some(self.resolve_action(d, &action, true)?);
        }
        if let Some(preview) = &self.action_preview {
            let mut display = preview.text.clone();
            if let Some(cmd) = &preview.command {
                display = format!(
                    "{} · {}\n{}",
                    cmd.program
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    cmd.profile.name,
                    cmd.profile.arguments.join("\n")
                );
            }
            if dst == Destination::Website {
                let url = url::Url::parse(&display).map_err(|_| bad())?;
                ui.text(format!(
                    "{} · {}",
                    l("将发送到", "Will send to"),
                    url.origin().ascii_serialization()
                ))
                .w_fill();
            }
            for line in display.lines() {
                ui.text(if flowgo_core::clipboard::safe_text(line) {
                    library::redact(line)
                } else {
                    "[…]".to_owned()
                })
                .text_size(13)
                .w_fill();
            }
            if button(ui, "取消预览", "Cancel preview") {
                self.chord_target = None;
                self.action_preview = None;
            } else if ui
                .button(format!("{} · {}", l("确认", "Confirm"), dst.label()))
                .primary()
                .clicked()
            {
                let old = self.action_preview.take().ok_or_else(bad)?;
                let new = self.resolve_action(d, &action, true)?;
                if old != new {
                    return Err(bad());
                }
                let id = action.dependency;
                match dst {
                    Destination::Clipboard => ui.copy_text(new.text),
                    Destination::Rename => {
                        self.switch(Page::Move);
                        self.value = new.text;
                    }
                    Destination::SmartPaste => {
                        self.switch(Page::Model);
                        self.input = new.text;
                    }
                    Destination::Extension => {
                        self.switch(Page::Store);
                        self.input = new.text;
                        self.name = id;
                    }
                    Destination::Program | Destination::Workflow => {
                        self.switch(Page::Flow);
                        self.steps = new.steps;
                        self.value = new.text;
                        if dst == Destination::Workflow {
                            self.name = id;
                        }
                    }
                    Destination::Website => {
                        windows::shell_open(std::ffi::OsStr::new(&new.text)).map_err(ioerr)?
                    }
                    Destination::Open => {
                        let hits = self.selection(d)?;
                        let [hit] = hits.as_slice() else {
                            return Err(bad());
                        };
                        perform(&hit.as_target(), flowgo_actions::Action::Open, &[])
                            .map_err(ioerr)?;
                    }
                    Destination::Command => {
                        let profile = new.command.ok_or_else(bad)?.profile;
                        let target = d.catalog.get(&id).cloned().ok_or_else(bad)?;
                        match d.dispatch_program(
                            &target,
                            flowgo_actions::Action::NewWindow,
                            profile.arguments,
                            false,
                            task_windows::Input::Manual(&|| None),
                        )? {
                            task_windows::DispatchOutcome::Picker => return Err(bad()),
                            task_windows::DispatchOutcome::Activated => (),
                            task_windows::DispatchOutcome::Launch(prepared) => {
                                d.run_prepared_program(prepared)?
                            }
                        }
                    }
                    Destination::Keys => {
                        let keys = windows::tasks::Chord::parse(&id).ok_or_else(bad)?;
                        let target = self.chord_target.take().ok_or_else(bad)?;
                        target.send(handle(ui).ok_or_else(bad)?,keys,|p|d.prefs.clipboard.accepts_owner(p))
                        .map_err(|_|l("无法确认目标或完整发送，请检查原应用。不会自动重试。","Target unavailable or delivery incomplete. Check the app. No automatic retry.").to_string())?;
                        self.notice = l("已发送一次快捷键。", "Shortcut sent once.").into();
                    }
                    Destination::Insert | Destination::Shortcut => {
                        let edit = self.paste.take().ok_or_else(bad)?;
                        let launcher = handle(ui).ok_or_else(bad)?;
                        let allowed = |p: &Path| d.prefs.clipboard.accepts_owner(p);
                        if dst == Destination::Insert {
                            edit.insert(launcher, &new.text, allowed)
                        } else {
                            edit.edit_shortcut(launcher, &id, allowed)
                        }
                        .map_err(ioerr)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn templates_are_nonrecursive_and_require_available_parameters() {
        let mut a: Action =
            serde_json::from_str(r#"{"template":"{text} {url}","target":"Clipboard"}"#).unwrap();
        assert_eq!(a.expand(&[], "{path}").unwrap(), "{path} %7Bpath%7D");
        assert!(a.expand(&[], "").is_err());
        a.template = "{path}".into();
        assert!(a.validate().is_ok());
        assert!(a.expand(&[], "").is_err());
        a.template = "{action:loop}".into();
        assert!(a.validate().is_err());
        a.template = "fixed".into();
        assert_eq!(a.expand(&[], "").unwrap(), "fixed");
    }
    #[test]
    fn chord_preview_must_identify_the_program_and_chord() {
        assert_eq!(
            chord_preview("editor.exe", "Ctrl+Shift+P").unwrap(),
            "editor.exe · Ctrl+Shift+P"
        );
        for name in ["secret.exe", "a\nb.exe", "a\u{202e}exe"] {
            assert!(chord_preview(name, "Ctrl+F").is_err());
        }
    }
    #[test]
    fn chord_configuration_is_data_only_and_never_accepts_a_template() {
        let mut action = Action {
            template: String::new(),
            target: Destination::Keys,
            dependency: "Ctrl+Shift+P".into(),
        };
        assert!(action.validate().is_ok());
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(
            serde_json::from_str::<Action>(&json).unwrap().dependency,
            "Ctrl+Shift+P"
        );
        action.template = "{text}".into();
        assert!(action.validate().is_err());
        action.template.clear();
        action.dependency = "Ctrl+{text}".into();
        assert!(action.validate().is_err());
    }
    #[test]
    fn website_cannot_take_authority_from_input() {
        for value in [
            "https://{text}/",
            "https:////{text}/",
            "https://u:p@host/",
            "file:///tmp",
            "https://host\\example.com/",
        ] {
            assert!(
                Action {
                    template: value.into(),
                    target: Destination::Website,
                    dependency: String::new()
                }
                .validate()
                .is_err()
            );
        }
        let a = Action {
            template: "https://example.com/?q={url}".into(),
            target: Destination::Website,
            dependency: String::new(),
        };
        assert_eq!(
            a.expand(&[], "a & b").unwrap(),
            "https://example.com/?q=a%20%26%20b"
        );
        assert!(!shortcut("Alt+F4"));
    }
}

use super::*;
use rusqlite::{Connection, OpenFlags};
use windows::tasks::searchable_windows;
fn browser(path: &Path) -> bool {
    path.file_name().is_some_and(|s| {
        s.eq_ignore_ascii_case("chrome.exe")
            || s.eq_ignore_ascii_case("msedge.exe")
            || s.eq_ignore_ascii_case("firefox.exe")
    })
}
fn history(path: &Path, filter: &str, t: &Ticket) -> R<String> {
    let parent = path.parent().ok_or_else(bad)?;
    let id = windows::directory_identity(parent).map_err(ioerr)?;
    let firefox = path.file_name().is_some_and(|n| n == "places.sqlite");
    if (!firefox && path.file_name().is_none_or(|n| n != "History")) || !windows::fixed_path(path) {
        return Err(bad());
    }
    let m = std::fs::symlink_metadata(path).map_err(ioerr)?;
    use std::os::windows::fs::MetadataExt;
    if m.file_attributes() & 0x400 != 0 || !m.is_file() || windows::history_number(path).is_none() {
        return Err(bad());
    }
    let db =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| bad())?;
    db.busy_timeout(Duration::from_millis(300))
        .map_err(|_| bad())?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(|_| bad())?;
    let query = if firefox {
        "SELECT substr(title,1,160),substr(url,1,2048) FROM moz_places WHERE hidden=0 AND visit_count>0 ORDER BY last_visit_date DESC LIMIT 500"
    } else {
        "SELECT substr(title,1,160),substr(url,1,2048) FROM urls WHERE hidden=0 ORDER BY last_visit_time DESC LIMIT 500"
    };
    let mut stmt = db.prepare(query).map_err(|_| bad())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|_| bad())?;
    let mut s = String::new();
    for (title, link) in rows.flatten() {
        if !t.current() {
            return Err(bad());
        }
        if let Ok(url) = url::Url::parse(&link)
            && matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && let Some(host) = url.host_str()
            && (title.to_lowercase().contains(filter) || host.to_lowercase().contains(filter))
        {
            s.push_str(&format!(
                "{} · {}\n",
                title.replace(['\r', '\n'], " "),
                host
            ))
        }
    }
    if windows::directory_identity(parent).ok() != Some(id) {
        return Err(bad());
    }
    Ok(if s.is_empty() {
        l("无结果", "No matches").into()
    } else {
        s
    })
}
pub(super) enum Link {
    Program(String, PathBuf),
    Pwa(PathBuf, PathBuf, Vec<String>),
    Copy(PathBuf),
    Game(PathBuf, u64),
}
fn pwa(program: &Path, raw: &str) -> Option<(PathBuf, Vec<String>)> {
    let args = flowgo_actions::arguments(raw).ok()?;
    let candidate = match program.file_name()?.to_str()?.to_ascii_lowercase().as_str() {
        "chrome_proxy.exe" | "chrome.exe" => program.with_file_name("chrome.exe"),
        "msedge_proxy.exe" | "msedge.exe" => program.with_file_name("msedge.exe"),
        _ => return None,
    };
    let mut app = false;
    let mut profile = false;
    for arg in &args {
        if let Some(id) = arg.strip_prefix("--app-id=")
            && !app
            && id.len() == 32
            && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
        {
            app = true
        } else if let Some(v) = arg.strip_prefix("--profile-directory=")
            && !profile
            && (v == "Default"
                || v.strip_prefix("Profile ")
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
        {
            profile = true
        } else {
            return None;
        }
    }
    app.then_some((candidate, args))
}
fn launch(d: &Desktop, path: &Path, args: &[String]) -> R<()> {
    let app = d
        .applications
        .iter()
        .find(|a| {
            a.program.as_os_str().eq_ignore_ascii_case(path.as_os_str())
                && d.catalog.get(&a.target.id).is_some()
                && d.prefs.listed(&a.target.id)
        })
        .ok_or_else(bad)?;
    let mut c = std::process::Command::new(&app.program);
    c.args(args);
    windows::tasks::spawn_program(
        c,
        app.program_id.as_deref().ok_or_else(bad)?,
        windows::tasks::ShowState::Default,
    )
    .map_err(ioerr)?;
    Ok(())
}
fn shortcuts(dir: &Path, t: &Ticket) -> R<Answer> {
    windows::directory_identity(dir).map_err(ioerr)?;
    let mut rows = vec![];
    for e in std::fs::read_dir(dir).map_err(ioerr)?.take(500).flatten() {
        if !t.current() {
            return Err(bad());
        }
        let p = e.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("url"))
            && let Ok(bytes) = read(&p, 16384)
            && let Ok(text) = std::str::from_utf8(&bytes)
            && let Some(game) = text.lines().find_map(|s| {
                s.strip_prefix("URL=steam://rungameid/")
                    .and_then(|id| id.parse::<u64>().ok())
            })
        {
            rows.push(Link::Game(p, game));
            continue;
        }
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            || windows::history_number(&p).is_none()
        {
            continue;
        }
        if let Ok(link) = windows::read_link(&p)
            && !link.elevated
            && windows::fixed_path(&link.program)
        {
            if link.arguments.is_empty()
                && let Ok(app) = flowgo_providers::inspect_program(&link.program)
            {
                rows.push(Link::Program(app.target.id, link.program))
            } else if let Some((program, args)) = pwa(&link.program, &link.arguments) {
                rows.push(Link::Pwa(p, program, args))
            } else if !link.arguments.is_empty() {
                rows.push(Link::Copy(p))
            }
        }
    }
    Ok(Answer::Links(rows))
}
impl Studio {
    pub(super) fn sources(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.text(l("常用片段", "Snippets")).font_semibold();
        field(ui, l("名称 / 关键词", "Name / keyword"), &mut self.name);
        let mut remove = None;
        for (k, v) in &self.data.snippets {
            if !k.to_lowercase().contains(&self.name.to_lowercase()) {
                continue;
            }
            ui.row().w_fill().gap(6).children(|ui| {
                if ui.button(k).outline().clicked() {
                    self.name = k.clone();
                    self.value = v.clone();
                    self.output.clear()
                }
                if button(ui, "删除片段", "Delete snippet") {
                    remove = Some(k.clone())
                }
            });
        }
        if let Some(k) = remove {
            self.save(d, |s| {
                s.snippets.remove(&k);
            })?
        }
        area(
            ui,
            l("模板 · {date} 及 {text}", "Template · {date} and {text}"),
            &mut self.value,
        );
        if field(
            ui,
            l("变量 / 历史过滤", "Value / history filter"),
            &mut self.input,
        ) {
            self.task.stop();
            self.output.clear();
        }
        if button(ui, "保存模板", "Save snippet") {
            if !name_ok(&self.name) || self.value.is_empty() || self.value.len() > 65536 {
                return Err(bad());
            }
            let k = self.name.clone();
            let v = self.value.clone();
            self.save(d, |s| {
                s.snippets.insert(k, v);
            })?;
        }
        if button(ui, "展开预览", "Preview snippet") {
            self.task.stop();
            self.output = self
                .value
                .replace("{date}", &chrono::Local::now().date_naive().to_string())
                .replace("{text}", &self.input);
        }
        if button(ui, "送入翻译预览", "Preview translation") {
            let text = self.value.clone();
            self.switch(Page::Model);
            self.input = text;
            self.value = l("翻译为简体中文", "Translate to English").into();
            return Ok(());
        }
        d.tab_sources(ui)?;
        ui.text(l(
            "按需来源 · 只读取本次选择",
            "On-demand sources · current selection only",
        ))
        .font_semibold();
        if field(
            ui,
            l("目录 / 历史文件", "Folder / history file"),
            &mut self.path,
        ) {
            self.links.clear();
            self.task.stop();
            self.output.clear()
        }
        if button(
            ui,
            "授权一次 · Edge / Chrome History 或 Firefox places.sqlite 的标题和域名",
            "Allow once · Edge / Chrome History or Firefox places.sqlite titles and domains",
        ) {
            let path = PathBuf::from(&self.path);
            let base = PathBuf::from(
                windows::known_folder(windows::KnownFolder::LocalAppData).ok_or_else(bad)?,
            );
            let folder = path.parent().and_then(Path::parent);
            let firefox = path.file_name().is_some_and(|v| v == "places.sqlite")
                && windows::known_folder(windows::KnownFolder::RoamingAppData).is_some_and(|b| {
                    folder == Some(Path::new(&b).join(r"Mozilla\Firefox\Profiles").as_path())
                });
            let chromium = path.file_name().is_some_and(|v| v == "History")
                && [r"Microsoft\Edge\User Data", r"Google\Chrome\User Data"]
                    .iter()
                    .any(|p| folder == Some(base.join(p).as_path()));
            if !firefox && !chromium {
                return Err(bad());
            }
            let needle = self.input.to_lowercase();
            self.task
                .start(move |t| Ok(Answer::Output(history(&path, &needle, &t)?)))?;
        }
        if button(
            ui,
            "授权一次 · 浏览器窗口标题（非全部标签）",
            "Allow once · browser windows, not all tabs",
        ) {
            let allowed = d
                .applications
                .iter()
                .filter(|a| browser(&a.program) && d.catalog.get(&a.target.id).is_some())
                .filter_map(|a| Some((a.program.clone(), a.program_id.clone()?)))
                .collect();
            self.task.start(move |t| {
                Ok(Answer::Windows(
                    searchable_windows(Some(&allowed), || t.current())
                        .map_err(ioerr)?
                        .0,
                ))
            })?;
        }
        if button(
            ui,
            "授权一次 · 管理已收录应用的窗口",
            "Allow once · manage included app windows",
        ) {
            let allowed = d
                .applications
                .iter()
                .filter(|a| {
                    d.catalog.get(&a.target.id).is_some()
                        && d.prefs.clipboard.accepts_owner(&a.program)
                })
                .filter_map(|a| Some((a.program.clone(), a.program_id.clone()?)))
                .collect();
            self.task.start(move |t| {
                Ok(Answer::Windows(
                    searchable_windows(Some(&allowed), || t.current())
                        .map_err(ioerr)?
                        .0,
                ))
            })?;
        }
        for w in &self.windows {
            use windows::tasks::ShowState;
            let mut result = Ok(());
            ui.row().w_fill().gap(5).items_center().children(|ui| {
                if ui.button(&w.window.title).outline().w_fill().clicked() {
                    result = w.activate()
                }
                for (name, state) in [
                    (l("最小化", "Minimize"), ShowState::Minimized),
                    (l("最大化", "Maximize"), ShowState::Maximized),
                    (l("还原", "Restore"), ShowState::Default),
                ] {
                    if ui.button(name).outline().clicked() {
                        result = w.window.show_as(&w.path, &w.program_id, state)
                    }
                }
            });
            ui.row().w_fill().gap(5).items_center().children(|ui| {
                for (name, on) in [
                    (l("置顶", "Always on top"), true),
                    (l("取消置顶", "Remove from top"), false),
                ] {
                    if ui.button(name).outline().clicked() {
                        result = w.window.set_topmost(&w.path, &w.program_id, on)
                    }
                }
                for (name, right) in [
                    (l("左半屏", "Left half"), false),
                    (l("右半屏", "Right half"), true),
                ] {
                    if ui.button(name).outline().clicked() {
                        result = w.window.arrange(
                            &w.path,
                            &w.program_id,
                            w.window.screen.unwrap_or(1),
                            right,
                        )
                    }
                }
            });
            result.map_err(ioerr)?;
        }
        if button(
            ui,
            "扫描游戏与应用快捷方式 / PWA",
            "Scan game & app shortcuts / PWAs",
        ) {
            let dir = PathBuf::from(&self.path);
            self.task.start(move |t| shortcuts(&dir, &t))?;
        }
        hint(
            ui,
            l(
                "仅收录无参数的本机程序。PWA、Steam 仅向已收录程序传递下列受限参数。其他快捷方式仅可复制路径。",
                "Only plain local apps can be added. PWA and Steam use included programs with the shown parameters. Other links are copy-only.",
            ),
        );
        for item in &self.links {
            match item {
                Link::Program(id, path) => {
                    hint(ui, &path.display().to_string());
                    if button(ui, "核对并收录程序", "Verify and add program") {
                        d.add_single(id, path)?;
                        self.notice = tr("已保存").into()
                    }
                }
                Link::Copy(path) => {
                    if ui
                        .button(format!(
                            "{} · {}",
                            l("复制路径", "Copy path"),
                            path.display()
                        ))
                        .outline()
                        .clicked()
                    {
                        ui.copy_text(path.display().to_string())
                    }
                }
                Link::Pwa(path, program, args) => {
                    hint(
                        ui,
                        &format!(
                            "{} → {} {}",
                            path.display(),
                            program.display(),
                            flowgo_actions::display_arguments(args)
                        ),
                    );
                    if button(ui, "用已收录浏览器打开 PWA", "Open PWA in included browser")
                    {
                        launch(d, program, args)?
                    }
                }
                Link::Game(path, id) => {
                    hint(ui, &format!("{} · Steam {id}", path.display()));
                    if button(ui, "用已收录 Steam 启动", "Launch through included Steam") {
                        let mut apps = d.applications.iter().filter(|a| {
                            a.program
                                .file_name()
                                .is_some_and(|n| n.eq_ignore_ascii_case("steam.exe"))
                                && d.catalog.get(&a.target.id).is_some()
                        });
                        let program = &apps.next().ok_or_else(bad)?.program;
                        if apps.any(|a| &a.program != program) {
                            return Err(bad());
                        }
                        launch(d, program, &["-applaunch".into(), id.to_string()])?
                    }
                }
            }
        }
        if button(
            ui,
            "查看已登记 WSL 发行版",
            "List registered WSL distributions",
        ) {
            self.task.stop();
            self.distributions = windows::distributions();
        }
        for name in &self.distributions {
            if ui
                .button(format!(
                    "{} · {name}",
                    l("启动 WSL 发行版", "Start WSL distribution")
                ))
                .outline()
                .clicked()
            {
                if name.is_empty()
                    || name.starts_with('-')
                    || name.chars().any(char::is_control)
                    || !windows::distributions().contains(name)
                {
                    return Err(bad());
                }
                let program = PathBuf::from(
                    windows::known_folder(windows::KnownFolder::System).ok_or_else(bad)?,
                )
                .join("wsl.exe");
                let mut cmd = std::process::Command::new(&program);
                cmd.arg("--distribution").arg(name);
                windows::tasks::spawn_program(
                    cmd,
                    &windows::file_identity(&program).map_err(ioerr)?,
                    windows::tasks::ShowState::Default,
                )
                .map_err(ioerr)?;
            }
        }
        if button(ui, "保存本机项目目录", "Save project folder") {
            let path = PathBuf::from(&self.path);
            if self.path.len() > 4096 || flowgo_files::text::sensitive(&path) {
                return Err(bad());
            }
            let id = windows::directory_identity(&path).map_err(ioerr)?;
            let path = self.path.clone();
            self.save(d, |data| {
                data.projects.insert(path, id);
            })?;
        }
        for (path, id) in self.data.projects.clone() {
            if ui
                .button(format!("{}  {path}", l("打开", "Open")))
                .outline()
                .clicked()
            {
                if windows::directory_identity(Path::new(&path)).ok().as_ref() != Some(&id) {
                    return Err(bad());
                }
                windows::shell_open(Path::new(&path).as_os_str()).map_err(ioerr)?
            }
            if let Some(flow) = self.data.project_flows.get(&path).cloned() {
                if ui
                    .button(format!(
                        "{} · {flow}",
                        l("预演绑定的工作空间", "Preview linked workspace")
                    ))
                    .outline()
                    .clicked()
                {
                    if windows::directory_identity(Path::new(&path)).ok().as_ref() != Some(&id) {
                        return Err(bad());
                    }
                    let steps = self.data.flows.get(&flow).cloned().ok_or_else(bad)?;
                    self.switch(Page::Flow);
                    self.name = flow;
                    self.steps = steps;
                    self.value = path;
                    return Ok(());
                }
                if button(ui, "解除工作空间绑定", "Unlink workspace") {
                    self.save(d, |s| {
                        s.project_flows.remove(&path);
                    })?
                }
            } else {
                let choices = self.data.flows.keys().cloned().collect::<Vec<_>>();
                for flow in choices {
                    if ui
                        .button(format!("{} · {flow}", l("绑定工作空间", "Link workspace")))
                        .outline()
                        .clicked()
                    {
                        self.save(d, |s| {
                            s.project_flows.insert(path.clone(), flow);
                        })?;
                    }
                }
            }
            if button(ui, "移除项目引用", "Remove project reference") {
                self.save(d, |s| {
                    s.projects.remove(&path);
                    s.project_flows.remove(&path);
                })?
            }
        }
        Ok(())
    }
}

use super::*;
use workspace::{Binding, Failure, Launch, State, When};
fn reason(f: Failure) -> &'static str {
    match f {
        Failure::Deadline => l("超过工作流总时限", "Workflow deadline exceeded"),
        Failure::Changed => l(
            "目标、参数或授权已变更",
            "Target, arguments or permissions changed",
        ),
        Failure::Windows => l("无法枚举目标窗口", "Cannot inspect target windows"),
        Failure::Ambiguous => l("多个窗口或归属不明确", "Ambiguous window or owner"),
        Failure::Launch => l("启动失败", "Could not launch"),
        Failure::Activate => l("无法激活窗口", "Activation failed"),
        Failure::Timeout => l(
            "等待窗口超时，程序可能已启动",
            "Window timed out. Program may have started.",
        ),
        Failure::Layout => l("无法应用布局", "Layout failed"),
        Failure::NoTarget => l(
            "仅激活模式未找到窗口",
            "No matching window in activate-only mode",
        ),
        Failure::Input => l(
            "前序输出不可用，或现有窗口不能接收参数",
            "Missing prior output or existing window cannot accept input",
        ),
    }
}
fn condition(w: When) -> &'static str {
    match w {
        When::Always => l("始终", "Always"),
        When::Running => l("正在运行", "Running"),
        When::Absent => l("尚未运行", "Absent"),
        When::Success => l("指定步骤成功", "Prior succeeded"),
        When::Failure => l("指定步骤失败", "Prior failed"),
        When::Skipped => l("指定步骤跳过", "Prior skipped"),
        When::AllSucceeded => l("此前全部成功", "All succeeded"),
        When::AnyFailure => l("此前任一步失败", "Any failed"),
    }
}
fn resolve(d: &Desktop, steps: &[Step], i: usize, input: &str) -> Option<Launch> {
    let s = steps.get(i)?;
    let mut launch = d.workspace_template(&s.id, s.binding != Binding::None)?;
    if s.binding == Binding::None {
        return Some(launch);
    }
    let prior = || {
        let n = s.after.unwrap_or(i).checked_sub(1)?;
        let step = steps.get(..i)?.get(n)?;
        d.workspace_template(&step.id, step.binding != Binding::None)
    };
    let value = match s.binding {
        Binding::Input => input.to_owned(),
        Binding::Profile => prior()?.profile.name,
        Binding::Folder => prior()?.profile.working_dir?.to_str()?.to_owned(),
        Binding::None => return None,
    };
    if value.trim().is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return None;
    }
    let mut used = false;
    launch.profile = launch
        .profile
        .expand(|key| {
            used = true;
            match key {
                "text" | "query" | "input" => Ok(value.clone()),
                "url" => Ok(flowgo_core::launch::template::url_component(&value)),
                _ => Err("unsupported input"),
            }
        })
        .ok()?;
    used.then_some(launch)
}

fn named_target(d: &Desktop, name: &str, dynamic: bool) -> R<String> {
    let mut found = d
        .catalog
        .targets()
        .filter(|t| t.configurable && t.title.eq_ignore_ascii_case(name.trim()));
    let Some(t) = found.next() else {
        return Err(l(
            "找不到同名的本机应用或配置，请输入完整名称。",
            "Enter the exact name of a local app or profile.",
        )
        .into());
    };
    if found.next().is_some() || d.workspace_template(&t.id, dynamic).is_none() {
        return Err(l(
            "名称重复或目标与本步参数不兼容，请检查本机配置。",
            "Ambiguous name or incompatible arguments. Check the local profile.",
        )
        .into());
    }
    Ok(t.id.clone())
}
fn invalid(n: usize) -> String {
    format!(
        "{} {n} · {}",
        l("第", "Row"),
        l(
            "缺项、重复、路径或依赖冲突",
            "Missing field, duplicate, bad path or dependency"
        )
    )
}
impl Studio {
    pub(super) fn selection(&self, d: &Desktop) -> R<Vec<Hit>> {
        if self.selection.is_empty() || d.index_paused || !d.prefs.files.enabled {
            return Err(bad());
        }
        for hit in &self.selection {
            if d.prefs.files.excludes(&hit.path)
                || !d
                    .prefs
                    .files
                    .roots
                    .iter()
                    .any(|r| r.identity == hit.root && hit.path.starts_with(&r.path))
                || flowgo_files::text::sensitive(&hit.path)
            {
                return Err(bad());
            }
            d.files.verify_hit(hit).map_err(ioerr)?;
        }
        Ok(self.selection.clone())
    }
    fn plan(&self, d: &Desktop) -> R<Vec<workspace::Move>> {
        let hits = self.selection(d)?;
        if hits.iter().any(|h| h.entry.directory) {
            return Err(bad());
        }
        let folder = if self.path.is_empty() {
            None
        } else {
            let path = PathBuf::from(&self.path);
            if !d.prefs.files.roots.iter().any(|r| {
                path.starts_with(&r.path)
                    && windows::directory_identity(&r.path).ok().as_ref() == Some(&r.identity)
            }) || d.prefs.files.excludes(&path)
                || flowgo_files::text::sensitive(&path)
                || path.starts_with(flowgo_core::portable::data_boundary(&d.root))
            {
                return Err(bad());
            }
            Some(path)
        };
        let plan = workspace::prepare_transfers(
            &hits.into_iter().map(|h| h.path).collect::<Vec<_>>(),
            &self.value,
            folder,
            self.conflict,
            true,
        )
        .map_err(invalid)?;
        if plan.iter().any(|m| {
            d.prefs.files.excludes(&m.target)
                || flowgo_files::text::sensitive(&m.target)
                || flowgo_core::index::covered(
                    &m.target,
                    flowgo_core::portable::data_boundary(&d.root),
                )
        }) {
            return Err(bad());
        }
        Ok(plan)
    }
    pub(super) fn organize(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        hint(
            ui,
            l(
                "回收支持本机目录和文件，含子项最多 250 项。改名、移动和复制仅限普通文件。跨盘移动先复制核对，另行确认后回收原件。遇错停止，不覆盖，已完成项目保留。",
                "Recycle up to 250 local items including descendants. Rename, move and copy files only. Cross-drive moves copy and verify first. Recycling originals needs separate approval. Stops on error, keeps completed items.",
            ),
        );
        if self.task.kind == JobKind::Transfer {
            self.transfer.render(ui);
            return Ok(());
        }
        if self.recycle.is_some() {
            return self.review_recycle(d, ui);
        }
        if self.selection.is_empty() {
            return Ok(());
        }
        if !self.copy_files && button(ui, "预演移入回收站", "Review recycling") {
            self.prepare_recycle(d)?;
            ui.request_repaint();
            return Ok(());
        }
        for (i, h) in self.selection.iter().enumerate() {
            hint(ui, &format!("{} · {}", i + 1, h.path.display()))
        }
        if self.model.enabled {
            field(ui, l("改名需求", "Rename request"), &mut self.name);
            if !self.name.trim().is_empty() && let Some(reply)=self.model.advise(ui,&mut self.task,
                r#"Suggest a filename stem pattern as JSON only, e.g. {"pattern":"Project-{date}-{n}-{name}"}. Use only words, spaces, underscores, hyphens and the literal placeholders {date}, {name}, {n}. No extensions, paths, scripts or commands."#,self.name.clone())? {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Pattern{pattern:String}
                let p=serde_json::from_str::<Pattern>(&reply).map_err(|_|bad())?.pattern;
                let plain=p.replace("{date}","").replace("{n}","").replace("{name}","");
                if !name_ok(&p)||!plain.chars().all(|c|c.is_alphanumeric()||" _-".contains(c)) {return Err(bad())}
                ui.text(&p).w_fill();
                if button(ui,"填入命名模板","Use pattern"){ self.input=p;self.moves.clear();self.model.clear_advice() }
            }
        }
        if field(ui, l("命名模板", "Name pattern"), &mut self.input) {
            self.moves.clear();
        }
        hint(
            ui,
            l(
                "例如 报价-{date}-{n}-{name}。日期取自本机修改时间，保留扩展名。仅生成草稿。",
                "Example: quote-{date}-{n}-{name}. Uses local modification dates and keeps extensions. Draft only.",
            ),
        );
        if button(ui, "生成名称草稿", "Draft names") {
            self.moves.clear();
            let names = self
                .selection
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let stem = h.path.file_stem().unwrap_or_default().to_string_lossy();
                    let mut pattern = self.input.clone();
                    if pattern.contains("{date}") {
                        let time = h.entry.modified.ok_or_else(|| {
                            format!(
                                "{} {} · {}",
                                l("第", "Row"),
                                i + 1,
                                l("缺少修改日期", "Missing modification date")
                            )
                        })?;
                        let day = chrono::DateTime::<chrono::Local>::from(time).date_naive();
                        pattern = pattern.replace("{date}", &day.to_string());
                    }
                    let mut s = pattern
                        .replace("{n}", &format!("{:02}", i + 1))
                        .replace("{name}", &stem);
                    if let Some(ext) = h.path.extension() {
                        s.push('.');
                        s.push_str(&ext.to_string_lossy())
                    }
                    Ok(s)
                })
                .collect::<R<Vec<_>>>()?;
            self.value = names.join("\n");
            self.path.clear()
        }
        if ui
            .checkbox(
                &mut self.copy_files,
                l("复制并保留原文件", "Copy and keep originals"),
            )
            .changed()
        {
            self.moves.clear();
            self.notice.clear();
        }
        if area(ui, l("新文件名", "New names"), &mut self.value)
            | field(
                ui,
                if self.copy_files {
                    l("复制到 · 留空原目录", "Copy to (optional)")
                } else {
                    l("移至 · 留空原目录", "Move to (optional)")
                },
                &mut self.path,
            )
        {
            self.moves.clear()
        }
        use workspace::Conflict;
        let policy = match self.conflict {
            Conflict::Reject => l("重名时拒绝整批", "Reject conflicts"),
            Conflict::Skip => l("跳过重名项", "Skip conflicts"),
            Conflict::Number => l("重名时自动编号", "Number conflicts"),
        };
        if ui.button(policy).outline().clicked() {
            self.conflict = match self.conflict {
                Conflict::Reject => Conflict::Skip,
                Conflict::Skip => Conflict::Number,
                Conflict::Number => Conflict::Reject,
            };
            self.moves.clear()
        }
        if button(ui, "检查并预演", "Review changes") {
            self.moves.clear();
            self.moves = self.plan(d)?;
            self.output.clear();
            if self.moves.is_empty() {
                self.output = self
                    .selection
                    .iter()
                    .map(|h| {
                        format!(
                            "{} · {}\n",
                            l("重名跳过", "Skipped conflict"),
                            h.path.display()
                        )
                    })
                    .collect();
            }
            self.notice = format!(
                "{} {} · {} {}",
                l("待执行", "Planned"),
                self.moves.len(),
                l("跳过", "Skipped"),
                self.selection.len() - self.moves.len()
            );
        }
        if !self.moves.is_empty() {
            let staged = !self.copy_files && self.moves.iter().any(workspace::Move::crosses_volume);
            if staged {
                hint(
                    ui,
                    l(
                        "跨盘项先复制并逐字节核对文件内容。之后可保留两份，或再次确认回收原件。同卷项在本次确认时执行。",
                        "Cross-drive items are copied and compared byte for byte. Keep both or separately confirm recycling. Same-drive items move on this confirmation.",
                    ),
                );
            }
            for h in &self.selection {
                if !self.moves.iter().any(|m| m.source == h.path) {
                    hint(
                        ui,
                        &format!(
                            "{} · {}",
                            l("重名跳过", "Skipped conflict"),
                            h.path.display()
                        ),
                    )
                }
            }
            for m in &self.moves {
                let action = if self.copy_files {
                    l("复制", "Copy")
                } else if m.crosses_volume() {
                    l("跨盘复制并核对", "Copy and verify")
                } else {
                    l("改名 / 移动", "Rename / move")
                };
                ui.text(format!(
                    "{action} · {}  →  {}",
                    m.source.display(),
                    m.target.display()
                ))
                .w_fill()
                .text_size(13);
            }
            if button(ui, "取消改动", "Cancel changes") {
                self.moves.clear()
            } else if ui
                .button(if self.copy_files {
                    l("确认逐项复制", "Confirm copy")
                } else if staged {
                    l("确认执行第一阶段", "Confirm first stage")
                } else {
                    l("确认逐项改名 / 移动", "Confirm rename / move")
                })
                .primary()
                .clicked()
            {
                if self.moves != self.plan(d)? {
                    self.moves.clear();
                    return Err(bad());
                }
                self.output = self
                    .selection
                    .iter()
                    .filter(|h| !self.moves.iter().any(|m| m.source == h.path))
                    .map(|h| format!("{} · {}\n", l("跳过", "Skipped"), h.path.display()))
                    .collect();
                self.start_transfers(d)?;
                ui.request_repaint();
            }
        }
        Ok(())
    }
    fn validate(&self, d: &Desktop) -> R<Vec<(Step, Launch)>> {
        workspace::validate(&self.steps).map_err(invalid)?;
        self.steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let launch =
                    resolve(d, &self.steps, i, &self.value).ok_or_else(|| invalid(i + 1))?;
                Ok((s.clone(), launch))
            })
            .collect()
    }
    pub(super) fn workspace(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        if let Some(run) = &mut self.run {
            if !run.finished() {
                if button(ui, "停止后续步骤", "Cancel remaining") {
                    run.cancel()
                }
                let mut started = None;
                run.advance(
                    |_, i| resolve(d, &self.steps, i, &self.value),
                    |id, launch| {
                        let owner = d.profile_app(&launch.profile).ok()?;
                        let stamp = flowgo_actions::spawn_profile(owner, &d.prefs, &launch.profile)
                            .ok()??;
                        started = Some((stamp, id.to_owned()));
                        Some(stamp)
                    },
                    |w| d.sessions.id(w).map(str::to_owned),
                );
                if let Some((stamp, id)) = started {
                    d.sessions.associate(stamp, id)
                }
                ui.request_repaint_after(Duration::from_millis(150));
            }
            let mut report = String::new();
            for (i, ((s, _), state)) in run.steps.iter().zip(&run.results).enumerate() {
                let status = match state {
                    State::Pending => l("等待", "Pending"),
                    State::Failed => l("失败", "Failed"),
                    State::Done => l("完成", "Done"),
                    State::Cancelled => l("取消", "Cancelled"),
                    State::Skipped => l("跳过", "Skipped"),
                };
                let line = format!(
                    "{} · {} · {} · {} ms  {}",
                    i + 1,
                    d.catalog.get(&s.id).map_or("?", |t| t.title.as_str()),
                    status,
                    run.elapsed[i].as_millis(),
                    run.failures[i].map_or("", reason)
                );
                ui.text(&line).w_fill().text_size(13);
                report.push_str(&line);
                report.push('\n');
            }
            if run.finished() && button(ui, "复制执行报告", "Copy report") {
                ui.copy_text(report)
            }
            if run.finished() && button(ui, "返回编辑", "Edit again") {
                self.run = None
            }
            return Ok(());
        }
        field(ui, l("工作空间名称", "Workspace name"), &mut self.name);
        for (k, v) in self.data.flows.clone() {
            ui.row().gap(8).children(|ui| {
                if ui.button(&k).outline().clicked() {
                    self.name = k.clone();
                    self.steps = v;
                    self.value.clear();
                    self.review = None
                }
            });
        }
        if self.data.flows.contains_key(&self.name)
            && button(ui, "删除本机工作空间", "Remove saved workspace")
        {
            let key = self.name.clone();
            self.save(d, |s| {
                s.flows.remove(&key);
                s.project_flows.retain(|_, v| v != &key);
            })?;
        }
        hint(
            ui,
            l(
                "沿用已有配置的工作目录和环境组。输入准确名称，逗号分隔。例如「打开 记事本、计算器，左右分屏」。",
                "Use existing profiles and environments. Enter exact names separated by commas. Try “Notepad, Calculator, split screen”.",
            ),
        );
        field(ui, l("应用 / 配置", "App / profile"), &mut self.input);
        if button(ui, "按名称生成工作流草稿", "Draft from names") {
            self.review = None;
            let request = self.input.trim();
            let pair = request
                .strip_suffix("左右分屏")
                .or_else(|| request.strip_suffix("split screen"));
            let names = pair
                .unwrap_or(request)
                .trim_end()
                .trim_end_matches([',', '，'])
                .trim();
            let names = names
                .strip_prefix("打开")
                .unwrap_or(names)
                .replace("然后", ",");
            let mut steps = names
                .split([',', '，', '、'])
                .map(|name| {
                    Ok(Step {
                        id: named_target(d, name, false)?,
                        ..Default::default()
                    })
                })
                .collect::<R<Vec<_>>>()?;
            if pair.is_some() {
                let [left, right] = steps.as_mut_slice() else {
                    return Err(l(
                        "左右分屏需要两个明确的应用或配置名称。",
                        "Split screen requires exactly two apps or profiles.",
                    )
                    .into());
                };
                left.monitor = 1;
                right.monitor = 1;
                right.right = true;
            }
            workspace::validate(&steps).map_err(invalid)?;
            self.steps = steps;
            self.review = None
        }
        for t in d
            .catalog
            .targets()
            .filter(|t| {
                t.configurable
                    && matches!(t.destination, Destination::Program(_))
                    && t.title.to_lowercase().contains(&self.input.to_lowercase())
            })
            .take(6)
        {
            if ui
                .button(format!(
                    "＋ {}  ·  {}",
                    t.title,
                    t.destination.path().unwrap().display()
                ))
                .outline()
                .clicked()
            {
                self.steps.push(Step {
                    id: t.id.clone(),
                    ..Default::default()
                });
                self.review = None
            }
        }
        hint(
            ui,
            l(
                "条件默认依据上一步，可选择更早的结果。屏幕 0 保持原位。多窗或归属不明时停止。",
                "Conditions use the prior result unless changed. Screen 0 preserves layout. Ambiguous windows stop the step.",
            ),
        );
        if self.steps.len() > 32 {
            self.steps.truncate(32);
            self.review = None;
            self.notice = l("最多 32 步", "32 steps maximum").into()
        }
        if self.steps.iter().any(|s| s.binding == Binding::Input)
            && field(
                ui,
                l("本次参数 · 不保存", "Input · not saved"),
                &mut self.value,
            )
        {
            self.review = None;
        }
        hint(
            ui,
            l(
                "动态配置仅允许 {input}、{query}、{text}、{url}。可映射本次输入或成功步骤的配置名、工作目录。失败分支需在来源步骤勾选「失败继续」。",
                "Dynamic profiles accept {input}, {query}, {text}, {url} from this run or a successful step. Enable Continue on a source step to use failure branches.",
            ),
        );
        let mut remove = None;
        let mut up = None;
        let mut bind = None;
        if !self.steps.is_empty() {
            hint(
                ui,
                l(
                    "导入的模板可逐步绑定。先在「应用 / 配置」中输入本机完整名称，再选择要绑定的步骤。原条件和布局会保留。",
                    "To bind a template step, enter an exact local app or profile name above. Binding preserves conditions and layout.",
                ),
            );
        }
        for (i, s) in self.steps.iter_mut().enumerate() {
            let old = s.clone();
            let title = d.catalog.get(&s.id).map_or_else(
                || format!("{} · {}", l("待绑定", "Unbound"), s.id),
                |t| t.title.clone(),
            );
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(format!("{}   {}", i + 1, title))
                    .w_fill()
                    .font_semibold();
                if button(ui, "绑定上方名称", "Bind name above") {
                    bind = Some(i);
                }
            });
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                if ui.button(condition(s.when)).clicked() {
                    s.when = match s.when {
                        When::Always => When::Running,
                        When::Running => When::Absent,
                        When::Absent if i > 0 => When::Success,
                        When::Success => When::Failure,
                        When::Failure => When::Skipped,
                        When::Skipped => When::AllSucceeded,
                        When::AllSucceeded => When::AnyFailure,
                        _ => When::Always,
                    }
                }
                if i > 0 && ui.button(format!("← {}", s.after.unwrap_or(i))).clicked() {
                    s.after = Some(s.after.unwrap_or(i) % i + 1)
                }
                if ui
                    .button(format!("{} {}", l("屏幕", "Display"), s.monitor))
                    .clicked()
                {
                    s.monitor = (s.monitor + 1) % 5
                }
                if s.monitor > 0 {
                    ui.checkbox(&mut s.right, l("右半屏", "Right"));
                }
                ui.checkbox(&mut s.skip_errors, l("失败继续", "Continue"));
                if i > 0 && ui.button("↑").clicked() {
                    up = Some(i)
                }
                if ui.button("×").clicked() {
                    remove = Some(i)
                }
            });
            ui.row().gap(6).children(|ui| {
                let label = match s.binding {
                    Binding::None => l("固定参数", "Fixed arguments"),
                    Binding::Input => l("本次输入", "Run input"),
                    Binding::Profile => l("指定步骤配置名", "Prior profile name"),
                    Binding::Folder => l("指定步骤工作目录", "Prior working folder"),
                };
                if ui.button(label).outline().clicked() {
                    s.binding = match s.binding {
                        Binding::None => Binding::Input,
                        Binding::Input if i > 0 => Binding::Profile,
                        Binding::Profile => Binding::Folder,
                        _ => Binding::None,
                    }
                }
                if s.monitor != 0
                    && ui
                        .button(format!(
                            "{} {} s",
                            l("等待窗口", "Wait for window"),
                            s.timeout()
                        ))
                        .outline()
                        .clicked()
                {
                    s.timeout_secs = match s.timeout() {
                        8 => 15,
                        15 => 30,
                        30 => 60,
                        60 => 3,
                        _ => 8,
                    };
                }
            });
            if old != *s {
                self.review = None
            }
        }
        if let Some(i) = bind {
            self.review = None;
            let id = named_target(d, &self.input, self.steps[i].binding != Binding::None)?;
            if self
                .steps
                .iter()
                .enumerate()
                .any(|(j, s)| j != i && s.id == id)
            {
                return Err(l(
                    "另一条步骤已绑定这个目标。",
                    "Another step already uses this target.",
                )
                .into());
            }
            self.task.stop();
            self.model.clear_advice();
            self.steps[i].id = id;
            self.notice = l(
                "本步已绑定。请重新校验并预演。",
                "Step bound. Validate and preview again.",
            )
            .into();
        }
        if let Some(i) = remove {
            self.steps.remove(i);
            self.review = None
        }
        if let Some(i) = up {
            self.steps.swap(i - 1, i);
            self.review = None
        }
        if self.model.enabled && !self.steps.is_empty() {
            field(ui, l("布局与条件需求", "Layout request"), &mut self.path);
            hint(
                ui,
                l(
                    "只提交需求和已选应用的编号与标题，不含参数、环境或文件路径。",
                    "Only send your request and chosen app numbers and titles. Arguments, environment and paths stay local.",
                ),
            );
            if !self.path.trim().is_empty() {
                let choices=self.steps.iter().enumerate().map(|(i,s)|serde_json::json!({"number":i+1,"title":d.catalog.get(&s.id).map(|t|&t.title)})).collect::<Vec<_>>();
                let data = serde_json::json!({"request":self.path,"choices":choices}).to_string();
                if let Some(reply)=self.model.advise(ui,&mut self.task,
                    r#"Return a JSON array with one object for every choice: [{"number":1,"screen":1,"right":false,"when":"Always"}]. Preserve order. screen is 0 for unchanged, 1..4 otherwise. when must be Always, Running, Absent or Success (previous step succeeded). No other fields."#,data)?{
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Layout{number:usize,screen:u32,right:bool,when:When}
                    let layout:Vec<Layout>=serde_json::from_str(&reply).map_err(|_|bad())?;
                    if layout.len()!=self.steps.len(){return Err(bad())}
                    let mut proposal=self.steps.clone();
                    for (i,item) in layout.into_iter().enumerate(){
                        if item.number!=i+1 || item.screen>4 || !matches!(item.when,When::Always|When::Success|When::Running|When::Absent){return Err(bad())}
                        let s=&mut proposal[i];
                        if s.after.is_some() && item.when==When::Success && s.after!=Some(i){return Err(bad())}
                        s.monitor=item.screen;
                        s.right=item.right;
                        s.when=item.when;
                        ui.text(format!("{} · {} · {} · {}",i+1,condition(s.when),s.monitor,if s.monitor==0{"—"}else if s.right{l("右","Right")}else{l("左","Left")})).text_size(13);
                    }
                    workspace::validate(&proposal).map_err(invalid)?;
                    if button(ui,"采用布局与条件草稿","Use layout and condition draft"){
                        self.steps=proposal;self.review=None;self.model.clear_advice();
                    }
                }
            }
        }
        if !self.steps.is_empty() && button(ui, "校验并预演", "Validate & preview") {
            self.review = Some(self.validate(d)?)
        }
        if let Some(review) = &self.review {
            for (s, r) in review {
                ui.text(format!(
                    "{} · {} · {} {} · {:?} · env ×{}",
                    s.id,
                    condition(s.when),
                    r.program.display(),
                    flowgo_actions::display_arguments(&r.profile.arguments),
                    r.profile.working_dir,
                    r.profile.environment.variables.len()
                ))
                .text_size(12)
                .w_fill();
            }
            if button(ui, "保存工作空间", "Save workspace") {
                if !name_ok(&self.name) || self.validate(d)? != *review {
                    return Err(bad());
                }
                let k = self.name.clone();
                let v = self.steps.clone();
                self.save(d, |s| {
                    s.flows.insert(k, v);
                })?;
            } else if ui
                .button(l(
                    "确认执行 · 可能启动程序或调整窗口",
                    "Run now · may launch apps or move windows",
                ))
                .primary()
                .clicked()
            {
                if self.validate(d)? != *review {
                    return Err(bad());
                }
                self.run = self.review.take().map(Run::start)
            }
        }
        Ok(())
    }
}

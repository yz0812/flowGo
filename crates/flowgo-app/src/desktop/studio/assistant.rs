use super::*;
use chrono::{Datelike, Days, Local};
use serde_json::json;
use url::Url;
#[derive(Default)]
pub(super) struct Session {
    pub(super) enabled: bool,
    pub(super) reply: Option<(Submission, String)>,
    active: Option<Submission>,
    limits: Limits,
    endpoint: String,
    model: String,
    key: String,
    pub(super) preview: Option<Submission>,
    used: u64,
    requested: u32,
    reported: u32,
    calls: u32,
    fixed: bool,
    compare: bool,
}
#[derive(Clone, Copy, PartialEq)]
struct Limits {
    seconds: u64,
    tokens: u32,
    budget: u32,
    calls: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            seconds: 35,
            tokens: 1024,
            budget: 0,
            calls: 20,
        }
    }
}
#[derive(Clone, PartialEq)]
pub(super) struct Submission {
    limits: Limits,
    url: String,
    model: String,
    key: String,
    instruction: String,
    text: String,
}
impl Submission {
    fn validate(&self) -> R<()> {
        let u = Url::parse(&self.url).map_err(|_| bad())?;
        if !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
            || !(u.scheme() == "https"
                || (u.scheme() == "http"
                    && matches!(u.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))))
            || !name_ok(&self.model)
            || self.instruction.trim().is_empty()
            || self.instruction.len() > 4096
            || self.text.trim().is_empty()
            || self.text.len() > 32768
            || self.key.len() > 80
            || !self
                .key
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"-_.".contains(&v))
            || self.url.chars().any(char::is_control)
            || self.url.trim() != self.url
        {
            return Err(bad());
        }
        Ok(())
    }
    fn send(&self, t: Ticket) -> R<(String, Option<u64>)> {
        self.validate()?;
        let config = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(self.limits.seconds)))
            .build();
        let agent = ureq::Agent::new_with_config(config);
        let endpoint = Url::parse(&self.url).map_err(|_| bad())?;
        let mut req = agent.post(endpoint.as_str());
        if !self.key.is_empty() {
            let token = windows::model_credential(&self.key).map_err(|_| {
                l(
                    "无法读取指定的本机凭据，未发送。",
                    "Could not read the selected credential. Nothing sent.",
                )
                .to_string()
            })?;
            if token.chars().any(char::is_control) {
                return Err(bad());
            }
            req = req.header("Authorization", format!("Bearer {token}"))
        }
        let body = json!({"model":self.model,"stream":false,"max_tokens":self.limits.tokens,
            "messages":[{"role":"system","content":self.instruction},{"role":"user","content":self.text}]});
        if !t.current() {
            return Err(bad());
        }
        let error = || {
            l(
                "提供方不可用或响应无效，输入仍在。",
                "Provider unavailable or invalid response. Input preserved.",
            )
            .to_owned()
        };
        let mut response = req.send_json(body).map_err(|_| error())?;
        if !t.current() || !response.status().is_success() {
            return Err(error());
        }
        let data: serde_json::Value = response
            .body_mut()
            .with_config()
            .limit(256 * 1024)
            .read_json()
            .map_err(|_| error())?;
        let s = data["choices"][0]["message"]["content"]
            .as_str()
            .filter(|v| !v.trim().is_empty() && v.len() <= 65536 && !v.contains('\0'))
            .ok_or_else(error)?;
        if !t.current() {
            return Err(bad());
        }
        Ok((s.into(), data["usage"]["total_tokens"].as_u64()))
    }
}
impl Session {
    pub(super) fn record_usage(&mut self, tokens: Option<u64>) {
        if let Some(n) = tokens {
            self.used = self.used.saturating_add(n);
            self.reported += 1;
        }
    }
    fn usage(&self, ui: &mut Ui<'_>) {
        let budget = if self.limits.budget == 0 {
            l("不限", "off").into()
        } else {
            self.limits.budget.to_string()
        };
        hint(
            ui,
            &format!(
                "{} {}/{} · {} {}/{} tokens",
                l("会话请求", "Session requests"),
                self.calls,
                self.limits.calls,
                l("已申请输出", "Requested output"),
                self.requested,
                budget
            ),
        );
        if self.calls > 0 {
            let n = self.calls.saturating_sub(self.reported);
            let usage = if self.reported == 0 {
                l("未报告", "Unavailable").to_string()
            } else {
                format!("{} tokens", self.used)
            };
            hint(
                ui,
                &format!(
                    "{} {usage} · {} {n}",
                    l("提供方已报告总用量", "Reported total usage"),
                    l("尚无用量数据的请求", "Requests without usage data")
                ),
            );
        }
    }

    fn preview_ui(&self, ui: &mut Ui<'_>, request: &Submission) -> R<()> {
        let target = Url::parse(&request.url).map_err(|_| bad())?;
        let location = if matches!(target.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")) {
            l("本机地址", "Loopback address")
        } else {
            l("外部 HTTPS 地址", "Remote HTTPS address")
        };
        let credential = if request.key.is_empty() {
            l("不附带凭据", "No credential")
        } else {
            l("附带指定凭据", "With the specified credential")
        };
        ui.text(format!(
            "{location} · {credential}\n{} → {}",
            request.model, target
        ))
        .w_fill()
        .font_semibold();
        hint(
            ui,
            &format!(
                "{} {} s · {} {} tokens · {} {} B",
                l("超时", "Timeout"),
                request.limits.seconds,
                l("最多输出", "Output limit"),
                request.limits.tokens,
                l("本次原文", "Input"),
                request.text.len()
            ),
        );
        ui.text(l("指令", "Instruction")).font_semibold();
        ui.text(&request.instruction).w_fill().text_size(13);
        ui.text(l("将提交的原文", "Text to send")).font_semibold();
        ui.text(&request.text).w_fill().text_size(13);
        Ok(())
    }

    fn submit(&mut self, task: &mut StudioTask, request: Submission, advice: bool) -> R<()> {
        if !self.enabled || self.preview.as_ref() != Some(&request) || task.pending.is_some() {
            return Err(bad());
        }
        request.validate()?;
        if self.calls >= self.limits.calls {
            return Err(l("已达会话调用上限。", "Session request limit reached.").into());
        }
        let total = self.requested.saturating_add(request.limits.tokens);
        if self.limits.budget != 0 && total > self.limits.budget {
            return Err(l(
                "本次申请会超过会话输出预算。请调低单次输出或调整预算后重新预览。",
                "Request exceeds session output budget. Change the limits and preview again.",
            )
            .into());
        }
        task.start(move |t| {
            let (text, usage) = request.send(t)?;
            Ok(if advice {
                Answer::Advice(request, text, usage)
            } else {
                Answer::Model(text, usage)
            })
        })?;
        if advice {
            task.kind = JobKind::Advice;
        }
        // Count the approved request even if cancelled or no usage is reported.
        // A provider may already have received it.
        self.preview = None;
        self.calls += 1;
        self.requested = total;
        Ok(())
    }
    pub(super) fn clear_advice(&mut self) {
        self.preview = None;
        self.active = None;
        self.reply = None;
    }
    pub(super) fn advise(
        &mut self,
        ui: &mut Ui<'_>,
        task: &mut StudioTask,
        instruction: &str,
        text: String,
    ) -> R<Option<String>> {
        if !self.enabled {
            return Ok(None);
        }
        let req = Submission {
            limits: self.limits,
            url: self.endpoint.clone(),
            key: self.key.clone(),
            model: self.model.clone(),
            instruction: instruction.to_owned(),
            text,
        };
        if self.active.as_ref().is_some_and(|v| v != &req) {
            if task.kind == JobKind::Advice {
                task.stop()
            }
            self.clear_advice()
        }
        if let Some((source, result)) = &self.reply
            && source == &req
        {
            if button(ui, "丢弃模型建议", "Discard suggestion") {
                self.clear_advice();
                return Ok(None);
            }
            return Ok(Some(result.clone()));
        }
        if task.pending.is_some() {
            return Ok(None);
        }
        if self.preview.as_ref() != Some(&req) {
            if button(ui, "预览模型请求", "Preview model request") {
                req.validate()?;
                self.active = Some(req.clone());
                self.preview = Some(req);
            }
            return Ok(None);
        }
        self.usage(ui);
        self.preview_ui(ui, &req)?;
        if button(ui, "取消提交", "Cancel submission") {
            self.clear_advice()
        } else if button(ui, "确认发送一次", "Confirm and send once") {
            self.submit(task, req, true)?;
        }
        Ok(None)
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Tsv,
    Markdown,
    Plain,
}
fn table(input: &str, format: Format) -> String {
    let headings = [l("任务", "Task"), l("负责人", "Owner"), l("期限", "Due")];
    let mut out = match format {
        Format::Tsv => format!("{}\n", headings.join("\t")),
        Format::Markdown => format!("| {} |\n| --- | --- | --- |\n", headings.join(" | ")),
        Format::Plain => String::new(),
    };
    for s in input.lines().filter(|s| !s.trim().is_empty()).take(500) {
        let mut cols = [String::new(), String::new(), String::new()];
        for (i, part) in s.split([',', '，', '；', ';', '\t']).enumerate() {
            let p = part.trim().trim_start_matches("- ");
            let (column, v) = if let Some((k, v)) = p.split_once([':', '：']) {
                match k.trim().to_lowercase().as_str() {
                    "负责人" | "owner" => (1, v.trim()),
                    "期限" | "截止" | "截止时间" | "due" => (2, v.trim()),
                    "任务" | "事项" | "task" => (0, v.trim()),
                    _ => (0, p),
                }
            } else if i > 0 && (p.contains(['月', '日', '周', '/']) || p.starts_with("明天")) {
                (2, p)
            } else {
                (0, p)
            };
            if !cols[column].is_empty() {
                cols[column].push(' ')
            }
            if format == Format::Tsv && v.starts_with(['=', '+', '-', '@']) {
                cols[column].push('\'')
            }
            cols[column].push_str(v)
        }
        match format {
            Format::Tsv => out.push_str(&cols.join("\t")),
            Format::Markdown => {
                let cells = cols.map(|v| v.replace('\\', "\\\\").replace('|', "\\|"));
                out.push_str(&format!("| {} |", cells.join(" | ")));
            }
            Format::Plain => out.push_str(&format!(
                "{}  ·  {} {}  ·  {} {}",
                cols[0], headings[1], cols[1], headings[2], cols[2]
            )),
        }
        out.push('\n')
    }
    out
}
impl Studio {
    pub(super) fn assistant(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        hint(
            ui,
            l(
                "本机规则 · 原文在上方，转换结果在下方。模型只在本次会话内启用。",
                "Local rules · compare input with the editable result below. Models are session-only.",
            ),
        );
        let mut changed = area(
            ui,
            l("原文 / OCR 校对", "Original / verify OCR"),
            &mut self.input,
        );
        hint(
            ui,
            l(
                "可用 Win+Shift+S 截取选区。只在点击后读取剪贴板图像，核对数字后再转换。",
                "Use Win+Shift+S to snip a region. Read the clipboard image only on click. Verify numbers before conversion.",
            ),
        );
        hint(
            ui,
            l(
                "内置截图会在 2 秒后开始。拖动框选，按 Esc 或右键取消。只在本机识别，不写入剪贴板。",
                "After 2 seconds drag to capture. Esc or right-click cancels. Local OCR only, clipboard unchanged.",
            ),
        );
        let capture_table = button(ui, "框选并识别表格", "Capture table");
        if capture_table || button(ui, "框选并识别文字", "Capture text") {
            self.model.preview = None;
            self.output.clear();
            self.task.start(move |t| {
                use flowgo_files::worker::Task;
                for _ in 0..20 {
                    if !t.current() {
                        return Err(bad());
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let region = windows::capture_region(|| t.current()).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::Interrupted {
                        l("已取消截图。", "Capture cancelled.").to_owned()
                    } else {
                        l(
                            "无法截图，请缩小选区后重试。",
                            "Cannot capture. Try a smaller area.",
                        )
                        .to_owned()
                    }
                })?;
                let frame = image::RgbaImage::from_raw(region.width, region.height, region.rgba)
                    .ok_or_else(bad)?;
                let mut png = std::io::Cursor::new(Vec::new());
                frame
                    .write_to(&mut png, image::ImageFormat::Png)
                    .map_err(|_| bad())?;
                let op = if capture_table {
                    Task::Table
                } else {
                    Task::Image
                };
                Ok(Answer::Output(op.run(png.get_ref(), &t).map_err(ioerr)?))
            })?;
        }
        let table_ocr = button(
            ui,
            "识别截图表格 · 按位置估算行列",
            "Recognize table from screenshot · estimated cells",
        );
        if table_ocr
            || button(
                ui,
                "读取当前截图并在本机 OCR",
                "Read clipboard image and OCR locally",
            )
        {
            let png = ui.clipboard_image().ok_or_else(bad)?.into_png();
            self.model.preview = None;
            self.output.clear();
            self.task.start(move |t| {
                use flowgo_files::worker::Task;
                let operation = if table_ocr { Task::Table } else { Task::Image };
                Ok(Answer::Output(operation.run(&png, &t).map_err(ioerr)?))
            })?;
        }
        if let Some(h) = self.selection.first().cloned() {
            hint(ui, h.name());
            if button(ui, "本机 OCR · 读取第一项", "Local OCR · first item") {
                self.selection(d)?;
                let view = d.files.clone();
                self.task.start(move |t| {
                    Ok(Answer::Output(view.document(&h, &t, true).map_err(ioerr)?))
                })?;
            }
        }
        if !self.output.is_empty() && self.task.pending.is_none() {
            let numeric = self
                .output
                .lines()
                .enumerate()
                .filter(|(_, s)| s.chars().any(|c| c.is_ascii_digit()))
                .take(20)
                .map(|(i, _)| (i + 1).to_string())
                .collect::<Vec<_>>();
            if !numeric.is_empty() {
                hint(
                    ui,
                    &format!(
                        "{} {}",
                        l(
                            "请核对含数字的行（前 20 行）",
                            "Review numeric lines (first 20)"
                        ),
                        numeric.join(", ")
                    ),
                )
            }
            if button(
                ui,
                "按连续空格分列为制表符文本",
                "Split on repeated spaces into TSV",
            ) {
                let mut rows = Vec::new();
                let mut expected = None;
                let mut gaps = 0;
                for line in self.output.lines().filter(|v| !v.trim().is_empty()) {
                    let fields = line
                        .split(['\t', '　'])
                        .flat_map(|part| part.split("  "))
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(|v| {
                            if v.starts_with(['=', '+', '-', '@']) {
                                format!("'{v}")
                            } else {
                                v.to_owned()
                            }
                        })
                        .collect::<Vec<_>>();
                    if *expected.get_or_insert(fields.len()) != fields.len() {
                        gaps += 1
                    }
                    rows.push(fields.join("\t"));
                }
                self.output = rows.join("\n");
                self.notice = format!(
                    "{} {gaps}",
                    l("与首行列数不同的行数", "Rows with different column counts")
                );
            }
        }
        if !self.output.is_empty()
            && button(ui, "以校对结果替换原文", "Use corrected result as input")
        {
            self.input = std::mem::take(&mut self.output);
            changed = true
        }
        if changed {
            self.task.stop();
            self.model.preview = None;
            self.output.clear()
        }
        hint(
            ui,
            l(
                "本机整理待办 · 缺项留空，最多 500 行",
                "Format tasks locally · leave gaps blank, up to 500 lines",
            ),
        );
        ui.row().gap(8).children(|ui| {
            for (label, format) in [
                (l("制表符文本", "TSV"), Format::Tsv),
                ("Markdown", Format::Markdown),
                (l("纯文本", "Plain text"), Format::Plain),
            ] {
                if ui.button(label).outline().clicked() {
                    self.task.stop();
                    self.model.preview = None;
                    self.output = table(&self.input, format);
                }
            }
        });
        if ui
            .checkbox(
                &mut self.model.enabled,
                l("启用模型 · 本次会话", "Enable model for this session"),
            )
            .changed()
        {
            self.task.stop();
            self.model.clear_advice();
            if !self.model.enabled {
                self.model.model.clear();
                self.model.endpoint.clear();
                self.model.key.clear();
                self.output.clear()
            }
        }
        if !self.model.enabled {
            return Ok(());
        }
        let mut dirty = field(ui, l("完整端点", "Chat endpoint"), &mut self.model.endpoint);
        if dirty && !self.model.key.is_empty() {
            self.model.key.clear();
            self.notice = l(
                "端点已更改，请重新选择凭据名。",
                "Endpoint changed. Re-enter the credential name.",
            )
            .into();
        }
        dirty |= field(ui, l("模型", "Model"), &mut self.model.model);
        dirty |= field(
            ui,
            l("凭据名 · 可空", "Credential (optional)"),
            &mut self.model.key,
        );
        hint(
            ui,
            l(
                "兼容 Chat Completions 的 HTTPS 或本机 HTTP。凭据管理器目标为 flowGo/ai-名称。单次输入 32 KiB。",
                "Chat Completions over HTTPS or loopback HTTP. Credential target flowGo/ai-name. Input up to 32 KiB.",
            ),
        );
        let limits = &mut self.model.limits;
        ui.row().gap(6).children(|ui| {
            if ui
                .button(format!("{} {} s", l("超时", "Timeout"), limits.seconds))
                .outline()
                .clicked()
            {
                limits.seconds = match limits.seconds {
                    35 => 60,
                    60 => 90,
                    90 => 15,
                    _ => 35,
                };
                dirty = true;
            }
            if ui
                .button(format!("{} {} tokens", l("输出", "Output"), limits.tokens))
                .outline()
                .clicked()
            {
                limits.tokens = match limits.tokens {
                    1024 => 2048,
                    2048 => 4096,
                    4096 => 512,
                    _ => 1024,
                };
                dirty = true;
            }
            if ui
                .button(format!(
                    "{} {} {}",
                    l("上限", "Limit"),
                    limits.calls,
                    l("次", "calls")
                ))
                .outline()
                .clicked()
            {
                limits.calls = match limits.calls {
                    20 => 50,
                    50 => 5,
                    5 => 10,
                    _ => 20,
                };
                dirty = true;
            }
        });
        let cap = if limits.budget == 0 {
            l("不限", "off").into()
        } else {
            limits.budget.to_string()
        };
        if ui
            .button(format!(
                "{} · {cap}",
                l("会话输出预算", "Session output budget")
            ))
            .outline()
            .clicked()
        {
            limits.budget = match limits.budget {
                0 => 4096,
                4096 => 16384,
                16384 => 65536,
                _ => 0,
            };
            dirty = true;
        }
        hint(
            ui,
            l(
                "每次确认计入一次请求，按申请的最大输出扣减预算。取消、失败或未报告用量时不退回额度。实际计费以提供方为准。",
                "Approved requests count at their output limit, even if cancelled or unreported. Actual billing depends on the provider.",
            ),
        );
        for prompt in [
            l(
                "翻译为中文，保留数字和格式",
                "Translate to English, preserving numbers and formatting",
            ),
            l("摘要并列出待办", "Summarize and extract tasks"),
            l("解释这段文字", "Explain the text"),
            l("改写为简洁的回复", "Rewrite as a concise reply"),
        ] {
            if ui.button(prompt).outline().clicked() {
                self.value = prompt.into();
                dirty = true
            }
        }
        let mut remove = None;
        for (name, instruction) in &self.data.templates {
            ui.row().gap(8).children(|ui| {
                if ui.button(name).clicked() {
                    self.name = name.clone();
                    self.value = instruction.clone();
                    dirty = true
                }
                if button(ui, "删除指令", "Delete instruction") {
                    remove = Some(name.clone());
                }
            });
        }
        if let Some(name) = remove {
            self.save(d, |s| {
                s.templates.remove(&name);
            })?;
        }
        dirty |= area(
            ui,
            l("指令 · 请勿包含样本", "Instruction · exclude samples"),
            &mut self.value,
        );
        if dirty {
            self.task.stop();
            self.model.clear_advice()
        }
        field(ui, l("模板名称", "Template name"), &mut self.name);
        if button(ui, "仅保存指令", "Save instruction only") {
            let k = self.name.clone();
            let v = self.value.clone();
            if !name_ok(&k) || v.is_empty() || v.len() > 4096 {
                return Err(bad());
            }
            self.save(d, |s| {
                s.templates.insert(k, v);
            })?;
        }
        self.model.usage(ui);
        let request = Submission {
            limits: self.model.limits,
            url: self.model.endpoint.clone(),
            model: self.model.model.clone(),
            key: self.model.key.clone(),
            instruction: self.value.clone(),
            text: self.input.clone(),
        };
        if self.model.preview.as_ref() != Some(&request) {
            if button(ui, "预览发送内容", "Preview request") {
                request.validate()?;
                self.model.preview = Some(request)
            }
        } else {
            self.model.preview_ui(ui, &request)?;
            if button(ui, "取消提交", "Cancel submission") {
                self.model.preview = None
            } else if ui
                .button(l("确认发送一次", "Confirm and send once"))
                .primary()
                .clicked()
            {
                self.model.submit(&mut self.task, request, false)?;
                self.output.clear();
            }
        }
        Ok(())
    }
    pub(super) fn compare_and_insert(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.checkbox(
            &mut self.model.compare,
            l(
                "按行对照 · 最多 20 处，单行预览 256 字符",
                "Compare by line · up to 20 changes, 256 characters per line",
            ),
        );
        if self.model.compare {
            let mut before = self.input.lines();
            let mut after = self.output.lines();
            let mut changes = 0;
            for i in 1.. {
                let (a, b) = (before.next(), after.next());
                if a.is_none() && b.is_none() {
                    break;
                }
                if a == b {
                    continue;
                }
                for (sign, line) in [("−", a), ("+", b)] {
                    if let Some(s) = line {
                        ui.text(format!(
                            "{i} {sign} {}",
                            s.chars().take(256).collect::<String>()
                        ))
                        .text_size(13)
                        .w_fill();
                    }
                }
                changes += 1;
                if changes == 20 {
                    break;
                }
            }
            if changes == 0 {
                hint(ui, l("行内容一致", "Lines match"));
            }
        }
        if self.paste.is_some()
            && self.task.pending.is_none()
            && button(
                ui,
                "确认回填到原编辑框",
                "Confirm insert into original edit",
            )
        {
            self.paste
                .take()
                .ok_or_else(bad)?
                .insert(handle(ui).ok_or_else(bad)?, &self.output, |p| {
                    d.prefs.clipboard.accepts_owner(p)
                })
                .map_err(|_| {
                    l(
                        "焦点或选区已变，请手动复制。",
                        "Target changed. Copy manually.",
                    )
                    .to_string()
                })?;
        }
        Ok(())
    }
    pub(super) fn search(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        hint(
            ui,
            l(
                "本机规则 · 例如「在 @work 找上周改过的 PDF 报价单，最大的排前面」。选定范围后可编辑，再交给专业搜索。",
                "Local rules · Try “@work last week pdf quote largest”. Edit filters before opening Search.",
            ),
        );
        if field(ui, l("需求或动作", "Question or action"), &mut self.input) {
            self.query = None;
            self.search_root = None;
            self.model.clear_advice();
            self.task.stop();
            self.output.clear()
        }
        if ui
            .checkbox(
                &mut self.model.fixed,
                l(
                    "固定日期 · 取消勾选则保留相对时间",
                    "Freeze dates · otherwise keep relative dates",
                ),
            )
            .changed()
        {
            self.query = None;
            self.search_root = None;
            self.model.clear_advice();
            if self.task.kind == JobKind::Advice {
                self.task.stop();
            }
        }
        let today = Local::now();
        hint(ui, &format!("{} · {}", today.date_naive(), today.offset()));
        if button(ui, "查找动作与设置", "Suggest actions and settings") {
            self.task.stop();
            self.output = [
                ("快捷键 热键 唤醒 hotkey", "设置 → 快捷键"),
                ("历史 剪贴板 clipboard", "设置 → 功能模块 → 剪贴板"),
                ("应用 配置 启动 app", "设置 → 应用管理"),
                ("别名 alias", "设置 → 搜索与启动"),
                ("颜色 外观 theme", "设置 → 外观"),
                ("权限 目录 文件 索引 index", "设置 → 文件索引"),
                ("重命名 整理 rename", "文件搜索 → 批量整理"),
                ("置顶 最上面 固定窗口 topmost", l("固定 flowGo 主搜索窗口 → Ctrl+P", "Pin the flowGo launcher → Ctrl+P")),
                ("置顶 最上面 固定窗口 topmost", l("将其他窗口置顶 → 效率中心 → 片段与来源 → 管理已收录应用的窗口 → 置顶", "Pin an application window → Snippets & sources → Manage included app windows → Always on top")),
                ("窗口 切换 window", "Ctrl+K → 已有窗口"),
                ("翻译 粘贴 translate", "效率中心 → 智能粘贴"),
            ]
            .iter()
            .filter(|(keys, _)| {
                keys.split_whitespace()
                    .any(|k| self.input.to_lowercase().contains(k))
            })
            .map(|(_, v)| *v)
            .collect::<Vec<_>>()
            .join("\n");
            if self.output.is_empty() {
                self.notice =
                    l("未找到匹配的动作或设置。", "No matching action or setting.").into();
            } else {
                self.notice.clear();
            }
        }
        if !d.prefs.files.enabled || d.index_paused {
            return Ok(());
        }
        for r in &d.prefs.files.roots {
            if ui
                .button(format!(
                    "{} @{}  ·  {}",
                    l("限定", "Limit to"),
                    r.alias,
                    r.path.display()
                ))
                .outline()
                .clicked()
            {
                self.model.clear_advice();
                self.task.stop();
                self.search_root = None;
                self.query = None;
                let question = scoped_question(&self.input, r)?;
                self.search_root = Some(r.identity.clone());
                match interpret(&question, r, today.date_naive(), self.model.fixed) {
                    Ok((req, range)) => {
                        self.query = Some(req);
                        self.notice = range;
                    }
                    Err(_) if self.model.enabled => {
                        self.notice = l(
                            "本机规则无法确定条件，可编辑需求或预览模型请求。",
                            "No clear local filters. Edit the question or preview a model request.",
                        )
                        .into();
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        if self.model.enabled
            && let Some(id) = &self.search_root
            && let Some(r) = d.prefs.files.roots.iter().find(|r| &r.identity == id)
        {
            let question = scoped_question(&self.input, r)?;
            hint(ui, &format!("@{} · {}", r.alias, r.path.display()));
            hint(
                ui,
                l(
                    "可选模型解析 · 仅提交问题，不附目录树。采用后仍可修改。",
                    "Optional model filters. Only the question is sent, without a directory tree.",
                ),
            );
            if let Some(reply)=self.model.advise(ui,&mut self.task,
                r#"Return only JSON {"name":"filename words","extension":"pdf","date":"lastweek","order":"largest","min_bytes":0}. extension is empty or pdf/docx/xlsx/pptx/md/txt/png/jpg/rs. date is empty, today, yesterday, lastweek or last7days. order is empty, largest, smallest or newest. Use empty fields for unspecified criteria. For ambiguity return only {"clarify":"question"}. Never return paths, operators or executable instructions."#,
                question)?{
                match suggestion(&reply,r,today.date_naive(),self.model.fixed)?{
                    Suggestion::Clarify(v)=>hint(ui,&v),
                    Suggestion::Filter(new,dates)=>{
                        ui.text(format!("@{} · {} · {} · {:?} · ≥ {} B",r.alias,new.input,dates,new.sort,new.min_bytes)).w_fill().text_size(13);
                        if button(ui,"采用筛选草稿","Use suggested filters"){
                            self.query=Some(new);self.notice=dates;self.model.clear_advice()
                        }
                    }
                }
            }
        }
        if let Some(q) = &mut self.query {
            if let Some(r) = d
                .prefs
                .files
                .roots
                .iter()
                .find(|r| Some(&r.identity) == q.root.as_ref())
            {
                ui.text(format!("@{} · {}", r.alias, r.path.display()))
                    .w_fill()
                    .font_semibold();
            }
            field(ui, l("文件名筛选", "Name filters"), &mut q.input);
            hint(
                ui,
                &format!("{:?} · {}", q.sort, if q.reverse { "↓" } else { "↑" }),
            );
            if button(ui, "切换排序字段", "Cycle sort field") {
                use flowgo_core::index::Sort;
                q.sort = match q.sort {
                    Sort::Name => Sort::Size,
                    Sort::Size => Sort::Modified,
                    Sort::Modified => Sort::Created,
                    Sort::Created => Sort::Path,
                    _ => Sort::Name,
                }
            }
            if q.min_bytes > 0 && ui.button(format!("≥ {} B ×", q.min_bytes)).clicked() {
                q.min_bytes = 0;
            }
            ui.checkbox(&mut q.reverse, l("降序", "Descending"));
            if button(ui, "打开专业搜索", "View results") {
                if q.input.trim().is_empty()
                    || q.input.len() > 1024
                    || q.input.contains('@')
                    || flowgo_files::text::explicit(&q.input)
                    || !d
                        .prefs
                        .files
                        .roots
                        .iter()
                        .any(|r| Some(&r.identity) == q.root.as_ref())
                {
                    return Err(bad());
                }
                flowgo_files::query::NameFilter::parse(&q.input, std::time::SystemTime::now())
                    .map_err(|_| bad())?;
                d.port
                    .as_ref()
                    .ok_or_else(bad)?
                    .send(Message::Filter(q.clone()))
            }
        }
        self.semantic(d, ui)
    }
}
enum Suggestion {
    Clarify(String),
    Filter(Request, String),
}
fn suggestion(
    text: &str,
    root: &flowgo_core::index::Root,
    today: chrono::NaiveDate,
    fixed: bool,
) -> R<Suggestion> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        name: String,
        extension: String,
        date: String,
        order: String,
        min_bytes: u64,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Clarification {
        clarify: String,
    }
    if let Ok(c) = serde_json::from_str::<Clarification>(text)
        && name_ok(&c.clarify)
    {
        return Ok(Suggestion::Clarify(c.clarify));
    }
    let f: Fields = serde_json::from_str(text).map_err(|_| bad())?;
    if !matches!(
        f.extension.as_str(),
        "" | "pdf" | "docx" | "xlsx" | "pptx" | "md" | "txt" | "png" | "jpg" | "rs"
    ) || f.name.len() > 192
        || !f
            .name
            .chars()
            .all(|v| v.is_alphanumeric() || " ._-".contains(v))
        || f.name.split_whitespace().any(|s| {
            s.starts_with('-') || matches!(s.to_lowercase().as_str(), "and" | "or" | "not")
        })
    {
        return Err(bad());
    }
    let mut q = Request {
        root: Some(root.identity.clone()),
        min_bytes: f.min_bytes,
        ..Default::default()
    };
    let mut date = String::new();
    if !f.date.is_empty() {
        let term = match f.date.as_str() {
            "lastweek" => "last week",
            "last7days" => "last 7 days",
            "today" => "today",
            "yesterday" => "yesterday",
            _ => return Err(bad()),
        };
        let (parsed, range) = interpret(term, root, today, fixed)?;
        date = range;
        q.input = parsed.input;
    }
    if !f.extension.is_empty() {
        q.input.push_str(&format!(" ext:{}", f.extension))
    }
    q.input = format!("{} {}", q.input, f.name).trim().to_owned();
    if q.input.is_empty() {
        return Err(bad());
    }
    use flowgo_core::index::Sort;
    (q.sort, q.reverse) = match f.order.as_str() {
        "" => (Sort::Name, false),
        "largest" => (Sort::Size, true),
        "smallest" => (Sort::Size, false),
        "newest" => (Sort::Modified, true),
        _ => return Err(bad()),
    };
    flowgo_files::query::NameFilter::parse(&q.input, std::time::SystemTime::now())
        .map_err(|_| bad())?;
    Ok(Suggestion::Filter(q, date))
}
fn scoped_question(input: &str, root: &flowgo_core::index::Root) -> R<String> {
    let s = input.trim();
    if s.is_empty() || s.len() > 1024 {
        return Err(bad());
    }
    let Some((head, tail)) = s.split_once('@') else {
        return Ok(s.into());
    };
    let alias = tail.split_whitespace().next().ok_or_else(bad)?;
    if tail.starts_with(char::is_whitespace)
        || tail.contains('@')
        || alias.to_lowercase() != root.alias.to_lowercase()
    {
        return Err(l(
            "目录别名与选定范围不符。",
            "Folder alias does not match the selected scope.",
        )
        .into());
    }
    let text = format!("{} {}", head.trim(), tail[alias.len()..].trim());
    if text.trim().is_empty() {
        return Err(bad());
    }
    Ok(text.trim().into())
}
fn interpret(
    input: &str,
    root: &flowgo_core::index::Root,
    today: chrono::NaiveDate,
    fixed: bool,
) -> R<(Request, String)> {
    use flowgo_core::index::Sort;
    let mut s = input.trim().to_lowercase();
    if s.len() > 1024 || s.contains([':', '*', '?', '(', ')', '!', '|', '/', '\\', '"']) {
        return Err(bad());
    }
    if s.contains('@') {
        return Err(bad());
    }
    let mut terms = vec![];
    let mut range = String::new();
    let mut sort = Sort::Name;
    let mut reverse = false;
    for (keys, code) in [
        (["上周", "last week"], "lastweek"),
        (["近七天", "last 7 days"], "last7days"),
        (["最近7天", "最近七天"], "last7days"),
        (["今天", "today"], "today"),
        (["昨天", "yesterday"], "yesterday"),
    ] {
        if keys.iter().any(|k| s.contains(k)) {
            if !range.is_empty() {
                return Err(bad());
            }
            for k in keys {
                s = s.replace(k, " ")
            }
            let monday = today - Days::new(today.weekday().num_days_from_monday().into());
            let (a, b) = match code {
                "lastweek" => (monday - Days::new(7), monday - Days::new(1)),
                "last7days" => (today - Days::new(6), today),
                "yesterday" => (today - Days::new(1), today - Days::new(1)),
                _ => (today, today),
            };
            range = format!("{a}..{b}");
            terms.push(format!("dm:{}", if fixed { &range } else { code }));
        }
    }
    for (term, kind, desc) in [
        ("最大的排前面", Sort::Size, true),
        ("最大", Sort::Size, true),
        ("largest", Sort::Size, true),
        ("最小", Sort::Size, false),
        ("最新", Sort::Modified, true),
        ("newest", Sort::Modified, true),
    ] {
        if s.contains(term) {
            if sort != Sort::Name {
                return Err(bad());
            }
            sort = kind;
            reverse = desc;
            s = s.replace(term, " ")
        }
    }
    for ext in [
        "pdf", "docx", "xlsx", "pptx", "md", "txt", "png", "jpg", "rs",
    ] {
        if s.split_whitespace().any(|v| v == ext) || ext == "pdf" && s.contains(ext) {
            terms.push(format!("ext:{ext}"));
            s = s.replacen(ext, " ", 1);
        }
    }
    for k in [
        "修改过的",
        "改过的",
        "修改的",
        "文件名包含",
        "名字包含",
        "帮我找",
        "找一下",
        "找出",
        "查找",
        "，",
        ",",
        "。",
    ] {
        s = s.replace(k, " ")
    }
    let name = s
        .trim()
        .trim_start_matches("在 ")
        .trim()
        .trim_start_matches('找')
        .trim();
    if !name.is_empty() {
        terms.push(name.to_string())
    }
    if terms.is_empty() {
        return Err(bad());
    }
    Ok((
        Request {
            input: terms.join(" "),
            root: Some(root.identity.clone()),
            sort,
            reverse,
            ..Default::default()
        },
        range,
    ))
}

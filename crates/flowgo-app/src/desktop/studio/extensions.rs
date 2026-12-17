//! Data-only packages and profiles. Neither can contain a host executable or grants.
use super::*;
mod icons;
mod releases;
pub(super) use icons::Icons;
pub(super) use releases::Releases;
mod market;
mod signature;
pub(super) use market::{Catalog, Policy};
mod sync;
mod theme;
use flowgo_core::{Accent, HomeLayout, Language, portable::DisplayProfile};
use sha2::{Digest, Sha256};
pub(super) use signature::Candidate;
pub(super) use sync::{Listing, Review, SyncLog, SyncSession};
pub(super) use theme::{Bundle, Editor};
use url::Url;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    display: DisplayProfile,
    language: Language,
    accent: Accent,
    #[serde(default)]
    layout: HomeLayout,
}
impl Profile {
    fn snapshot(p: &Preferences) -> Self {
        Self {
            display: DisplayProfile::from(p),
            language: p.language,
            accent: p.accent,
            layout: p.layout.clone(),
        }
    }
    fn validate(&self) -> R<()> {
        if !self.layout.valid() {
            return Err(bad());
        }
        Ok(())
    }
    fn apply(&self, d: &mut Desktop) -> R<()> {
        self.validate()?;
        let mut p = d.prefs.clone();
        self.display.apply(&mut p);
        p.accent = self.accent;
        p.language = self.language;
        p.layout = self.layout.clone();
        d.commit(p)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Capability {
    Uppercase {},
    Lowercase {},
    Trim {},
    Preview {
        extension: String,
        format: PreviewFormat,
    },
    Web {
        origin: String,
        parameter: String,
    },
    Theme {
        profile: Profile,
    },
    Icons {
        symbols: String,
    },
    Workflow {
        steps: Vec<Step>,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PreviewFormat {
    Outline,
    Numbered,
}
impl PreviewFormat {
    fn label(self) -> &'static str {
        match self {
            Self::Outline => l("Markdown 标题", "Markdown headings"),
            Self::Numbered => l("带行号文本", "Numbered text"),
        }
    }
}
fn preview_limit() -> String {
    l(
        "预览仅限 64 KiB 内的文本文件，解码后也须在限额内。",
        "Both file and decoded preview must be within 64 KiB.",
    )
    .into()
}
fn transform_answer(id: String, version: u32, result: io::Result<String>) -> R<Answer> {
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
    {
        return Err(l("进程忙，请稍后重试。", "Workers busy. Try again.").into());
    }
    Ok(Answer::Transform(id, version, result))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    api: u8,
    id: String,
    version: u32,
    name: String,
    author: String,
    keyword: String,
    action: Capability,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    package: Package,
    previous: Option<Package>,
    #[serde(default)]
    origin: market::Origin,
    #[serde(default)]
    previous_origin: market::Origin,
    // Only retain a rollback package from the same verified publisher.
    #[serde(default)]
    signer: Option<String>,
    enabled: bool,
    #[serde(default)]
    failures: u8,
    #[serde(default)]
    timeout: bool,
}
fn valid_id(v: &str) -> bool {
    name_ok(v)
        && v.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}
fn valid_label(s: &str) -> bool {
    name_ok(s) && !s.chars().any(|c|matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
}
impl Package {
    fn category(&self) -> usize {
        match self.action {
            Capability::Web { .. } => 2,
            Capability::Theme { .. } => 3,
            Capability::Icons { .. } => 4,
            Capability::Workflow { .. } => 5,
            _ => 1,
        }
    }
    fn permission(&self) -> String {
        match &self.action {
            Capability::Preview { extension, format } => format!(
                "{} · .{} · {}",
                format.label(),
                extension,
                l(
                    "仅手动读取首项 · 64 KiB / 前 4096 行 · AppContainer",
                    "Manual first-file preview · 64 KiB / first 4,096 lines · AppContainer"
                )
            ),
            Capability::Web { origin, .. } => format!("HTTPS · {origin}"),
            Capability::Theme { .. } | Capability::Icons { .. } => {
                l("仅静态外观", "Static appearance only").into()
            }
            Capability::Workflow { .. } => l(
                "仅生成草稿，无执行权",
                "Draft only, no execution permission",
            )
            .into(),
            _ => l(
                "离线文本 · AppContainer 隔离",
                "Offline text · AppContainer",
            )
            .into(),
        }
    }
    fn digest(&self) -> R<String> {
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(self).map_err(|_| bad())?)
        ))
    }
    fn validate(&self, d: &Desktop, state: &Data) -> R<()> {
        if d.prefs.aliases.contains_key(&self.keyword)
            || state
                .extensions
                .values()
                .any(|v| v.package.id != self.id && v.package.keyword == self.keyword)
        {
            return Err(bad());
        }
        self.validate_manifest()
    }

    fn validate_manifest(&self) -> R<()> {
        if self.api != 1
            || self.version == 0
            || !valid_id(&self.id)
            || !valid_id(&self.keyword)
            || !valid_label(&self.author)
            || !valid_label(&self.name)
            || !flowgo_core::quick::valid_alias(&self.keyword)
            || matches!(
                self.keyword.as_str(),
                "es" | "bm" | "clip" | "win" | "file" | "app" | "tools"
            )
        {
            return Err(bad());
        }
        match &self.action {
            Capability::Preview { extension, format } => {
                let allowed = match format {
                    PreviewFormat::Outline => extension == "md",
                    PreviewFormat::Numbered => matches!(
                        extension.as_str(),
                        "txt" | "md" | "csv" | "log" | "rs" | "py" | "js" | "ts" | "json" | "toml"
                    ),
                };
                if !allowed {
                    return Err(bad());
                }
            }
            Capability::Web { origin, parameter } => {
                let url = Url::parse(origin).map_err(|_| bad())?;
                if url.scheme() != "https"
                    || url.origin().ascii_serialization() != *origin
                    || !valid_id(parameter)
                    || url.domain().is_none()
                {
                    return Err(bad());
                }
            }
            Capability::Theme { profile } => profile.validate()?,
            Capability::Icons { symbols }
                if symbols.is_empty()
                    || symbols.len() > 32
                    || symbols.chars().any(char::is_control) =>
            {
                return Err(bad());
            }
            Capability::Workflow { steps } => workspace::validate(steps).map_err(|_| bad())?,
            _ => (),
        }
        Ok(())
    }
}
fn get(url: &str, t: &Ticket) -> R<Vec<u8>> {
    fetch(url, t, 0)
}

/// Release feeds on GitHub answer with HTTPS redirects to the asset host.
/// Redirects stay HTTPS-only and the signature check decides trust.
fn fetch(url: &str, t: &Ticket, redirects: u32) -> R<Vec<u8>> {
    let address = Url::parse(url).map_err(|_| bad())?;
    if address.scheme() != "https"
        || !address.username().is_empty()
        || address.password().is_some()
        || !t.current()
    {
        return Err(bad());
    }
    let config = ureq::Agent::config_builder()
        .max_redirects(redirects)
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(12)))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .get(url)
        .call()
        .map_err(|_| bad())?;
    if !response.status().is_success() || !t.current() {
        return Err(bad());
    }
    response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()
        .map_err(|_| bad())
}
impl Studio {
    fn clear_candidate(&mut self) {
        self.package = None;
        self.publisher_pin.clear();
        self.value.clear();
    }

    pub(super) fn plugin_previews(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        let Some(hit) = self.selection.first() else {
            return Ok(());
        };
        let Some(ext) = hit.path.extension() else {
            return Ok(());
        };
        if hit.entry.directory || flowgo_files::text::sensitive(&hit.path) {
            return Ok(());
        }
        for item in self.data.extensions.values().filter(|item| item.enabled) {
            let p = &item.package;
            let Capability::Preview { extension, format } = &p.action else {
                continue;
            };
            if !ext.eq_ignore_ascii_case(extension)
                || p.validate(d, &self.data).is_err()
                || market::blocked(&self.data, p, item.signer.as_deref())
            {
                continue;
            }
            hint(ui, &p.permission());
            if ui
                .button(format!(
                    "{} · {} v{}",
                    l("允许预览首项", "Preview first file"),
                    p.name,
                    p.version
                ))
                .outline()
                .clicked()
            {
                let hit = self.selection(d)?.remove(0);
                if hit.entry.size > 65536 {
                    return Err(preview_limit());
                }
                let view = d.files.clone();
                let task = match format {
                    PreviewFormat::Outline => flowgo_files::worker::Task::Outline,
                    PreviewFormat::Numbered => flowgo_files::worker::Task::Numbered,
                };
                let id = p.id.clone();
                let version = p.version;
                self.output.clear();
                self.pdf = None;
                self.task.start(move |t| {
                    // The container sees only decoded text, never the grant or path.
                    let body = view.extract(&hit, &t, false).map_err(ioerr)?.text;
                    if body.len() > 65536 {
                        return Err(preview_limit());
                    }
                    let result = task.run(body.as_bytes(), &t);
                    view.verify_hit(&hit).map_err(ioerr)?;
                    transform_answer(id, version, result)
                })?;
                break;
            }
        }
        Ok(())
    }
    pub(super) fn transform_result(
        &mut self,
        d: &Desktop,
        id: String,
        v: u32,
        result: io::Result<String>,
    ) -> R<()> {
        let Some(ext) = self
            .data
            .extensions
            .get(&id)
            .filter(|e| e.enabled && e.package.version == v)
        else {
            return Ok(());
        };
        if market::blocked(&self.data, &ext.package, ext.signer.as_deref()) {
            return Err(bad());
        }
        ext.package.validate(d, &self.data)?;
        let preview = matches!(ext.package.action, Capability::Preview { .. });
        if preview {
            if self.page != Page::Files {
                return Err(bad());
            }
            self.selection(d)?;
        }
        if result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
        {
            self.notice = l(
                "无法建立或核验 AppContainer，已停止转换并保留原文。请使用普通用户权限并检查系统策略和本机可用空间。",
                "Cannot start or verify AppContainer. Input retained. Check that you are not elevated, and review system policy and free space.",
            ).into();
            return Ok(());
        }
        let failures = if result.is_ok() {
            0
        } else {
            ext.failures.saturating_add(1)
        };
        let timeout = result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut);
        if failures != ext.failures {
            self.save(d, |s| {
                if let Some(e) = s.extensions.get_mut(&id) {
                    e.failures = failures;
                    e.timeout = timeout;
                    e.enabled = failures < 3;
                }
            })?;
        }
        match result {
            Ok(text) => {
                self.output = text;
                self.notice = if preview && self.output.is_empty() {
                    l("预览中没有符合条件的行。", "No matching lines in preview.")
                } else if preview {
                    l(
                        "已在 AppContainer 中完成预览。",
                        "Preview generated in AppContainer.",
                    )
                } else if self.output.is_empty() {
                    l(
                        "已在 AppContainer 中完成转换，结果为空。",
                        "AppContainer finished. The result is empty.",
                    )
                } else {
                    l(
                        "已在 AppContainer 中完成转换。",
                        "Converted in AppContainer.",
                    )
                }
                .into();
            }
            Err(_) => {
                self.notice = if failures >= 3 {
                    l(
                        "连续失败 3 次，已停用。审核后可手动启用。",
                        "Disabled after 3 failures. Review before re-enabling.",
                    )
                } else {
                    l(
                        "独立进程未完成，原文已保留。",
                        "Worker failed. Original input retained.",
                    )
                }
                .into()
            }
        }
        Ok(())
    }
    pub(super) fn extensions(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        hint(
            ui,
            l(
                "仅声明式包。首次安装签名包需要独立核对发布者指纹。安装和更新前请核对权限，网页查询需要另行点击目标域名。",
                "Declarative packages only. Confirm the publisher fingerprint independently on first signed install. Review permissions. Web queries require a separate click.",
            ),
        );
        if field(
            ui,
            l("文件 / 市场 HTTPS", "File / HTTPS catalog"),
            &mut self.path,
        ) {
            self.clear_candidate();
            self.catalog.clear();
            self.task.stop()
        }
        if button(ui, "读取本机包", "Inspect local package") {
            self.task.stop();
            self.clear_candidate();
            self.catalog.clear();
            let p = PathBuf::from(&self.path);
            self.task
                .start(move |_| Ok(Answer::Package(signature::inspect(&read(&p, 256 << 10)?)?)))?;
        }
        if button(ui, "读取本机目录文件", "Inspect local catalog file") {
            self.task.stop();
            self.clear_candidate();
            self.catalog.clear();
            self.updates_only = false;
            let path = PathBuf::from(&self.path);
            self.task.start(move |t| {
                Ok(Answer::Catalog(Catalog::read(
                    &read(&path, 256 << 10)?,
                    &t,
                )?))
            })?;
        }
        if button(
            ui,
            "连接上述地址 · 获取目录和更新",
            "Fetch catalog and updates from this address",
        ) {
            self.fetch_market()?;
        }
        field(
            ui,
            l("名称 / 作者 / ID", "Name / author / ID"),
            &mut self.name,
        );
        ui.row().gap(5).children(|ui| {
            for (i, name) in [
                l("全部", "All"),
                l("文本", "Text"),
                l("网页", "Web"),
                l("主题", "Themes"),
                l("图标", "Icons"),
                l("工作流", "Workflows"),
            ]
            .into_iter()
            .enumerate()
            {
                let b = ui.button(name);
                if (if self.category == i {
                    b.primary()
                } else {
                    b.outline()
                })
                .clicked()
                {
                    self.category = i
                }
            }
        });
        let browse = self.review_market(d, ui)?;
        if browse && !self.catalog.entries.is_empty() {
            ui.checkbox(
                &mut self.updates_only,
                l("仅显示已安装扩展的更新", "Only available updates"),
            );
        }
        let upgrade = |e: &Candidate| {
            let p = &e.package;
            self.data.extensions.get(&p.id).is_some_and(|installed| {
                p.version > installed.package.version
                    && (installed.signer.is_none() || installed.signer == e.signer)
                    && !market::blocked(&self.data, p, e.signer.as_deref())
                    && p.validate(d, &self.data).is_ok()
            })
        };
        let matches = |e: &Candidate| {
            let p = &e.package;
            if (self.category != 0 && p.category() != self.category)
                || self.updates_only && !upgrade(e)
            {
                return false;
            }
            format!(
                "{} {} {} {} {}",
                p.id,
                p.author,
                p.name,
                p.keyword,
                p.permission()
            )
            .to_lowercase()
            .contains(&self.name.to_lowercase())
        };
        for entry in self.catalog.entries.iter().filter(|e| browse && matches(e)) {
            let p = &entry.package;
            if market::blocked(&self.data, p, entry.signer.as_deref()) {
                hint(
                    ui,
                    &format!(
                        "{} · {} v{}",
                        l("已吊销或下架", "Revoked or withdrawn"),
                        p.id,
                        p.version
                    ),
                );
                continue;
            }
            if ui
                .button(format!(
                    "{}{} · v{} · {} · {}",
                    if upgrade(entry) {
                        l("可更新 · ", "Update · ")
                    } else {
                        ""
                    },
                    p.name,
                    p.version,
                    p.permission(),
                    if entry.signer.is_some() {
                        l("已验签", "Signed")
                    } else {
                        l("未签名", "Unsigned")
                    }
                ))
                .outline()
                .clicked()
            {
                self.publisher_pin.clear();
                self.value.clear();
                self.package = Some(entry.clone())
            }
        }
        if let Some(entry) = self.package.clone() {
            let p = &entry.package;
            if let Err(e) = p.validate(d, &self.data) {
                self.clear_candidate();
                return Err(e);
            }
            let digest = p.digest()?;
            let installed = self.data.extensions.get(&p.id);
            let previous = installed.map(|v| v.package.clone());
            let pinned = installed.and_then(|e| e.signer.as_deref());
            hint(ui, &format!("ID  {} · {}", p.id, entry.origin.label()));
            if let Some(signer) = &entry.signer {
                hint(
                    ui,
                    &format!(
                        "{}  {signer}",
                        l("已验签 · 公钥指纹", "Signature valid · key fingerprint")
                    ),
                );
                if pinned.is_none() {
                    hint(
                        ui,
                        l(
                            "请从独立可信渠道取得指纹。批准后，此 ID 只接受同一密钥签名的版本，旧的未签名版本不再保留。",
                            "Get the fingerprint independently. Approval pins this ID to that key and discards any unsigned rollback.",
                        ),
                    );
                    field(
                        ui,
                        l("可信公钥指纹", "Trusted fingerprint"),
                        &mut self.publisher_pin,
                    );
                }
            } else {
                hint(
                    ui,
                    l(
                        "未签名，无法确认发布者。请独立核对摘要。",
                        "Unsigned. Verify the digest independently.",
                    ),
                );
            }
            if let Some(trusted) = pinned {
                hint(
                    ui,
                    &format!("{}  {trusted}", l("已绑定指纹", "Pinned fingerprint")),
                );
            }
            ui.text(format!(
                "{} · {} / {}  ·  v{}\n{}  →  {}\nSHA-256  {}\n{:?}",
                p.name,
                p.author,
                p.keyword,
                p.version,
                previous.as_ref().map_or("—".into(), Package::permission),
                p.permission(),
                digest,
                p.action
            ))
            .w_fill()
            .text_size(12);
            field(ui, l("预期摘要 · 可空", "Expected hash"), &mut self.value);
            if button(ui, "取消安装", "Cancel install") {
                self.clear_candidate()
            } else if market::blocked(&self.data, p, entry.signer.as_deref()) {
                hint(
                    ui,
                    l(
                        "发布者已吊销或该版本已下架，无法安装。",
                        "Publisher revoked or release withdrawn. Installation blocked.",
                    ),
                );
            } else if pinned.is_some() && pinned != entry.signer.as_deref() {
                hint(
                    ui,
                    l(
                        "该扩展已绑定发布者。拒绝未签名或使用其他密钥的版本。",
                        "This extension is pinned. Unsigned versions and different keys are rejected.",
                    ),
                );
            } else if !entry.rollback
                && previous
                    .as_ref()
                    .is_some_and(|old| p.version <= old.version)
            {
                hint(
                    ui,
                    l(
                        "已安装相同或更高版本。请从已安装扩展中审核回退。",
                        "Same or newer version installed. Review rollback from the installed extension.",
                    ),
                );
            } else if button(
                ui,
                "批准列出的权限并安装",
                "Approve listed permissions & install",
            ) {
                entry.verify_pin(installed, &self.publisher_pin)?;
                if !self.value.is_empty() && !digest.eq_ignore_ascii_case(self.value.trim()) {
                    return Err(bad());
                }
                if !entry.rollback
                    && matches!(entry.origin, market::Origin::Market { .. })
                    && !browse
                {
                    return Err(bad());
                }
                if entry.rollback
                    && !installed
                        .and_then(|item| item.previous.as_ref())
                        .is_some_and(|v| v.digest().ok().as_ref() == Some(&digest))
                {
                    return Err(bad());
                }
                let enabled = installed.is_none_or(|item| item.enabled);
                let mut previous = previous.filter(|_| pinned == entry.signer.as_deref());
                let mut previous_origin = installed.map(|e| e.origin.clone()).unwrap_or_default();
                if previous
                    .as_ref()
                    .is_some_and(|p| market::blocked(&self.data, p, pinned))
                {
                    previous = None;
                    if !entry.rollback
                        && let Some(item) = installed
                    {
                        previous = item
                            .previous
                            .clone()
                            .filter(|p| !market::blocked(&self.data, p, pinned));
                        previous_origin = item.previous_origin.clone();
                    }
                }
                self.task.stop();
                self.output.clear();
                self.save(d, |s| {
                    s.extensions.insert(
                        entry.package.id.clone(),
                        Installed {
                            package: entry.package,
                            signer: entry.signer,
                            origin: entry.origin,
                            previous_origin,
                            enabled,
                            failures: 0,
                            timeout: false,
                            previous,
                        },
                    );
                })?;
                self.clear_candidate();
                if !enabled {
                    self.notice = l(
                        "已安装并保持停用，请核对后手动启用。",
                        "Installed and kept disabled. Review before enabling.",
                    )
                    .into();
                }
            }
        }
        if area(ui, l("仅本次输入", "Current input only"), &mut self.input) {
            self.task.stop();
            self.output.clear();
        }
        for (id, ext) in self.data.extensions.clone() {
            let p = ext.package;
            if (self.category != 0 && p.category() != self.category)
                || !format!(
                    "{} {} {} {} {}",
                    p.id,
                    p.author,
                    p.keyword,
                    p.name,
                    p.permission()
                )
                .to_lowercase()
                .contains(&self.name.to_lowercase())
            {
                continue;
            }
            ui.text(format!(
                "{} · v{} · {} · {}",
                p.name,
                p.version,
                p.keyword,
                p.permission()
            ))
            .font_semibold();
            hint(ui, &ext.origin.label());
            if let Some(signer) = &ext.signer {
                hint(
                    ui,
                    &format!("{}  {signer}", l("已绑定指纹", "Pinned fingerprint")),
                );
            } else {
                hint(ui, l("未签名", "Unsigned"));
            }
            if ext.failures > 0 {
                hint(
                    ui,
                    &format!(
                        "{} {}/3 · {}",
                        l("连续失败", "Consecutive failures"),
                        ext.failures,
                        if ext.timeout {
                            l("超时", "Timeout")
                        } else {
                            l("进程退出或响应无效", "Worker exited or invalid result")
                        }
                    ),
                );
            }
            let blocked = market::blocked(&self.data, &p, ext.signer.as_deref());
            if blocked {
                hint(
                    ui,
                    l(
                        "发布者已吊销或此版本已下架，已停用。",
                        "Publisher revoked or release withdrawn. Disabled.",
                    ),
                );
            }
            let mut enabled = ext.enabled && !blocked;
            if !blocked
                && ui
                    .checkbox(&mut enabled, l("启用此扩展", "Enable this extension"))
                    .changed()
            {
                if enabled {
                    p.validate(d, &self.data)?
                }
                self.task.stop();
                self.save(d, |s| {
                    if let Some(e) = s.extensions.get_mut(&id) {
                        if enabled {
                            e.failures = 0;
                            e.timeout = false;
                        }
                        e.enabled = enabled
                    }
                })?;
                self.output.clear();
                continue;
            }
            if let Some(old) = ext.previous {
                if market::blocked(&self.data, &old, ext.signer.as_deref()) {
                    hint(
                        ui,
                        l(
                            "旧版本已下架或发布者已吊销，禁止回退。",
                            "Rollback blocked by revocation.",
                        ),
                    );
                } else if button(ui, "审核回退版本", "Review rollback") {
                    self.task.stop();
                    self.clear_candidate();
                    self.package = Some(Candidate {
                        package: old,
                        signer: ext.signer.clone(),
                        origin: ext.previous_origin,
                        rollback: true,
                    });
                }
            }
            let remove = if ext.signer.is_some() {
                button(
                    ui,
                    "卸载并解除发布者绑定",
                    "Uninstall and remove publisher pin",
                )
            } else {
                button(ui, "卸载此扩展", "Uninstall")
            };
            if remove {
                self.task.stop();
                self.clear_candidate();
                self.save(d, |s| {
                    s.extensions.remove(&id);
                })?;
                self.output.clear();
                continue;
            }
            if !enabled {
                continue;
            }
            if p.validate(d, &self.data).is_err() {
                hint(
                    ui,
                    l(
                        "权限或关键词冲突，已隔离。",
                        "Quarantined due to a permission or keyword conflict.",
                    ),
                );
                continue;
            }
            if self.input.len() > 65536 {
                return Err(l(
                    "扩展输入上限为 64 KiB，按 UTF-8 字节数计算。",
                    "Extension input exceeds 64 KiB of UTF-8.",
                )
                .into());
            }
            match p.action {
                Capability::Preview { .. } => hint(
                    ui,
                    l(
                        "请在「文件与导出」中选用此预览。",
                        "Use this preview from Files & export.",
                    ),
                ),
                Capability::Web { origin, parameter } => {
                    let mut url = Url::parse(&origin).map_err(|_| bad())?;
                    url.query_pairs_mut().append_pair(&parameter, &self.input);
                    if ui
                        .button(format!("{} {origin}", l("用以上内容查询", "Send input to")))
                        .clicked()
                        && !self.input.trim().is_empty()
                        && url.as_str().len() <= 4096
                    {
                        windows::shell_open(std::ffi::OsStr::new(url.as_str())).map_err(ioerr)?
                    }
                }
                Capability::Theme { profile } => {
                    if button(ui, "预览外观方案", "Review profile") {
                        self.switch(Page::Themes);
                        self.profile = Some(profile);
                        return Ok(());
                    }
                }
                Capability::Icons { symbols } => {
                    if button(ui, "应用静态图标", "Apply icon pack") {
                        let mut next = d.prefs.clone();
                        next.layout.icons = symbols;
                        d.commit(next)?
                    }
                }
                Capability::Workflow { steps } => {
                    if button(ui, "复制到工作流编辑器", "Copy to workflow editor") {
                        self.switch(Page::Flow);
                        self.steps = steps;
                        return Ok(());
                    }
                }
                action => {
                    hint(
                        ui,
                        l(
                            "仅发送上方文本，最多 64 KiB。临时容器不申请网络权限，限时 5 秒。隔离不可用时停止。",
                            "Only the text above, up to 64 KiB. Temporary container, no network capability, 5 s limit. Stops if isolation is unavailable.",
                        ),
                    );
                    if button(ui, "转换文本", "Transform text") {
                        use flowgo_files::worker::Task;
                        let task = match action {
                            Capability::Uppercase {} => Task::Upper,
                            Capability::Lowercase {} => Task::Lower,
                            Capability::Trim {} => Task::Trim,
                            _ => return Err(bad()),
                        };
                        let text = self.input.clone();
                        let v = p.version;
                        self.output.clear();
                        self.task.start(move |t| {
                            transform_answer(id, v, task.run(text.as_bytes(), &t))
                        })?
                    }
                }
            }
        }
        Ok(())
    }
    pub(super) fn themes(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        if self.task.kind == JobKind::Theme {
            hint(
                ui,
                l(
                    "正在检查方案、图片和字体，可随时停止。",
                    "Checking the profile, images and fonts. You can stop at any time.",
                ),
            );
            return Ok(());
        }
        let current = Profile::snapshot(&d.prefs);
        self.icon_editor(d, ui)?;
        hint(
            ui,
            l(
                "收藏区背景仅保留本机静态缩略图，高对比度或隐私模式下使用纯色。",
                "Favorites use a local static thumbnail. High contrast and private mode use solid colors.",
            ),
        );
        if let Some(hit) = self.selection.first()
            && hit.path.extension().is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().to_str(),
                    Some("png" | "jpg" | "bmp" | "jpeg" | "webp")
                )
            })
            && ui
                .button(format!(
                    "{} · {}",
                    l("预览背景", "Review background"),
                    hit.name()
                ))
                .clicked()
        {
            let view = d.files.clone();
            let h = hit.clone();
            self.task.start(move |t| {
                let flowgo_files::Preview::Image(image) =
                    view.read_preview(&h, &t).map_err(ioerr)?
                else {
                    return Err(bad());
                };
                let mut rgba = image.rgba.to_vec();
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    pixel[3] /= 6
                }
                Ok(Answer::Artwork(Artwork {
                    width: image.width,
                    height: image.height,
                    rgba,
                }))
            })?;
        }
        if let Some(art) = &self.artwork
            && let Some(image) = art.decode()
        {
            ui.image(&image).w(cpui::Sizing::FILL).h(88);
            if button(ui, "模糊背景预览", "Blur background preview") {
                self.artwork = Some(theme::blur(art)?);
                return Ok(());
            }
            if button(ui, "调整遮罩", "Adjust overlay") {
                if let Some(art) = &mut self.artwork {
                    for pixel in art.rgba.as_chunks_mut::<4>().0 {
                        if pixel[3] != 0 {
                            pixel[3] = match pixel[3] {
                                1..=35 => 44,
                                36..=50 => 60,
                                _ => 24,
                            }
                        }
                    }
                }
                return Ok(());
            }
            if button(ui, "应用收藏区背景", "Apply favorites background") {
                let art = self.artwork.take();
                self.save(d, |data| data.artwork = art)?;
                d.launcher.wallpaper = Some(image)
            } else if button(ui, "放弃背景草稿", "Discard background preview") {
                self.artwork = None;
            }
        }
        if self.data.artwork.is_some() && button(ui, "移除背景", "Remove background") {
            self.save(d, |data| data.artwork = None)?;
            d.launcher.wallpaper = None
        }
        hint(
            ui,
            l(
                "方案包含外观、字体名称、语言、首页与失焦隐藏。同步不含图片。同步目录与版本由你选择，冲突时保留双方。",
                "Profiles include appearance, font names, language, home and hide-on-blur. Images are excluded from sync. Conflicts retain both versions.",
            ),
        );
        field(ui, l("方案名", "Profile"), &mut self.name);
        if button(ui, "保存当前方案", "Save current profile") {
            let key = self.name.clone();
            if !name_ok(&key) {
                return Err(bad());
            }
            self.save(d, |s| {
                s.profiles.insert(key, current.clone());
            })?;
        }
        for (k, v) in &self.data.profiles {
            if ui.button(k).outline().clicked() {
                self.editor = Default::default();
                self.profile = Some(v.clone());
                self.value.clear()
            }
        }
        if button(ui, "编辑当前主题", "Edit current theme") {
            self.editor = Default::default();
            self.profile = Some(current.clone());
            self.value.clear()
        }
        if let Some(p) = &mut self.profile {
            self.editor.history(ui, p, &mut self.value);
            let before = p.clone();
            Editor::profile_options(ui, p);
            self.editor.typography(ui, p, &before);
            ui.text(l("外观与颜色", "Appearance and colors"))
                .font_semibold();
            hint(
                ui,
                l(
                    "启动器使用纯色背景。高对比度下使用系统配色。",
                    "The launcher uses solid surfaces. High contrast uses system colors.",
                ),
            );
            field(ui, l("主题色 #RRGGBB", "Accent #RRGGBB"), &mut self.value);
            field(ui, l("静态图标字符", "Icon symbols"), &mut p.layout.icons);
            ui.row().w_fill().gap(6).children(|ui| {
                for (accent, label) in [
                    (Accent::Green, l("常青", "Green")),
                    (Accent::Indigo, l("靛蓝", "Indigo")),
                    (Accent::Violet, l("紫罗兰", "Violet")),
                    (Accent::Amber, l("琥珀", "Amber")),
                    (Accent::Windows, "Windows"),
                ] {
                    let b = ui.button(label).small();
                    if (if p.accent == accent {
                        b.primary()
                    } else {
                        b.outline()
                    })
                    .clicked()
                    {
                        p.accent = accent;
                        self.value.clear();
                    }
                }
            });
            if !self.value.is_empty()
                && let Some(accent) = Accent::parse_hex(&self.value)
            {
                p.accent = accent
            }
            if button(ui, "恢复默认颜色和背景", "Reset colors and background") {
                p.accent = Accent::default();
                p.display.appearance = Appearance::System;
                p.layout.backdrop = 0;
                self.value.clear();
            }
            self.editor.record(before, p);
            let themes = d.appearance.colors(p.accent);
            if let Accent::Custom([r, g, b]) = p.accent {
                hint(
                    ui,
                    &format!(
                        "{}  #{r:02X}{g:02X}{b:02X}",
                        l("自定义主题色", "Custom accent")
                    ),
                );
            }
            for (index, mode) in [Appearance::Light, Appearance::Dark]
                .into_iter()
                .enumerate()
            {
                if p.display.appearance == Appearance::System || p.display.appearance == mode {
                    ui.text(if index == 0 {
                        l("浅色预览", "Light preview")
                    } else {
                        l("深色预览", "Dark preview")
                    })
                    .font_semibold();
                    flowgo_ui::launcher::theme_preview(
                        ui,
                        &p.layout,
                        self.icon_editor.preview(&d.launcher),
                        themes[index],
                    );
                }
            }
            if button(ui, "应用所示方案", "Apply displayed profile") {
                if !self.value.is_empty() && Accent::parse_hex(&self.value).is_none() {
                    return Err(bad());
                }
                let old = &current.layout.style;
                let next = &p.layout.style;
                let restart =
                    old.latin != next.latin || old.cjk != next.cjk || old.mono != next.mono;
                p.apply(d)?;
                self.notice = if restart {
                    l(
                        "已应用方案。请从托盘退出并重启以加载新字体族。",
                        "Profile applied. Quit from the tray and restart to load the new fonts.",
                    )
                } else {
                    l(
                        "已应用方案，图片资源请单独确认。",
                        "Profile applied. Confirm image resources separately.",
                    )
                }
                .into();
                self.profile = None;
                self.value.clear();
                self.editor = Default::default();
            } else if button(ui, "放弃更改", "Discard changes") {
                self.profile = None;
                self.editor = Default::default();
                self.icon_editor = Default::default();
                self.artwork = None;
                self.value.clear();
                self.notice.clear();
            }
        }
        if field(
            ui,
            l("JSON / .flowtheme / 同步", "JSON / .flowtheme / sync"),
            &mut self.path,
        ) {
            self.backup = None;
        }
        if button(ui, "备份当前方案 · 新 JSON", "Back up to new JSON") {
            create(
                Path::new(&self.path),
                "json",
                &serde_json::to_vec_pretty(&current).map_err(|_| bad())?,
            )?;
            self.notice = tr("已保存").into()
        }
        if button(
            ui,
            "导出已应用的方案、背景和图标",
            "Export applied theme, background and icons",
        ) {
            theme::write(
                Path::new(&self.path),
                &self.name,
                &current,
                self.data.artwork.as_ref(),
                &self.data.images,
            )?;
            self.notice = tr("已保存").into()
        }
        if button(ui, "预览导入", "Review import") {
            self.import_profile(PathBuf::from(&self.path))?;
            return Ok(());
        }
        if button(
            ui,
            "备份显示设置、收藏与别名",
            "Back up appearance, favorites and aliases",
        ) {
            let path = Path::new(&self.path);
            if !windows::fixed_path(path) {
                return Err(bad());
            }
            windows::directory_identity(path.parent().ok_or_else(bad)?).map_err(ioerr)?;
            flowgo_storage::export_settings(&d.prefs, path).map_err(ioerr)?;
            self.notice = tr("已保存").into()
        }
        if button(ui, "预览设置备份合并", "Review settings merge") {
            let path = PathBuf::from(&self.path);
            let bytes = read(&path, 4 << 20)?;
            flowgo_storage::import_settings(&d.prefs, &bytes).map_err(ioerr)?;
            self.backup = Some((path, bytes))
        }
        if let Some((path, bytes)) = &self.backup {
            let (merged, conflicts) =
                flowgo_storage::import_settings(&d.prefs, bytes).map_err(ioerr)?;
            hint(
                ui,
                &format!(
                    "{} · {} · +{} {} · +{} {} · {} {}\n{:?}",
                    path.display(),
                    l(
                        "保留本机冲突项，不导入执行授权",
                        "Local wins, no execution grants"
                    ),
                    merged.favorites.len() - d.prefs.favorites.len(),
                    l("收藏", "favorites"),
                    merged.aliases.len() - d.prefs.aliases.len(),
                    l("别名", "aliases"),
                    conflicts,
                    l("冲突", "conflicts"),
                    Profile::snapshot(&merged)
                ),
            );
            for (name, ids) in merged
                .aliases
                .iter()
                .filter(|(k, _)| !d.prefs.aliases.contains_key(*k))
                .take(40)
            {
                ui.text(format!("{}  →  {}", name, ids.join(", ")))
                    .text_size(12)
                    .w_fill();
            }
            if button(ui, "确认合并", "Confirm merge") {
                if &read(path, 4 << 20)? != bytes {
                    return Err(bad());
                }
                d.commit(merged)?;
                self.backup = None
            } else if button(ui, "放弃合并", "Discard merge") {
                self.backup = None
            }
        }
        self.sync_panel(d, ui)?;
        self.release_panel(d, ui)?;
        if button(ui, "进入更新检查", "Open update verification") {
            d.settings.page = 10;
            d.settings.filter.clear();
            d.port
                .as_ref()
                .ok_or_else(bad)?
                .send(Message::Event(DesktopEvent::Settings))
        }
        Ok(())
    }
    fn import_profile(&mut self, path: PathBuf) -> R<()> {
        self.task.stop();
        self.notice.clear();
        self.task.start(move |ticket| {
            let bundle = if path
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("flowtheme"))
            {
                theme::read_package(&path, &ticket)?
            } else {
                let profile: Profile =
                    serde_json::from_slice(&read(&path, 65536)?).map_err(|_| bad())?;
                profile.validate()?;
                Bundle {
                    meta: l(
                        "已读取本机方案，请核对后应用。",
                        "Profile loaded. Review before applying.",
                    )
                    .into(),
                    profile,
                    icons: Default::default(),
                    background: None,
                }
            };
            if !ticket.current() {
                return Err(bad());
            }
            let mut editor = Editor::default();
            editor.check_fonts(&bundle.profile);
            Ok(Answer::Theme(Box::new((bundle, editor))))
        })?;
        self.task.kind = JobKind::Theme;
        Ok(())
    }
    pub(super) fn review_theme(&mut self, (bundle, editor): (Bundle, Editor)) -> R<()> {
        let mut icons = Icons::default();
        if !bundle.icons.is_empty() {
            icons.load(bundle.icons)?;
        }
        self.icon_editor = icons;
        self.editor = editor;
        self.artwork = bundle.background;
        self.profile = Some(bundle.profile);
        self.value.clear();
        self.notice = bundle.meta;
        Ok(())
    }
}

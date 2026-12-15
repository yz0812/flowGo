//! A catalog approves its own release list, never the package publishers.
//! Only explicit review can change local revocations. Keep the last approved
//! generation and its denials across restarts, timeouts and offline use.
use super::*;
use std::collections::BTreeSet;

const PREFIX: &[u8] = b"flowGo.windows.catalog.v1\0";

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) enum Origin {
    #[default]
    Unknown,
    Local,
    Legacy,
    Market {
        key: String,
        revision: u64,
    },
}
impl Origin {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Unknown => l("旧版未记录来源", "Source not recorded").into(),
            Self::Local => l("本机包", "Local package").into(),
            Self::Legacy => l("未签名目录", "Unsigned catalog").into(),
            Self::Market { key, revision } => {
                format!("{} r{revision} · {key}", l("签名目录", "Signed catalog"))
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    catalog: String,
    modulus: String,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    api: u8,
    name: String,
    revision: u64,
    expires: i64,
    revoked_publishers: BTreeSet<String>,
    withdrawn: BTreeSet<Release>,
    packages: Vec<signature::Signed>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Release {
    publisher: String,
    id: String,
    version: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::desktop::studio) struct Policy {
    name: String,
    revision: u64,
    expires: i64,
    digest: String,
    // Local opt-in only. No address can be supplied by a catalog payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    revoked_publishers: BTreeSet<String>,
    withdrawn: BTreeSet<Release>,
}

fn fingerprint(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Policy {
    fn current(&self) -> bool {
        self.expires > chrono::Utc::now().timestamp()
    }
    fn blocks(&self, p: &Package, signer: Option<&str>) -> bool {
        let Some(key) = signer else { return false };
        self.revoked_publishers.contains(key)
            || self
                .withdrawn
                .iter()
                .any(|r| r.publisher == key && r.id == p.id && r.version == p.version)
    }
    fn available(&self, old: Option<&Self>) -> R<bool> {
        if !self.current() {
            return Err(l(
                "目录已过期，请取得新版。既有吊销记录继续生效。",
                "Catalog expired. Get a newer copy. Existing revocations still apply.",
            )
            .into());
        }
        let Some(old) = old else { return Ok(false) };
        if self.revision < old.revision
            || (self.revision == old.revision && self.digest != old.digest)
        {
            return Err(l(
                "目录版本落后或同一版本内容冲突，已拒绝。",
                "Older or conflicting catalog revision rejected.",
            )
            .into());
        }
        if !self.revoked_publishers.is_superset(&old.revoked_publishers)
            || !self.withdrawn.is_superset(&old.withdrawn)
        {
            return Err(l(
                "新版目录缺失已有吊销记录，已拒绝。",
                "New catalog omits existing revocations. Rejected.",
            )
            .into());
        }
        Ok(self.revision == old.revision)
    }
    fn summary(&self) -> String {
        let expiry = chrono::DateTime::from_timestamp(self.expires, 0)
            .map(|v| v.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_default();
        format!(
            "{} · r{} · {} {} · {} {} · {} {}",
            self.name,
            self.revision,
            l("有效期至", "Expires"),
            expiry,
            l("吊销发布者", "Revoked publishers"),
            self.revoked_publishers.len(),
            l("下架版本", "Withdrawn releases"),
            self.withdrawn.len()
        )
    }
}

pub(super) fn blocked(state: &Data, p: &Package, signer: Option<&str>) -> bool {
    state.markets.values().any(|v| v.blocks(p, signer))
}

#[derive(Default)]
pub(in crate::desktop::studio) struct Catalog {
    pub(super) entries: Vec<Candidate>,
    signed: Option<(String, Policy)>,
    pin: String,
    forget: Option<String>,
    loaded: bool,
    remote: Option<String>,
}

impl Catalog {
    pub(in crate::desktop::studio) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(super) fn read(bytes: &[u8], t: &Ticket) -> R<Self> {
        if bytes.len() > 256 * 1024 || !t.current() {
            return Err(bad());
        }
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
            return Ok(Self {
                entries: signature::legacy_catalog(bytes, t)?,
                loaded: true,
                ..Default::default()
            });
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| bad())?;
        let key = signature::verify(
            PREFIX,
            &envelope.catalog,
            &envelope.modulus,
            &envelope.signature,
        )
        .map_err(|_| {
            l(
                "目录签名无效，未更改任何扩展或吊销记录。",
                "Invalid catalog signature. Extensions and revocations unchanged.",
            )
            .to_string()
        })?;
        let m: Manifest = serde_json::from_str(&envelope.catalog).map_err(|_| bad())?;
        if m.api != 1
            || !valid_label(&m.name)
            || m.revision == 0
            || m.packages.len() > 128
            || chrono::DateTime::from_timestamp(m.expires, 0).is_none()
            || m.revoked_publishers.len() > 128
            || m.withdrawn.len() > 512
            || m.revoked_publishers.iter().any(|v| !fingerprint(v))
            || m.withdrawn
                .iter()
                .any(|v| !fingerprint(&v.publisher) || !valid_id(&v.id) || v.version == 0)
        {
            return Err(bad());
        }
        let policy = Policy {
            name: m.name,
            revision: m.revision,
            expires: m.expires,
            digest: format!("{:x}", Sha256::digest(envelope.catalog.as_bytes())),
            address: None,
            revoked_publishers: m.revoked_publishers,
            withdrawn: m.withdrawn,
        };
        policy.available(None)?;
        let mut entries = vec![];
        let mut ids = BTreeSet::new();
        let mut publishers = BTreeMap::new();
        for package in m.packages {
            if !t.current() {
                return Err(bad());
            }
            let mut entry = package.inspect()?;
            let p = &entry.package;
            let signer = entry.signer.as_deref().ok_or_else(bad)?;
            if p.validate_manifest().is_err()
                || !ids.insert((p.id.clone(), p.version))
                || publishers
                    .insert(p.id.clone(), signer.to_owned())
                    .is_some_and(|old| old != signer)
                || policy.blocks(p, Some(signer))
            {
                return Err(l(
                    "目录含重复、冲突、下架或无效的包，已拒绝。",
                    "Duplicate, conflicting, withdrawn or invalid catalog entry.",
                )
                .into());
            }
            entry.origin = Origin::Market {
                key: key.clone(),
                revision: m.revision,
            };
            entries.push(entry);
        }
        Ok(Self {
            entries,
            signed: Some((key, policy)),
            loaded: true,
            ..Default::default()
        })
    }
}

impl Studio {
    pub(super) fn fetch_market(&mut self) -> R<()> {
        self.task.stop();
        self.clear_candidate();
        self.catalog.clear();
        self.updates_only = false;
        let url = Url::parse(&self.path).map_err(|_| bad())?;
        if url.scheme() != "https"
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(l(
                "请使用不含账号、密码和片段的 HTTPS 目录地址。",
                "Use an HTTPS catalog URL without credentials or fragments.",
            )
            .into());
        }
        let expected = self.data.markets.iter().find_map(|(key, policy)| {
            (policy.address.as_deref() == Some(url.as_str())).then(|| key.clone())
        });
        self.task.start(move |t| {
            let mut catalog = Catalog::read(&get(url.as_str(), &t)?, &t)?;
            if let Some(key) = expected
                && catalog.signed.as_ref().map(|s| &s.0) != Some(&key)
            {
                return Err(l(
                    "保存的目录地址返回了不同密钥或未签名的目录，已拒绝。",
                    "Saved address returned a different signing key or unsigned catalog. Rejected.",
                )
                .into());
            }
            if url.query().is_none() && url.as_str().len() <= 2048 {
                catalog.remote = Some(url.to_string());
            }
            Ok(Answer::Catalog(catalog))
        })
    }

    fn trusted_markets(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        if self.data.markets.is_empty() {
            return Ok(());
        }
        ui.text(l("已信任的目录", "Trusted catalogs"))
            .font_semibold();
        let mut remove = None;
        let mut forget_address = None;
        let mut refresh = None;
        for (key, policy) in &self.data.markets {
            hint(ui, &format!("{}\n{key}", policy.summary()));
            if !policy.current() {
                hint(
                    ui,
                    l(
                        "目录已过期，现有吊销记录继续生效。",
                        "Catalog expired. Existing revocations remain in effect.",
                    ),
                );
            }
            if let Some(address) = &policy.address {
                hint(ui, address);
                if button(
                    ui,
                    "检查此目录的更新和吊销",
                    "Check updates and revocations",
                ) {
                    refresh = Some(address.clone());
                }
                if button(ui, "仅移除地址", "Forget address only") {
                    forget_address = Some(key.clone());
                }
            }
            if self.catalog.forget.as_ref() == Some(key) {
                hint(
                    ui,
                    l(
                        "移除后将清除该目录的版本和吊销记录。已停用的扩展不会自动启用。",
                        "Removing trust clears this catalog’s revision and revocations. Disabled extensions stay disabled.",
                    ),
                );
                if button(
                    ui,
                    "确认移除目录信任和吊销记录",
                    "Confirm removing trust and revocations",
                ) {
                    remove = Some(key.clone());
                }
                if button(ui, "保留信任", "Keep trust") {
                    self.catalog.forget = None;
                }
            } else if button(ui, "移除目录信任…", "Remove catalog trust…") {
                self.catalog.forget = Some(key.clone());
            }
        }
        if let Some(address) = refresh {
            self.path = address;
            self.fetch_market()?;
        }
        if let Some(key) = forget_address {
            self.task.stop();
            self.save(d, |data| {
                if let Some(policy) = data.markets.get_mut(&key) {
                    policy.address = None;
                }
            })?;
        }
        if let Some(key) = remove {
            self.task.stop();
            self.save(d, |s| {
                s.markets.remove(&key);
            })?;
            self.clear_candidate();
            self.catalog.clear();
            self.output.clear();
        }
        Ok(())
    }

    /// Until the reviewed policy is saved successfully, its entries remain
    /// unavailable. A legacy array can never change publisher restrictions.
    pub(super) fn review_market(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<bool> {
        self.trusted_markets(d, ui)?;
        if !self.catalog.loaded {
            return Ok(false);
        }
        hint(
            ui,
            &format!(
                "{} · {} · {} {}",
                l("目录来源", "Catalog source"),
                self.path,
                self.catalog.entries.len(),
                l("个包", "packages")
            ),
        );
        let Some((key, policy)) = &self.catalog.signed else {
            hint(
                ui,
                l(
                    "旧版目录未签名，不提供吊销更新。每个包仍须单独审核。",
                    "Unsigned legacy catalog. No revocation updates. Review each package separately.",
                ),
            );
            return Ok(true);
        };
        let old = self.data.markets.get(key);
        let approved = match policy.available(old) {
            Ok(v) => v,
            Err(message) => {
                self.catalog.clear();
                self.clear_candidate();
                self.notice = message;
                ui.request_repaint();
                return Ok(false);
            }
        };
        if approved {
            hint(
                ui,
                &format!(
                    "{} · {} · {key}",
                    l("已核对目录签名", "Catalog signature checked"),
                    policy.summary()
                ),
            );
            if let Some(address) = &self.catalog.remote
                && old.is_some_and(|p| p.address.as_ref() != Some(address))
            {
                hint(
                    ui,
                    l(
                        "仅保存公开地址，检查更新时才连接。请确认路径中没有密钥。",
                        "Save only public URLs. Check the path for secrets. Connections are manual.",
                    ),
                );
                if button(
                    ui,
                    "保存此地址供手动检查",
                    "Save this URL for manual checks",
                ) {
                    let key = key.clone();
                    let address = address.clone();
                    self.save(d, |data| {
                        if let Some(p) = data.markets.get_mut(&key) {
                            p.address = Some(address);
                        }
                    })?;
                }
            }
            return Ok(true);
        }
        ui.text(l("审核目录与吊销记录", "Review catalog and revocations"))
            .font_semibold();
        hint(
            ui,
            &format!(
                "{}\n{}  {key}",
                policy.summary(),
                l("目录公钥指纹", "Catalog key fingerprint")
            ),
        );
        if let Some(old) = old {
            hint(
                ui,
                &format!(
                    "{} · {} → {}",
                    l("目录版本", "Revision"),
                    old.revision,
                    policy.revision
                ),
            );
        } else {
            hint(
                ui,
                l(
                    "请独立核对目录指纹。信任目录后仍需单独核对每个发布者。",
                    "Check the catalog fingerprint independently. Each publisher still requires separate approval.",
                ),
            );
            field(
                ui,
                l("可信目录指纹", "Catalog fingerprint"),
                &mut self.catalog.pin,
            );
        }
        hint(
            ui,
            l(
                "批准后，吊销记录适用于本机所有来源的签名包，包括已安装版本和回退版本。不会自动安装或升级。",
                "Approval applies revocations to signed packages from all sources, including installed and rollback versions. No automatic installs or updates.",
            ),
        );
        for hash in &policy.revoked_publishers {
            if old.is_none_or(|o| !o.revoked_publishers.contains(hash)) {
                hint(
                    ui,
                    &format!("{}  {hash}", l("新增吊销发布者", "Revoke publisher")),
                );
            }
        }
        for release in &policy.withdrawn {
            if old.is_none_or(|o| !o.withdrawn.contains(release)) {
                hint(
                    ui,
                    &format!(
                        "{}  {} v{} · {}",
                        l("新增下架版本", "Withdraw release"),
                        release.id,
                        release.version,
                        release.publisher
                    ),
                );
            }
        }
        for (id, item) in &self.data.extensions {
            if item.enabled && policy.blocks(&item.package, item.signer.as_deref()) {
                ui.text(format!(
                    "{}  {id} v{}",
                    l("将停用", "Will disable"),
                    item.package.version
                ))
                .font_semibold();
            }
            if let Some(p) = &item.previous
                && policy.blocks(p, item.signer.as_deref())
            {
                hint(
                    ui,
                    &format!(
                        "{}  {id} v{}",
                        l("将阻止回退", "Will block rollback"),
                        p.version
                    ),
                );
            }
        }
        if button(ui, "放弃本次目录", "Discard catalog") {
            self.catalog.clear();
            self.clear_candidate();
            return Ok(false);
        }
        if button(
            ui,
            "信任此目录并应用吊销记录",
            "Trust catalog and apply revocations",
        ) {
            if old.is_none() && !key.eq_ignore_ascii_case(self.catalog.pin.trim()) {
                return Err(l(
                    "请核对独立取得的目录公钥指纹。",
                    "Check the catalog fingerprint from an independent source.",
                )
                .into());
            }
            policy.available(old)?;
            let (key, mut policy) = (key.clone(), policy.clone());
            policy.address = old.and_then(|old| old.address.clone());
            self.task.stop();
            self.clear_candidate();
            self.output.clear();
            self.save(d, |s| {
                for item in s.extensions.values_mut() {
                    if policy.blocks(&item.package, item.signer.as_deref()) {
                        item.enabled = false;
                    }
                }
                s.markets.insert(key, policy);
            })?;
            self.catalog.pin.clear();
            return Ok(true);
        }
        Ok(false)
    }
}

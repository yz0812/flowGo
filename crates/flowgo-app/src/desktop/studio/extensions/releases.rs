//! Opt-in release notices. Only two fixed metadata URLs may be fetched.
use super::*;
use flowgo_core::update::Verification;
use flowgo_storage::update::{Channel, PUBLISHER, release_channel, signed_notice};

#[derive(Default)]
pub(in crate::desktop::studio) struct Releases {
    stop: Option<mpsc::Sender<()>>,
    results: Option<Receiver<Option<Verification>>>,
    generation: Generation,
    latest: Option<Option<Verification>>,
    auto_status: Option<&'static str>,
    auto_generation: Generation,
    auto_stop: Option<mpsc::Sender<()>>,
    auto_job: Option<Receiver<Result<Option<crate::desktop::update::Staged>, ()>>>,
    auto_ready: Option<crate::desktop::update::Staged>,
    auto_installing: bool,
    auto_retry: bool,
    auto_checked_at: Option<Instant>,
}

impl Releases {
    fn reset_notice(&mut self) {
        self.generation.cancel();
        self.stop = None;
        self.results = None;
        self.latest = None;
    }
}
impl Drop for Releases {
    fn drop(&mut self) {
        self.generation.cancel();
        self.auto_generation.cancel();
    }
}

fn endpoint(base: &str, channel: Channel) -> Option<String> {
    let url = Url::parse(base).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || !url.path().ends_with('/')
    {
        return None;
    }
    let name = match channel {
        Channel::Stable => "stable",
        Channel::Preview => "preview",
    };
    Some(format!("{url}{name}/flowgo.exe"))
}
fn configured() -> Option<String> {
    PUBLISHER?;
    endpoint(option_env!("FLOWGO_RELEASE_BASE")?, release_channel())
}

fn metadata(url: &str, limit: u64, ticket: &Ticket) -> io::Result<Vec<u8>> {
    if !ticket.current() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(12)))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .get(url)
        .call()
        .map_err(|_| io::ErrorKind::Other)?;
    if !response.status().is_success() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    copy_limited(response.body_mut().as_reader(), &mut bytes, limit, ticket)?;
    Ok(bytes)
}

fn copy_limited(
    mut reader: impl Read,
    mut writer: impl Write,
    limit: u64,
    ticket: &Ticket,
) -> io::Result<u64> {
    let mut buffer = [0; 64 * 1024];
    let mut total = 0u64;
    loop {
        if !ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Never read more than one byte past the remaining budget.
        let capacity = buffer.len().min((limit - total).saturating_add(1) as usize);
        let count = reader.read(&mut buffer[..capacity])?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .filter(|v| *v <= limit)
            .ok_or(io::ErrorKind::FileTooLarge)?;
        writer.write_all(&buffer[..count])?;
    }
    if total == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    writer.flush()?;
    Ok(total)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn download(url: &str, destination: &Path, ticket: &Ticket) -> io::Result<u64> {
    let address = Url::parse(url).map_err(|_| io::ErrorKind::InvalidInput)?;
    if address.scheme() != "https"
        || !address.username().is_empty()
        || address.password().is_some()
        || !ticket.current()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(12)))
        .timeout_recv_body(Some(Duration::from_secs(12)))
        .timeout_global(Some(Duration::from_secs(60)))
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .get(url)
        .call()
        .map_err(|_| io::ErrorKind::Other)?;
    if response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|size| size == 0 || size > 40_000_000)
        || !response.status().is_success()
        || !ticket.current()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut file = std::fs::File::create_new(destination)?;
    let total = copy_limited(
        response.body_mut().as_reader(),
        &mut file,
        40_000_000,
        ticket,
    )?;
    file.sync_all()?;
    Ok(total)
}

impl Studio {
    pub(in crate::desktop) fn automatic_update_ready(&self) -> bool {
        self.data.auto_update && !self.corrupt && configured().is_some()
    }

    pub(in crate::desktop) fn auto_update_enabled(&self) -> bool {
        self.data.auto_update
    }

    pub(in crate::desktop) fn automatic_update_available(&self) -> bool {
        !self.corrupt && configured().is_some()
    }

    pub(in crate::desktop) fn set_automatic_update(&mut self, d: &Desktop, enabled: bool) -> R<()> {
        if enabled && configured().is_none() {
            return Err(bad());
        }
        self.save(d, |data| data.auto_update = enabled)?;
        if !enabled {
            self.releases.auto_generation.cancel();
            if let Some(stop) = self.releases.auto_stop.take() {
                let _ = stop.send(());
            }
            self.releases.auto_job = None;
            self.releases.auto_ready = None;
            self.releases.auto_checked_at = None;
            self.releases.auto_status = None;
        }
        Ok(())
    }

    pub(in crate::desktop) fn auto_update_status(&self) -> Option<&'static str> {
        self.releases.auto_status
    }

    pub(in crate::desktop) fn auto_update_tick(
        &mut self,
        allowed: bool,
        root: &Path,
        port: Option<&Port>,
    ) {
        if !allowed || !self.automatic_update_ready() {
            self.releases.auto_generation.cancel();
            if let Some(stop) = self.releases.auto_stop.take() {
                let _ = stop.send(());
            }
            self.releases.auto_job = None;
            self.releases.auto_ready = None;
            self.releases.auto_checked_at = None;
            self.releases.auto_status = None;
            return;
        }
        if self.releases.auto_installing {
            return;
        }
        if self.releases.auto_ready.is_some() {
            if let Some(stop) = self.releases.auto_stop.take() {
                let _ = stop.send(());
            }
            return;
        }
        if let Some(job) = &self.releases.auto_job {
            let result = match job.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err(()),
            };
            self.releases.auto_job = None;
            self.releases.auto_retry = result.is_err();
            self.releases.auto_checked_at = Some(Instant::now());
            match result {
                Ok(Some(staged)) => {
                    self.releases.auto_ready = Some(staged);
                    self.releases.auto_status = Some(l(
                        "自动更新已下载，等待应用空闲",
                        "Update downloaded; waiting for the app to become idle",
                    ));
                }
                Ok(None) => {
                    self.releases.auto_status =
                        Some(l("当前渠道没有新版本。", "Up to date on this channel."))
                }
                Err(()) => {
                    self.releases.auto_status = Some(l(
                        "自动更新失败，稍后重试",
                        "Automatic update failed; retrying later",
                    ))
                }
            }
        }
        if self.releases.auto_ready.is_some() {
            return;
        }
        let interval = if self.releases.auto_retry { 300 } else { 86400 };
        if self
            .releases
            .auto_checked_at
            .is_some_and(|at| at.elapsed() < Duration::from_secs(interval))
        {
            return;
        }
        let (Some(url), Some(key), Some(port)) = (configured(), PUBLISHER, port.cloned()) else {
            return;
        };
        let root = root.to_owned();
        let ticket = self.releases.auto_generation.begin();
        let (tx, rx) = mpsc::sync_channel(1);
        let (stop, signal) = mpsc::channel();
        if thread::Builder::new()
            .name("flowgo-auto-update".into())
            .spawn(move || {
                let result = (|| -> Result<Option<crate::desktop::update::Staged>, ()> {
                    let manifest_data =
                        metadata(&format!("{url}.json"), 8192, &ticket).map_err(|_| ())?;
                    let signature_data =
                        metadata(&format!("{url}.sig"), 384, &ticket).map_err(|_| ())?;
                    let notice =
                        signed_notice(&manifest_data, &signature_data, release_channel(), key)
                            .map_err(|_| ())?;
                    if notice.version <= crate::desktop::update::current() {
                        return Ok(None);
                    }
                    let mut staged =
                        crate::desktop::update::Staged::create(&root).map_err(|_| ())?;
                    let _pin = windows::PinnedDirectory::open(
                        &root,
                        &windows::directory_identity(&root).map_err(|_| ())?,
                    )
                    .map_err(|_| ())?;
                    let _stage_pin = windows::PinnedDirectory::open(
                        staged.path.parent().ok_or(())?,
                        &staged.identity,
                    )
                    .map_err(|_| ())?;
                    download(&url, &staged.path, &ticket).map_err(|_| ())?;
                    write_new(&staged.path.with_extension("exe.json"), &manifest_data)
                        .map_err(|_| ())?;
                    write_new(&staged.path.with_extension("exe.sig"), &signature_data)
                        .map_err(|_| ())?;
                    let checked = flowgo_storage::update::check(
                        &staged.path,
                        crate::desktop::update::current(),
                        release_channel(),
                        Some(&key),
                        || ticket.current(),
                    )
                    .map_err(|_| ())?;
                    if !checked.report().accepted() || !ticket.current() {
                        return Err(());
                    }
                    staged.stamp = checked.stamp();
                    Ok(Some(staged))
                })();
                let ready = matches!(&result, Ok(Some(_)));
                let retry = result.is_err();
                if !ticket.current() || tx.send(result).is_err() {
                    return;
                }
                port.wake.wake();
                // Hidden tray windows need an explicit wake for the next check.
                // A small margin ensures the receiver's completion timestamp is due.
                if ready {
                    while matches!(
                        signal.recv_timeout(Duration::from_secs(5)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) && ticket.current()
                    {
                        port.wake.wake();
                    }
                    return;
                }
                let delay = Duration::from_secs(if retry { 301 } else { 86401 });
                if matches!(
                    signal.recv_timeout(delay),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) && ticket.current()
                {
                    port.wake.wake();
                }
            })
            .is_ok()
        {
            self.releases.auto_stop = Some(stop);
            self.releases.auto_job = Some(rx);
            self.releases.auto_status = Some(l(
                "正在后台检查并下载更新",
                "Checking and downloading updates in the background",
            ));
        } else {
            self.auto_install_failed();
        }
    }

    pub(in crate::desktop) fn take_auto_update(
        &mut self,
    ) -> Option<crate::desktop::update::Staged> {
        self.releases.auto_ready.take()
    }

    pub(in crate::desktop) fn auto_install_started(&mut self) {
        self.releases.auto_installing = true;
        if let Some(stop) = self.releases.auto_stop.take() {
            let _ = stop.send(());
        }
        self.releases.auto_status = Some(l(
            "正在静默安装并重启",
            "Installing silently and restarting",
        ));
    }

    pub(in crate::desktop) fn auto_install_failed(&mut self) {
        self.releases.auto_installing = false;
        self.releases.auto_ready = None;
        self.releases.auto_status = Some(l(
            "自动安装未启动，当前版本保持不变",
            "Automatic installation did not start; current version unchanged",
        ));
        self.releases.auto_checked_at = Some(Instant::now());
        self.releases.auto_retry = true;
    }

    pub(in crate::desktop) fn release_tick(&mut self, allowed: bool, port: Option<&Port>) {
        if !allowed || !self.data.check_releases || self.corrupt {
            if self.releases.stop.is_some() {
                self.releases.reset_notice();
            }
            return;
        }
        if let Some(rx) = &self.releases.results {
            if let Ok(result) = rx.try_recv() {
                self.releases.latest = Some(result);
            }
            return;
        }
        let (Some(url), Some(key), Some(port)) = (configured(), PUBLISHER, port.cloned()) else {
            return;
        };
        let ticket = self.releases.generation.begin();
        let (tx, rx) = mpsc::sync_channel(1);
        let (stop, signal) = mpsc::channel();
        if thread::Builder::new()
            .name("flowgo-release-notice".into())
            .spawn(move || {
                while ticket.current() {
                    let result = (|| {
                        let manifest = get(&format!("{url}.json"), &ticket).ok()?;
                        let signature = get(&format!("{url}.sig"), &ticket).ok()?;
                        signed_notice(&manifest, &signature, release_channel(), key).ok()
                    })();
                    if !ticket.current() || tx.send(result).is_err() {
                        break;
                    }
                    port.wake.wake();
                    if !matches!(
                        signal.recv_timeout(Duration::from_secs(86400)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .is_ok()
        {
            self.releases.stop = Some(stop);
            self.releases.results = Some(rx);
        }
    }

    pub(super) fn release_panel(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.text(l("程序版本通知", "Release notifications"))
            .font_semibold();
        let Some(url) = configured().filter(|_| !d.settings.portable) else {
            hint(
                ui,
                l(
                    "当前版本未配置在线发布源或为便携版。仅支持本机校验。",
                    "No online feed for this build or portable mode. Local verification only.",
                ),
            );
            return Ok(());
        };
        hint(
            ui,
            &format!(
                "{} · {url}",
                l(
                    "启用后启动时及每 24 小时获取签名清单，不自动下载和安装",
                    "Fetch signed notices on launch and every 24 hours. No automatic download or installation"
                )
            ),
        );
        let mut on = self.data.check_releases;
        if ui
            .checkbox(&mut on, l("启用周期检查", "Enable periodic checks"))
            .changed()
        {
            self.save(d, |data| data.check_releases = on)?;
            self.releases.reset_notice();
            self.release_tick(true, d.port.as_ref());
        }
        if !on {
            return Ok(());
        }
        match &self.releases.latest {
            None => hint(ui, l("正在检查…", "Checking…")),
            Some(None) => hint(
                ui,
                l(
                    "在线检查或签名核对失败，当前版本不变。",
                    "Check or signature verification failed. Current build unchanged.",
                ),
            ),
            Some(Some(info)) if info.version > crate::desktop::update::current() => {
                let [a, b, c] = info.version;
                ui.text(format!(
                    "{} {a}.{b}.{c} · {} B",
                    l("可用版本", "Available"),
                    info.size
                ))
                .font_semibold();
                if let Some((notes, permissions)) = &info.notes {
                    hint(ui, notes);
                    hint(ui, permissions);
                }
                hint(
                    ui,
                    l(
                        "请将安装包和同名 .json、.sig 保存到同一目录，再进入更新检查。",
                        "Save the installer and matching .json and .sig files together, then open verification.",
                    ),
                );
                if button(ui, "复制下载地址", "Copy download URL") {
                    ui.copy_text(url);
                }
            }
            _ => hint(ui, l("当前渠道没有新版本。", "Up to date on this channel.")),
        }
        if button(ui, "重新检查签名清单", "Refresh signed notice") {
            self.releases.reset_notice();
            self.release_tick(true, d.port.as_ref());
        }
        Ok(())
    }
}
#[test]
fn channel_and_origin_are_fixed() {
    for s in [
        "http://example.org/",
        "https://a@example.org/",
        "https://example.org/?key",
        "https://example.org/#frag",
    ] {
        assert!(endpoint(s, Channel::Stable).is_none());
    }
    assert_eq!(
        endpoint("https://example.org/v1/", Channel::Preview).unwrap(),
        "https://example.org/v1/preview/flowgo.exe"
    );
}

#[test]
fn bounded_transfer_rejects_oversize_and_accepts_exact_limit() {
    use std::io::Cursor;
    let generation = Generation::default();
    let ticket = generation.begin();
    let mut output = Vec::new();
    assert_eq!(
        copy_limited(Cursor::new(b"1234"), &mut output, 4, &ticket).unwrap(),
        4
    );
    assert_eq!(output, b"1234");
    let mut output = Vec::new();
    assert_eq!(
        copy_limited(Cursor::new(b"12345"), &mut output, 4, &ticket)
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
    generation.cancel();
    assert_eq!(
        copy_limited(Cursor::new(b"1"), &mut Vec::new(), 4, &ticket)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Interrupted
    );
}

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
}

impl Drop for Releases {
    fn drop(&mut self) {
        self.generation.cancel();
    }
}

/// Builds without `FLOWGO_RELEASE_BASE` follow the newest regular GitHub
/// release. `latest` skips pre-releases, so the stable feed must be published
/// as a regular release.
const GITHUB_RELEASES: &str = "https://github.com/yz0812/flowGo/releases/latest/download/";

/// Release assets are flat, so the channel is part of the file name.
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
    Some(format!("{url}flowgo-{name}"))
}

fn base() -> &'static str {
    option_env!("FLOWGO_RELEASE_BASE").unwrap_or(GITHUB_RELEASES)
}

fn configured() -> Option<String> {
    PUBLISHER?;
    endpoint(base(), release_channel())
}

/// The installer sits next to the feed with its own `.json` and `.sig`, so
/// the three downloads can be verified offline without renaming.
fn installer(version: [u32; 3]) -> String {
    let [a, b, c] = version;
    format!("{}flowGo-{a}.{b}.{c}-windows-x64-setup.exe", base())
}

impl Studio {
    pub(in crate::desktop) fn release_tick(&mut self, allowed: bool, port: Option<&Port>) {
        if !allowed || !self.data.check_releases || self.corrupt {
            if self.releases.stop.is_some() {
                self.releases = Releases::default();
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
                        let manifest = fetch(&format!("{url}.json"), &ticket, 5).ok()?;
                        let signature = fetch(&format!("{url}.sig"), &ticket, 5).ok()?;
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
            self.releases = Releases::default();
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
                        "从 GitHub 发布页下载安装包及同名 .json、.sig 到同一目录，再在「版本与便携」中选择更新包。",
                        "Download the installer and its .json and .sig from the GitHub release into one folder, then select it under Version.",
                    ),
                );
                let download = installer(info.version);
                hint(ui, &download);
                if button(ui, "复制下载地址", "Copy download URL") {
                    ui.copy_text(download);
                }
            }
            _ => hint(ui, l("当前渠道没有新版本。", "Up to date on this channel.")),
        }
        if button(ui, "重新检查签名清单", "Refresh signed notice") {
            self.releases = Releases::default();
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
        "https://example.org/v1/flowgo-preview"
    );
    assert_eq!(
        endpoint(GITHUB_RELEASES, Channel::Stable).unwrap(),
        "https://github.com/yz0812/flowGo/releases/latest/download/flowgo-stable"
    );
}

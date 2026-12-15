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
        "https://example.org/v1/preview/flowgo.exe"
    );
}

//! Produce the offline extension bundle only after an explicit user action.
use super::{Browser, transport};
use crate::desktop::ui_helpers::l;
use flowgo_platform::windows;
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

fn slug(b: Browser) -> &'static str {
    match b {
        Browser::Edge => "edge",
        Browser::Chrome => "chrome",
        Browser::Firefox => "firefox",
    }
}
pub(super) fn folder(root: &Path, b: Browser) -> PathBuf {
    // Keep the host path stable. Never overwrite a previously loaded bundle.
    root.join("browser-tabs-v1")
        .join(format!("{}-1.1.0", slug(b)))
}
fn pin(dir: &Path) -> io::Result<windows::PinnedDirectory> {
    windows::PinnedDirectory::open(dir, &windows::directory_identity(dir)?)
}
fn subdir(path: &Path) -> io::Result<windows::PinnedDirectory> {
    match fs::create_dir(path) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    pin(path)
}
fn write_owned(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let path = dir.join(name);
    match fs::File::create_new(&path) {
        Ok(mut file) => {
            file.write_all(data)?;
            file.sync_all()
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let mut bytes = vec![];
            windows::ScopedFile::open(dir, &windows::directory_identity(dir)?, &path)?
                .take(data.len() as u64 + 1)
                .read_to_end(&mut bytes)?;
            if bytes != data {
                return Err(e);
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}
fn apply(root: &Path, browser: Browser, on: bool) -> io::Result<()> {
    windows::require_unelevated()?;
    let _root = pin(root)?;
    let base = root.join("browser-tabs-v1");
    let dir = folder(root, browser);
    let name = format!("{}-host.json", slug(browser));
    if on {
        let _base = subdir(&base)?;
        let _folder = subdir(&dir)?;
        let firefox = browser == Browser::Firefox;
        let manifest = if firefox {
            include_str!("extension/firefox.json")
        } else {
            include_str!("extension/chromium.json")
        };
        for (name, data) in [
            ("manifest.json", manifest),
            ("bridge.js", include_str!("extension/bridge.js")),
            ("popup.html", include_str!("extension/popup.html")),
            ("popup.js", include_str!("extension/popup.js")),
        ] {
            write_owned(&dir, name, data.as_bytes())?;
        }
        let exe = std::env::current_exe()?;
        if !windows::fixed_path(&exe) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut host = serde_json::json!({
            "name":"local.flowgo.tabs","description":"flowGo local tab connection",
            "type":"stdio","path":exe.to_str().ok_or(io::ErrorKind::InvalidData)?
        });
        if firefox {
            host["allowed_extensions"] = serde_json::json!([transport::ADDON]);
        } else {
            let origin = transport::origin(browser).ok_or(io::ErrorKind::InvalidData)?;
            host["allowed_origins"] = serde_json::json!([origin]);
        }
        write_owned(&base, &name, &serde_json::to_vec_pretty(&host)?)?;
        windows::set_tab_host(slug(browser), &base.join(name), true)?;
    } else {
        windows::set_tab_host(slug(browser), &base.join(name), false)?;
    }
    Ok(())
}
pub(super) fn register(root: &Path, browser: Browser, on: bool) -> Result<(), String> {
    apply(root, browser, on).map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            l(
                "已有其他版本的文件或注册项，未覆盖。请先核对旧版本。",
                "Different files or registration exist. Check the previous version.",
            )
            .into()
        } else {
            l(
                "无法更改本机浏览器连接，请检查数据目录和当前用户权限。",
                "Cannot change the browser host. Check local data folder and user permissions.",
            )
            .into()
        }
    })
}

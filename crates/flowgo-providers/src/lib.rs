//! Application discovery is metadata-only; no candidate is executed while indexing.
#![forbid(unsafe_code)]
use flowgo_core::{Destination as D, Glyph as G, Preferences, Target, Ticket};
use flowgo_platform::windows::file_identity;
use std::{
    collections::HashSet,
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

fn known(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|x| x.is_absolute())
}

/// Available before the background providers finish. Do not rely on PATH lookup.
pub fn builtin() -> Vec<Target> {
    let mut targets = vec![];
    if let Some(win) = known("SystemRoot") {
        let sys = win.join("System32");
        let alias = |name: &str| {
            known("LOCALAPPDATA")
                .map(|p| p.join(r"Microsoft\WindowsApps").join(name))
                .filter(|p| p.is_file())
        };
        for (id, label, icon, path, keywords) in [
            (
                "explorer",
                "资源管理器",
                G::Folder,
                win.join("explorer.exe"),
                "explorer 文件管理器",
            ),
            (
                "terminal",
                "终端",
                G::Terminal,
                alias("wt.exe").unwrap_or_else(|| sys.join("cmd.exe")),
                "terminal wt cmd 命令提示符",
            ),
            (
                "notepad",
                "记事本",
                G::Pen,
                sys.join("notepad.exe"),
                "notepad 文本编辑器",
            ),
            (
                "calculator",
                "计算器",
                G::Calculator,
                sys.join("calc.exe"),
                "calculator calc",
            ),
            (
                "paint",
                "画图",
                G::Palette,
                alias("mspaint.exe").unwrap_or_else(|| sys.join("mspaint.exe")),
                "paint mspaint",
            ),
            (
                "snip",
                "截图工具",
                G::Scissors,
                sys.join("SnippingTool.exe"),
                "snip screenshot",
            ),
        ] {
            if path.is_file() {
                targets.push(Target::new(id, label, icon, D::Program(path), keywords));
            }
        }
    }
    targets.push(Target::new(
        "settings",
        "设置",
        G::Settings,
        D::Settings,
        "flowgo settings 偏好设置 hotkey kjqd 开机启动 快捷键 黑色",
    ));
    if let Some(dir) = known("USERPROFILE")
        .map(|d| d.join("Downloads"))
        .filter(|x| x.is_dir())
    {
        targets.push(Target::new(
            "downloads",
            "下载",
            G::Download,
            D::Folder(dir),
            "downloads",
        ));
    }
    targets
}

pub fn roots(p: &Preferences) -> Vec<(PathBuf, usize)> {
    let mut roots = vec![];
    if p.shortcuts {
        for (key, folder, depth) in [
            ("APPDATA", r"Microsoft\Windows\Start Menu\Programs", 8),
            ("ProgramData", r"Microsoft\Windows\Start Menu\Programs", 8),
            ("PUBLIC", "Desktop", 0),
            ("USERPROFILE", "Desktop", 0),
        ] {
            if let Some(d) = known(key).map(|x| x.join(folder)).filter(|d| d.is_dir()) {
                roots.push((d, depth));
            }
        }
    }
    for path in &p.folders {
        roots.push((path.clone(), 4));
    }
    roots
}

#[derive(Default)]
pub struct Batch {
    pub targets: Vec<Target>,
    pub failed: usize,
}
fn candidate(path: &Path) -> Option<Target> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let title = path.file_stem()?.to_str()?;
    let name = title.to_lowercase();
    if [
        "unins",
        "uninstall",
        "setup",
        "update",
        "helper",
        "crashpad",
        "卸载",
        "安装程序",
    ]
    .iter()
    .any(|x| name.starts_with(x))
    {
        return None;
    }
    let dest = match ext.as_str() {
        "exe" => D::Program(path.to_owned()),
        "lnk" => D::Link(path.to_owned()),
        _ => return None,
    };
    let id = file_identity(path).ok()?;
    // A changed shortcut must not silently inherit the previous binding.
    let id = if ext == "lnk" {
        let m = path.metadata().ok()?;
        format!("{id}:{:x}:{}", m.last_write_time(), m.len())
    } else {
        id
    };
    let keywords = match name.as_str() {
        "wechat" | "weixin" | "微信" => "wechat 微信 wx",
        "chrome" | "google chrome" => "谷歌浏览器 chrome",
        _ => "",
    };
    Some(Target::new(id, title, G::Application, dest, keywords))
}

pub fn scan(roots: &[(PathBuf, usize)], ticket: &Ticket) -> Option<Batch> {
    let mut seen = HashSet::new();
    let mut result = Batch::default();
    let mut dirs = roots.to_vec();
    while let Some((dir, depth)) = dirs.pop() {
        if !ticket.current() {
            return None;
        }
        if !dir.is_absolute()
            || dir.to_string_lossy().starts_with(r"\\")
            || !fs::symlink_metadata(&dir)
                .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        {
            result.failed += 1;
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            result.failed += 1;
            continue;
        };
        for entry in entries {
            if !ticket.current() {
                return None;
            }
            let Ok(entry) = entry else {
                result.failed += 1;
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                result.failed += 1;
                continue;
            };
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            if meta.is_dir() {
                if depth > 0
                    && !["node_modules", "target", ".git", "__pycache__"]
                        .contains(&entry.file_name().to_string_lossy().as_ref())
                {
                    dirs.push((entry.path(), depth - 1));
                }
            } else if let Some(item) = candidate(&entry.path())
                && seen.insert(item.id.clone())
            {
                result.targets.push(item);
            }
        }
    }
    result
        .targets
        .sort_by(|a, b| a.title.cmp(&b.title).then(a.id.cmp(&b.id)));
    ticket.current().then_some(result)
}
pub fn verify(target: &Target) -> io::Result<()> {
    let Some(path) = target.destination.path() else {
        return Ok(());
    };
    if !path.is_absolute() || !path.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if target.id.starts_with("app:") && !candidate(path).is_some_and(|c| c.id == target.id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Generation;
    #[test]
    fn native_sources_are_real_and_include_settings() {
        let set = builtin();
        assert!(set.iter().any(|t| t.id == "settings"));
        assert!(set.iter().any(|t| t.id == "explorer"));
        assert!(set.iter().all(|t| verify(t).is_ok()));
    }
    #[test]
    fn duplicate_roots_cancel_and_file_replacement() -> io::Result<()> {
        let dir = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let exe = dir.join("测试.exe");
        let moved = dir.join("旧文件.tmp");
        fs::write(&exe, b"fixture, not executable")?;
        fs::write(dir.join("uninstall.exe"), b"skip")?;
        let roots = vec![(dir.clone(), 0), (dir.clone(), 1)];
        let generation = Generation::default();
        let first = generation.begin();
        let batch = scan(&roots, &first).unwrap();
        assert_eq!(batch.targets.len(), 1);
        let item = &batch.targets[0];
        assert!(verify(item).is_ok());
        fs::rename(&exe, &moved)?;
        fs::write(&exe, b"replacement")?;
        assert!(verify(item).is_err());
        generation.cancel();
        assert!(scan(&roots, &first).is_none());
        fs::remove_file(exe)?;
        fs::remove_file(moved)?;
        fs::remove_file(dir.join("uninstall.exe"))?;
        fs::remove_dir(dir)
    }
}

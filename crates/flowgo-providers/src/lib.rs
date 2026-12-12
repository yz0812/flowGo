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
            if let Some(d) = known(key).map(|x| x.join(folder)) {
                roots.push((d, depth));
            }
        }
    }
    for path in &p.folders {
        roots.push((path.clone(), 4));
    }
    for path in p.manual_apps.values() {
        roots.push((path.clone(), 0));
    }
    roots
}

mod discovery;
pub use discovery::{Batch, inspect_program, monitor, verify};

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
        let prefs = Preferences {
            folders: vec![dir.clone(), dir.clone()],
            shortcuts: false,
            ..Default::default()
        };
        let generation = Generation::default();
        let first = generation.begin();
        let mut batch = Batch::default();
        monitor(&prefs, &first, |b| {
            batch = b;
            false
        });
        assert_eq!(batch.apps.len(), 1);
        let item = &batch.apps[0].target;
        assert!(verify(item).is_ok());
        fs::rename(&exe, &moved)?;
        fs::write(&exe, b"replacement")?;
        assert!(verify(item).is_err());
        generation.cancel();
        monitor(&prefs, &first, |_| panic!("late scan published"));
        fs::remove_file(exe)?;
        fs::remove_file(moved)?;
        fs::remove_file(dir.join("uninstall.exe"))?;
        fs::remove_dir(dir)
    }
}

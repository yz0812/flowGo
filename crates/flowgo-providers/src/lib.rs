//! Application discovery is metadata-only; no candidate is executed while indexing.
#![forbid(unsafe_code)]
pub mod bookmarks;
mod system;
use flowgo_core::applications::{FolderRule, Scope, SourceKind as K};
use flowgo_core::{Destination as D, Glyph as G, Preferences, Target, Ticket};
use flowgo_platform::windows::file_identity;
use std::{
    collections::HashSet,
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
pub use system::is_system_builtin;

fn known(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|x| x.is_absolute())
}

mod windows_settings;
pub use windows_settings::windows_settings_uri;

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
    targets.extend(windows_settings::entries().map(|&(id, title, keywords)| {
        Target::new(id, title, G::Settings, D::WindowsSettings, keywords)
    }));
    targets.push(Target::new(
        "settings",
        "设置",
        G::Settings,
        D::Settings,
        "flowgo settings 偏好设置 hotkey kjqd 开机启动 快捷键 黑色",
    ));
    system::extend(&mut targets);
    targets
}

/// Fixed entry points only. Do not resolve .cpl or .msc files on the search path.
pub fn control_panel() -> Vec<Target> {
    let Some(system) = known("SystemRoot").map(|p| p.join("System32")) else {
        return vec![];
    };
    [
        ("control", "控制面板", "control.exe"),
        ("taskmgr", "任务管理器", "Taskmgr.exe"),
        ("msinfo32", "系统信息", "msinfo32.exe"),
        ("resmon", "资源监视器", "resmon.exe"),
        ("perfmon", "性能监视器", "perfmon.exe"),
        ("eventvwr", "事件查看器", "eventvwr.exe"),
    ]
    .into_iter()
    .filter_map(|(id, name, exe)| {
        let path = system.join(exe);
        path.is_file().then(|| {
            Target::new(
                id,
                name,
                G::Settings,
                D::Program(path),
                format!("{id} 控制面板 管理工具"),
            )
        })
    })
    .collect()
}

/// Compute the exact scopes once, off the UI thread. PATH grants only its top level.
pub fn roots(p: &Preferences) -> Vec<Scope> {
    let mut scopes = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let mut add = |kind, root: PathBuf, rule: FolderRule| {
        if rule.enabled && rule.valid() && seen.insert((kind, root.clone())) {
            scopes.push(Scope { root, kind, rule });
        }
    };
    let options = &p.source_options;
    if options.registered {
        add(
            K::Registered,
            K::Registered.label().into(),
            FolderRule::default(),
        );
    }
    for (on, kind, key, sub, depth) in [
        (
            p.shortcuts,
            K::Shortcuts,
            "APPDATA",
            r"Microsoft\Windows\Start Menu\Programs",
            8,
        ),
        (
            p.shortcuts,
            K::Shortcuts,
            "ProgramData",
            r"Microsoft\Windows\Start Menu\Programs",
            8,
        ),
        (p.shortcuts, K::Shortcuts, "PUBLIC", "Desktop", 0),
        (p.shortcuts, K::Shortcuts, "USERPROFILE", "Desktop", 0),
        (
            options.pinned,
            K::Pinned,
            "APPDATA",
            r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar",
            0,
        ),
        (
            options.user_programs,
            K::UserPrograms,
            "LOCALAPPDATA",
            "Programs",
            3,
        ),
        (
            options.program_files,
            K::ProgramFiles,
            "ProgramFiles",
            "",
            3,
        ),
        (
            options.program_files,
            K::ProgramFiles,
            "ProgramFiles(x86)",
            "",
            3,
        ),
    ] {
        if on && let Some(mut root) = known(key) {
            if !sub.is_empty() {
                root.push(sub);
            }
            if root.parent().is_some() {
                add(
                    kind,
                    root,
                    FolderRule {
                        depth,
                        exe: kind != K::Pinned,
                        lnk: matches!(kind, K::Shortcuts | K::Pinned),
                        ..Default::default()
                    },
                );
            }
        }
    }
    if options.path
        && let Some(path) = env::var_os("PATH")
    {
        for dir in env::split_paths(&path)
            .filter(|dir| dir.parent().is_some() && flowgo_platform::windows::fixed_path(dir))
            .take(128)
        {
            add(
                K::Path,
                dir,
                FolderRule {
                    depth: 0,
                    lnk: false,
                    ..Default::default()
                },
            );
        }
    }
    for root in &p.folders {
        add(K::Folder, root.clone(), p.folder_rule(root));
    }
    for (on, kind) in [
        (options.packaged, K::Packaged),
        (options.running, K::Running),
    ] {
        if on {
            add(kind, kind.label().into(), FolderRule::default());
        }
    }
    for path in p.manual_apps.values() {
        add(K::Manual, path.clone(), FolderRule::default());
    }
    scopes
}

mod discovery;
mod usage;
pub use discovery::{Batch, indexed_program, inspect_program, monitor, monitor_sources, verify};
pub use usage::measure_application;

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
        let panel = control_panel();
        assert!(panel.iter().any(|t| t.id == "control"));
        assert!(panel.iter().all(|t| verify(t).is_ok()));
        let mut prefs = Preferences {
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        assert!(roots(&prefs).is_empty());
        prefs.source_options.registered = true;
        assert_eq!(roots(&prefs)[0].kind, K::Registered);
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
            source_options: Default::default(),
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

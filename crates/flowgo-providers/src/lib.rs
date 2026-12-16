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
        let cmd = sys.join("cmd.exe");
        let (terminal, terminal_keywords) = if let Some(wt) = alias("wt.exe") {
            if cmd.is_file() {
                targets.push(Target::new(
                    "cmd",
                    "命令提示符",
                    G::Terminal,
                    D::Program(cmd),
                    "cmd command prompt",
                ));
            }
            (wt, "windows terminal wt")
        } else {
            (cmd, "terminal cmd 命令提示符 command prompt")
        };
        for (id, label, icon, path, keywords) in [
            (
                "explorer",
                "资源管理器",
                G::Folder,
                win.join("explorer.exe"),
                "file explorer 文件资源管理器 文件管理器",
            ),
            ("terminal", "终端", G::Terminal, terminal, terminal_keywords),
            (
                "powershell",
                "Windows PowerShell",
                G::Terminal,
                sys.join(r"WindowsPowerShell\v1.0\powershell.exe"),
                "powershell",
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
                alias("SnippingTool.exe").unwrap_or_else(|| sys.join("SnippingTool.exe")),
                "snip screenshot snipping tool 截屏",
            ),
            (
                "mstsc",
                "远程桌面连接",
                G::Application,
                sys.join("mstsc.exe"),
                "远程控制 远控 mstsc rdp remote desktop connection",
            ),
        ] {
            if path.is_file() {
                targets.push(Target::new(id, label, icon, D::Program(path), keywords));
            }
        }
        for (id, title, keywords) in [
            (
                "msra",
                "Windows 远程协助",
                "Windows Remote Assistance 远程帮助",
            ),
            ("charmap", "字符映射表", "Character Map 特殊字符"),
            ("psr", "步骤记录器", "Steps Recorder 问题步骤记录器"),
            ("magnify", "放大镜", "Magnifier"),
            ("osk", "屏幕键盘", "On-Screen Keyboard 虚拟键盘 软键盘"),
            ("narrator", "讲述人", "Narrator 屏幕阅读器"),
            ("livecaptions", "实时字幕", "Live Captions"),
            ("voiceaccess", "语音访问", "Voice Access"),
            ("winver", "Windows 版本", "About Windows 关于系统 系统版本"),
            (
                "dxdiag",
                "DirectX 诊断工具",
                "DirectX Diagnostic Tool 显卡信息",
            ),
            ("displayswitch", "投影", "Project 切换显示器"),
        ] {
            let path = sys.join(format!("{id}.exe"));
            if path.is_file() {
                targets.push(Target::new(
                    id,
                    title,
                    G::Application,
                    D::Program(path),
                    keywords,
                ));
            }
        }
        if let Some(path) = known("ProgramFiles")
            .map(|p| p.join(r"Windows NT\Accessories\wordpad.exe"))
            .filter(|p| p.is_file())
        {
            targets.push(Target::new(
                "wordpad",
                "写字板",
                G::Pen,
                D::Program(path),
                "wordpad",
            ));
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
    let Some(win) = known("SystemRoot") else {
        return vec![];
    };
    let system = win.join("System32");
    [
        ("control.exe", "控制面板", "Control Panel"),
        ("taskmgr.exe", "任务管理器", "Task Manager"),
        ("msinfo32.exe", "系统信息", "System Information"),
        ("resmon.exe", "资源监视器", "Resource Monitor"),
        (
            "perfmon.exe",
            "性能监视器",
            "Performance Monitor perfmon.msc",
        ),
        ("eventvwr.exe", "事件查看器", "Event Viewer eventvwr.msc"),
        ("regedit.exe", "注册表编辑器", "Registry Editor 注册表"),
        ("cleanmgr.exe", "磁盘清理", "Disk Cleanup 清理磁盘"),
        (
            "dfrgui.exe",
            "碎片整理和优化驱动器",
            "Defragment and Optimize Drives 磁盘碎片整理 磁盘优化",
        ),
        ("msconfig.exe", "系统配置", "System Configuration"),
        (
            "mdsched.exe",
            "Windows 内存诊断",
            "Windows Memory Diagnostic 内存检测",
        ),
        ("recoverydrive.exe", "恢复驱动器", "Recovery Drive"),
        ("odbcad32.exe", "ODBC 数据源", "ODBC Data Sources"),
        ("iscsicpl.exe", "iSCSI 发起程序", "iSCSI Initiator"),
        (
            "systempropertiesadvanced.exe",
            "高级系统设置",
            "Advanced System Settings 系统属性 环境变量",
        ),
        (
            "optionalfeatures.exe",
            "Windows 功能",
            "Windows Features 启用或关闭 Windows 功能",
        ),
        ("compmgmt.msc", "计算机管理", "Computer Management 电脑管理"),
        ("devmgmt.msc", "设备管理器", "Device Manager 设备管理"),
        (
            "diskmgmt.msc",
            "磁盘管理",
            "Disk Management 硬盘管理 磁盘分区",
        ),
        ("services.msc", "服务", "Services 系统服务 服务管理"),
        (
            "taskschd.msc",
            "任务计划程序",
            "Task Scheduler 计划任务 定时任务",
        ),
        (
            "gpedit.msc",
            "本地组策略编辑器",
            "Local Group Policy Editor 组策略",
        ),
        ("secpol.msc", "本地安全策略", "Local Security Policy"),
        ("comexp.msc", "组件服务", "Component Services"),
        (
            "printmanagement.msc",
            "打印管理",
            "Print Management 打印机管理",
        ),
        (
            "wf.msc",
            "高级安全 Windows Defender 防火墙",
            "Windows Defender Firewall with Advanced Security 防火墙",
        ),
        (
            "lusrmgr.msc",
            "本地用户和组",
            "Local Users and Groups 用户管理",
        ),
        (
            "certmgr.msc",
            "用户证书管理",
            "Manage User Certificates 证书管理器",
        ),
        (
            "certlm.msc",
            "计算机证书管理",
            "Manage Computer Certificates",
        ),
        ("fsmgmt.msc", "共享文件夹", "Shared Folders 共享管理"),
    ]
    .into_iter()
    .filter_map(|(file, name, keywords)| {
        let (id, ext) = file.rsplit_once('.')?;
        let path = if file == "regedit.exe" {
            win.join(file)
        } else {
            system.join(file)
        };
        path.is_file().then(|| {
            Target::new(
                id,
                name,
                G::Settings,
                if ext == "msc" {
                    D::Document(path)
                } else {
                    D::Program(path)
                },
                format!("{id} {file} {keywords} 控制面板 管理工具"),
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
pub use discovery::{
    Batch, indexed_program, inspect_program, monitor, monitor_sources, monitor_sources_cached,
    verify,
};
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

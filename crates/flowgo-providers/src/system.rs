//! Built-in shell locations and manual actions share the System source switch.
use super::{D, G, Target};
use flowgo_platform::windows::{KnownFolder as K, fixed_path, known_folder};
use std::path::PathBuf;

pub fn is_system_builtin(t: &Target) -> bool {
    !matches!(t.destination, D::Settings) && t.id != "downloads"
}

pub(super) fn extend(targets: &mut Vec<Target>) {
    targets.extend([
        Target::new(
            "system:this-pc",
            "此电脑",
            G::Folder,
            D::ThisPc,
            "我的电脑 This PC My Computer 磁盘",
        ),
        Target::new(
            "system:recycle-bin",
            "回收站",
            G::Folder,
            D::RecycleBin,
            "Recycle Bin 垃圾桶",
        ),
    ]);
    for (folder, id, title, keywords) in [
        (K::Desktop, "system:desktop", "桌面", "Desktop 桌面目录"),
        (
            K::Documents,
            "system:documents",
            "文档",
            "Documents 我的文档",
        ),
        (K::Downloads, "downloads", "下载", "Downloads 下载目录"),
        (K::Pictures, "system:pictures", "图片", "Pictures 相册 照片"),
        (K::Videos, "system:videos", "视频", "Videos 影片"),
        (K::Music, "system:music", "音乐", "Music 歌曲"),
        (
            K::Profile,
            "system:profile",
            "用户目录",
            "User profile 用户文件夹 主目录 userprofile",
        ),
        (
            K::LocalAppData,
            "system:localappdata",
            "本地应用数据",
            "Local AppData localappdata",
        ),
        (
            K::RoamingAppData,
            "system:roamingappdata",
            "漫游应用数据",
            "Roaming AppData appdata roaming",
        ),
        (
            K::Startup,
            "system:startup",
            "启动目录",
            "Startup folder 开机启动目录 启动文件夹 自启动目录 shell:startup",
        ),
    ] {
        if let Some(path) = known_folder(folder)
            .map(PathBuf::from)
            .filter(|path| fixed_path(path) && path.is_dir())
        {
            targets.push(Target::new(
                id,
                title,
                if id == "downloads" {
                    G::Download
                } else {
                    G::Folder
                },
                D::Folder(path),
                keywords,
            ));
        }
    }
    let temp = std::env::temp_dir();
    if fixed_path(&temp) && temp.is_dir() {
        targets.push(Target::new(
            "system:temp",
            "临时目录",
            G::Folder,
            D::Folder(temp),
            "temp tmp 临时文件夹 temporary folder",
        ));
    }
    for (id, title, keywords) in [
        (
            "lock",
            "锁定电脑",
            "Lock computer 锁屏 锁定 锁电脑 锁定计算机 lockscreen",
        ),
        ("sleep", "睡眠", "Sleep 电脑睡眠 待机"),
        ("hibernate", "休眠", "Hibernate 电脑休眠"),
        ("shutdown", "关机", "Shut down 关闭电脑 关闭计算机 shutdown"),
        ("restart", "重启", "Restart 重启电脑 重新启动 reboot"),
        ("logoff", "注销", "Sign out 退出登录 注销用户 logoff logout"),
        (
            "monitor-off",
            "关闭屏幕",
            "Turn off display 息屏 熄屏 关闭显示器",
        ),
        ("mute", "静音", "Mute 关闭声音 关闭音量"),
        ("unmute", "取消静音", "Unmute 恢复声音 打开声音"),
        (
            "desktop",
            "显示桌面",
            "Show desktop 回到桌面 最小化所有窗口",
        ),
        ("empty-bin", "清空回收站", "Empty Recycle Bin 清理回收站"),
        (
            "restart-explorer",
            "重启资源管理器",
            "Restart Explorer 重启文件资源管理器 restart explorer",
        ),
        (
            "ip",
            "复制本机 IP",
            "Copy local IP ip 本机ip 本地ip ip地址 ipv4",
        ),
        (
            "hostname",
            "复制电脑名称",
            "Copy computer name 电脑名称 计算机名 主机名 设备名称 hostname",
        ),
    ] {
        targets.push(Target::new(
            format!("system:action:{id}"),
            title,
            G::Settings,
            D::SystemAction(id),
            keywords,
        ));
    }
}

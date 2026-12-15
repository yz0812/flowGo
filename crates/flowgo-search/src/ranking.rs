use flowgo_core::Preferences;
use std::collections::HashMap;

// Match whole titles or executable stems. An uninstaller should not inherit
// the shorthand for the application it removes.
pub(super) fn app_terms(name: &str) -> &'static str {
    match name {
        "微信" | "wechat" | "weixin" => " wx 微信 wechat weixin",
        "企业微信" | "wecom" | "wxwork" => " qywx 企业微信 wecom wxwork",
        "钉钉" | "dingtalk" => " dd 钉钉 dingtalk",
        "飞书" | "feishu" | "lark" => " fs 飞书 feishu lark",
        "腾讯会议" | "wemeet" | "腾讯会议 rooms" => " txhy 腾讯会议 wemeet",
        "网易云音乐" | "cloudmusic" => " wyyyy 网易云 网易云音乐 cloudmusic",
        "google chrome" | "chrome" | "谷歌浏览器" => " chrome 谷歌 谷歌浏览器 浏览器 google",
        "msedge" | "microsoft edge" => " edge 微软浏览器 浏览器",
        "mozilla firefox" | "firefox" => " firefox 火狐 火狐浏览器 浏览器",
        "visual studio code" | "code" => " vscode vs代码 代码编辑器",
        "visual studio" | "devenv" => " vs visualstudio",
        "intellij idea" | "idea64" => " idea intellij",
        "adobe photoshop" | "photoshop" => " ps photoshop 修图",
        "adobe illustrator" | "illustrator" => " ai illustrator",
        "winword" | "word" | "microsoft word" => " word 文字处理",
        "excel" | "microsoft excel" => " excel 表格",
        "powerpnt" | "powerpoint" | "microsoft powerpoint" => " ppt powerpoint 幻灯片 演示文稿",
        "mstsc" => " 连接远程桌面 远程连接",
        "explorer" => " 打开文件夹 文件管理",
        _ => "",
    }
}

// A single slipped key, including diagonals on a staggered QWERTY keyboard.
pub(super) fn adjacent_typo(query: &str, candidate: &str) -> bool {
    if query.len() != candidate.len() {
        return false;
    }
    let mut differences = query.bytes().zip(candidate.bytes()).filter(|(a, b)| a != b);
    let Some((left, right)) = differences.next() else {
        return false;
    };
    if differences.next().is_some() {
        return false;
    }
    fn position(key: u8) -> Option<(i32, i32)> {
        ["qwertyuiop", "asdfghjkl", "zxcvbnm"]
            .iter()
            .enumerate()
            .find_map(|(row, keys)| {
                Some((row as i32, 2 * keys.find(key as char)? as i32 + row as i32))
            })
    }
    matches!(
        (position(left), position(right)),
        (Some((r, x)), Some((s, y))) if (r - s).abs() <= 1 && (x - y).abs() <= 2
    )
}

// Cache the tie-breaker per hit. The recency factor halves after seven days.
// Logarithmic frequency keeps repeated launches from dominating.
pub(super) fn usage(p: &Preferences, now: u64) -> HashMap<&str, (u32, u64)> {
    if !p.search.smart_ranking || p.private || p.layout.no_history {
        return HashMap::new();
    }
    p.history
        .iter()
        .filter_map(|h| {
            let age = now.saturating_sub(h.last);
            if age >= 30 * 86400 || h.count == 0 {
                return None;
            }
            let frequency = 1 + h.count.ilog2().min(8);
            let score = frequency * 1024 * 168 / (168 + (age / 3600) as u32);
            Some((h.id.as_str(), (score, h.last)))
        })
        .collect()
}

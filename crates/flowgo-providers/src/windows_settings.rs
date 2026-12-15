//! Settings search and launch share the same allowlist for this machine.
mod pages;

use flowgo_platform::windows::SettingsSupport;

type Page = (&'static str, &'static str, &'static str);

// Keep the original target ID so aliases, favorites and history survive upgrades.
const NETWORK_ID: &str = "ms-settings:network";
const NETWORK_URI: &str = "ms-settings:network-status";

pub fn windows_settings_uri(id: &str) -> Option<&'static str> {
    resolve(entries(), id)
}

fn resolve(mut pages: impl Iterator<Item = &'static Page>, id: &str) -> Option<&'static str> {
    let key = pages.find(|p| p.0 == id)?.0;
    Some(if key == NETWORK_ID { NETWORK_URI } else { key })
}

// Refresh on catalog rebuild and recheck at launch. Typing only searches the catalog.
pub(super) fn entries() -> impl Iterator<Item = &'static Page> {
    pages_for(SettingsSupport::read())
}

fn pages_for(support: SettingsSupport) -> impl Iterator<Item = &'static Page> {
    [
        (true, pages::BASE),
        (support.build >= 17763, pages::WIN10_1809),
        (support.build >= 19041, pages::WIN10_2004),
        (support.build >= 22000, pages::WIN11),
        (support.ethernet, pages::ETHERNET),
        (support.wifi, pages::WIFI),
        (support.build >= 19041 && support.pinyin, pages::PINYIN),
        (support.build >= 19041 && support.wubi, pages::WUBI),
    ]
    .into_iter()
    .filter(|(available, _)| *available)
    .flat_map(|(_, group)| group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const ALL: SettingsSupport = SettingsSupport {
        build: 26100,
        wifi: true,
        ethernet: true,
        pinyin: true,
        wubi: true,
    };

    #[test]
    fn unique_fixed_destinations_include_the_original_network_id() {
        let mut titles = HashSet::new();
        let mut uris = HashSet::new();
        for &(id, title, keywords) in pages_for(ALL) {
            assert!(!title.is_empty() && titles.insert(title), "{title}");
            assert!(
                keywords.contains(' ') && keywords.starts_with(|c: char| c.is_ascii_alphabetic()),
                "{title}"
            );
            let uri = resolve(pages_for(ALL), id).unwrap();
            assert!(uris.insert(uri), "{uri}");
            assert!(
                uri.strip_prefix("ms-settings:")
                    .unwrap()
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch == b'-'),
                "{uri}"
            );
            if id != NETWORK_ID {
                assert_eq!(uri, id);
            }
        }
        assert!((80..=120).contains(&uris.len()));
        assert!(pages_for(SettingsSupport::default()).count() >= 80);
        assert_eq!(
            resolve(pages_for(ALL), "ms-settings:network"),
            Some("ms-settings:network-status")
        );
        assert!(!pages_for(ALL).any(|p| p.0 == NETWORK_URI));
        for unexpected in [
            "ms-settings:unknown",
            "ms-settings:appsfeatures?foo",
            "ms-settings:display#anchor",
            "ms-settings:display ",
            "ms-settings:network-status",
            "ms-settings:network-status?x",
            "ms-settings:windowsupdate-action",
            "ms-settings:signinoptions-launchpinenrollment",
            "shell:AppsFolder",
        ] {
            assert_eq!(resolve(pages_for(ALL), unexpected), None, "{unexpected}");
        }
    }

    #[test]
    fn catalog_and_open_use_the_same_settings_pages() {
        let settings: Vec<_> = crate::builtin()
            .into_iter()
            .filter(|t| matches!(t.destination, crate::D::WindowsSettings))
            .collect();
        assert!((80..=120).contains(&settings.len()));
        assert!(settings.iter().any(|t| t.id == "ms-settings:network"));
        for target in settings {
            let expected = if target.id == NETWORK_ID {
                NETWORK_URI
            } else {
                &target.id
            };
            assert_eq!(
                windows_settings_uri(&target.id),
                Some(expected),
                "{}",
                target.title
            );
        }
    }

    #[test]
    fn later_pages_are_unavailable_before_their_build() {
        for (build, page) in [
            (17763, "ms-settings:clipboard"),
            (19041, "ms-settings:easeofaccess-cursor"),
            (19041, "ms-settings:regionlanguage-chsime-pinyin"),
            (22000, "ms-settings:camera"),
            (22000, "ms-settings:network-advancedsettings"),
        ] {
            let at = |build| resolve(pages_for(SettingsSupport { build, ..ALL }), page);
            assert_eq!(at(build - 1), None, "{page}");
            assert_eq!(at(build), Some(page), "{page}");
        }
    }

    #[test]
    fn network_and_input_methods_are_independent_and_keep_parent_keywords() {
        for flags in 0..16 {
            let support = SettingsSupport {
                wifi: flags & 1 != 0,
                ethernet: flags & 2 != 0,
                pinyin: flags & 4 != 0,
                wubi: flags & 8 != 0,
                ..ALL
            };
            for (page, enabled) in [
                ("network-wifi", support.wifi),
                ("network-wifisettings", support.wifi),
                ("network-mobilehotspot", support.wifi),
                ("network-ethernet", support.ethernet),
                ("regionlanguage-chsime-pinyin", support.pinyin),
                ("regionlanguage-chsime-pinyin-keyconfig", support.pinyin),
                ("regionlanguage-chsime-wubi", support.wubi),
            ] {
                let id = format!("ms-settings:{page}");
                assert_eq!(
                    resolve(pages_for(support), &id).is_some(),
                    enabled,
                    "{page}"
                );
            }
        }
        for (id, words) in [
            (
                "ms-settings:regionlanguage",
                &["微软拼音", "五笔", "候选词"][..],
            ),
            (NETWORK_ID, &["无线网络", "wifi", "热点", "以太网"][..]),
            ("ms-settings:display", &["显卡设置", "HDR"][..]),
            ("ms-settings:powersleep", &["电池", "节电模式"][..]),
            ("ms-settings:mousetouchpad", &["触摸板", "触控板"][..]),
        ] {
            let keywords = pages_for(SettingsSupport::default())
                .find(|p| p.0 == id)
                .unwrap()
                .2;
            for &word in words {
                assert!(keywords.contains(word), "{word} -> {id}");
            }
        }
    }

    #[test]
    fn spoken_queries_are_searchable_as_whole_keywords() {
        for (query, page) in [
            ("输入法切换", "keyboard-advanced"),
            ("中英文切换", "keyboard-advanced"),
            ("调时间", "dateandtime"),
            ("改壁纸", "personalization-background"),
            ("连蓝牙", "bluetooth"),
            ("调亮度", "display"),
            ("调色温", "nightlight"),
            ("麦克风", "sound"),
            ("麦克风权限", "privacy-microphone"),
            ("卸载软件", "appsfeatures"),
            ("开机自启", "startupapps"),
            ("电脑配置", "about"),
            ("网速", "network"),
            ("改刷新率", "display-advanced"),
            ("默认浏览器", "defaultapps"),
            ("关闭粘滞键", "easeofaccess-keyboard"),
            ("麦克风没声音", "sound"),
            ("忘记wifi", "network-wifisettings"),
            ("候选词", "regionlanguage-chsime-pinyin"),
            ("深色模式", "personalization-colors"),
            ("改密码", "signinoptions"),
        ] {
            let id = format!("ms-settings:{page}");
            let keywords = pages_for(ALL).find(|p| p.0 == id).unwrap().2;
            assert!(
                keywords.split_whitespace().any(|k| k == query),
                "{query} -> {page}"
            );
        }
    }
}

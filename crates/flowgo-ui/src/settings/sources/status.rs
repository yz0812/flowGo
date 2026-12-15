use super::{
    FolderRule, Preferences, SettingEvent, Settings, SourceKind as K, SourceReport, Status, Ui,
    age, divider, notice, section,
};
use crate::language::{self, tr};

fn busy(r: &SourceReport, s: &Status<'_>) -> bool {
    match r.kind {
        K::Indexed => s.indexed_busy,
        _ => {
            s.scanning
                && s.rescanning
                    .is_none_or(|key| key.0 == r.kind && key.1 == r.root)
        }
    }
}

fn problem(r: &SourceReport) -> bool {
    r.limited || r.errors > 0
}

fn state(r: &SourceReport, scanning: bool, rule: Option<&FolderRule>) -> &'static str {
    if scanning {
        "正在刷新"
    } else if r.limited {
        "达到扫描上限"
    } else if r.errors > 0 && r.entries == 0 {
        "不可访问"
    } else if r.errors > 0 {
        "部分受限"
    } else if rule.is_some_and(|r| !r.track) {
        "已关闭跟踪"
    } else if !r.supports_rescan() {
        "跟随刷新"
    } else {
        "正常"
    }
}

fn note(r: &SourceReport, rule: Option<&FolderRule>) -> String {
    if r.limited {
        return match r.kind {
            K::Indexed => tr("只核验每个已授权根的前 4096 个程序候选。").into(),
            K::Registered => tr("已达到安装记录枚举上限，部分条目未检查。").into(),
            _ => tr("单个来源最多检查 30000 个目录项，可缩小范围或降低递归深度。").into(),
        };
    }
    if r.errors > 0 {
        use std::io::ErrorKind;
        return tr(match (r.kind, r.first_error) {
            (K::Registered, _) => "部分安装记录无法读取或指向无效程序，已跳过。",
            (K::Path, Some(ErrorKind::PermissionDenied)) => {
                "此 PATH 目录权限不足或包含目录联接，已跳过。"
            }
            (_, Some(ErrorKind::PermissionDenied)) => {
                "部分目录或文件无权访问或不符合本机路径规则，已跳过。"
            }
            (_, Some(ErrorKind::NotFound)) => "扫描时找不到目录或文件，请检查路径后刷新。",
            _ => "部分入口缺失或当前权限无法读取，已跳过。可检查路径与访问权限。",
        })
        .into();
    }
    match r.kind {
        K::Folder => {
            let Some(rule) = rule else {
                return tr("按本机自定义目录规则发现应用。").into();
            };
            let types = match (rule.exe, rule.lnk) {
                (true, true) => tr(".exe 和 .lnk"),
                (true, false) => ".exe",
                _ => ".lnk",
            };
            let tracking = if rule.track {
                tr("已启用变化跟踪")
            } else {
                tr("未跟踪变化，需手动刷新")
            };
            language::source_folder(rule.depth, types, tracking)
        }
        K::Shortcuts => tr("解析快捷方式与程序的本机目标，不触发启动。").into(),
        K::ProgramFiles | K::UserPrograms => tr("仅读取可访问的安装目录和本机版本信息。").into(),
        K::Path => tr("仅查看本机 PATH 目录的顶层可执行文件。").into(),
        K::Registered => tr("读取本机 App Paths 注册的程序路径。").into(),
        K::Running => tr("只在本次会话中保留可见窗口对应的应用。").into(),
        K::Packaged => tr("按 Windows 系统应用标识识别打包应用。").into(),
        K::Manual => tr("只核对手动指定的程序文件。").into(),
        K::Indexed => tr("随已授权的文件索引刷新，不额外遍历磁盘。").into(),
        K::Pinned => tr("只读取已固定的快捷方式。").into(),
        _ => tr("随应用列表更新，无需单独扫描。").into(),
    }
}

fn source_row(
    ui: &mut Ui<'_>,
    p: &Preferences,
    s: &Status<'_>,
    r: &SourceReport,
) -> Option<SettingEvent> {
    let t = ui.theme();
    let rule = (r.kind == K::Folder).then(|| p.folder_rule(&r.root));
    let default_name = if r.kind == K::Shortcuts && r.root.ends_with("Desktop") {
        tr("桌面快捷方式")
    } else if r.kind == K::Shortcuts {
        tr("开始菜单")
    } else {
        tr(r.kind.label())
    };
    let name = rule
        .as_ref()
        .map(|rule| rule.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(default_name);
    let scanning = busy(r, s);
    let state = state(r, scanning, rule.as_ref());
    let color = if scanning {
        crate::accent_text(t)
    } else if problem(r) {
        t.danger
    } else if state == "正常" {
        crate::accent_text(t)
    } else {
        t.muted_foreground
    };
    let mut event = None;
    ui.row()
        .min_h(74)
        .w_fill()
        .gap(12)
        .px(14)
        .py(8)
        .items_center()
        .when(scanning, |c| c.bg(t.muted))
        .children(|ui| {
            ui.column().w_fill().gap(2).children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.column().w(145).children(|ui| {
                        ui.text(name)
                            .font_semibold()
                            .text_size(13)
                            .w_fill()
                            .truncate()
                            .tooltip(name);
                    });
                    ui.column()
                        .px(5)
                        .py(2)
                        .rounded(5)
                        .bg(if state == "正常" {
                            t.secondary
                        } else {
                            t.muted
                        })
                        .children(|ui| {
                            ui.text(tr(state)).text_size(11).text_color(color);
                        });
                    let root = r.root.to_string_lossy();
                    if root != name && root != r.kind.label() {
                        ui.text(&*root)
                            .mono()
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(&*root);
                    }
                });
                let info = language::source_stats(&age(r.refreshed), r.entries, r.errors);
                ui.text(&info)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&info);
                let note = if scanning {
                    tr("正在核对当前来源，其他来源会保留上次扫描结果。").to_string()
                } else {
                    note(r, rule.as_ref())
                };
                ui.text(&note)
                    .text_size(12)
                    .w_fill()
                    .truncate()
                    .tooltip(&note)
                    .text_color(if problem(r) && !scanning {
                        t.danger
                    } else {
                        t.muted_foreground
                    });
            });
            if r.supports_rescan() {
                if ui
                    .button(if scanning {
                        tr("刷新中…")
                    } else {
                        tr("重新扫描")
                    })
                    .outline()
                    .disabled(s.scanning)
                    .clicked()
                {
                    event = Some(SettingEvent::RescanSource((r.kind, r.root.clone())));
                }
            } else {
                ui.text(if r.kind == K::Indexed {
                    tr("随索引刷新")
                } else {
                    tr("随列表刷新")
                })
                .text_size(12)
                .muted();
            }
        });
    event
}

impl Settings {
    pub fn open_source_status(&mut self) {
        self.page = 3;
        self.sources.edit = None;
        self.sources.single = None;
        self.sources.tab = 3;
    }

    pub(super) fn source_status(&self, ui: &mut Ui<'_>, s: &Status<'_>) -> Option<SettingEvent> {
        notice(
            ui,
            tr("单独重扫只检查所选来源根，不扩大文件索引范围，不运行程序，也不会删除本机文件。"),
        );
        let mut event = None;
        let mut counts = [0usize; 4];
        for r in s.reports {
            let index = if busy(r, s) {
                1
            } else if problem(r) {
                2
            } else if !r.supports_rescan() {
                3
            } else {
                0
            };
            counts[index] += 1;
        }
        let [normal, scanning, errors, linked] = counts;
        let hint = language::source_summary(normal, scanning, errors, linked);
        section(ui, tr("已启用来源的扫描状态"), &hint, |ui| {
            if s.reports.is_empty() {
                ui.row().w_fill().h(72).center().children(|ui| {
                    ui.text(if s.scanning {
                        tr("正在检查应用来源…")
                    } else {
                        tr("暂无来源记录，请启用来源或刷新。")
                    })
                    .muted()
                    .text_size(13);
                });
            }
            for (i, r) in s.reports.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                ui.key((r.kind.label(), &r.root), |ui| {
                    if let Some(action) = source_row(ui, &self.draft, s, r) {
                        event = Some(action);
                    }
                });
            }
        });
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_enumerated_sources_allow_independent_refresh() {
        let mut r = SourceReport {
            kind: K::Folder,
            root: r"D:\Tools".into(),
            ..Default::default()
        };
        assert!(r.supports_rescan());
        let rule = FolderRule {
            track: false,
            ..Default::default()
        };
        assert_eq!(state(&r, false, Some(&rule)), "已关闭跟踪");
        r.errors = 1;
        assert_eq!(state(&r, false, Some(&rule)), "不可访问");
        r.entries = 3;
        assert_eq!(state(&r, false, None), "部分受限");
        r.limited = true;
        assert_eq!(state(&r, false, None), "达到扫描上限");
        assert_eq!(state(&r, true, None), "正在刷新");
        for kind in [K::System, K::ControlPanel, K::Indexed, K::Legacy] {
            r.kind = kind;
            assert!(!r.supports_rescan());
        }
    }
}

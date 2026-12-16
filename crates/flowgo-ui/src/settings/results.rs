//! Main-search preferences. File grants and window-title access are independent.
use super::{Preferences, Ui, divider, group, row, toggle};
use crate::language::tr;
use flowgo_core::search::{MatchMode, WindowScope};

fn choice<T: Copy + Eq>(ui: &mut Ui<'_>, selected: &mut T, items: [(T, &str); 2], disabled: bool) {
    ui.row().items_center().gap(4).children(|ui| {
        for (value, label) in items {
            let on = *selected == value;
            if ui
                .button(label)
                .small()
                .disabled(disabled)
                .when(on, |b| b.primary())
                .when(!on, |b| b.outline())
                .clicked()
            {
                *selected = value;
            }
        }
    });
}

pub(super) fn show(ui: &mut Ui<'_>, draft: &mut Preferences) {
    let p = &mut draft.search;
    group(ui, tr("普通搜索"), |ui| {
        row(
            ui,
            tr("匹配模式"),
            match p.match_mode {
                MatchMode::Strict => tr("输入满 4 个字母且没有直接匹配时，最多可跳过 2 个字符。"),
                MatchMode::Relaxed => tr("输入满 3 个字母即可按顺序匹配，字母间隔不限。"),
            },
            |ui| {
                choice(
                    ui,
                    &mut p.match_mode,
                    [
                        (MatchMode::Strict, tr("严格")),
                        (MatchMode::Relaxed, tr("宽松")),
                    ],
                    false,
                );
            },
        );
        divider(ui);
        toggle(
            ui,
            tr("显示匹配的文件和文件夹"),
            tr("仅检索文件索引已授权目录。关闭后仍可使用 f、d、es 和专业文件窗口。"),
            &mut p.files,
        );
        divider(ui);
        toggle(
            ui,
            tr("智能排序"),
            if draft.private || draft.layout.no_history {
                tr("当前不使用本机启动历史。")
            } else {
                tr("匹配程度相同时，优先显示近期常用的应用、目录和设置。")
            },
            &mut p.smart_ranking,
        );
        divider(ui);
        row(
            ui,
            tr("结果排列"),
            tr("分组时先显示最多 3 项最佳匹配，其余结果按来源列出。"),
            |ui| {
                choice(
                    ui,
                    &mut p.grouped,
                    [(true, tr("分组")), (false, tr("混排"))],
                    false,
                );
            },
        );
    });
    group(ui, tr("窗口检索"), |ui| {
        toggle(
            ui,
            tr("按标题和程序查找窗口"),
            if draft.private {
                tr("当前处于隐私模式，窗口检索已暂停。")
            } else {
                tr("默认关闭。只在搜索时读取窗口标题，不写入使用历史。")
            },
            &mut p.windows,
        );
        divider(ui);
        row(
            ui,
            tr("检索范围"),
            tr("仅当前桌面可核验的普通权限程序。隐私模式下暂停。"),
            |ui| {
                choice(
                    ui,
                    &mut p.window_scope,
                    [
                        (WindowScope::Included, tr("已收录应用")),
                        (WindowScope::CurrentUser, tr("当前用户")),
                    ],
                    !p.windows,
                );
            },
        );
    });
    group(ui, tr("快捷筛选示例"), |ui| {
        let t = ui.theme();
        row(
            ui,
            tr("w 设计评审"),
            tr("输入 w 和空格，只查找已打开的窗口。"),
            |ui| {
                ui.text(tr("Enter  切换窗口"))
                    .text_color(crate::accent_text(t))
                    .font_semibold()
                    .text_size(13);
            },
        );
    });
}

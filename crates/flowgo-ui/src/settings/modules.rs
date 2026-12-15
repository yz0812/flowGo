use super::{Preferences, Ui, divider, group, row, toggle};
use crate::language::tr;

pub(super) fn show(ui: &mut Ui<'_>, draft: &mut Preferences) {
    group(ui, tr("本地识别与效率工具"), |ui| {
        toggle(
            ui,
            tr("本地工具"),
            tr("使用时间与日期、单位、JSON、URL、Base64、颜色、文本和二维码工具。"),
            &mut draft.modules.tools,
        );
        divider(ui);
        row(
            ui,
            tr("智能建议"),
            if draft.modules.tools {
                tr("仅在主搜索中识别当前输入，不读取剪贴板。")
            } else {
                tr("启用本地工具后可使用输入建议。")
            },
            |ui| {
                let mut enabled = draft.modules.tools && draft.modules.suggestions;
                if ui
                    .switch(&mut enabled, "")
                    .aria_label(tr("智能建议"))
                    .disabled(!draft.modules.tools)
                    .changed()
                {
                    draft.modules.suggestions = enabled;
                }
            },
        );
    });
    group(ui, tr("使用本地工具"), |ui| {
        row(
            ui,
            tr("输入 :tools 打开工具列表"),
            tr("也可以输入 :json、:time、:unit、:url、:base64、:color、:text 或 :qr。"),
            |ui| {
                let t = ui.theme();
                ui.text(tr("离线处理"))
                    .text_color(crate::accent_text(t))
                    .text_size(12);
            },
        );
    });
}

pub(super) enum Page {
    Bookmarks,
    Clipboard,
}

pub(super) fn sources(
    ui: &mut Ui<'_>,
    draft: &Preferences,
    status: &super::Status<'_>,
) -> Option<Page> {
    let mut open = None;
    group(ui, tr("可选数据来源"), |ui| {
        row(
            ui,
            tr("剪贴板"),
            tr("当前建议和历史独立授权。隐私模式下暂停读取。"),
            |ui| {
                let state = if draft.private || status.read_only {
                    tr("已暂停")
                } else if status.clipboard.listening {
                    tr("正在监听")
                } else if draft.clipboard.suggestions {
                    tr("按需读取")
                } else if draft.clipboard.history {
                    tr("已暂停")
                } else {
                    tr("默认关闭")
                };
                ui.text(state).muted().text_size(12);
                if ui.button(tr("管理剪贴板")).outline().clicked() {
                    open = Some(Page::Clipboard);
                }
            },
        );
        divider(ui);
        row(
            ui,
            tr("浏览器书签"),
            tr("单独授权 Edge 或 Chrome 配置，输入 bm 加空格搜索。"),
            |ui| {
                let state = if !draft.bookmarks.enabled {
                    tr("默认关闭")
                } else if draft.private || status.read_only {
                    tr("已暂停")
                } else if draft.bookmarks.sources.is_empty() {
                    tr("未授权")
                } else {
                    tr("已启用")
                };
                ui.text(state).muted().text_size(12);
                if ui.button(tr("管理书签")).outline().clicked() {
                    open = Some(Page::Bookmarks);
                }
            },
        );
    });
    open
}

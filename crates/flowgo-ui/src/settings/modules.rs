use super::{Preferences, Ui, divider, group, row, toggle};

pub(super) fn show(ui: &mut Ui<'_>, draft: &mut Preferences) {
    group(ui, "本地识别与效率工具", |ui| {
        toggle(
            ui,
            "本地工具",
            "使用时间与日期、单位、JSON、URL、Base64、颜色、文本和二维码工具。",
            &mut draft.modules.tools,
        );
        divider(ui);
        row(
            ui,
            "智能建议",
            if draft.modules.tools {
                "仅在主搜索中识别当前输入，不读取剪贴板。"
            } else {
                "启用本地工具后可使用输入建议。"
            },
            |ui| {
                let mut enabled = draft.modules.tools && draft.modules.suggestions;
                if ui
                    .switch(&mut enabled, "")
                    .aria_label("智能建议")
                    .disabled(!draft.modules.tools)
                    .changed()
                {
                    draft.modules.suggestions = enabled;
                }
            },
        );
    });
    group(ui, "使用本地工具", |ui| {
        row(
            ui,
            "输入 :tools 打开工具列表",
            "也可以输入 :json、:time、:unit、:url、:base64、:color、:text 或 :qr。",
            |ui| {
                let t = ui.theme();
                ui.text("离线处理").text_color(t.accent).text_size(12);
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
    group(ui, "可选数据来源", |ui| {
        row(
            ui,
            "剪贴板",
            "当前建议和历史独立授权。隐私模式下暂停读取。",
            |ui| {
                let state = if draft.private || status.read_only {
                    "已暂停"
                } else if status.clipboard.listening {
                    "正在监听"
                } else if draft.clipboard.suggestions {
                    "按需读取"
                } else if draft.clipboard.history {
                    "已暂停"
                } else {
                    "默认关闭"
                };
                ui.text(state).muted().text_size(12);
                if ui.button("管理剪贴板").outline().clicked() {
                    open = Some(Page::Clipboard);
                }
            },
        );
        divider(ui);
        row(
            ui,
            "浏览器书签",
            "单独授权 Edge 或 Chrome 配置，输入 bm 加空格搜索。",
            |ui| {
                let state = if !draft.bookmarks.enabled {
                    "默认关闭"
                } else if draft.private || status.read_only {
                    "已暂停"
                } else if draft.bookmarks.sources.is_empty() {
                    "未授权"
                } else {
                    "已启用"
                };
                ui.text(state).muted().text_size(12);
                if ui.button("管理书签").outline().clicked() {
                    open = Some(Page::Bookmarks);
                }
            },
        );
    });
    open
}

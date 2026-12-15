use super::*;
use crate::language::tr;
use crate::preview::Pane;

pub(super) fn panel(
    ui: &mut Ui<'_>,
    pane: &mut Pane,
    selection: Option<(usize, &Hit)>,
    p: &Preferences,
    inline: bool,
    width: f32,
) -> Option<Intent> {
    let t = ui.theme();
    let mut event = None;
    if !inline {
        ui.row()
            .w_fill()
            .h(38)
            .px(14)
            .items_center()
            .bg(t.muted)
            .children(|ui| {
                ui.text(tr("只读预览")).font_semibold().text_size(13);
                ui.spacer();
                ui.text(crate::preview::hotkey(p))
                    .mono()
                    .text_size(12)
                    .muted();
            });
    }
    if let Some((i, hit)) = selection {
        let mut details = |ui: &mut Ui<'_>| {
            ui.text(hit.name())
                .w_fill()
                .line_clamp(2)
                .font_semibold()
                .text_size(14);
            ui.text(hit.path.display())
                .mono()
                .w_fill()
                .line_clamp(if inline { 1 } else { 3 })
                .tooltip(hit.path.display())
                .text_size(12)
                .muted();
            if inline {
                Pane::metadata(ui, hit);
            }
            ui.row().w_fill().gap(5).children(|ui| {
                if ui.button(tr("打开")).small().primary().clicked() {
                    event = Some(Intent::Open(i));
                }
                if ui.button(tr("定位")).small().outline().clicked() {
                    event = Some(Intent::Locate(i));
                }
                if ui.button(tr("复制路径")).small().outline().clicked() {
                    event = Some(Intent::Copy(i));
                }
            });
        };
        if inline {
            ui.row().fill().children(|ui| {
                ui.scroll().w(width * 0.49).h_fill().children(|ui| {
                    ui.column().w_fill().p(12).gap(6).children(&mut details);
                });
                split(ui);
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().p(12).gap(6).children(|ui| {
                        pane.content(ui, &hit.path, width * 0.49 - 28., true);
                    });
                });
            });
        } else {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().p(14).gap(10).children(|ui| {
                    details(ui);
                    pane.content(ui, &hit.path, width - 30., false);
                    Pane::metadata(ui, hit);
                });
            });
        }
    } else {
        ui.column().fill().center().children(|ui| {
            ui.text(tr("暂无选中文件")).muted().text_size(12);
        });
    }
    if !inline {
        ui.row().w_fill().h(34).bg(t.muted).center().children(|ui| {
            ui.text(tr("仅在本机读取 · 不载入外部资源"))
                .text_color(crate::accent_text(t))
                .text_size(12);
        });
    }
    event
}

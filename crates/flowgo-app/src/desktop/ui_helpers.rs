//! Small shared helpers for desktop-owned panels (browser tab pairing).
use cpui::Ui;
use flowgo_ui::language::english;

pub(super) fn l(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

pub(super) fn button(ui: &mut Ui<'_>, zh: &'static str, en: &'static str) -> bool {
    ui.button(l(zh, en)).outline().clicked()
}
pub(super) fn field(ui: &mut Ui<'_>, label: &str, s: &mut String) -> bool {
    let mut changed = false;
    ui.row().w_fill().gap(12).items_center().children(|ui| {
        ui.text(label).w(152).text_size(13);
        changed = ui
            .text_input(s)
            .w_fill()
            .max_length(4096)
            .aria_label(label)
            .changed();
    });
    changed
}
pub(super) fn hint(ui: &mut Ui<'_>, label: &str) {
    ui.text(label).text_size(12).muted().w_fill();
}

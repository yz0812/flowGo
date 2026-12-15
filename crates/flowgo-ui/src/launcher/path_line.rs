use super::Ui;
use cpui::FontKind;
use std::{borrow::Cow, path::Path};

pub(super) fn path_line(ui: &mut Ui<'_>, path: &Path, font: FontKind) {
    // Measure the space left after the title, badges and actions have been laid out.
    ui.row().w_fill().children(|ui| {
        let original = path.to_string_lossy();
        let label = compact(&original, ui.available_width());
        ui.text(label.as_ref())
            .font(font)
            .text_size(12)
            .muted()
            .w_fill()
            .truncate()
            .tooltip(original.as_ref());
    });
}

// Budget a 12 px line conservatively for both UI and fixed-width fonts. Prefer
// whole trailing components. An oversized filename keeps its extension.
fn compact(path: &str, width: f32) -> Cow<'_, str> {
    let advance = |c: char| match c {
        'W' | 'M' | '@' | '%' => 12.,
        c if c.is_ascii() => 8.,
        c if c.len_utf16() == 2 => 24.,
        _ => 12.,
    };
    let prefix = if path.as_bytes().get(1) == Some(&b':') && path.is_char_boundary(1) {
        &path[..2]
    } else {
        ""
    };
    let remaining = width - 12. - prefix.chars().map(advance).sum::<f32>();
    let mut cut = path.len();
    let mut separator = None;
    let mut total = 0.;
    for (index, c) in path.char_indices().rev() {
        total += advance(c);
        if total > width {
            let tail = &path[separator.unwrap_or(cut)..];
            return Cow::Owned(format!("{prefix}…{tail}"));
        }
        if total <= remaining {
            cut = index;
            if matches!(c, '/' | '\\') && index + 1 < path.len() {
                separator = Some(index);
            }
        }
    }
    Cow::Borrowed(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_the_leaf_and_do_not_change_short_labels() {
        assert!(matches!(compact(r"D:\工作", 100.), Cow::Borrowed(_)));
        assert_eq!(
            compact(r"D:\2026\项目文档\合同\终稿.pdf", 124.),
            r"D:…\合同\终稿.pdf"
        );
        assert_eq!(
            compact(r"D:\2026\项目文档\合同\终稿.pdf", 120.),
            r"D:…\终稿.pdf"
        );
        assert_eq!(compact(r"\\server\shared\folder\索引", 52.), r"…\索引");
        assert_eq!(compact("folder/📝很长很长的项目名称.txt", 70.), "…名称.txt");
    }
}

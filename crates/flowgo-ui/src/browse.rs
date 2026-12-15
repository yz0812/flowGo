//! Folder navigation is a view of an authorized index, never a filesystem walk.
use crate::language::{self, tr};
use cpui::{Key, Shortcut, Ui};
use flowgo_core::index::{Category, DirectoryQuery, Folder, IndexSettings, Request, Root};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Enter(usize),
    Up,
    Exit,
    Page(usize),
}

pub struct Location {
    pub root: Root,
    pub parents: Vec<Request>,
    pub folder: Folder,
    pub offset: usize,
    pub total: usize,
}
const PAGE: usize = 8;
impl Location {
    pub fn request(&self, input: &str) -> Request {
        Request {
            input: input.into(),
            root: Some(self.root.identity.clone()),
            folder: Some(self.folder.clone()),
            limit: PAGE,
            offset: self.offset,
            ..Default::default()
        }
    }
    pub(crate) fn chip(&self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let mut title = format!("@{}", self.root.alias);
        if let Some(name) = self.folder.relative.file_name() {
            title.push_str(&format!(" / {}", name.to_string_lossy()));
        }
        ui.row()
            .rounded(7)
            .h(30)
            .px(8)
            .items_center()
            .bg(t.secondary)
            .children(|ui| {
                ui.text(abbreviate(&title, 18))
                    .text_color(crate::accent_text(t))
                    .font_semibold()
                    .text_size(13)
                    .tooltip(&title);
            });
    }
}
fn abbreviate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s.to_owned()
    }
}

pub(crate) fn enter_key(ui: &mut Ui<'_>) -> bool {
    // The search field normally owns arrows. Consume only the exact navigation chord.
    if ui
        .input()
        .shortcuts
        .contains(&Shortcut::new(Key::Right).alt())
    {
        ui.take_key(Key::Right);
        return true;
    }
    false
}

pub(crate) fn enter_button(ui: &mut Ui<'_>, name: &str, active: bool) -> bool {
    let button = ui
        .button(tr("进入"))
        .small()
        .aria_label(language::enter_folder(name))
        .tooltip(tr("进入文件夹 · Alt+→"));
    if active {
        button.primary().clicked()
    } else {
        button.outline().clicked()
    }
}
pub(crate) fn path(
    ui: &mut Ui<'_>,
    root: Option<&Root>,
    folder: &Folder,
    page: Option<(usize, usize)>,
) -> Option<Navigation> {
    let t = ui.theme();
    let mut nav = None;
    let mut parts =
        vec![root.map_or_else(|| tr("授权范围已失效").into(), |r| format!("@{}", r.alias))];
    for part in folder.relative.components() {
        parts.push(part.as_os_str().to_string_lossy().into_owned());
    }
    let label = parts.join("   ›   ");
    ui.row()
        .w_fill()
        .h(38)
        .px(14)
        .gap(9)
        .bg(t.muted)
        .items_center()
        .children(|ui| {
            if ui
                .button(tr("上一级"))
                .small()
                .outline()
                .tooltip(tr("返回上一级 · Esc"))
                .clicked()
            {
                nav = Some(Navigation::Up);
            }
            ui.text(&label)
                .font_semibold()
                .text_size(13)
                .text_color(crate::accent_text(t))
                .w_fill()
                .truncate()
                .tooltip(&label);
            if let Some((offset, total)) = page {
                if offset != 0 || total > PAGE {
                    if ui
                        .button(tr("上一页"))
                        .outline()
                        .small()
                        .disabled(offset == 0)
                        .clicked()
                    {
                        nav = Some(Navigation::Page(offset.saturating_sub(PAGE)));
                    }
                    ui.text(format!(
                        "{} / {}",
                        offset / PAGE + 1,
                        total.div_ceil(PAGE).max(1)
                    ))
                    .text_size(12);
                    if ui
                        .button(tr("下一页"))
                        .outline()
                        .small()
                        .disabled(offset + PAGE >= total)
                        .clicked()
                    {
                        nav = Some(Navigation::Page(offset + PAGE));
                    }
                } else {
                    ui.text(language::children(total)).muted().text_size(12);
                }
            } else {
                ui.text(tr("仅当前层"))
                    .text_size(12)
                    .text_color(crate::accent_text(t));
            }
            if ui.button(tr("返回搜索")).small().outline().clicked() {
                nav = Some(Navigation::Exit);
            }
        });
    nav
}
pub fn bookmark(request: &Request, settings: &IndexSettings) -> Request {
    let mut saved = request.bookmark();
    if saved.root.is_none()
        && let Some(DirectoryQuery::Open(root) | DirectoryQuery::Search(root)) =
            settings.directory_query(&saved.input)
    {
        saved.root = Some(root.identity.clone());
    }
    saved
}
/// Old alias bookmarks have no root ID. Remove the original entry instead
/// of adding a duplicate, but always bind newly created entries to a root.
pub(crate) fn toggle_key(
    request: &Request,
    settings: &IndexSettings,
    entries: &[Request],
) -> Request {
    let saved = bookmark(request, settings);
    if saved.root.is_some() && saved.folder.is_none() && !entries.contains(&saved) {
        let mut legacy = saved.clone();
        legacy.root = None;
        if entries.contains(&legacy) && bookmark(&legacy, settings) == saved {
            return legacy;
        }
    }
    saved
}

pub(crate) fn label(saved: &Request, settings: &IndexSettings) -> String {
    let mut parts = vec![];
    if let Some(id) = &saved.root {
        parts.push(
            settings
                .roots
                .iter()
                .find(|r| &r.identity == id)
                .map_or_else(|| tr("范围已失效").into(), |r| format!("@{}", r.alias)),
        );
    }
    if let Some(folder) = &saved.folder {
        parts.push(if folder.relative.as_os_str().is_empty() {
            tr("根目录一级").into()
        } else {
            folder.relative.display().to_string()
        });
    }
    if saved.category != Category::All {
        parts.push(
            match saved.category {
                Category::Files => tr("文件"),
                Category::Folders => tr("文件夹"),
                Category::Code => tr("源码"),
                Category::Document => tr("文档"),
                Category::Archive => tr("压缩包"),
                Category::Program => tr("程序"),
                Category::Image => tr("图片"),
                Category::Video => tr("视频"),
                Category::Audio => tr("音频"),
                Category::All => tr("全部"),
            }
            .into(),
        );
    }
    if !saved.input.trim().is_empty() {
        let input = saved.input.trim();
        if let Some(prefix) = parts.first()
            && input.starts_with(prefix)
        {
            parts.remove(0);
        }
        parts.push(input.into());
    }
    if saved.min_bytes > 0 {
        parts.push(format!("≥ {}", crate::files::bytes(saved.min_bytes)));
    }
    if saved.modified_days > 0 {
        parts.push(language::recent_days(saved.modified_days));
    }
    if parts.is_empty() {
        return tr("全部文件").into();
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_alias_bookmarks_can_be_removed_without_matching_another_root() {
        let settings = IndexSettings {
            enabled: true,
            roots: vec![Root {
                path: r"C:\sample".into(),
                identity: "dir:a".into(),
                alias: "demo".into(),
            }],
            ..Default::default()
        };
        let old = Request {
            input: "@demo".into(),
            ..Default::default()
        };
        let bound = bookmark(&old, &settings);
        assert_eq!(bound.root.as_deref(), Some("dir:a"));
        let page = Request {
            offset: 250,
            ..bound.clone()
        };
        assert_eq!(
            toggle_key(&page, &settings, std::slice::from_ref(&old)),
            old
        );
        let other = Request {
            root: Some("dir:b".into()),
            ..bound.clone()
        };
        assert_eq!(toggle_key(&other, &settings, &[old]), other);
        assert_eq!(toggle_key(&page, &settings, &[]), bound);
    }
}

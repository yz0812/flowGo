use super::*;
use flowgo_files::{Document, PdfInfo, PdfSource, Thumbnail};

fn source_label(source: PdfSource) -> &'static str {
    match source {
        PdfSource::Text => l("文本层", "Text"),
        PdfSource::Ocr => "OCR",
        PdfSource::NoText => l("OCR 未检出文字", "No text detected by OCR"),
        PdfSource::Failed => l("OCR 失败或不可用", "OCR failed or unavailable"),
        PdfSource::Skipped => l("超出提取限额", "Extraction limit reached"),
    }
}

pub(super) fn coverage(info: &PdfInfo) -> String {
    let count = |kind| info.pages.iter().filter(|p| p.source == kind).count();
    let text = count(PdfSource::Text);
    let ocr = count(PdfSource::Ocr);
    let empty = count(PdfSource::NoText);
    let failed = count(PdfSource::Failed);
    let skipped = info.total as usize - text - ocr - empty - failed;
    let mut summary = if english() {
        format!(
            "PDF · {text} text · {ocr} OCR · {empty} no text detected · {failed} failed · {skipped} outside limits"
        )
    } else {
        format!(
            "PDF · 文本层 {text} 页 · OCR {ocr} 页 · 未检出文字 {empty} 页 · 失败 {failed} 页 · 超出范围 {skipped} 页"
        )
    };
    if info.partial() {
        let mut missing: Vec<_> = info
            .pages
            .iter()
            .filter(|p| p.lines.is_empty())
            .take(8)
            .map(|p| p.number.to_string())
            .collect();
        if missing.len() < 8 && info.pages.len() < info.total as usize {
            let first = info.pages.len() + 1;
            missing.push(if first == info.total as usize {
                first.to_string()
            } else {
                format!("{first}–{}", info.total)
            });
        } else if missing.len() < info.total as usize - text - ocr {
            missing.push("…".into());
        }
        summary.push_str(&format!(
            "\n{} {}",
            l("无正文页", "Pages without extracted text"),
            missing.join(", ")
        ));
    }
    summary
}

pub(super) fn location(info: Option<&PdfInfo>, line: usize) -> String {
    match info.and_then(|p| p.location(line)) {
        Some(page) => format!(
            "p.{} · {} · L{}",
            page.number,
            source_label(page.source),
            line + 1
        ),
        None => format!("L{}", line + 1),
    }
}

pub(in crate::desktop::studio) struct PageView {
    hit: Hit,
    doc: Document,
    number: u32,
    jump: String,
    image: Option<(cpui::Bitmap, u32, u32)>,
}

impl PageView {
    pub(in crate::desktop::studio) fn new((hit, doc): (Hit, Document)) -> Self {
        Self {
            hit,
            doc,
            number: 1,
            jump: "1".into(),
            image: None,
        }
    }

    pub(in crate::desktop::studio) fn accept(&mut self, number: u32, data: Thumbnail) -> R<()> {
        if self.number != number {
            return Err(bad());
        }
        let bitmap = cpui::Bitmap::from_rgba(data.width, data.height, data.rgba).ok_or_else(bad)?;
        self.image = Some((bitmap, data.width, data.height));
        Ok(())
    }
}

impl Studio {
    pub(super) fn show_pdf(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        let Some(view) = &mut self.pdf else {
            return Ok(());
        };
        if !d.prefs.files.enabled
            || d.index_paused
            || self.selection.first() != Some(&view.hit)
            || d.prefs.files.excludes(&view.hit.path)
            || d.files.verify_hit(&view.hit).is_err()
        {
            self.pdf = None;
            if self.task.kind == JobKind::PdfImage {
                self.task.stop();
            }
            return Err(bad());
        }
        let info = view.doc.pdf.as_ref().ok_or_else(bad)?;
        hint(ui, &coverage(info));
        if info.partial() {
            hint(
                ui,
                l(
                    "部分页面没有可检索正文，可跳至原页查看图像。",
                    "Some pages have no searchable text. Jump to a page to view its image.",
                ),
            );
        }
        let mut next = view.number;
        let mut close = false;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            if view.number > 1 && button(ui, "上一页", "Previous") {
                next -= 1;
            }
            ui.text(format!("{} / {}", view.number, info.total))
                .font_semibold();
            if view.number < info.total && button(ui, "下一页", "Next") {
                next += 1;
            }
            ui.text_input(&mut view.jump)
                .w(72)
                .max_length(10)
                .aria_label(l("原页码", "Page number"));
            if button(ui, "跳转", "Go") {
                next = view.jump.trim().parse().unwrap_or(0);
            }
            close = button(ui, "关闭预览", "Close preview");
        });
        if !(1..=info.total).contains(&next) {
            return Err(format!(
                "{} 1 – {}",
                l("有效页码", "Valid pages"),
                info.total
            ));
        }
        if close || next != view.number {
            if self.task.kind == JobKind::PdfImage {
                self.task.stop();
            }
            if close {
                self.pdf = None;
                return Ok(());
            }
            view.number = next;
            view.jump = next.to_string();
            view.image = None;
            self.notice.clear();
        }
        let n = view.number;
        let source = info
            .pages
            .get((n - 1) as usize)
            .map_or(PdfSource::Skipped, |p| p.source);
        ui.text(format!("p.{n} · {}", source_label(source)))
            .font_semibold();
        if let Some((bitmap, w, h)) = &view.image {
            let ratio = (520.0 / *w as f32).min(680.0 / *h as f32).min(1.);
            ui.image(bitmap)
                .size((*w as f32 * ratio).max(1.), (*h as f32 * ratio).max(1.))
                .alt(l("PDF 原页图像", "PDF page image"));
            if button(ui, "收起图像", "Hide image") {
                view.image = None;
            }
        } else if self.task.pending.is_none() && button(ui, "查看本页图像", "Show page image")
        {
            let hit = view.hit.clone();
            let files = d.files.clone();
            self.task.start(move |t| {
                let image = files.pdf_preview(&hit, n, &t).map_err(|_| {
                    l(
                        "本页无法渲染，请检查原文件或页尺寸。",
                        "Cannot render this page. Check the file or page dimensions.",
                    )
                    .to_owned()
                })?;
                Ok(Answer::PdfImage(n, image))
            })?;
            self.task.kind = JobKind::PdfImage;
        }
        if let Some(body) = view.doc.page_text(n).filter(|s| !s.is_empty()) {
            if button(ui, "复制本页正文", "Copy page text") {
                ui.copy_text(body.to_owned());
            }
            let shown: String = body.chars().take(32768).collect();
            if shown.len() < body.len() {
                hint(
                    ui,
                    l(
                        "显示前 32768 字，复制可获得本页完整提取结果。",
                        "First 32,768 characters shown. Copy for the full extracted page.",
                    ),
                );
            }
            ui.text(shown).w_fill().text_size(13);
        }
        Ok(())
    }
}

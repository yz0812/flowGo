//! Document text and trusted, out-of-band PDF page locations. Only the
//! per-request child parses PDF data, decodes rendered images or performs OCR.
use crate::{Thumbnail, worker::Task};
use flowgo_core::Ticket;
use flowgo_platform::windows;
use std::{
    io::{self, Cursor},
    ops::Range,
    time::{Duration, Instant},
};

const TEXT_PAGES: u32 = 512;
const OCR_PAGES: usize = 8;
// Leave room for page identifiers in both the wire format and clipboard output.
const BODY_LIMIT: usize = (8 << 20) - (32 << 10);

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

pub struct Document {
    pub text: String,
    pub pdf: Option<PdfInfo>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PdfSource {
    Text,
    Ocr,
    NoText,
    Failed,
    Skipped,
}
pub struct PdfPage {
    pub number: u32,
    pub source: PdfSource,
    pub lines: Range<usize>,
    bytes: Range<usize>,
}
pub struct PdfInfo {
    pub total: u32,
    pub pages: Vec<PdfPage>,
}
impl PdfInfo {
    /// The line number is zero-based, global to the extracted body.
    pub fn location(&self, line: usize) -> Option<&PdfPage> {
        let i = self.pages.partition_point(|p| p.lines.end <= line);
        self.pages.get(i).filter(|p| p.lines.contains(&line))
    }
    pub fn partial(&self) -> bool {
        self.pages.len() < self.total as usize || self.pages.iter().any(|p| p.lines.is_empty())
    }
}
impl Document {
    pub fn page_text(&self, number: u32) -> Option<&str> {
        let page = self
            .pdf
            .as_ref()?
            .pages
            .get(number.checked_sub(1)? as usize)?;
        self.text.get(page.bytes.clone())
    }
}

// A zero total is the explicit "parser unavailable" response. Encrypted
// documents fail outright and never request the alternative provider.
#[derive(serde::Serialize, serde::Deserialize)]
enum PageBody {
    Text(String),
    Unavailable,
    OverLimit,
}
impl PageBody {
    fn text(&self) -> &str {
        match self {
            Self::Text(body) => body,
            _ => "",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Batch {
    total: u32,
    pages: Vec<(u32, PageBody)>,
}
impl Batch {
    fn bounded(
        total: u32,
        input: impl IntoIterator<Item = (u32, Option<String>)>,
    ) -> io::Result<Self> {
        // Allow for the envelope and escaped strings. Drop a whole oversized
        // page without consuming OCR slots or crowding out later pages.
        let mut left = BODY_LIMIT;
        let mut pages = vec![];
        for (number, body) in input {
            let value = match body {
                None => PageBody::Unavailable,
                Some(s) if s.len() > left => PageBody::OverLimit,
                Some(s) => {
                    let len = serde_json::to_vec(&s)?.len();
                    if len > left {
                        PageBody::OverLimit
                    } else {
                        left -= len;
                        PageBody::Text(s)
                    }
                }
            };
            pages.push((number, value));
        }
        Ok(Self { total, pages })
    }
}
fn text_layer(data: &[u8]) -> io::Result<Batch> {
    let Ok(doc) = lopdf::Document::load_mem(data) else {
        return Ok(Batch {
            total: 0,
            pages: vec![],
        });
    };
    if doc.is_encrypted() {
        return Err(invalid());
    }
    let ids = doc.get_pages();
    let total = u32::try_from(ids.len()).map_err(|_| invalid())?;
    Batch::bounded(
        total,
        ids.keys()
            .take(TEXT_PAGES as usize)
            .map(|&n| (n, doc.extract_text(&[n]).ok())),
    )
}
pub(super) fn process(task: Task, data: &[u8], pages: &[u32]) -> io::Result<Vec<u8>> {
    let batch = match task {
        Task::Pdf => text_layer(data)?,
        Task::PdfOcr => {
            let result = windows::ocr_pdf_pages(data, pages, || true)?;
            Batch::bounded(result.total, result.pages)?
        }
        Task::PdfPreview => {
            let png = windows::pdf_preview(data, pages[0])?;
            let mut reader =
                image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(1200);
            limits.max_image_height = Some(1200);
            limits.max_alloc = Some(16 << 20);
            reader.limits(limits);
            let rgba = reader.decode().map_err(|_| invalid())?.into_rgba8();
            let mut out = Vec::with_capacity(8 + rgba.len());
            out.extend_from_slice(&rgba.width().to_le_bytes());
            out.extend_from_slice(&rgba.height().to_le_bytes());
            out.extend_from_slice(rgba.as_raw());
            return Ok(out);
        }
        _ => return Err(invalid()),
    };
    Ok(serde_json::to_vec(&batch)?)
}

fn recognize(data: &[u8], ticket: &Ticket, requested: &[u32], total: u32) -> io::Result<Batch> {
    let bytes = Task::PdfOcr.run_raw(data, ticket, requested)?;
    let batch: Batch = serde_json::from_slice(&bytes)?;
    if batch.total == 0
        || (total != 0 && total != batch.total)
        || !batch
            .pages
            .iter()
            .map(|p| p.0)
            .eq(requested.iter().copied().filter(|n| *n <= batch.total))
    {
        return Err(invalid());
    }
    Ok(batch)
}

pub(super) fn extract(data: &[u8], ticket: &Ticket) -> io::Result<Document> {
    // The second worker shares the original per-document time budget.
    let deadline = Instant::now() + Duration::from_secs(25);
    let Batch {
        mut total,
        mut pages,
    } = serde_json::from_slice(&Task::Pdf.run_raw(data, ticket, &[])?)?;
    if !pages.iter().map(|p| p.0).eq(1..=total.min(TEXT_PAGES)) {
        return Err(invalid());
    }
    let mut sources = vec![PdfSource::Text; pages.len()];
    let mut missing = vec![];
    for ((n, body), source) in pages.iter().zip(&mut sources) {
        if matches!(body, PageBody::OverLimit) {
            *source = PdfSource::Skipped;
        } else if body.text().trim().is_empty() {
            if missing.len() < OCR_PAGES {
                missing.push(*n);
                *source = PdfSource::Failed;
            } else {
                *source = PdfSource::Skipped;
            }
        }
    }
    if total == 0 {
        missing.extend(1..=OCR_PAGES as u32);
    }
    if !missing.is_empty() {
        // A failed or timed out OCR worker must not erase the text layer.
        let ocr_ticket = ticket.clone().until(deadline);
        match recognize(data, &ocr_ticket, &missing, total) {
            Ok(batch) => {
                if total == 0 {
                    total = batch.total;
                    pages = batch
                        .pages
                        .iter()
                        .map(|p| (p.0, PageBody::Unavailable))
                        .collect();
                    sources = vec![PdfSource::Failed; pages.len()];
                }
                for (n, body) in batch.pages {
                    let i = (n - 1) as usize;
                    sources[i] = match &body {
                        PageBody::Unavailable => PdfSource::Failed,
                        PageBody::OverLimit => PdfSource::Skipped,
                        PageBody::Text(s) if s.trim().is_empty() => PdfSource::NoText,
                        PageBody::Text(_) => PdfSource::Ocr,
                    };
                    pages[i].1 = body;
                }
            }
            Err(e) if total == 0 => return Err(e),
            Err(_) => {}
        }
    }
    if !ticket.current() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut text = String::new();
    let mut line = 0;
    let mut info = PdfInfo {
        total,
        pages: vec![],
    };
    // Reserve the text layer first, so earlier OCR pages cannot crowd out
    // later original text when the combined body hits the output limit.
    let reserved: usize = pages
        .iter()
        .zip(&sources)
        .filter(|(_, src)| **src == PdfSource::Text)
        .map(|((_, s), _)| s.text().len() + 1)
        .sum();
    let mut extra = BODY_LIMIT.saturating_sub(reserved);
    for ((number, body), mut source) in pages.into_iter().zip(sources) {
        let first = line;
        let start = text.len();
        let s = body.text().trim_end_matches(['\n', '\r']);
        if source == PdfSource::Ocr {
            if s.len() + 1 > extra {
                source = PdfSource::Skipped;
            } else {
                extra -= s.len() + 1;
            }
        }
        if matches!(source, PdfSource::Text | PdfSource::Ocr) {
            text.push_str(s);
            text.push('\n');
            line += text[start..].lines().count();
        }
        info.pages.push(PdfPage {
            number,
            source,
            lines: first..line,
            bytes: start..text.len(),
        });
    }
    Ok(Document {
        text,
        pdf: Some(info),
    })
}

pub(super) fn preview(data: &[u8], number: u32, ticket: &Ticket) -> io::Result<Thumbnail> {
    let out = Task::PdfPreview.run_raw(data, ticket, &[number])?;
    let mut bytes = Cursor::new(out.as_slice());
    let mut word = [0; 4];
    use io::Read;
    bytes.read_exact(&mut word)?;
    let width = u32::from_le_bytes(word);
    bytes.read_exact(&mut word)?;
    let height = u32::from_le_bytes(word);
    if !(1..=1200).contains(&width)
        || !(1..=1200).contains(&height)
        || out.len() != 8 + (width * height * 4) as usize
    {
        return Err(invalid());
    }
    Ok(Thumbnail {
        original: (width, height),
        width,
        height,
        rgba: out[8..].into(),
    })
}

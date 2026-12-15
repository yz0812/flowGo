//! Bounded in-memory Windows OCR and PDF rendering in the document worker.
use std::io;
use windows::core::Result as WinResult;
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Graphics::Imaging::{BitmapDecoder, BitmapEncoder},
    Media::Ocr::OcrEngine,
    Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
type Stream = InMemoryRandomAccessStream;

fn unsupported() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::core::HRESULT(-1))
}
fn with_stream<T>(data: &[u8], run: impl FnOnce(&Stream) -> WinResult<T>) -> io::Result<T> {
    if data.is_empty() || data.len() > 8 << 20 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: constructed only after successful initialization on this thread.
            unsafe { RoUninitialize() }
        }
    }
    // SAFETY: all WinRT objects are used and released on this worker thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| io::ErrorKind::Unsupported)?;
    let _apartment = Apartment;
    let load = || -> WinResult<T> {
        let stream = Stream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(data)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        run(&stream)
    };
    load().map_err(|_| io::ErrorKind::Unsupported.into())
}
fn open_pdf(stream: &Stream) -> WinResult<PdfDocument> {
    let doc = PdfDocument::LoadFromStreamAsync(stream)?.join()?;
    if doc.IsPasswordProtected()? || doc.PageCount()? == 0 {
        return Err(unsupported());
    }
    Ok(doc)
}
fn render(doc: &PdfDocument, number: u32, edge: f32) -> WinResult<Stream> {
    let page = doc.GetPage(number.checked_sub(1).ok_or_else(unsupported)?)?;
    let draw = || {
        let size = page.Size()?;
        let (w, h) = (size.Width, size.Height);
        if !w.is_finite()
            || !h.is_finite()
            || w <= 0.
            || h <= 0.
            || w * h > 12_000_000.
            || w.max(h) > 4096.
        {
            return Err(unsupported());
        }
        let scale = (edge / w.max(h)).min(2.);
        let opts = PdfPageRenderOptions::new()?;
        opts.SetDestinationWidth((w * scale).round().max(1.) as u32)?;
        opts.SetDestinationHeight((h * scale).round().max(1.) as u32)?;
        opts.SetBitmapEncoderId(BitmapEncoder::PngEncoderId()?)?;
        let image = Stream::new()?;
        page.RenderWithOptionsToStreamAsync(&image, &opts)?.join()?;
        image.Seek(0)?;
        Ok(image)
    };
    let result = draw();
    page.Close()?;
    result
}

pub fn pdf_preview(data: &[u8], number: u32) -> io::Result<Vec<u8>> {
    with_stream(data, |stream| {
        let doc = open_pdf(stream)?;
        let png = render(&doc, number, 1200.)?;
        let len = png.Size()?;
        if !(1..=8 << 20).contains(&len) {
            return Err(unsupported());
        }
        let input = DataReader::CreateDataReader(&png.GetInputStreamAt(0)?)?;
        if input.LoadAsync(len as u32)?.join()? != len as u32 {
            return Err(unsupported());
        }
        let mut bytes = vec![0; len as usize];
        input.ReadBytes(&mut bytes)?;
        Ok(bytes)
    })
}

pub struct PdfOcr {
    pub total: u32,
    // 1-based page numbers. None means a failed page, distinct from a blank one.
    pub pages: Vec<(u32, Option<String>)>,
}
pub fn ocr_pdf_pages(data: &[u8], pages: &[u32], current: impl Fn() -> bool) -> io::Result<PdfOcr> {
    if pages.is_empty() || pages.len() > 8 || pages.contains(&0) || !current() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    with_stream(data, |stream| {
        let doc = open_pdf(stream)?;
        let total = doc.PageCount()?;
        let mut result = PdfOcr {
            total,
            pages: Vec::new(),
        };
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok();
        for &n in pages {
            if !current() {
                return Err(unsupported());
            }
            if n > total {
                continue;
            }
            let text = engine.as_ref().and_then(|e| {
                render(&doc, n, 2048.)
                    .and_then(|image| recognize(&image, e, false))
                    .ok()
            });
            result.pages.push((n, text));
        }
        Ok(result)
    })
}

fn recognize(source: &Stream, engine: &OcrEngine, table: bool) -> WinResult<String> {
    let mut output = String::new();
    let decoder = BitmapDecoder::CreateAsync(source)?.join()?;
    if decoder.PixelWidth()?.saturating_mul(decoder.PixelHeight()?) > 16_000_000 {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            -1,
        )));
    }
    let bitmap = decoder.GetSoftwareBitmapAsync()?.join()?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    if table {
        let mut words = vec![];
        for line in result.Lines()? {
            for word in line.Words()? {
                let r = word.BoundingRect()?;
                let value = word
                    .Text()?
                    .to_string_lossy()
                    .replace(['\n', '\t', '\r'], " ");
                words.push((r.Y + r.Height / 2., r.X, r.Width, r.Height, value));
            }
        }
        words.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut rest = &mut words[..];
        while let Some(first) = rest.first() {
            let threshold = first.0 + first.3.max(1.) * 0.6;
            let n = rest.partition_point(|p| p.0 <= threshold).max(1);
            let (row, later) = rest.split_at_mut(n);
            row.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut end = None;
            for (_, x, w, h, word) in row.iter() {
                let new_cell = end.is_none_or(|last: f32| *x - last > h.max(1.) * 0.9);
                if let Some(last) = end {
                    if new_cell {
                        output.push('\t')
                    } else if *x - last > h.max(1.) * 0.15 {
                        output.push(' ')
                    }
                }
                if new_cell && word.trim_start().starts_with(['=', '+', '-', '@']) {
                    output.push('\'')
                }
                output.push_str(word);
                end = Some(x + w);
            }
            output.push('\n');
            rest = later;
        }
        return Ok(output);
    }
    for line in result.Lines()? {
        output.push_str(&line.Text()?.to_string_lossy());
        output.push('\n');
    }
    Ok(output)
}
fn image(data: &[u8], table: bool) -> io::Result<String> {
    let text = with_stream(data, |stream| {
        recognize(
            stream,
            &OcrEngine::TryCreateFromUserProfileLanguages()?,
            table,
        )
    })?;
    if text.trim().is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}
pub fn ocr_table(data: &[u8]) -> io::Result<String> {
    image(data, true)
}
pub fn ocr(data: &[u8], pdf: bool, current: impl Fn() -> bool) -> io::Result<String> {
    if !current() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !pdf {
        return image(data, false);
    }
    let mut out = String::new();
    for (n, text) in ocr_pdf_pages(data, &[1, 2, 3, 4, 5, 6, 7, 8], &current)?.pages {
        if let Some(s) = text.filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("[OCR · p.{n}]\n{s}\n"));
        }
    }
    if out.is_empty() || !current() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(out)
}

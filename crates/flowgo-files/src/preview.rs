//! Desktop previews never grant content access to tools. No shell preview handlers,
//! document renderers, external references or on-disk thumbnail cache.
use crate::{Coverage, FileView, Phase, query::Hit, text};
use flowgo_core::{Ticket, index::Root};
use flowgo_platform::windows::directory_identity;
use image::{ImageFormat, ImageReader, Limits};
use std::{
    io::{self, Cursor, Read},
    ops::Bound::{Excluded, Unbounded},
    path::Path,
    sync::Arc,
};

#[cfg(test)]
mod tests;

const TEXT_LIMIT: u64 = 32 * 1024;
const IMAGE_LIMIT: u64 = 8 * 1024 * 1024;
const PIXELS: u64 = 12_000_000;
const MAX_SIDE: u32 = 8192;
const CHILDREN: usize = 8;
const SCAN_LIMIT: usize = 4096;
// Offline, recall-on-open and recall-on-data-access.
pub(crate) const REMOTE: u32 = 0x1000 | 0x40000 | 0x400000;

pub enum Preview {
    Text {
        value: String,
        encoding: &'static str,
    },
    Image(Thumbnail),
    Directory(DirectoryPreview),
    Properties,
}

pub struct Thumbnail {
    pub original: (u32, u32),
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

#[derive(Default)]
pub struct DirectoryPreview {
    pub children: Vec<Child>,
    pub directories: usize,
    pub files: usize,
    pub bytes: u64,
    pub partial: bool,
}

pub struct Child {
    pub name: String,
    pub size: Option<u64>,
}

fn check(ticket: &Ticket) -> io::Result<()> {
    if !ticket.current() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

fn contents(scope: &Coverage, parent: &Path, ticket: &Ticket) -> io::Result<DirectoryPreview> {
    let mut result = DirectoryPreview::default();
    let range = scope
        .entries
        .range::<_, Path>((Excluded(parent), Unbounded));
    for (i, (path, entry)) in range.enumerate() {
        check(ticket)?;
        if !path.starts_with(parent) {
            break;
        }
        if i >= SCAN_LIMIT {
            result.partial = true;
            break;
        }
        if path.parent() != Some(parent)
            || entry.attributes & (REMOTE | 0x400) != 0
            || text::sensitive(path)
        {
            continue;
        }
        if entry.directory {
            result.directories += 1;
        } else {
            result.files += 1;
            result.bytes = result.bytes.saturating_add(entry.size);
        }
        if result.children.len() < CHILDREN
            && let Some(name) = path.file_name()
        {
            result.children.push(Child {
                name: name.to_string_lossy().into_owned(),
                size: (!entry.directory).then_some(entry.size),
            });
        }
    }
    Ok(result)
}

fn embedded(data: &[u8], ticket: &Ticket) -> Option<Preview> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).ok()?;
    if zip.len() > 2048 {
        return None;
    }
    for name in [
        "docProps/thumbnail.jpeg",
        "docProps/thumbnail.jpg",
        "docProps/thumbnail.png",
        "Thumbnails/thumbnail.png",
    ] {
        if let Ok(file) = zip.by_name(name) {
            let mut bytes = vec![];
            file.take(1_048_577).read_to_end(&mut bytes).ok()?;
            if bytes.len() > 1_048_576 {
                return None;
            }
            return thumbnail(
                &bytes,
                if name.ends_with(".png") {
                    ImageFormat::Png
                } else {
                    ImageFormat::Jpeg
                },
                ticket,
            );
        }
    }
    None
}
fn information(ext: &str, b: &[u8], size: u64) -> Option<Preview> {
    let number = |i| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let ascii = |i, n| {
        std::str::from_utf8(b.get(i..i + n)?)
            .ok()
            .filter(|s| s.bytes().all(|x| x.is_ascii_graphic() || x == 32))
    };
    let value = match ext {
        "pdf" if b.starts_with(b"%PDF-") => ascii(1, 7)?.to_owned(),
        "wav" if b.starts_with(b"RIFF") && b.get(8..16)? == b"WAVEfmt " => format!(
            "WAVE · {} Hz · {} ch · ≈ {} s",
            number(24)?,
            u16::from_le_bytes(b[22..24].try_into().ok()?),
            size.checked_div(number(28)? as u64)?
        ),
        "mp4" | "m4a" if b.get(4..8)? == b"ftyp" => format!("MPEG-4 · {}", ascii(8, 4)?),
        "mp3" if b.starts_with(b"ID3") => format!("MP3 · ID3v2.{}", b.get(3)?),
        "url" => {
            let text = text::decode(b).ok()?.0;
            let url = text.lines().find_map(|line| line.strip_prefix("URL="))?;
            let (scheme, rest) = url.split_once("://")?;
            let host = rest.split(['/', '?', '#']).next()?;
            if !matches!(scheme, "http" | "https") || host.is_empty() || host.contains('@') {
                return None;
            }
            format!("{scheme}://{host}")
        }
        _ => return None,
    };
    Some(Preview::Text {
        value,
        encoding: "Metadata",
    })
}

fn plain_text(mut data: &[u8], truncated: bool) -> Option<Preview> {
    // Only remove incomplete code units exactly at the byte budget boundary.
    if truncated {
        if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
            let end = data.len() - 2;
            let last = [data[end], data[end + 1]];
            let unit = if data[0] == 0xff {
                u16::from_le_bytes(last)
            } else {
                u16::from_be_bytes(last)
            };
            if (0xd800..=0xdbff).contains(&unit) {
                data = &data[..end];
            }
        } else if let Err(e) = std::str::from_utf8(data)
            && e.error_len().is_none()
        {
            data = &data[..e.valid_up_to()];
        }
    }
    let (text, encoding) = text::decode(data).ok()?;
    let mut value: String = text.chars().take(4096).collect();
    if truncated || value.len() != text.len() {
        value.push_str("\n… 已截断");
    }
    Some(Preview::Text { value, encoding })
}

fn thumbnail(data: &[u8], format: ImageFormat, ticket: &Ticket) -> Option<Preview> {
    let reader = || {
        let mut r = ImageReader::with_format(Cursor::new(data), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(64 * 1024 * 1024);
        r.limits(limits);
        r
    };
    let (w, h) = reader().into_dimensions().ok()?;
    if w == 0
        || h == 0
        || w.max(h) > MAX_SIDE
        || u64::from(w) * u64::from(h) > PIXELS
        || !ticket.current()
    {
        return None;
    }
    let image = reader().decode().ok()?;
    if (image.width(), image.height()) != (w, h) || !ticket.current() {
        return None;
    }
    let image = if w > 480 || h > 320 {
        image.thumbnail(480, 320)
    } else {
        image
    };
    let pixels = image.into_rgba8();
    Some(Preview::Image(Thumbnail {
        original: (w, h),
        width: pixels.width(),
        height: pixels.height(),
        rgba: pixels.into_raw().into(),
    }))
}

impl FileView {
    fn preview_scope(&self, id: &str) -> io::Result<&Coverage> {
        self.coverage
            .iter()
            .find(|c| c.root.identity == id && c.visible() && c.phase != Phase::Paused)
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }

    pub fn preview_root(&self, root: &Root, ticket: &Ticket) -> io::Result<Preview> {
        check(ticket)?;
        let scope = self.preview_scope(&root.identity)?;
        if &scope.root != root
            || text::sensitive(&root.path)
            || directory_identity(&root.path)? != root.identity
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let listing = contents(scope, Path::new(""), ticket)?;
        check(ticket)?;
        if directory_identity(&root.path)? != root.identity {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Preview::Directory(listing))
    }

    pub fn read_preview(&self, hit: &Hit, ticket: &Ticket) -> io::Result<Preview> {
        check(ticket)?;
        let scope = self.preview_scope(&hit.root)?;
        if hit.entry.attributes & REMOTE != 0 || text::sensitive(&hit.path) {
            return Ok(Preview::Properties);
        }
        let preview = if hit.entry.directory {
            self.verify_hit(hit)?;
            let parent = hit
                .path
                .strip_prefix(&scope.root.path)
                .map_err(|_| io::ErrorKind::PermissionDenied)?;
            Preview::Directory(contents(scope, parent, ticket)?)
        } else {
            let ext = hit
                .path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let format = match ext.as_str() {
                "png" => Some(ImageFormat::Png),
                "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
                "bmp" => Some(ImageFormat::Bmp),
                "gif" => Some(ImageFormat::Gif),
                "webp" => Some(ImageFormat::WebP),
                "mp4" | "m4a" | "wav" | "mp3" | "pdf" | "url" | "docx" | "xlsx" | "pptx"
                | "odt" | "txt" | "md" | "rs" | "toml" | "json" | "js" | "ts" | "jsx" | "tsx"
                | "vue" | "html" | "css" | "go" | "py" | "cpp" | "h" | "c" | "csv" | "ini"
                | "log" | "xml" | "yaml" | "yml" | "sql" | "java" => None,
                _ => return Ok(Preview::Properties),
            };
            if format.is_some() && hit.entry.size > IMAGE_LIMIT {
                return Ok(Preview::Properties);
            }
            let len = if format.is_some()
                || (matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt")
                    && hit.entry.size <= IMAGE_LIMIT)
            {
                hit.entry.size
            } else {
                hit.entry.size.min(TEXT_LIMIT)
            };
            let mut file = self.checked_file(hit)?;
            check(ticket)?;
            let mut data = vec![0; len as usize];
            for chunk in data.chunks_mut(64 * 1024) {
                check(ticket)?;
                file.read_exact(chunk)?;
            }
            check(ticket)?;
            match format {
                Some(format) => thumbnail(&data, format, ticket),
                None if matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt") => {
                    embedded(&data, ticket)
                }
                None if matches!(ext.as_str(), "mp4" | "m4a" | "wav" | "mp3" | "pdf" | "url") => {
                    information(&ext, &data, hit.entry.size)
                }
                None if ext == "json" && hit.entry.size <= TEXT_LIMIT => {
                    serde_json::from_slice::<serde_json::Value>(&data)
                        .and_then(|v| serde_json::to_vec_pretty(&v))
                        .ok()
                        .and_then(|v| plain_text(&v, false))
                        .or_else(|| plain_text(&data, false))
                }
                None => plain_text(&data, hit.entry.size > TEXT_LIMIT),
            }
            .unwrap_or(Preview::Properties)
        };
        check(ticket)?;
        self.verify_hit(hit)?;
        check(ticket)?;
        Ok(preview)
    }
}

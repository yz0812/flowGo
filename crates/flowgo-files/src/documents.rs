//! Ephemeral, bounded extraction. XML and PDF providers never resolve linked resources.
use crate::{Document, FileView, Thumbnail, pdf, query::Hit, text};
use flowgo_core::Ticket;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, Cursor, Read},
};

const LIMIT: usize = 8 << 20;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
pub(super) fn office(data: &[u8], ticket: &Ticket) -> io::Result<String> {
    use quick_xml::{Reader, events::Event};
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    if archive.len() > 2048 {
        return Err(invalid());
    }
    let mut remaining = LIMIT;
    let mut parts = BTreeMap::new();
    // Resolve spreadsheet string indices before reading cells. Never include
    // unused shared strings, formula source, or removed values in results.
    let mut shared: Vec<String> = Vec::new();
    let mut expanded = LIMIT;
    let mut entries = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i)?;
        entries.push((entry.name() != "xl/sharedStrings.xml", i));
    }
    entries.sort_unstable();
    for (_, i) in entries {
        if !ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let part = archive.by_index(i)?;
        let name = part.name().to_owned();
        if !matches!(
            name.as_str(),
            "word/document.xml" | "xl/sharedStrings.xml" | "content.xml"
        ) && !(name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
            && !(name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
        {
            continue;
        }
        let mut xml = Vec::new();
        part.take((remaining + 1) as u64).read_to_end(&mut xml)?;
        remaining = remaining.checked_sub(xml.len()).ok_or_else(invalid)?;
        let mut reader = Reader::from_reader(&xml[..]);
        let mut output = String::new();
        let mut depth = 0usize;
        let mut shared_cell = false;
        let mut reading = false;
        let worksheet = name.starts_with("xl/worksheets/");
        let dictionary = name == "xl/sharedStrings.xml";
        loop {
            if !ticket.current() || output.len() > LIMIT {
                return Err(invalid());
            }
            match reader.read_event().map_err(|_| invalid())? {
                Event::Eof => break,
                Event::DocType(_) => return Err(invalid()),
                Event::Start(t) => {
                    let local = t.local_name();
                    match local.as_ref() {
                        b"c" if worksheet => {
                            shared_cell = t
                                .try_get_attribute("t")
                                .map_err(|_| invalid())?
                                .is_some_and(|a| a.value.as_ref() == b"s");
                        }
                        b"v" | b"t" => reading = true,
                        _ => (),
                    }
                    depth += 1;
                    if depth > 128 {
                        return Err(invalid());
                    }
                }
                Event::Text(t) if reading || name == "content.xml" => {
                    let text = t.decode().map_err(|_| invalid())?;
                    if worksheet && shared_cell {
                        let id = text.trim().parse::<usize>().map_err(|_| invalid())?;
                        let cell = shared.get(id).ok_or_else(invalid)?;
                        expanded = expanded.checked_sub(cell.len()).ok_or_else(invalid)?;
                        output.push_str(cell);
                    } else {
                        output.push_str(&text)
                    }
                }
                Event::GeneralRef(t) if reading || name == "content.xml" => {
                    output.push(match t.as_ref() {
                        b"amp" => '&',
                        b"lt" => '<',
                        b"gt" => '>',
                        b"quot" => '"',
                        b"apos" => '\'',
                        _ => return Err(invalid()),
                    })
                }
                Event::End(t) => {
                    depth = depth.checked_sub(1).ok_or_else(invalid)?;
                    match t.local_name().as_ref() {
                        b"si" if dictionary => {
                            if shared.len() > 100000 {
                                return Err(invalid());
                            }
                            shared.push(std::mem::take(&mut output))
                        }
                        b"v" | b"t" => reading = false,
                        b"p" | b"row" | b"tr" => output.push('\n'),
                        b"c" | b"tc" => output.push('\t'),
                        _ => (),
                    }
                }
                _ => (),
            }
        }
        if !dictionary && !output.trim().is_empty() {
            parts.insert(name, output);
        }
    }
    if parts.is_empty() {
        return Err(invalid());
    }
    Ok(parts.into_values().collect::<Vec<_>>().join("\n"))
}

impl FileView {
    pub fn current_entry(&self, hit: &Hit) -> bool {
        self.coverage.iter().any(|c| {
            c.visible()
                && c.root.identity == hit.root
                && hit
                    .path
                    .strip_prefix(&c.root.path)
                    .is_ok_and(|p| c.entries.get(p) == Some(&hit.entry))
        })
    }
    pub fn selected_file(&self, path: &std::path::Path) -> io::Result<Hit> {
        let (c, e) = self
            .coverage
            .iter()
            .filter(|c| c.visible())
            .find_map(|c| {
                let e = c.entries.get(path.strip_prefix(&c.root.path).ok()?)?;
                Some((c, e))
            })
            .ok_or_else(invalid)?;
        let hit = Hit {
            path: path.into(),
            root: c.root.identity.clone(),
            entry: e.clone(),
        };
        self.verify_hit(&hit)?;
        Ok(hit)
    }
    fn document_bytes(&self, hit: &Hit, ticket: &Ticket) -> io::Result<Vec<u8>> {
        if !ticket.current() || text::sensitive(&hit.path) || hit.entry.size > LIMIT as u64 {
            return Err(invalid());
        }
        let file = self.checked_file(hit)?;
        let mut data = Vec::new();
        file.take((LIMIT + 1) as u64).read_to_end(&mut data)?;
        if data.len() != hit.entry.size as usize {
            return Err(invalid());
        }
        if !ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(data)
    }

    pub fn pdf_preview(&self, hit: &Hit, number: u32, ticket: &Ticket) -> io::Result<Thumbnail> {
        if !hit
            .path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            return Err(invalid());
        }
        let data = self.document_bytes(hit, ticket)?;
        let image = pdf::preview(&data, number, ticket)?;
        self.verify_hit(hit)?;
        if !ticket.current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(image)
    }

    pub fn extract(&self, hit: &Hit, ticket: &Ticket, images: bool) -> io::Result<Document> {
        let data = self.document_bytes(hit, ticket)?;
        let ext = hit
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let doc = if ext == "pdf" {
            pdf::extract(&data, ticket)?
        } else {
            let s = match ext.as_str() {
                "docx" | "pptx" | "xlsx" | "odt" => {
                    crate::worker::Task::Office.run(&data, ticket)?
                }
                "png" | "jpeg" | "jpg" | "bmp" if images => {
                    crate::worker::Task::Image.run(&data, ticket)?
                }
                "txt" | "json" | "md" | "csv" | "rs" | "py" | "js" | "toml" | "ts" | "log"
                | "c" | "h" | "cpp" | "go" | "xml" | "yaml" | "html" => text::decode(&data)?.0,
                _ => return Err(io::ErrorKind::Unsupported.into()),
            };
            Document { text: s, pdf: None }
        };
        self.verify_hit(hit)?;
        if doc.text.len() > LIMIT || !ticket.current() {
            return Err(invalid());
        }
        Ok(doc)
    }

    pub fn document(&self, hit: &Hit, ticket: &Ticket, images: bool) -> io::Result<String> {
        let doc = self.extract(hit, ticket, images)?;
        let Some(info) = &doc.pdf else {
            return Ok(doc.text);
        };
        if doc.text.is_empty() {
            return Err(invalid());
        }
        let mut out = String::new();
        let mut covered = 0;
        for page in info.pages.iter().filter(|p| !p.lines.is_empty()) {
            let tag = if page.source == crate::PdfSource::Ocr {
                "OCR"
            } else {
                "PDF"
            };
            out.push_str(&format!("[{tag} · p.{}]\n", page.number));
            out.push_str(doc.page_text(page.number).ok_or_else(invalid)?);
            covered += 1;
        }
        if info.partial() {
            out.push_str(&format!(
                "[PDF · {covered}/{} pages with extracted text]\n",
                info.total
            ));
        }
        if out.len() > LIMIT || !ticket.current() {
            return Err(invalid());
        }
        Ok(out)
    }

    /// Hash only repeated sizes. A partial run can prove a match but never uniqueness.
    pub fn duplicates(&self, hits: &[Hit], ticket: &Ticket) -> (Vec<Vec<usize>>, bool) {
        let mut sizes = BTreeMap::new();
        for h in hits.iter().filter(|h| !h.entry.directory) {
            *sizes.entry(h.entry.size).or_insert(0) += 1;
        }
        let mut groups: BTreeMap<[u8; 32], Vec<usize>> = BTreeMap::new();
        let mut remaining = 128u64 << 20;
        let mut partial = false;
        let mut buf = [0u8; 65536];
        for (i, h) in hits.iter().enumerate() {
            if !ticket.current() {
                partial = true;
                break;
            }
            if h.entry.directory || sizes[&h.entry.size] < 2 {
                continue;
            }
            if text::sensitive(&h.path) || h.entry.size > remaining {
                partial = true;
                continue;
            }
            remaining -= h.entry.size;
            let result = (|| -> io::Result<_> {
                let mut file = self.checked_file(h)?.take(h.entry.size + 1);
                let mut hash = Sha256::new();
                while ticket.current() {
                    let n = file.read(&mut buf)?;
                    if n == 0 && file.limit() == 1 {
                        self.verify_hit(h)?;
                        return Ok(hash.finalize().into());
                    }
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                }
                Err(invalid())
            })();
            if let Ok(hash) = result {
                groups.entry(hash).or_default().push(i)
            } else {
                partial = true
            }
        }
        (
            groups.into_values().filter(|g| g.len() > 1).collect(),
            partial,
        )
    }
}

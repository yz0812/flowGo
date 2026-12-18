//! Binary format constants, ordered path comparison, and safe UTF-8/wide
//! component serialization for v2 per-volume disk segments.
use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};

pub(crate) const MAGIC: &[u8; 8] = b"FGIX0002";
pub(crate) const VERSION: u32 = 2;
// UTF-8 byte trigrams occupy only 24 bits. Keep directory postings separate
// so common directory names do not inflate file-name candidate lists.
// A single posting for block zero distinguishes new segments from legacy v2.
pub(crate) const PARENT_TAG: u32 = 1 << 24;
pub(crate) const HAS_PARENTS: u32 = u32::MAX;
pub(crate) const BLOCK_SIZE: usize = 1024;
pub(crate) const HEADER_SIZE: usize = 128;
pub(crate) const META_RECORD_SIZE: usize = 37;
pub(crate) const DIR_NUM_RECORD_SIZE: usize = 12;
pub(crate) const TRIGRAM_DIR_RECORD_SIZE: usize = 16;
pub(crate) const FENCE_STRIDE: usize = 256;

pub(crate) const ROW_FLAG_DIRECTORY: u8 = 1 << 0;
pub(crate) const ROW_FLAG_NUMBERED: u8 = 1 << 1;

const COMP_UTF8: u8 = 1;
const COMP_WIDE: u8 = 0;

/// Relative path ordered component-by-component by `OsStr::as_encoded_bytes()`,
/// matching the DFS pre-order of `tree::Snapshot`.
#[derive(Clone, Debug, Default)]
pub(crate) struct OrderedPath(pub PathBuf);

pub(crate) fn cmp_components(a: &[&OsStr], b: &[&OsStr]) -> Ordering {
    for (x, y) in a.iter().zip(b.iter()) {
        match x.as_encoded_bytes().cmp(y.as_encoded_bytes()) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    a.len().cmp(&b.len())
}

pub(crate) fn cmp_paths(a: &Path, b: &Path) -> Ordering {
    let mut ca = a.components();
    let mut cb = b.components();
    loop {
        match (ca.next(), cb.next()) {
            (Some(x), Some(y)) => {
                match x
                    .as_os_str()
                    .as_encoded_bytes()
                    .cmp(y.as_os_str().as_encoded_bytes())
                {
                    Ordering::Equal => continue,
                    ord => return ord,
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}

impl PartialEq for OrderedPath {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for OrderedPath {}

impl PartialOrd for OrderedPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for OrderedPath {
    fn cmp(&self, other: &Self) -> Ordering {
        cmp_paths(&self.0, &other.0)
    }
}

pub(crate) fn split_normal_components(path: &Path) -> Option<Vec<&OsStr>> {
    let mut out = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(name) => out.push(name),
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn encode_component(comp: &OsStr, out: &mut Vec<u8>) -> io::Result<()> {
    if let Some(s) = comp.to_str() {
        let len = u16::try_from(s.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        out.push(COMP_UTF8);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    } else {
        let wide: Vec<u16> = comp.encode_wide().collect();
        let len = u16::try_from(wide.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        out.push(COMP_WIDE);
        out.extend_from_slice(&len.to_le_bytes());
        for w in wide {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    Ok(())
}

/// Decodes one component from `data` at `*pos`. Returns `(utf8_slice_if_utf8, wide_count_if_wide)`.
/// On UTF-8, `name_buf` is untouched and `&str` borrows directly from `data`.
/// On wide, `odd_buf` is populated with the decoded `OsString`.
pub(crate) fn decode_component<'a>(
    data: &'a [u8],
    pos: &mut usize,
    odd_buf: &mut OsString,
) -> io::Result<Option<&'a str>> {
    let Some(&flags) = data.get(*pos) else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    *pos += 1;
    let len = read_u16(data, pos)? as usize;
    match flags {
        COMP_UTF8 => {
            let end = pos.checked_add(len).ok_or(io::ErrorKind::InvalidData)?;
            let slice = data.get(*pos..end).ok_or(io::ErrorKind::InvalidData)?;
            *pos = end;
            let text = std::str::from_utf8(slice).map_err(|_| io::ErrorKind::InvalidData)?;
            Ok(Some(text))
        }
        COMP_WIDE => {
            let byte_len = len.checked_mul(2).ok_or(io::ErrorKind::InvalidData)?;
            let end = pos
                .checked_add(byte_len)
                .ok_or(io::ErrorKind::InvalidData)?;
            let slice = data.get(*pos..end).ok_or(io::ErrorKind::InvalidData)?;
            *pos = end;
            let wide: Vec<u16> = slice
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            *odd_buf = OsString::from_wide(&wide);
            Ok(None)
        }
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

pub(crate) fn encode_key(comps: &[&OsStr], out: &mut Vec<u8>) -> io::Result<()> {
    let count = u16::try_from(comps.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    out.extend_from_slice(&count.to_le_bytes());
    for comp in comps {
        encode_component(comp, out)?;
    }
    Ok(())
}

pub(crate) fn cmp_encoded_key_with_comps(
    encoded: &[u8],
    target: &[&OsStr],
    scratch: &mut OsString,
) -> io::Result<Ordering> {
    let mut pos = 0;
    let count = read_u16(encoded, &mut pos)? as usize;
    let common = count.min(target.len());
    for target_comp in target.iter().take(common) {
        let ord = match decode_component(encoded, &mut pos, scratch)? {
            Some(s) => s.as_bytes().cmp(target_comp.as_encoded_bytes()),
            None => scratch.as_encoded_bytes().cmp(target_comp.as_encoded_bytes()),
        };
        if ord != Ordering::Equal {
            return Ok(ord);
        }
    }
    Ok(count.cmp(&target.len()))
}

pub(crate) fn read_u16(data: &[u8], pos: &mut usize) -> io::Result<u16> {
    let end = pos.checked_add(2).ok_or(io::ErrorKind::InvalidData)?;
    let bytes = data.get(*pos..end).ok_or(io::ErrorKind::InvalidData)?;
    *pos = end;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

pub(crate) fn read_u32(data: &[u8], pos: &mut usize) -> io::Result<u32> {
    let end = pos.checked_add(4).ok_or(io::ErrorKind::InvalidData)?;
    let bytes = data.get(*pos..end).ok_or(io::ErrorKind::InvalidData)?;
    *pos = end;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

pub(crate) fn read_u64(data: &[u8], pos: &mut usize) -> io::Result<u64> {
    let end = pos.checked_add(8).ok_or(io::ErrorKind::InvalidData)?;
    let bytes = data.get(*pos..end).ok_or(io::ErrorKind::InvalidData)?;
    *pos = end;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

pub(crate) fn write_varint(mut v: u32, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn read_varint(data: &[u8], pos: &mut usize) -> io::Result<u32> {
    let mut val = 0u32;
    let mut shift = 0u32;
    loop {
        let Some(&b) = data.get(*pos) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        *pos += 1;
        val |= u32::from(b & 0x7f)
            .checked_shl(shift)
            .ok_or(io::ErrorKind::InvalidData)?;
        if b & 0x80 == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 35 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

/// Regex simple case folding also matches long s against ASCII s.
/// Preserve the original keys for case-sensitive and filename searches.
pub(crate) fn collect_index_trigrams(text: &str, out: &mut Vec<u32>) {
    collect_trigrams(text, out);
    if !text.is_ascii() && text.contains('ſ') {
        collect_trigrams(&text.replace('ſ', "s"), out);
    }
}

/// Extract 3-byte lowercase sliding windows from a UTF-8 filename or query literal.
pub(crate) fn collect_trigrams(text: &str, out: &mut Vec<u32>) {
    if text.len() < 3 {
        return;
    }
    if text.is_ascii() {
        let bytes = text.as_bytes();
        for w in bytes.windows(3) {
            let tg = (u32::from(w[0].to_ascii_lowercase()) << 16)
                | (u32::from(w[1].to_ascii_lowercase()) << 8)
                | u32::from(w[2].to_ascii_lowercase());
            out.push(tg);
        }
        return;
    }
    thread_local! {
        static LOWER: std::cell::RefCell<(String, String)> = const {
            std::cell::RefCell::new((String::new(), String::new()))
        };
    }
    LOWER.with_borrow_mut(|(lower, norm)| {
        lower.clear();
        norm.clear();
        let mut has_fullwidth = false;
        for ch in text.chars() {
            for lc in ch.to_lowercase() {
                lower.push(lc);
            }
            let mapped = match ch {
                '\u{ff01}'..='\u{ff5e}' => {
                    has_fullwidth = true;
                    char::from_u32(ch as u32 - 0xfee0).unwrap()
                }
                '\u{3000}' => {
                    has_fullwidth = true;
                    ' '
                }
                other => other,
            };
            for lc in mapped.to_lowercase() {
                norm.push(lc);
            }
        }
        for s in [lower.as_str(), norm.as_str()] {
            let bytes = s.as_bytes();
            if bytes.len() >= 3 {
                for w in bytes.windows(3) {
                    let tg = (u32::from(w[0]) << 16) | (u32::from(w[1]) << 8) | u32::from(w[2]);
                    out.push(tg);
                }
            }
            if !has_fullwidth {
                break;
            }
        }
    });
}

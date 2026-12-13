//! Validate clipboard blocks as untrusted bytes. Never read past a format's
//! declared payload or keep padding from a global-memory allocation.
use super::{Value, fixed_path};
use std::path::PathBuf;

pub(super) fn text(bytes: &[u8]) -> Option<String> {
    let mut units = vec![];
    for part in bytes.as_chunks::<2>().0 {
        let u = u16::from_le_bytes(*part);
        if u == 0 {
            return String::from_utf16(&units).ok();
        }
        units.push(u);
    }
    None
}

fn int(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

pub(super) fn files(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let start = usize::try_from(int(bytes, 0)?).ok()?;
    // DROPFILES with fWide set. Reject legacy code pages and ambiguous paths.
    if start < 20 || !start.is_multiple_of(2) || int(bytes, 16)? == 0 {
        return None;
    }
    let mut data = bytes.get(start..)?;
    let mut paths = vec![];
    loop {
        let raw = text(data)?;
        if raw.is_empty() {
            return (!paths.is_empty()).then_some(paths);
        }
        if raw.len() > 4096 || paths.len() == 32 {
            return None;
        }
        data = data.get((raw.encode_utf16().count() + 1) * 2..)?;
        let path = PathBuf::from(raw);
        if !fixed_path(&path) {
            return None;
        }
        paths.push(path);
    }
}

pub(super) fn bitmap(bytes: &[u8]) -> Option<Value> {
    let header = int(bytes, 0)?;
    let width = int(bytes, 4)?;
    let signed = int(bytes, 8)?;
    let height = signed.checked_abs()?;
    let depth = u16::from_le_bytes(bytes.get(14..16)?.try_into().ok()?);
    if !matches!(header, 40 | 108 | 124)
        || !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || width * height > 16_777_216
        || bytes.get(12..14)? != [1, 0]
        || !matches!(depth, 24 | 32)
        || int(bytes, 16)? != 0
        || int(bytes, 32)? != 0
        || (header == 124 && int(bytes, 116)? != 0)
    {
        return None;
    }
    let (width, height, bpp) = (width as usize, height as usize, depth as usize / 8);
    let stride = (width * bpp).next_multiple_of(4);
    let body = bytes.get(header as usize..)?.get(..stride * height)?;
    let mut pixels = Vec::with_capacity(width * height * 4);
    for i in 0..height {
        let row = if signed < 0 { height - 1 - i } else { i };
        let begin = row * stride;
        for p in body[begin..begin + width * bpp].chunks_exact(bpp) {
            pixels.extend_from_slice(&[p[0], p[1], p[2], 0]);
        }
    }
    Some(Value::Bitmap {
        width: width as u32,
        height: height as u32,
        pixels,
    })
}
pub(super) fn encode_text(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}
pub(super) fn encode_files(paths: &[PathBuf]) -> Option<Vec<u8>> {
    if paths.is_empty() || paths.len() > 32 {
        return None;
    }
    let mut data: Vec<u8> = [20u32, 0, 0, 0, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for path in paths {
        if !fixed_path(path) {
            return None;
        }
        data.extend(encode_text(path.to_str()?));
    }
    data.extend([0, 0]);
    Some(data)
}
pub(super) fn encode_bitmap(w: u32, h: u32, pixels: &[u8]) -> Option<Vec<u8>> {
    if !(1..=8192).contains(&w)
        || !(1..=8192).contains(&h)
        || w * h > 16_777_216
        || pixels.len() != (w * h * 4) as usize
    {
        return None;
    }
    let mut bytes: Vec<u8> = [40, w, h, 1 | (32 << 16), 0, w * h * 4, 0, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    bytes.extend_from_slice(pixels);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synthetic_clipboard_formats_are_bounded_and_roundtrip() {
        let mut raw = encode_text("合成😀");
        raw.extend([1, 2, 3, 4]);
        assert_eq!(text(&raw).as_deref(), Some("合成😀"));
        assert!(text(&[1, 0]).is_none() && text(&[0, 216, 0, 0]).is_none());
        let paths = vec![
            std::env::temp_dir().join("sample.txt"),
            std::env::temp_dir().join("other"),
        ];
        let list = encode_files(&paths).unwrap();
        assert_eq!(files(&list).unwrap(), paths);
        assert!(files(&list[..list.len() - 2]).is_none());
        assert!(encode_files(&[PathBuf::from(r"\\server\share\ignored")]).is_none());
        let mut block = encode_bitmap(1, 2, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        block[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        let Value::Bitmap { pixels, .. } = bitmap(&block).unwrap() else {
            panic!()
        };
        assert_eq!(pixels, [4, 5, 6, 0, 1, 2, 3, 0]);
        block[14] = 24;
        assert!(bitmap(&block).is_some());
        assert!(bitmap(&block[..47]).is_none());
        block[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(bitmap(&block).is_none());
    }
}

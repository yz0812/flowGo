use super::safe_text;
use crate::{Destination, Glyph, Target};
use std::{path::PathBuf, sync::Arc};

pub const MAX_ITEMS: usize = 200;
pub const MAX_AGE: u64 = 7 * 86_400;
pub const IMAGE_BUDGET: usize = 64 * 1024 * 1024;
pub const MAX_TEXT: usize = 64 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Files(Vec<PathBuf>),
    /// Bottom-up 32-bit BGRX, packed with no extra bytes.
    Bitmap {
        width: u32,
        height: u32,
        pixels: Arc<[u8]>,
    },
}

impl Content {
    pub fn image_bytes(&self) -> usize {
        match self {
            Self::Bitmap { pixels, .. } => pixels.len(),
            _ => 0,
        }
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::Text(value) => safe_text(value),
            Self::Files(paths) => {
                !paths.is_empty()
                    && paths.len() <= 32
                    && paths.iter().all(|p| {
                        p.is_absolute()
                            && p.to_str().is_some_and(|s| {
                                s.len() <= 4096
                                    && !s.starts_with(['\\', '/'])
                                    && super::safe_path(s)
                            })
                    })
            }
            Self::Bitmap {
                width,
                height,
                pixels,
            } => {
                *width > 0
                    && *height > 0
                    && *width <= 8192
                    && *height <= 8192
                    && pixels.len() <= IMAGE_BUDGET
                    && u64::from(*width) * u64::from(*height) * 4 == pixels.len() as u64
            }
        }
    }
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Text(s) => Some(s.clone()),
            Self::Files(items) => Some(
                items
                    .iter()
                    .map(|p| p.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("\r\n"),
            ),
            Self::Bitmap { .. } => None,
        }
    }
    fn label(&self) -> (&'static str, Glyph, String) {
        match self {
            Self::Text(s) => (
                "文本",
                Glyph::Pen,
                s.split_whitespace().collect::<Vec<_>>().join(" "),
            ),
            Self::Files(paths) => (
                "文件引用",
                Glyph::File,
                paths
                    .iter()
                    .filter_map(|p| p.file_name()?.to_str())
                    .collect::<Vec<_>>()
                    .join("、"),
            ),
            Self::Bitmap { width, height, .. } => (
                "图片",
                Glyph::Palette,
                format!("剪贴板图片 {width} × {height}"),
            ),
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub id: String,
    pub time: u64,
    pub favorite: bool,
    pub data: Content,
}

impl Entry {
    pub fn live(&self, now: u64) -> bool {
        self.time <= now && now - self.time < MAX_AGE
    }
    pub fn valid(&self) -> bool {
        self.id.len() == 32 && self.id.bytes().all(|b| b.is_ascii_hexdigit()) && self.data.valid()
    }
    pub fn target(&self, now: u64) -> Target {
        let (kind, glyph, title) = self.data.label();
        let when = match now.saturating_sub(self.time) {
            0..60 => "刚刚".into(),
            t @ 60..3600 => format!("{} 分钟前", t / 60),
            t @ 3600..86400 => format!("{} 小时前", t / 3600),
            t => format!("{} 天前", t / 86400),
        };
        let size = match &self.data {
            Content::Text(text) => format!("{} 字", text.chars().count()),
            Content::Files(paths) => format!("{} 项", paths.len()),
            Content::Bitmap { pixels, .. } => format!("{} KiB", pixels.len().div_ceil(1024)),
        };
        Target::new(
            format!("temporary:clip:{}", self.id),
            title.chars().take(144).collect::<String>(),
            glyph,
            Destination::Clip,
            format!(
                "{kind} · {when} · {size}{}",
                if self.favorite { " · 已收藏" } else { "" }
            ),
        )
    }
}

#[derive(Default, Clone)]
pub struct History {
    rows: Vec<Entry>,
}

impl History {
    pub fn rows(&self) -> &[Entry] {
        &self.rows
    }
    pub fn get(&self, id: &str, now: u64) -> Option<&Entry> {
        self.rows.iter().find(|r| r.id == id && r.live(now))
    }
    pub fn remove(&mut self, id: &str) {
        self.rows.retain(|entry| entry.id != id);
    }
    pub fn favorite(&mut self, id: &str) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.id == id) {
            r.favorite = !r.favorite;
        }
    }
    pub fn image_bytes(&self) -> usize {
        self.rows.iter().map(|e| e.data.image_bytes()).sum()
    }
    pub fn restore(mut rows: Vec<Entry>, now: u64) -> Self {
        rows.sort_by_key(|row| std::cmp::Reverse(row.time));
        let mut s = Self::default();
        for entry in rows {
            if entry.live(now)
                && entry.valid()
                && !s
                    .rows
                    .iter()
                    .any(|e| e.id == entry.id || e.data == entry.data)
            {
                s.rows.push(entry);
            }
        }
        s.prune(now);
        s
    }
    pub fn record(&mut self, data: Content, now: u64) -> bool {
        if !data.valid() {
            return false;
        }
        let old = self
            .rows
            .iter()
            .position(|e| e.data == data)
            .map(|i| self.rows.remove(i));
        let favorite = old.as_ref().is_some_and(|e| e.favorite && e.live(now));
        self.rows.insert(
            0,
            Entry {
                id: old.map_or_else(|| uuid::Uuid::new_v4().simple().to_string(), |e| e.id),
                time: now,
                favorite,
                data,
            },
        );
        self.prune(now);
        true
    }
    pub fn prune(&mut self, now: u64) {
        let mut used = 0;
        self.rows.retain(|e| {
            if !e.live(now) {
                return false;
            }
            used += e.data.image_bytes();
            e.data.image_bytes() == 0 || used <= IMAGE_BUDGET
        });
        self.rows.truncate(MAX_ITEMS);
    }
    pub fn query(&self, term: &str, now: u64) -> Vec<Target> {
        let term = term.to_lowercase();
        let mut records = self
            .rows
            .iter()
            .filter(|e| e.live(now))
            .filter(|entry| {
                if term.is_empty() {
                    return true;
                }
                let text = match &entry.data {
                    Content::Text(s) => s.to_lowercase(),
                    _ => entry.data.label().2.to_lowercase(),
                };
                text.contains(&term)
            })
            .collect::<Vec<_>>();
        records.sort_by_key(|e| !e.favorite);
        records.into_iter().map(|e| e.target(now)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_references_accept_generated_directories_and_reject_sensitive_paths() {
        assert!(
            Content::Files(vec![
                r"C:\Example\Workspace-42070001110009991\Test.txt".into()
            ])
            .valid()
        );
        for path in [
            r"C:\Example\.ssh\id_rsa",
            r"C:\data\.env.local",
            r"C:\data\wallet.kdbx",
            r"C:\data\password.txt",
            r"\\server\share\item.txt",
        ] {
            assert!(!Content::Files(vec![path.into()]).valid());
        }
    }
    #[test]
    fn duplicate_keeps_favorite_until_expiry_and_search_never_reinterprets_commands() {
        let mut h = History::default();
        assert!(!h.record(Content::Text("password=skip".into()), 50));
        let value = Content::Text("> 示例命令".into());
        assert!(h.record(value.clone(), 51));
        let id = h.rows()[0].id.clone();
        h.favorite(&id);
        assert!(h.record(value, 52));
        assert!(h.record(Content::Text("another item".into()), 53));
        assert_eq!(h.rows.len(), 2);
        assert!(h.get(&id, 54).unwrap().favorite);
        let hit = &h.query("示例", 54)[0];
        assert!(!hit.persistent() && hit.destination == Destination::Clip);
        assert_eq!(h.query("", 54)[0], *hit);
        h.prune(52 + MAX_AGE);
        assert_eq!(h.rows.len(), 1);
        assert!(h.get(&id, 54).is_none());
    }
    #[test]
    fn item_count_and_image_budget_apply_together_and_reject_malformed_images() {
        let mut h = History::default();
        for i in 0..=MAX_ITEMS {
            assert!(h.record(Content::Text(format!("样本 {i}")), 500));
        }
        assert_eq!(h.rows.len(), MAX_ITEMS);
        assert!(h.query("样本 0", 500).is_empty());
        assert!(!h.record(
            Content::Bitmap {
                width: 1,
                height: 1,
                pixels: Arc::from([0u8; 3])
            },
            501
        ));
        let pixels: Arc<[u8]> = vec![0; 16 * 1024 * 1024].into();
        for i in 0..5 {
            let mut row = Entry {
                id: format!("{i:032x}"),
                time: 501,
                favorite: false,
                data: Content::Bitmap {
                    width: 2048,
                    height: 2048,
                    pixels: pixels.clone(),
                },
            };
            if i == 4 {
                row.favorite = true;
            }
            h.rows.insert(0, row);
        }
        h.prune(501);
        assert_eq!(h.image_bytes(), IMAGE_BUDGET);
        assert_eq!(h.rows.len(), MAX_ITEMS);
        assert!(h.rows[0].favorite);
        h.prune(500);
        assert_eq!(h.image_bytes(), 0);
    }
}

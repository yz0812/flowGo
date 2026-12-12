//! Queries are evaluated only against an immutable, already-scoped view.
use super::{Entry, FileView, Phase};
use flowgo_core::{Ticket, index::Root};
use std::{
    fmt,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

mod syntax;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    All,
    Files,
    Folders,
    Code,
    Document,
    Archive,
    Program,
    Audio,
    Video,
    Image,
}
impl Category {
    pub fn includes(self, name: &str, e: &Entry) -> bool {
        if self == Self::All {
            return true;
        }
        if e.directory {
            return self == Self::Folders;
        }
        if self == Self::Files {
            return true;
        }
        let ext = Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let values = match self {
            Self::Code => {
                "rs toml json yaml yml md ini js ts jsx tsx vue go c cpp h cs java py html css sql"
            }
            Self::Document => "txt doc docx pdf md xls xlsx ppt pptx odt csv rtf",
            Self::Archive => "zip rar gz tar 7z bz2 xz",
            Self::Image => "jpg jpeg gif bmp webp png svg avif ico",
            Self::Video => "mp4 mov mkv avi webm m4v",
            Self::Audio => "mp3 wav flac m4a aac ogg",
            Self::Program => "exe com lnk msi",
            _ => return false,
        };
        values.split_whitespace().any(|x| x == ext)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Path,
    Size,
    Modified,
    Created,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub input: String,
    pub category: Category,
    pub root: Option<String>,
    pub sort: Sort,
    pub reverse: bool,
    pub offset: usize,
    pub limit: usize,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            input: String::new(),
            category: Category::All,
            root: None,
            sort: Sort::Name,
            reverse: false,
            offset: 0,
            limit: 250,
        }
    }
}
impl Request {
    /// Explicit launcher syntax keeps application lookups independent of the index.
    pub fn shortcut(input: &str) -> Option<Self> {
        let text = input.trim_start();
        let (category, input) = if text.starts_with('@') {
            (Category::All, text)
        } else {
            let (kind, rest) = text.split_once(' ')?;
            let filter = match kind.to_ascii_lowercase().as_str() {
                "f" => Category::Files,
                "d" => Category::Folders,
                "es" => Category::All,
                _ => return None,
            };
            (filter, rest)
        };
        Some(Self {
            input: input.into(),
            category,
            limit: 8,
            ..Default::default()
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub root: String,
    pub entry: Entry,
}
impl Hit {
    pub fn as_target(&self) -> flowgo_core::Target {
        use flowgo_core::{Destination, Glyph, Target};
        let (glyph, dest) = if self.entry.directory {
            (Glyph::Folder, Destination::Folder(self.path.clone()))
        } else {
            (Glyph::File, Destination::Document(self.path.clone()))
        };
        Target::new(
            format!("temporary:file:{}", self.path.display()),
            self.name(),
            glyph,
            dest,
            "",
        )
    }
    pub fn name(&self) -> &str {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("（名称不可显示）")
    }
}
#[derive(Clone, Default, Debug)]
pub struct Page {
    pub items: Vec<Hit>,
    pub total: usize,
    pub partial: bool,
    pub elapsed_ms: u128,
    pub revision: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Syntax(usize, &'static str),
    UnknownRoot,
    Unavailable,
    Cancelled,
    Limit,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(n, m) => write!(f, "第 {n} 个条件有误 · {m}"),
            Self::UnknownRoot => f.write_str("当前索引中没有这个目录或别名"),
            Self::Unavailable => f.write_str("指定目录尚未就绪或已离线"),
            Self::Cancelled => f.write_str("查询已取消"),
            Self::Limit => f.write_str("超出表达式长度、层数或分页限制"),
        }
    }
}
impl std::error::Error for Error {}

struct Match<'a> {
    root: &'a Root,
    path: &'a Path,
    entry: &'a Entry,
}
fn compare<T: Ord>(a: Option<T>, b: Option<T>, rev: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) if rev => b.cmp(&a),
        (Some(a), Some(b)) => a.cmp(&b),
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    }
}
impl FileView {
    pub fn search(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
    ) -> Result<Page, Error> {
        let start = Instant::now();
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        if !(1..=1000).contains(&request.limit) {
            return Err(Error::Limit);
        }
        let (alias, expr) = syntax::parse(&request.input, clock)?;
        let absolute = expr.needs_path();
        let mut hits = vec![];
        let mut roots = 0;
        let mut usable = 0;
        let mut partial = false;
        for range in &self.coverage {
            if alias
                .as_ref()
                .is_some_and(|a| *a != range.root.alias.to_lowercase())
                || request
                    .root
                    .as_ref()
                    .is_some_and(|id| *id != range.root.identity)
            {
                continue;
            }
            roots += 1;
            partial |= range.phase != Phase::Ready;
            if !range.visible() {
                continue;
            }
            usable += 1;
            for (path, entry) in range.entries.iter() {
                if !ticket.current() {
                    return Err(Error::Cancelled);
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    partial = true;
                    continue;
                };
                let full = absolute.then(|| range.root.path.join(path));
                if request.category.includes(name, entry)
                    && expr.test(name, full.as_deref().unwrap_or(path), entry)
                {
                    hits.push(Match {
                        root: &range.root,
                        path,
                        entry,
                    });
                }
            }
        }
        if roots == 0 {
            return Err(Error::UnknownRoot);
        }
        if usable == 0 {
            return Err(Error::Unavailable);
        }
        let cmp = |a: &Match<'_>, b: &Match<'_>| {
            let rev = request.reverse;
            let path = || {
                a.root
                    .path
                    .cmp(&b.root.path)
                    .then_with(|| a.path.cmp(b.path))
            };
            let primary = match request.sort {
                Sort::Name => compare(a.path.file_name(), b.path.file_name(), rev),
                Sort::Size => compare(
                    (!a.entry.directory).then_some(a.entry.size),
                    (!b.entry.directory).then_some(b.entry.size),
                    rev,
                ),
                Sort::Modified => compare(a.entry.modified, b.entry.modified, rev),
                Sort::Created => compare(a.entry.created, b.entry.created, rev),
                Sort::Path if rev => path().reverse(),
                Sort::Path => path(),
            };
            primary
                .then_with(path)
                .then_with(|| a.root.identity.cmp(&b.root.identity))
        };
        let total = hits.len();
        let first = request.offset.min(total);
        let end = first.saturating_add(request.limit).min(total);
        if end < total {
            hits.select_nth_unstable_by(end, cmp);
        }
        if first != 0 && first < end {
            hits[..end].select_nth_unstable_by(first, cmp);
        }
        let visible = &mut hits[first..end];
        visible.sort_unstable_by(cmp);
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        let items = visible
            .iter()
            .map(|m| Hit {
                root: m.root.identity.clone(),
                path: m.root.path.join(m.path),
                entry: m.entry.clone(),
            })
            .collect();
        Ok(Page {
            items,
            total,
            partial,
            revision: self.revision,
            elapsed_ms: start.elapsed().as_millis(),
        })
    }
}

#[cfg(test)]
mod tests;

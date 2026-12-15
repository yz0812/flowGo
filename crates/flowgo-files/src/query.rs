//! Entries come from a scoped snapshot. Explicit folder views also recheck
//! the live identities of the authorized root and current directory.
use super::{Entry, FileView, Phase};
use flowgo_core::{Ticket, index::Root};
use std::{
    fmt,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

pub(crate) mod fast;
mod suggest;
mod syntax;

use flowgo_core::index::Category::*;
pub use flowgo_core::index::{Category, Request, Sort};

fn includes(category: Category, name: &str, e: &Entry) -> bool {
    if category == All {
        return true;
    }
    if e.directory {
        return category == Folders;
    }
    if category == Files {
        return true;
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let values = match category {
        Code => "rs toml json yaml yml md ini js ts jsx tsx vue go c cpp h cs java py html css sql",
        Document => "txt doc docx pdf md xls xlsx ppt pptx odt csv rtf",
        Archive => "zip rar gz tar 7z bz2 xz",
        Image => "jpg jpeg gif bmp webp png svg avif ico",
        Video => "mp4 mov mkv avi webm m4v",
        Audio => "mp3 wav flac m4a aac ogg",
        Program => "exe com lnk msi",
        _ => return false,
    };
    values.split_whitespace().any(|x| x == ext)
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
        if let Some(page) = fast::search(self, request, clock, ticket) {
            return Ok(page);
        }
        self.search_filtered(request, clock, ticket, |_, _, _| Ok(true))
    }

    /// Additional caller policy is evaluated before aggregation, ordering and pagination.
    pub fn search_filtered(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut allow: impl FnMut(&Root, &Path, &Entry) -> Result<bool, Error>,
    ) -> Result<Page, Error> {
        self.ordered(request, clock, ticket, &mut allow, None)
    }

    /// Stream a single ordered snapshot. No page-by-page rescans or change to
    /// the public search limit. The caller refuses partial or changed scopes.
    pub fn visit_export(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut visit: impl FnMut(Hit) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.ordered(request, clock, ticket, |_, _, _| Ok(true), Some(&mut visit))
            .map(|_| ())
    }

    fn ordered(
        &self,
        request: &Request,
        clock: SystemTime,
        ticket: &Ticket,
        mut allow: impl FnMut(&Root, &Path, &Entry) -> Result<bool, Error>,
        mut export: Option<&mut dyn FnMut(Hit) -> Result<(), Error>>,
    ) -> Result<Page, Error> {
        let start = Instant::now();
        if !ticket.current() {
            return Err(Error::Cancelled);
        }
        if !(1..=2000).contains(&request.limit) {
            return Err(Error::Limit);
        }
        self.verify_folder(request)?;
        let (alias, expr) = syntax::parse(&request.input, clock)?;
        let today = chrono::DateTime::<chrono::Local>::from(clock).date_naive();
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
            let parent = request.folder.as_ref().map(|v| v.relative.as_path());
            let start_path = parent.unwrap_or_else(|| Path::new(""));
            for (path, entry) in range.entries.range::<Path, _>((
                std::ops::Bound::Excluded(start_path),
                std::ops::Bound::Unbounded,
            )) {
                if !ticket.current() {
                    return Err(Error::Cancelled);
                }
                if let Some(parent) = parent {
                    if !path.starts_with(parent) {
                        break;
                    }
                    if path.parent() != Some(parent) {
                        continue;
                    }
                }
                if entry.size < request.min_bytes {
                    continue;
                }
                if request.modified_days != 0
                    && !entry.modified.is_some_and(|t| {
                        let days = (today
                            - chrono::DateTime::<chrono::Local>::from(t).date_naive())
                        .num_days();
                        (0..i64::from(request.modified_days)).contains(&days)
                    })
                {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    partial = true;
                    continue;
                };
                let full = absolute.then(|| range.root.path.join(path));
                if includes(request.category, name, entry)
                    && expr.test(name, full.as_deref().unwrap_or(path), entry)
                    && allow(&range.root, path, entry)?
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
            if request.folder.is_some()
                && request.sort == Sort::Name
                && a.entry.directory != b.entry.directory
            {
                return b.entry.directory.cmp(&a.entry.directory);
            }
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
        if let Some(visit) = export.as_mut() {
            if partial {
                return Err(Error::Unavailable);
            }
            hits.sort_unstable_by(cmp);
            self.verify_folder(request)?;
            for m in hits {
                if !ticket.current() {
                    return Err(Error::Cancelled);
                }
                visit(Hit {
                    root: m.root.identity.clone(),
                    path: m.root.path.join(m.path),
                    entry: m.entry.clone(),
                })?;
            }
            return Ok(Page {
                total,
                revision: self.revision,
                ..Default::default()
            });
        }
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
        self.verify_folder(request)?;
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

pub struct NameFilter(syntax::Expr);
impl NameFilter {
    pub fn parse(text: &str, clock: SystemTime) -> Result<Self, Error> {
        let (alias, expression) = syntax::parse(text, clock)?;
        if alias.is_some() {
            return Err(Error::UnknownRoot);
        }
        Ok(Self(expression))
    }
    pub fn matches(&self, path: &Path, entry: &Entry) -> bool {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| self.0.test(name, path, entry))
    }
}

#[cfg(test)]
mod tests;

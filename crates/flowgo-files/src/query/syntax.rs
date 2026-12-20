use super::{Category, Error, Properties};
use crate::disk::{
    DiskSegment, collect_trigrams,
    format::{PARENT_TAG, collect_index_trigrams},
};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use pinyin::ToPinyin;
use regex::{Regex, RegexBuilder};
use std::{io, path::Path, time::SystemTime};

#[derive(Clone)]
pub(super) enum Expr {
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Not(Box<Expr>),
    Name(Regex, Vec<String>),
    Path(Regex, PathKeys),
    Absolute(String, PathKeys),
    Kind(Category),
    Extension(Vec<String>),
    Roman(String, bool),
    Size(u64, u64),
    Date(NaiveDate, NaiveDate, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BlockFilter {
    All,
    Empty,
    Blocks(Vec<u32>),
}

impl BlockFilter {
    /// Bound each worker's read buffer even on volumes with very long names.
    pub(super) fn runs(&self, blocks: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
        const RUN: usize = 4;
        let mut next = 0;
        std::iter::from_fn(move || match self {
            Self::Empty => None,
            Self::All => {
                let start = next;
                next = (start + RUN).min(blocks);
                (start < next).then_some(start..next)
            }
            Self::Blocks(ids) => {
                let first = *ids.get(next)? as usize;
                let mut n = 1;
                while n < RUN && ids.get(next + n).copied() == Some((first + n) as u32) {
                    n += 1;
                }
                next += n;
                Some(first..first + n)
            }
        })
    }
}

pub(super) fn intersect_sorted(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

fn union_sorted(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// A fragment can end in a directory as well as a file. Only components
/// followed by a separator are guaranteed to occur in a parent.
#[derive(Clone)]
pub(super) struct PathKeys {
    parents: Vec<u32>,
    last: Vec<u32>,
}

impl PathKeys {
    fn new(text: &str) -> Self {
        let mut keys = Self {
            parents: Vec::new(),
            last: Vec::new(),
        };
        let mut parts = text.rsplit('\\');
        let last = parts.next().unwrap_or_default();
        // Lowercasing and Unicode regex simple folding differ for some
        // scripts. Use only literal runs with predictable folding as hints.
        let collect = |part: &str, out: &mut Vec<u32>| {
            for run in part.split(|c: char| {
                matches!(c, '*' | '?') || !(c.is_ascii() || ('\u{4e00}'..='\u{9fff}').contains(&c))
            }) {
                collect_trigrams(run, out);
            }
        };
        collect(last, &mut keys.last);
        for part in parts {
            collect(part, &mut keys.parents);
        }
        for list in [&mut keys.parents, &mut keys.last] {
            list.sort_unstable();
            list.dedup();
            // Bound random reads even for long, pasted paths.
            list.truncate(32);
        }
        keys
    }

    fn plan(&self, segment: &DiskSegment, root: &Path) -> io::Result<BlockFilter> {
        if (self.parents.is_empty() && self.last.is_empty()) || !segment.has_parent_index()? {
            return Ok(BlockFilter::All);
        }
        // Segments contain paths relative to the root. A required literal
        // that already occurs in the root need not occur in the segment.
        let mut root_keys = Vec::new();
        collect_index_trigrams(&root.to_string_lossy(), &mut root_keys);
        let mut candidates: Option<Vec<u32>> = None;
        for (&tg, parent_only) in self
            .parents
            .iter()
            .map(|tg| (tg, true))
            .chain(self.last.iter().map(|tg| (tg, false)))
        {
            if root_keys.contains(&tg) {
                continue;
            }
            let dirs = segment.query_trigram_blocks_cached(tg | PARENT_TAG)?;
            let hits = if parent_only {
                dirs.to_vec()
            } else {
                union_sorted(&dirs, &segment.query_trigram_blocks_cached(tg)?)
            };
            let next = match candidates {
                None => hits,
                Some(prev) => intersect_sorted(&prev, &hits),
            };
            if next.is_empty() {
                return Ok(BlockFilter::Empty);
            }
            // Once only one block remains, decoding it is cheaper than
            // additional random posting reads. The regex verifies every hit.
            if next.len() == 1 {
                return Ok(BlockFilter::Blocks(next));
            }
            candidates = Some(next);
        }
        Ok(candidates.map_or(BlockFilter::All, BlockFilter::Blocks))
    }
}

pub(super) fn blocks_for_trigrams(
    segment: &DiskSegment,
    trigrams: &[u32],
) -> io::Result<BlockFilter> {
    if trigrams.is_empty() {
        return Ok(BlockFilter::All);
    }
    let mut current: Option<Vec<u32>> = None;
    for &tg in trigrams {
        let list = segment.query_trigram_blocks_cached(tg)?;
        if list.is_empty() {
            return Ok(BlockFilter::Empty);
        }
        current = Some(match current {
            None => list.to_vec(),
            Some(prev) => {
                let merged = intersect_sorted(&prev, &list);
                if merged.is_empty() {
                    return Ok(BlockFilter::Empty);
                }
                merged
            }
        });
    }
    Ok(current.map_or(BlockFilter::All, BlockFilter::Blocks))
}

impl Expr {
    pub(super) fn needs_path(&self) -> bool {
        match self {
            Self::Path(..) | Self::Absolute(..) => true,
            Self::Not(e) => e.needs_path(),
            Self::All(v) | Self::Any(v) => v.iter().any(Expr::needs_path),
            _ => false,
        }
    }
    pub(super) fn needs_meta(&self) -> bool {
        match self {
            Self::Size(..) | Self::Date(..) => true,
            Self::Not(e) => e.needs_meta(),
            Self::All(v) | Self::Any(v) => v.iter().any(Expr::needs_meta),
            _ => false,
        }
    }
    pub(super) fn plan_blocks(
        &self,
        segment: &DiskSegment,
        root: &Path,
    ) -> io::Result<BlockFilter> {
        match self {
            Self::Path(_, keys) => keys.plan(segment, root),
            Self::Absolute(path, keys) => {
                let bytes = root.as_os_str().as_encoded_bytes();
                if bytes.get(1) == Some(&b':')
                    && path.as_bytes().get(1) == Some(&b':')
                    && !bytes[0].eq_ignore_ascii_case(&path.as_bytes()[0])
                {
                    return Ok(BlockFilter::Empty);
                }
                keys.plan(segment, root)
            }
            Self::Name(_, literals) => {
                let mut tgs = Vec::new();
                for lit in literals {
                    collect_trigrams(lit, &mut tgs);
                }
                tgs.sort_unstable();
                tgs.dedup();
                blocks_for_trigrams(segment, &tgs)
            }
            Self::Extension(list) => {
                if list.is_empty() {
                    return Ok(BlockFilter::Empty);
                }
                let mut acc: Option<Vec<u32>> = None;
                for ext in list {
                    let dot_ext = format!(".{ext}");
                    let mut tgs = Vec::new();
                    collect_trigrams(&dot_ext, &mut tgs);
                    tgs.sort_unstable();
                    tgs.dedup();
                    match blocks_for_trigrams(segment, &tgs)? {
                        BlockFilter::All => return Ok(BlockFilter::All),
                        BlockFilter::Empty => {
                            acc.get_or_insert_with(Vec::new);
                        }
                        BlockFilter::Blocks(b) => {
                            acc = Some(match acc {
                                None => b,
                                Some(prev) => union_sorted(&prev, &b),
                            });
                        }
                    }
                }
                Ok(match acc {
                    Some(v) if v.is_empty() => BlockFilter::Empty,
                    Some(v) => BlockFilter::Blocks(v),
                    None => BlockFilter::Empty,
                })
            }
            Self::All(parts) => {
                let mut acc = BlockFilter::All;
                for part in parts {
                    match (acc, part.plan_blocks(segment, root)?) {
                        (BlockFilter::Empty, _) | (_, BlockFilter::Empty) => {
                            return Ok(BlockFilter::Empty);
                        }
                        (BlockFilter::All, other) | (other, BlockFilter::All) => acc = other,
                        (BlockFilter::Blocks(a), BlockFilter::Blocks(b)) => {
                            let merged = intersect_sorted(&a, &b);
                            if merged.is_empty() {
                                return Ok(BlockFilter::Empty);
                            }
                            acc = BlockFilter::Blocks(merged);
                        }
                    }
                }
                Ok(acc)
            }
            Self::Any(parts) => {
                let mut acc: Option<Vec<u32>> = None;
                for part in parts {
                    match part.plan_blocks(segment, root)? {
                        BlockFilter::All => return Ok(BlockFilter::All),
                        BlockFilter::Empty => {
                            acc.get_or_insert_with(Vec::new);
                        }
                        BlockFilter::Blocks(b) => {
                            acc = Some(match acc {
                                None => b,
                                Some(prev) => union_sorted(&prev, &b),
                            });
                        }
                    }
                }
                Ok(match acc {
                    Some(v) if v.is_empty() => BlockFilter::Empty,
                    Some(v) => BlockFilter::Blocks(v),
                    None => BlockFilter::Empty,
                })
            }
            _ => Ok(BlockFilter::All),
        }
    }
    pub(super) fn test(&self, name: &str, path: &Path, entry: Properties<'_>) -> bool {
        match self {
            Self::All(parts) => parts.iter().all(|e| e.test(name, path, entry)),
            Self::Any(parts) => parts.iter().any(|e| e.test(name, path, entry)),
            Self::Not(expr) => !expr.test(name, path, entry),
            Self::Name(re, _) => re.is_match(name),
            Self::Path(re, _) => re.is_match(&path.to_string_lossy()),
            Self::Absolute(prefix, _) => {
                // A trailing separator always scopes descendants. Without one,
                // a pasted full file path can also identify that file itself.
                let path = path.to_string_lossy();
                let folded;
                let candidate = if path.is_ascii() && !path.contains('/') {
                    path.as_ref()
                } else {
                    folded = path.replace('/', r"\").to_lowercase();
                    &folded
                };
                let bytes = candidate.as_bytes();
                bytes
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix.as_bytes()))
                    && (prefix.ends_with('\\')
                        || bytes.get(prefix.len()) == Some(&b'\\')
                        || (bytes.len() == prefix.len() && !entry.directory()))
            }
            Self::Kind(k) => super::includes(*k, name, entry),
            Self::Extension(list) => {
                // The extension of the key is the extension of its name.
                !entry.directory()
                    && Path::new(name)
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| {
                            if s.is_ascii() {
                                list.iter().any(|ext| ext.eq_ignore_ascii_case(s))
                            } else {
                                let lower = s.to_lowercase();
                                list.contains(&lower)
                            }
                        })
            }
            Self::Roman(term, initials) => {
                if name.is_ascii() {
                    // ASCII has no pinyin; romanizing only lowercases it.
                    return contains_ascii_lowercase(name, term);
                }
                thread_local! {
                    static ROMAN: std::cell::RefCell<String> = const {
                        std::cell::RefCell::new(String::new())
                    };
                }
                ROMAN.with_borrow_mut(|roman| {
                    roman.clear();
                    romanize(name, *initials, roman);
                    roman.contains(term.as_str())
                })
            }
            Self::Size(a, b) => !entry.directory() && (*a..=*b).contains(&entry.size()),
            Self::Date(a, b, created) => {
                let time = entry.date(*created);
                time.is_some_and(|t| (*a..=*b).contains(&DateTime::<Local>::from(t).date_naive()))
            }
        }
    }
}
/// `haystack.to_lowercase().contains(needle)` for an ASCII haystack.
fn contains_ascii_lowercase(haystack: &str, needle: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return true;
    }
    if !needle.is_ascii() || n.len() > h.len() {
        return false;
    }
    h.windows(n.len())
        .any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

pub(super) fn romanize(name: &str, initials: bool, output: &mut String) {
    for c in name.chars() {
        if let Some(py) = c.to_pinyin() {
            if initials {
                output.push(py.plain().as_bytes()[0] as char);
            } else {
                output.push_str(py.plain());
            }
        } else {
            output.extend(c.to_lowercase());
        }
    }
}

fn tokens(input: &str) -> Result<Vec<String>, Error> {
    if input.len() > 4096 || input.chars().any(char::is_control) {
        return Err(Error::Limit);
    }
    let mut result = vec![];
    let mut word = String::new();
    let mut quote = false;
    for c in input.chars() {
        if c == '"' {
            quote = !quote;
            continue;
        }
        if !quote
            && (c.is_whitespace()
                || c == '|'
                || (c == '!' && word.is_empty())
                || (matches!(c, '<' | '>') && !word.eq_ignore_ascii_case("size:")))
        {
            if !word.is_empty() {
                result.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                result.push(c.to_string());
            }
        } else {
            word.push(c);
        }
    }
    if quote {
        return Err(Error::Syntax(result.len() + 1, "双引号未闭合"));
    }
    if !word.is_empty() {
        result.push(word);
    }
    if result.len() > 96 {
        return Err(Error::Limit);
    }
    if result.is_empty() && !input.trim().is_empty() {
        return Err(Error::Syntax(1, "搜索词为空"));
    }
    Ok(result)
}

pub(super) fn parse(input: &str, clock: SystemTime) -> Result<(Option<String>, Expr), Error> {
    let parts = tokens(input)?;
    let alias = parts
        .first()
        .and_then(|s| s.strip_prefix('@'))
        .map(str::to_lowercase);
    if alias.as_ref().is_some_and(|s| s.is_empty()) {
        return Err(Error::Syntax(1, "请填写目录别名"));
    }
    let mut parser = Parser {
        parts: &parts,
        cursor: usize::from(alias.is_some()),
        today: DateTime::<Local>::from(clock).date_naive(),
    };
    if parser.cursor == parts.len() {
        return Ok((alias, Expr::All(vec![])));
    }
    let expr = parser.or(0)?;
    if parser.cursor != parts.len() {
        return Err(Error::Syntax(parser.cursor + 1, "多余的分组符号"));
    }
    Ok((alias, expr))
}

struct Parser<'a> {
    parts: &'a [String],
    cursor: usize,
    today: NaiveDate,
}
impl Parser<'_> {
    fn peek(&self) -> Option<&str> {
        self.parts.get(self.cursor).map(String::as_str)
    }
    fn or(&mut self, depth: usize) -> Result<Expr, Error> {
        if depth > 16 {
            return Err(Error::Limit);
        }
        let mut options = vec![];
        loop {
            let mut items = vec![];
            while !matches!(self.peek(), None | Some(">" | "|")) {
                let negate = self.peek() == Some("!");
                self.cursor += usize::from(negate);
                let idx = self.cursor;
                let Some(word) = self.parts.get(idx) else {
                    return Err(Error::Syntax(idx, "缺少排除条件"));
                };
                self.cursor += 1;
                let expr = match word.as_str() {
                    "<" => {
                        let nested = self.or(depth + 1)?;
                        if self.peek() != Some(">") {
                            return Err(Error::Syntax(idx + 1, "缺少结束分组符号"));
                        }
                        self.cursor += 1;
                        nested
                    }
                    ">" | "|" | "!" => return Err(Error::Syntax(idx + 1, "缺少条件")),
                    _ => predicate(word, self.today).map_err(|msg| Error::Syntax(idx + 1, msg))?,
                };
                items.push(if negate {
                    Expr::Not(Box::new(expr))
                } else {
                    expr
                });
            }
            if items.is_empty() {
                return Err(Error::Syntax(self.cursor + 1, "逻辑运算符缺少条件"));
            }
            options.push(Expr::All(items));
            if self.peek() != Some("|") {
                break;
            }
            self.cursor += 1;
        }
        Ok(Expr::Any(options))
    }
}

fn bytes(input: &str) -> Option<u64> {
    let suffix = input
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(input.len());
    let amount = input[..suffix].parse::<u64>().ok()?;
    let unit = match input[suffix..].to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "kb" | "k" => 1024,
        "mb" | "m" => 1024 * 1024,
        "gb" | "g" => 1024 * 1024 * 1024,
        _ => return None,
    };
    amount.checked_mul(unit)
}
fn size(input: &str) -> Option<(u64, u64)> {
    if let Some((a, b)) = input.split_once("..") {
        let (a, b) = (bytes(a)?, bytes(b)?);
        return (a <= b).then_some((a, b));
    }
    if let Some(n) = input.strip_prefix(">=") {
        return Some((bytes(n)?, u64::MAX));
    }
    if let Some(n) = input.strip_prefix("<=") {
        return Some((0, bytes(n)?));
    }
    if let Some(n) = input.strip_prefix('>') {
        return Some((bytes(n)?.checked_add(1)?, u64::MAX));
    }
    if let Some(n) = input.strip_prefix('<') {
        return Some((0, bytes(n)?.checked_sub(1)?));
    }
    let exact = bytes(input)?;
    Some((exact, exact))
}
fn dates(input: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    match input {
        "today" => Some((today, today)),
        "yesterday" => Some((today.pred_opt()?, today.pred_opt()?)),
        "lastweek" => {
            let monday =
                today.checked_sub_days(Days::new(today.weekday().num_days_from_monday().into()))?;
            Some((monday.checked_sub_days(Days::new(7))?, monday.pred_opt()?))
        }
        "last7days" => Some((today.checked_sub_days(Days::new(6))?, today)),
        _ => {
            let (from, to) = input.split_once("..").unwrap_or((input, input));
            let a = from.parse::<NaiveDate>().ok()?;
            let b = to.parse::<NaiveDate>().ok()?;
            (a <= b).then_some((a, b))
        }
    }
}

fn predicate(word: &str, today: NaiveDate) -> Result<Expr, &'static str> {
    if word.starts_with('@') {
        return Err("目录别名只能用在查询开头");
    }
    let drive = word.as_bytes().get(1) == Some(&b':')
        && word
            .as_bytes()
            .get(2)
            .is_some_and(|b| matches!(b, b'\\' | b'/'));
    let (prefix, term) = if drive {
        ("path", word)
    } else {
        word.split_once(':').unwrap_or(("", word))
    };
    let key = prefix.to_ascii_lowercase();
    let key = key.as_str();
    let kind = match key {
        "file" => Some(Category::Files),
        "folder" => Some(Category::Folders),
        "pic" => Some(Category::Image),
        "audio" => Some(Category::Audio),
        "video" => Some(Category::Video),
        "doc" => Some(Category::Document),
        "zip" => Some(Category::Archive),
        "exe" => Some(Category::Program),
        _ => None,
    };
    if let Some(k) = kind {
        if term.is_empty() {
            return Ok(Expr::Kind(k));
        }
        return Ok(Expr::All(vec![Expr::Kind(k), pattern(term, "")?]));
    }
    if term.is_empty() {
        return Err("缺少筛选值");
    }
    match key {
        "ext" => {
            let list = term.split(';').map(str::to_lowercase).collect::<Vec<_>>();
            if list
                .iter()
                .any(|x| x.is_empty() || x.contains(['*', '?', '\\', '/', ':', ' ']))
            {
                return Err("扩展名格式错误");
            }
            Ok(Expr::Extension(list))
        }
        "size" => size(term)
            .map(|(a, b)| Expr::Size(a, b))
            .ok_or("大小条件无效"),
        "dm" | "dc" => dates(&term.to_lowercase(), today)
            .map(|(a, b)| Expr::Date(a, b, key == "dc"))
            .ok_or("日期条件无效"),
        "py" | "pysx" => Ok(Expr::Roman(term.to_lowercase(), key == "pysx")),
        "content" | "ansicontent" | "utf8content" => Err("名称检索不读取正文，请改用受限文本搜索"),
        "" | "path" | "case" | "ww" | "wfn" | "regex" => pattern(term, key),
        _ => Err("无法识别筛选条件"),
    }
}

fn pattern(term: &str, mode: &str) -> Result<Expr, &'static str> {
    let regex = mode == "regex";
    let path = mode == "path" || (!regex && term.contains(['\\', '/']));
    let text = if path {
        term.replace('/', r"\")
    } else {
        term.to_owned()
    };
    if path && Path::new(&text).is_absolute() && !text.contains(['*', '?']) {
        if text.contains(r"\..\") {
            return Err("目录范围无效");
        }
        return Ok(Expr::Absolute(text.to_lowercase(), PathKeys::new(&text)));
    }
    let literals = if regex || path {
        Vec::new()
    } else {
        text.split(['*', '?'])
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect()
    };
    let wild = !regex && text.contains(['*', '?']);
    let mut expr = if regex {
        text.clone()
    } else {
        regex::escape(&text)
            .replace(r"\*", ".*")
            .replace(r"\?", ".")
    };
    if mode == "wfn" || (wild && !path) {
        expr = format!("^(?:{expr})$");
    }
    if mode == "ww" {
        expr = format!(r"\b(?:{expr})\b");
    }
    let re = RegexBuilder::new(&expr)
        .case_insensitive(!matches!(mode, "case" | "regex"))
        .size_limit(256 * 1024)
        .dfa_size_limit(256 * 1024)
        .nest_limit(32)
        .build()
        .map_err(|_| "模式错误或正则表达式过于复杂")?;
    Ok(if path {
        Expr::Path(re, PathKeys::new(&text))
    } else {
        Expr::Name(re, literals)
    })
}

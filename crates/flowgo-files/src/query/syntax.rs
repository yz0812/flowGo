use super::{
    Category, Error, Properties,
    patterns::{NamePattern, PathPattern, Steps, Text, plain_case},
};
use crate::disk::{
    DiskSegment, collect_trigrams,
    format::{PARENT_TAG, collect_index_trigrams},
    scan::{MAX_NEEDLES, Needles},
    zones::Zone,
};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime, TimeDelta, TimeZone};
use pinyin::ToPinyin;
use std::{
    fmt::Write,
    io,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(super) enum Expr {
    All(Vec<Expr>),
    Any(Vec<Expr>),
    Not(Box<Expr>),
    Name(Box<NamePattern>),
    Path(PathPattern, PathKeys),
    Absolute(String, PathKeys),
    Kind(Category),
    Extension(Vec<String>),
    Roman(String, bool),
    Size(u64, u64),
    Date(DayRange, bool),
}

/// Local calendar days as Unix seconds. A time zone lookup is a system call,
/// so only the two bounds are converted instead of the time of every row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DayRange {
    start: i64,
    /// Exclusive.
    end: i64,
}

impl DayRange {
    fn new(first: NaiveDate, last: NaiveDate) -> Self {
        Self {
            start: day_start(first),
            end: last.succ_opt().map_or(i64::MAX, day_start),
        }
    }

    /// The given number of days up to and including today.
    pub(super) fn recent(days: u32, clock: SystemTime) -> Self {
        let today = today(clock);
        let before = Days::new(u64::from(days.saturating_sub(1)));
        Self::new(
            today.checked_sub_days(before).unwrap_or(NaiveDate::MIN),
            today,
        )
    }

    pub(super) fn contains(self, time: SystemTime) -> bool {
        self.overlaps(time, time)
    }

    /// Whether some time between `first` and `last` can be in the range.
    pub(super) fn overlaps(self, first: SystemTime, last: SystemTime) -> bool {
        unix_seconds(first) < self.end && unix_seconds(last) >= self.start
    }
}

/// The first call in a process loads the time zone, which can take as long as
/// a whole search. Only ask when a condition needs it.
fn today(clock: SystemTime) -> NaiveDate {
    DateTime::<Local>::from(clock).date_naive()
}

/// Rounded down, also before 1970.
fn unix_seconds(time: SystemTime) -> i64 {
    let seconds = |d: Duration| i64::try_from(d.as_secs()).unwrap_or(i64::MAX);
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => seconds(after),
        Err(e) => -seconds(e.duration()) - i64::from(e.duration().subsec_nanos() != 0),
    }
}

fn day_start(day: NaiveDate) -> i64 {
    let midnight = day.and_time(NaiveTime::MIN);
    // A daylight saving change can skip midnight itself.
    (0..96)
        .find_map(|quarter| {
            Local
                .from_local_datetime(&(midnight + TimeDelta::minutes(quarter * 15)))
                .earliest()
        })
        .map_or_else(|| midnight.and_utc().timestamp(), |t| t.timestamp())
}

/// The part after the last dot, like `Path::extension`.
pub(super) fn extension(name: &[u8]) -> Option<&[u8]> {
    let dot = memchr::memrchr(b'.', name)?;
    (dot > 0 && name != b"..").then(|| &name[dot + 1..])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BlockFilter {
    All,
    Empty,
    Blocks(Vec<u32>),
}

impl BlockFilter {
    /// The blocks whose columns can hold a match. A block no scan has read
    /// the columns of can.
    pub(super) fn zoned(segment: &DiskSegment, may_match: impl Fn(&Zone) -> bool) -> Self {
        let blocks = segment.block_count();
        let ids: Vec<u32> = (0..blocks)
            .filter(|&id| segment.zone(id).is_none_or(&may_match))
            .map(|id| id as u32)
            .collect();
        match ids.len() {
            n if n == blocks => Self::All,
            0 => Self::Empty,
            _ => Self::Blocks(ids),
        }
    }

    pub(super) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Empty, _) | (_, Self::Empty) => Self::Empty,
            (Self::All, other) | (other, Self::All) => other,
            (Self::Blocks(a), Self::Blocks(b)) => {
                let both = intersect_sorted(&a, &b);
                if both.is_empty() {
                    Self::Empty
                } else {
                    Self::Blocks(both)
                }
            }
        }
    }

    /// The blocks that at least one filter selects.
    fn any(filters: impl Iterator<Item = io::Result<Self>>) -> io::Result<Self> {
        let mut any = Vec::new();
        for filter in filters {
            match filter? {
                Self::All => return Ok(Self::All),
                Self::Empty => (),
                Self::Blocks(ids) => any = union_sorted(&any, &ids),
            }
        }
        Ok(if any.is_empty() {
            Self::Empty
        } else {
            Self::Blocks(any)
        })
    }

    /// Runs of at most `longest` adjacent blocks, out of `blocks` in total.
    pub(super) fn runs(
        &self,
        blocks: usize,
        longest: usize,
    ) -> impl Iterator<Item = std::ops::Range<usize>> {
        let mut next = 0;
        std::iter::from_fn(move || match self {
            Self::Empty => None,
            Self::All => {
                let start = next;
                next = (start + longest).min(blocks);
                (start < next).then_some(start..next)
            }
            Self::Blocks(ids) => {
                let first = *ids.get(next)? as usize;
                let mut n = 1;
                while n < longest && ids.get(next + n).copied() == Some((first + n) as u32) {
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
            for run in part.split(|c: char| matches!(c, '*' | '?') || !plain_case(c)) {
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

fn blocks_for_text(segment: &DiskSegment, text: &str) -> io::Result<BlockFilter> {
    let mut trigrams = Vec::new();
    collect_trigrams(text, &mut trigrams);
    trigrams.sort_unstable();
    trigrams.dedup();
    blocks_for_trigrams(segment, &trigrams)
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
    /// The condition on a path as one for each of its names.
    pub(super) fn steps(&self) -> Option<Arc<Steps>> {
        match self {
            Self::Path(pattern, _) => pattern.steps.clone(),
            Self::Absolute(path, _) => Steps::below(path).map(Arc::new),
            _ => None,
        }
    }
    /// Whether only the text of a whole path tells if it matches.
    pub(super) fn needs_text(&self) -> bool {
        match self {
            Self::Path(..) | Self::Absolute(..) => self.steps().is_none(),
            Self::Not(e) => e.needs_text(),
            Self::All(v) | Self::Any(v) => v.iter().any(Expr::needs_text),
            _ => false,
        }
    }
    /// Whether a file and a directory with the same name can differ.
    pub(super) fn needs_kind(&self) -> bool {
        match self {
            Self::Kind(_) | Self::Extension(_) => true,
            Self::Not(e) => e.needs_kind(),
            Self::All(v) | Self::Any(v) => v.iter().any(Expr::needs_kind),
            _ => false,
        }
    }
    /// The same condition without needless parts. `All` of nothing matches
    /// everything, and `Any` of nothing does not match at all.
    pub(super) fn simplify(self) -> Self {
        let nothing = |e: &Self| matches!(e, Self::Any(v) if v.is_empty());
        let everything = |e: &Self| matches!(e, Self::All(v) if v.is_empty());
        let only = |mut parts: Vec<Self>, join: fn(Vec<Self>) -> Self| match parts.len() {
            1 => parts.remove(0),
            _ => join(parts),
        };
        match self {
            Self::All(parts) => {
                let mut all = Vec::new();
                for part in parts {
                    match part.simplify() {
                        Self::All(parts) => all.extend(parts),
                        part if nothing(&part) => return part,
                        part => all.push(part),
                    }
                }
                only(all, Self::All)
            }
            Self::Any(parts) => {
                let mut any = Vec::new();
                for part in parts {
                    match part.simplify() {
                        Self::Any(parts) => any.extend(parts),
                        part if everything(&part) => return part,
                        part => any.push(part),
                    }
                }
                only(any, Self::Any)
            }
            Self::Not(part) => match part.simplify() {
                Self::Not(part) => *part,
                part if nothing(&part) => Self::All(Vec::new()),
                part if everything(&part) => Self::Any(Vec::new()),
                part => Self::Not(Box::new(part)),
            },
            part => part,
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
    /// Whether no file can match.
    pub(super) fn only_folders(&self) -> bool {
        match self {
            Self::Kind(category) => *category == Category::Folders,
            Self::All(v) => v.iter().any(Expr::only_folders),
            Self::Any(v) => v.iter().all(Expr::only_folders),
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
            Self::Name(pattern) => {
                let mut acc = BlockFilter::All;
                for texts in &pattern.literals {
                    let texts = texts.iter().map(|text| blocks_for_text(segment, text));
                    acc = acc.and(BlockFilter::any(texts)?);
                    if acc == BlockFilter::Empty {
                        break;
                    }
                }
                Ok(acc)
            }
            Self::Extension(list) => BlockFilter::any(
                list.iter()
                    .map(|ext| blocks_for_text(segment, &format!(".{ext}"))),
            ),
            Self::All(parts) => {
                let mut acc = BlockFilter::All;
                for part in parts {
                    acc = acc.and(part.plan_blocks(segment, root)?);
                    if acc == BlockFilter::Empty {
                        break;
                    }
                }
                Ok(acc)
            }
            Self::Any(parts) => {
                BlockFilter::any(parts.iter().map(|part| part.plan_blocks(segment, root)))
            }
            Self::Size(..) | Self::Date(..) => {
                Ok(BlockFilter::zoned(segment, |zone| self.in_zone(zone)))
            }
            Self::Not(_) | Self::Kind(_) | Self::Roman(..) => Ok(BlockFilter::All),
        }
    }

    /// The blocks of the directories that all matches are in.
    pub(super) fn within(&self, segment: &DiskSegment, root: &Path) -> BlockFilter {
        match self {
            Self::Absolute(..) => self.plan_blocks(segment, root).unwrap_or(BlockFilter::All),
            Self::All(parts) => parts.iter().fold(BlockFilter::All, |all, part| {
                all.and(part.within(segment, root))
            }),
            _ => BlockFilter::All,
        }
    }

    /// Whether the columns of a block allow a match.
    pub(super) fn in_zone(&self, zone: &Zone) -> bool {
        match self {
            Self::Size(least, _) => zone.largest >= *least,
            Self::Date(days, created) => {
                zone.dated(*created, |first, last| days.overlaps(first, last))
            }
            _ => true,
        }
    }

    /// Text that differs between expressions with different matches.
    pub(super) fn write_key(&self, key: &mut String) {
        let mut list = |tag: char, parts: &[Self]| {
            key.push(tag);
            key.push('(');
            for part in parts {
                part.write_key(key);
            }
            key.push(')');
        };
        // Quoted text cannot be mistaken for what follows it.
        let _ = match self {
            Self::All(parts) => return list('&', parts),
            Self::Any(parts) => return list('|', parts),
            Self::Not(part) => return list('!', std::slice::from_ref(part)),
            Self::Name(p) => write!(key, "name{:?}", p.key()),
            Self::Path(p, _) => write!(key, "path{:?}", p.key()),
            Self::Absolute(prefix, _) => write!(key, "absolute{prefix:?}"),
            Self::Kind(kind) => write!(key, "{kind:?};"),
            Self::Extension(list) => write!(key, "extension{list:?}"),
            Self::Roman(term, initials) => write!(key, "roman{initials}{term:?}"),
            Self::Size(low, high) => write!(key, "size{low}-{high};"),
            Self::Date(days, created) => write!(key, "date{created}{days:?}"),
        };
    }

    /// Text that lets a scan skip names without looking at them.
    pub(super) fn needles(&self) -> Option<Needles> {
        let (literals, other_scripts) = self.required()?;
        Some(Needles::new(&literals, other_scripts))
    }

    /// Literals of which every match contains at least one, and whether names
    /// in other scripts can match without one.
    fn required(&self) -> Option<(Vec<Vec<u8>>, bool)> {
        match self {
            Self::Name(p) => {
                let list: Vec<_> = p.needles().map(<[u8]>::to_vec).collect();
                (!list.is_empty()).then_some((list, false))
            }
            Self::Extension(list) if list.len() <= MAX_NEEDLES => list
                .iter()
                .map(|ext| {
                    ext.chars()
                        .all(plain_case)
                        .then(|| format!(".{ext}").into_bytes())
                })
                .collect::<Option<Vec<_>>>()
                .filter(|list| !list.is_empty())
                .map(|list| (list, false)),
            Self::Roman(term, _) => Some((vec![term.clone().into_bytes()], true)),
            // The most selective one: fewest exceptions, then longest text.
            Self::All(parts) => parts
                .iter()
                .filter_map(Self::required)
                .max_by_key(|(list, other)| (!other, list.iter().map(Vec::len).min())),
            Self::Any(parts) => {
                let mut all = Vec::new();
                let mut other_scripts = false;
                for part in parts {
                    let (list, other) = part.required()?;
                    all.extend(list);
                    other_scripts |= other;
                }
                (1..=MAX_NEEDLES)
                    .contains(&all.len())
                    .then_some((all, other_scripts))
            }
            _ => None,
        }
    }

    /// Whether containing the only needle proves a match.
    pub(super) fn is_literal(&self) -> bool {
        match self {
            Self::Name(p) => p.exact,
            Self::All(v) | Self::Any(v) => matches!(v.as_slice(), [e] if e.is_literal()),
            _ => false,
        }
    }

    /// Decide from the columns and the bytes of the name alone, or without
    /// the name. `None` if that takes the whole test.
    pub(super) fn quick(&self, name: Option<Text<'_>>, entry: Properties<'_>) -> Option<bool> {
        match self {
            Self::All(parts) => {
                let mut known = Some(true);
                for part in parts {
                    match part.quick(name, entry) {
                        Some(true) => (),
                        Some(false) => return Some(false),
                        None => known = None,
                    }
                }
                known
            }
            Self::Any(parts) => {
                let mut known = Some(false);
                for part in parts {
                    match part.quick(name, entry) {
                        Some(false) => (),
                        Some(true) => return Some(true),
                        None => known = None,
                    }
                }
                known
            }
            Self::Not(expr) => expr.quick(name, entry).map(|known| !known),
            Self::Name(p) => p.quick(name?),
            Self::Kind(k) => Some(super::includes(*k, name?.lower, entry)),
            Self::Extension(list) => {
                if entry.directory() {
                    return Some(false);
                }
                let Some(ext) = extension(name?.lower) else {
                    return Some(false);
                };
                ext.is_ascii()
                    .then(|| list.iter().any(|x| x.as_bytes() == ext))
            }
            Self::Size(..) | Self::Date(..) => Some(self.column(entry)),
            Self::Path(..) | Self::Absolute(..) | Self::Roman(..) => None,
        }
    }

    pub(super) fn column(&self, entry: Properties<'_>) -> bool {
        match self {
            Self::Size(a, b) => !entry.directory() && (*a..=*b).contains(&entry.size()),
            Self::Date(days, created) => entry.date(*created).is_some_and(|t| days.contains(t)),
            _ => unreachable!("not a column"),
        }
    }

    pub(super) fn test(&self, name: &str, path: &Path, entry: Properties<'_>) -> bool {
        match self {
            Self::All(parts) => parts.iter().all(|e| e.test(name, path, entry)),
            Self::Any(parts) => parts.iter().any(|e| e.test(name, path, entry)),
            Self::Not(expr) => !expr.test(name, path, entry),
            Self::Name(p) => p.is_match(name),
            Self::Path(p, _) => p.is_match(&path.to_string_lossy()),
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
            Self::Kind(k) => super::includes(*k, name.as_bytes(), entry),
            Self::Extension(list) => {
                // The extension of the key is the extension of its name.
                !entry.directory()
                    && extension(name.as_bytes())
                        .and_then(|s| std::str::from_utf8(s).ok())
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
            Self::Size(..) | Self::Date(..) => self.column(entry),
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
        clock,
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
    clock: SystemTime,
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
                    _ => predicate(word, self.clock).map_err(|msg| Error::Syntax(idx + 1, msg))?,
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

fn predicate(word: &str, clock: SystemTime) -> Result<Expr, &'static str> {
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
        "dm" | "dc" => dates(&term.to_lowercase(), today(clock))
            .map(|(a, b)| Expr::Date(DayRange::new(a, b), key == "dc"))
            .ok_or("日期条件无效"),
        "py" | "pysx" => Ok(Expr::Roman(term.to_lowercase(), key == "pysx")),
        "content" | "ansicontent" | "utf8content" => Err("名称检索不读取正文，请改用受限文本搜索"),
        "" | "path" | "case" | "ww" | "wfn" | "regex" => pattern(term, key),
        _ => Err("无法识别筛选条件"),
    }
}

fn pattern(term: &str, mode: &str) -> Result<Expr, &'static str> {
    const COMPLEX: &str = "模式错误或正则表达式过于复杂";
    if mode == "regex" {
        let pattern = NamePattern::regex(term).ok_or(COMPLEX)?;
        return Ok(Expr::Name(Box::new(pattern)));
    }
    let path = mode == "path" || term.contains(['\\', '/']);
    let text = if path {
        term.replace('/', r"\")
    } else {
        term.to_owned()
    };
    let wild = text.contains(['*', '?']);
    if path && !wild && Path::new(&text).is_absolute() {
        if text.contains(r"\..\") {
            return Err("目录范围无效");
        }
        return Ok(Expr::Absolute(text.to_lowercase(), PathKeys::new(&text)));
    }
    if mode != "ww" && text.bytes().all(|b| b == b'*') {
        return Ok(Expr::All(Vec::new()));
    }
    let folds = mode != "case";
    if path {
        let pattern = match mode {
            "wfn" => PathPattern::between("^", &text, "$"),
            "ww" => PathPattern::between(r"\b", &text, r"\b"),
            _ => PathPattern::new(&text, folds),
        };
        return Ok(Expr::Path(pattern.ok_or(COMPLEX)?, PathKeys::new(&text)));
    }
    let pattern = if mode == "ww" {
        NamePattern::word(&text)
    } else {
        let open = !wild && mode != "wfn";
        NamePattern::text(&text, (open, open), folds)
    };
    Ok(Expr::Name(Box::new(pattern.ok_or(COMPLEX)?)))
}

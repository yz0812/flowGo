//! Text conditions on names and paths. Plain text and wildcards are compared
//! as bytes. The regular expression that defines what matches only decides
//! about the few names whose case does not fold byte by byte.
use super::literals;
use crate::disk::scan::Needles;
use memchr::memmem::Finder;
use regex::{Regex, RegexBuilder};
use std::{
    cell::RefCell,
    cmp::Reverse,
    sync::{Arc, OnceLock},
};

/// Longer text is compiled at once, because it can exceed the limits.
const SHORT: usize = 64;
/// One bit each, and some to spare.
const MAX_STEPS: usize = 32;

/// A name and the same in ASCII lower case.
#[derive(Clone, Copy)]
pub(super) struct Text<'a> {
    pub raw: &'a [u8],
    pub lower: &'a [u8],
}

impl Text<'_> {
    pub fn with<T>(name: &str, f: impl FnOnce(Text<'_>) -> T) -> T {
        thread_local! {
            static LOWER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        }
        LOWER.with_borrow_mut(|lower| {
            lower.clear();
            lower.extend_from_slice(name.as_bytes());
            lower.make_ascii_lowercase();
            f(Text {
                raw: name.as_bytes(),
                lower,
            })
        })
    }
}

/// The longest run whose case folding is plain ASCII lowering, or that has
/// no case at all. Split the original text: lowering it first can turn one
/// letter into an ASCII one plus a mark that no matching name contains.
fn longest_run(text: &str) -> Option<String> {
    text.split(|c: char| matches!(c, '*' | '?') || !plain_case(c))
        .max_by_key(|run| run.len())
        .filter(|run| !run.is_empty())
        .map(str::to_ascii_lowercase)
}

pub(super) fn plain_case(c: char) -> bool {
    c.is_ascii() || ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// A regular expression that is compiled when it is first needed. Threads
/// wait for each other's scratch space, so that each should have a clone.
#[derive(Clone)]
pub(super) struct Pattern {
    text: String,
    /// Ignores case.
    folds: bool,
    regex: OnceLock<Option<Regex>>,
}

impl Pattern {
    /// `text` is `length` bytes long without what has been put around it.
    fn new(text: String, folds: bool, length: usize) -> Option<Self> {
        let pattern = Self {
            text,
            folds,
            regex: OnceLock::new(),
        };
        (length <= SHORT || pattern.regex().is_some()).then_some(pattern)
    }

    /// `None` if it is not valid or too complex.
    fn regex(&self) -> Option<&Regex> {
        let compile = || {
            RegexBuilder::new(&self.text)
                .case_insensitive(self.folds)
                .size_limit(256 * 1024)
                .dfa_size_limit(256 * 1024)
                .nest_limit(32)
                .build()
                .ok()
        };
        self.regex.get_or_init(compile).as_ref()
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.regex().is_some_and(|regex| regex.is_match(text))
    }

    /// Tells patterns apart.
    pub fn key(&self) -> (bool, &str) {
        (self.folds, &self.text)
    }
}

/// Text in which `*` stands for any characters and `?` for a single one.
#[derive(Clone)]
struct Glob {
    /// The name starts with this.
    first: Vec<u8>,
    /// Then contains these, one after the other.
    middle: Vec<(Vec<u8>, Finder<'static>)>,
    /// And ends with this. Without it, `first` is the whole name.
    last: Option<Vec<u8>>,
    /// Compares the lowered name.
    folds: bool,
    /// Case folding also equates `ſ` with `s` and the Kelvin sign with `k`.
    more_cases: bool,
    /// Wildcards do not match line breaks.
    wild: bool,
}

/// Where in `name` the text ends that `part` describes, if it starts with it.
fn starts(name: &[u8], part: &[u8]) -> Option<usize> {
    let mut at = 0;
    for &wanted in part {
        let byte = *name.get(at)?;
        at += match wanted {
            b'?' => match byte {
                0xf0.. => 4,
                0xe0.. => 3,
                0xc0.. => 2,
                _ => 1,
            },
            _ if wanted == byte => 1,
            _ => return None,
        };
    }
    Some(at)
}

/// Where in `name` the text starts that `part` describes, if it ends with it.
fn ends(name: &[u8], part: &[u8]) -> Option<usize> {
    let mut at = name.len();
    for &wanted in part.iter().rev() {
        at = at.checked_sub(1)?;
        if wanted == b'?' {
            while matches!(name[at], 0x80..0xc0) {
                at = at.checked_sub(1)?;
            }
        } else if wanted != name[at] {
            return None;
        }
    }
    Some(at)
}

impl Glob {
    /// `open`: anything can come before and after the text. `None` if that
    /// takes the regular expression.
    fn new(text: &str, open: (bool, bool), folds: bool) -> Option<Self> {
        if folds && !text.chars().all(plain_case) {
            return None;
        }
        let mut text = text.to_owned();
        let wild = text.contains(['*', '?']);
        if folds {
            text.make_ascii_lowercase();
        }
        let mut parts: Vec<Vec<u8>> = text.split('*').map(|part| part.into()).collect();
        if open.0 {
            parts.insert(0, Vec::new());
        }
        if open.1 {
            parts.push(Vec::new());
        }
        let first = parts.remove(0);
        let last = parts.pop();
        parts.retain(|part| !part.is_empty());
        Some(Self {
            first,
            middle: parts
                .into_iter()
                .map(|part| {
                    let finder = Finder::new(&part).into_owned();
                    (part, finder)
                })
                .collect(),
            last,
            folds,
            more_cases: folds && text.contains(['s', 'k']),
            wild,
        })
    }

    fn matches(&self, name: &[u8]) -> bool {
        let Some(start) = starts(name, &self.first) else {
            return false;
        };
        let mut rest = &name[start..];
        let Some(last) = &self.last else {
            return rest.is_empty();
        };
        let Some(end) = ends(rest, last) else {
            return false;
        };
        rest = &rest[..end];
        // The first place where a part fits leaves the most for the others.
        self.middle.iter().all(|(part, finder)| {
            let found = if part.contains(&b'?') {
                (0..rest.len())
                    .filter(|&at| !matches!(rest[at], 0x80..0xc0))
                    .find_map(|at| Some(at + starts(&rest[at..], part)?))
            } else {
                finder.find(rest).map(|at| at + part.len())
            };
            found.is_some_and(|end| {
                rest = &rest[end..];
                true
            })
        })
    }

    /// `None` if that takes the regular expression.
    fn quick(&self, name: Text<'_>) -> Option<bool> {
        if self.matches(if self.folds { name.lower } else { name.raw }) {
            return (!self.wild || memchr::memchr(b'\n', name.raw).is_none()).then_some(true);
        }
        let more = |mark: &str| memchr::memmem::find(name.raw, mark.as_bytes()).is_some();
        let unsure = self.more_cases && !name.raw.is_ascii() && (more("ſ") || more("\u{212a}"));
        (!unsure).then_some(false)
    }
}

/// `text` as a regular expression.
fn escape(text: &str) -> String {
    regex::escape(text).replace(r"\*", ".*").replace(r"\?", ".")
}

#[derive(Clone)]
pub(super) struct NamePattern {
    regex: Pattern,
    glob: Option<Glob>,
    /// Every match contains a text of each list. Select the blocks to read.
    pub literals: Vec<Vec<String>>,
    /// Every match contains one of these, in ASCII lower case.
    needles: Vec<Finder<'static>>,
    /// The needle is the whole pattern: a name containing it matches.
    pub exact: bool,
}

impl NamePattern {
    /// `open`: anything can come before and after the text. `None` if the
    /// text is too complex.
    pub fn text(text: &str, open: (bool, bool), folds: bool) -> Option<Self> {
        let glob = Glob::new(text, open, folds);
        // Without it, most names take the regular expression.
        let length = glob.as_ref().map_or(usize::MAX, |_| text.len());
        let start = if open.0 { "" } else { "^" };
        let end = if open.1 { "" } else { "$" };
        let literals = text.split(['*', '?']).filter(|part| !part.is_empty());
        let needle = longest_run(text);
        Some(Self {
            regex: Pattern::new(format!("{start}(?:{}){end}", escape(text)), folds, length)?,
            glob,
            literals: literals.map(|part| vec![part.to_lowercase()]).collect(),
            exact: open == (true, true)
                && folds
                && needle.as_ref().is_some_and(|n| n.len() == text.len()),
            needles: needle.iter().map(|n| Finder::new(n).into_owned()).collect(),
        })
    }

    /// Text between word boundaries.
    pub fn word(text: &str) -> Option<Self> {
        let open = !text.contains(['*', '?']);
        let whole = Self::text(text, (open, open), true)?;
        Some(Self {
            regex: Pattern::new(format!(r"\b{}\b", whole.regex.text), true, usize::MAX)?,
            glob: None,
            exact: false,
            ..whole
        })
    }

    pub fn regex(text: &str) -> Option<Self> {
        let regex = Pattern::new(text.to_owned(), false, usize::MAX)?;
        let literals = literals::required(text);
        // The most selective list: longest texts, then fewest searches.
        let needles = literals
            .iter()
            .max_by_key(|list| (list.iter().map(String::len).min(), Reverse(list.len())))
            .into_iter()
            .flatten()
            .map(|n| Finder::new(n).into_owned())
            .collect();
        Some(Self {
            regex,
            glob: None,
            literals,
            needles,
            exact: false,
        })
    }

    /// Tells patterns apart.
    pub fn key(&self) -> (bool, &str) {
        self.regex.key()
    }

    pub fn needles(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.needles.iter().map(Finder::needle)
    }

    /// `None` if that takes the regular expression.
    pub fn quick(&self, name: Text<'_>) -> Option<bool> {
        if let Some(glob) = &self.glob {
            return glob.quick(name);
        }
        let missing = !self.needles.is_empty()
            && name.lower.is_ascii()
            && self.needles.iter().all(|n| n.find(name.lower).is_none());
        missing.then_some(false)
    }

    pub fn is_match(&self, name: &str) -> bool {
        let known = self
            .glob
            .as_ref()
            .and_then(|_| Text::with(name, |name| self.quick(name)));
        known.unwrap_or_else(|| self.regex.is_match(name))
    }
}

/// A condition on one component of a path.
#[derive(Clone)]
pub(super) enum Step {
    Name(Box<NamePattern>),
    /// Exactly this text, which is in lower case.
    Equals(String),
}

impl Step {
    pub fn quick(&self, name: Text<'_>) -> Option<bool> {
        match self {
            Self::Name(pattern) => pattern.quick(name),
            Self::Equals(text) if name.lower == text.as_bytes() => Some(true),
            Self::Equals(_) => name.raw.is_ascii().then_some(false),
        }
    }

    pub fn is_match(&self, name: &str) -> bool {
        match self {
            Self::Name(pattern) => pattern.is_match(name),
            Self::Equals(text) => name.to_lowercase() == *text,
        }
    }

    pub fn needles(&self) -> Option<Needles> {
        match self {
            Self::Name(pattern) => {
                let needles: Vec<_> = pattern.needles().collect();
                (!needles.is_empty()).then(|| Needles::new(&needles, false))
            }
            // Lowering can turn other letters into ASCII.
            Self::Equals(text) => {
                let plain = !text.is_empty() && text.chars().all(plain_case);
                plain.then(|| Needles::new(&[text], true))
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct PathPattern {
    regex: Pattern,
    /// The same condition for one name after the other.
    pub steps: Option<Arc<Steps>>,
}

impl PathPattern {
    /// Paths that contain the text. `None` if it is too complex.
    pub fn new(text: &str, folds: bool) -> Option<Self> {
        let steps = if text.contains(['*', '?']) {
            None
        } else {
            Steps::within(text, folds).map(Arc::new)
        };
        let length = steps.as_ref().map_or(usize::MAX, |_| text.len());
        Some(Self {
            regex: Pattern::new(escape(text), folds, length)?,
            steps,
        })
    }

    /// The same with something in front of the text and behind it.
    pub fn between(start: &str, text: &str, end: &str) -> Option<Self> {
        let regex = format!("{start}(?:{}){end}", escape(text));
        Some(Self {
            regex: Pattern::new(regex, true, usize::MAX)?,
            steps: None,
        })
    }

    pub fn is_match(&self, path: &str) -> bool {
        self.regex.is_match(path)
    }

    /// Tells patterns apart.
    pub fn key(&self) -> (bool, &str) {
        self.regex.key()
    }
}

/// Text in a path without wildcards, cut at the separators. Whether a path
/// contains it follows from its last name and what its parent has matched.
#[derive(Clone)]
pub(super) struct Steps {
    /// `None` matches every name.
    pub names: Vec<Option<Step>>,
    /// The path starts with the text. Otherwise it is anywhere in it.
    anchored: bool,
    /// With `anchored`, a file can be the text itself. It otherwise is the
    /// path of a directory that the matches are in.
    pub file: bool,
}

/// The names up to a component have matched the text.
const DONE: u64 = 1 << 63;

impl Steps {
    /// Paths that contain the text.
    pub fn within(text: &str, folds: bool) -> Option<Self> {
        let parts: Vec<_> = text.split('\\').collect();
        let last = parts.len() - 1;
        if last >= MAX_STEPS {
            return None;
        }
        let names = parts.iter().enumerate().map(|(i, part)| {
            // The text can start in a name and end in one.
            let open = (i == 0, i == last);
            if part.is_empty() && (open.0 || open.1) {
                return Some(None);
            }
            let name = NamePattern::text(part, open, folds)?;
            Some(Some(Step::Name(Box::new(name))))
        });
        Some(Self {
            names: names.collect::<Option<_>>()?,
            anchored: false,
            file: true,
        })
    }

    /// Paths below this one, or the file with this path. In lower case.
    pub fn below(path: &str) -> Option<Self> {
        let folder = path.strip_suffix('\\');
        let parts = folder.unwrap_or(path).split('\\');
        let names: Vec<_> = parts
            .map(|part| Some(Step::Equals(part.to_owned())))
            .collect();
        (names.len() <= MAX_STEPS).then_some(Self {
            names,
            anchored: true,
            file: folder.is_none(),
        })
    }

    /// The state before the first component.
    pub fn start(&self) -> u64 {
        u64::from(self.anchored)
    }

    /// Whether `names[at]` only has to match directories.
    pub fn folders(&self, at: usize) -> bool {
        at + 1 < self.names.len() || !self.file
    }

    /// One bit for each of `names` that matches this one.
    pub fn hits(&self, name: &str) -> u64 {
        let hit = |step: &Option<Step>| step.as_ref().is_none_or(|step| step.is_match(name));
        let hits = self.names.iter().map(hit).enumerate();
        hits.fold(0, |all, (i, hit)| all | u64::from(hit) << i)
    }

    /// The state after a component, given that of its parent and one bit for
    /// each of `names` that matches it.
    pub fn next(&self, parent: u64, hits: u64) -> u64 {
        if parent & DONE != 0 {
            return DONE;
        }
        // Bit `n`: the last `n + 1` components match as many names. When
        // anchored, the first `n` ones do.
        let (reached, whole) = if self.anchored {
            ((parent & hits) << 1, self.names.len())
        } else {
            (((parent << 1) | 1) & hits, self.names.len() - 1)
        };
        reached | (((reached >> whole) & 1) * DONE)
    }

    /// `matches` for a file, given the state of its parent and whether its
    /// name matches the last one.
    pub fn file_matches(&self, parent: u64, last: impl FnOnce() -> bool) -> bool {
        let before = if self.anchored {
            parent * u64::from(self.file)
        } else {
            (parent << 1) | 1
        };
        parent & DONE != 0 || (before >> (self.names.len() - 1) & 1 != 0 && last())
    }

    /// Whether a path matches, given its state and that of its parent.
    pub fn matches(&self, parent: u64, state: u64, directory: bool) -> bool {
        let own = !self.anchored || (self.file && !directory);
        (if own { state } else { parent }) & DONE != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[&str] = &[
        "",
        "a",
        "b",
        "ab",
        "aab",
        "abab",
        "a.b",
        ".a",
        "a.",
        "A.TXT",
        "main.rs",
        "MAIN.RS",
        "main.rs.bak",
        "ſkin",
        "skin",
        "SKIN.k",
        "\u{212a}it",
        "kit",
        "É.txt",
        "é",
        "e",
        "报告",
        "报告.txt",
        "报a告",
        "İma",
        "ima",
        "ß",
        "a\nb",
        "\n",
        "ab\n",
        "ＭＡＩＮ",
        "𝒳a",
        "a𝒳b",
        "?",
        "*",
        "axxbxxc",
        "abcabc",
        "aXbXc",
        "s",
        "ſ",
        "k",
        "s.s",
        "ſ.ſ",
    ];

    #[test]
    fn bytes_and_regular_expressions_agree() {
        for text in [
            "a",
            "A",
            "ab",
            "s",
            "k",
            "skin",
            "a*b",
            "*a",
            "a*",
            "*a*",
            "?",
            "??",
            "???",
            "?*",
            "*?",
            "*?b",
            "a?b",
            "a??b",
            "*.txt",
            "?.txt",
            "??.*",
            "*.*",
            "a*b*c",
            "*b*b*",
            "*ab*ab",
            "*?a?*",
            "报?",
            "报*",
            "?告",
            "*报?告*",
            "s*n",
            "?kin",
            "*k",
            "*s*",
            "é",
            "É*",
            "ß",
            "main.rs",
            "*.rs*",
            "**",
            "a**b",
            "*??*",
        ] {
            for open in [(true, true), (false, false), (true, false), (false, true)] {
                for folds in [false, true] {
                    let pattern = NamePattern::text(text, open, folds).unwrap();
                    for name in NAMES {
                        let expected = pattern.regex.is_match(name);
                        let what = format!("{text:?} {open:?} {folds} {name:?}");
                        assert_eq!(pattern.is_match(name), expected, "{what}");
                        let known = Text::with(name, |name| pattern.quick(name));
                        assert!(known.is_none_or(|known| known == expected), "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn steps_find_text_across_components() {
        let paths = [
            r"C:\a",
            r"C:\a\b",
            r"C:\a\b\c.txt",
            r"C:\ab\b\c",
            r"C:\x\a\b\a\bc",
            r"C:\xa\bx",
            r"C:\a\a\a\b",
            r"C:\src\main.rs",
            r"C:\ſrc\main",
            r"C:\项目\报告\a",
            r"C:\É\é",
            r"C:\b",
            r"C:\a\b\",
            r"C:\kit\\x",
            r"C:\\a",
        ];
        for text in [
            "a",
            "b",
            "c:",
            r"a\b",
            r"a\b\c",
            r"\a",
            r"a\",
            r"\",
            r"\a\",
            r"a\a\b",
            r"c:\a",
            r"c:\a\",
            r"c:\",
            "c:",
            r"c:\src\main.rs",
            r"src\m",
            r"目\报",
            r"é\é",
            r"\\a",
            r"c:\kit\\x",
            r"c:\é",
            r"C:\A\B",
            r"t\\",
            "zz",
        ] {
            for anchored in [false, true] {
                let steps = if anchored {
                    Steps::below(&text.to_lowercase()).unwrap()
                } else {
                    Steps::within(text, true).unwrap()
                };
                let regex = Pattern::new(regex::escape(text), true, 0).unwrap();
                for path in paths {
                    for directory in [false, true] {
                        let (mut parent, mut state) = (0, steps.start());
                        let mut last = "";
                        for name in path.split('\\') {
                            last = name;
                            (parent, state) = (state, steps.next(state, steps.hits(name)));
                        }
                        let expected = if anchored {
                            let (path, text) = (path.to_lowercase(), text.to_lowercase());
                            path.strip_prefix(&text).is_some_and(|rest| {
                                text.ends_with('\\')
                                    || rest.starts_with('\\')
                                    || (rest.is_empty() && !directory)
                            })
                        } else {
                            regex.is_match(path)
                        };
                        let found = steps.matches(parent, state, directory);
                        assert_eq!(found, expected, "{text} {anchored} {path} {directory}");
                        if !directory {
                            let last = steps.hits(last) >> (steps.names.len() - 1) != 0;
                            assert_eq!(steps.file_matches(parent, || last), found);
                        }
                    }
                }
            }
        }
    }
}

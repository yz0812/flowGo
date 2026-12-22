//! Walk the rows of a raw block without decoding the ones that cannot match.
//! Names lie back to back inside a block, so one substring search over the
//! whole block replaces a test per name. Row headers are always followed, both
//! to know which name a hit belongs to and to reject damaged blocks.
use super::format::{BLOCK_SIZE, COMP_UTF8, COMP_WIDE, ROW_FLAG_DIRECTORY, decode_component};
use memchr::memmem::{self, Finder};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    io,
    ops::{ControlFlow, Range},
    path::{Path, PathBuf},
};

/// More searches per block cost more than looking at each name.
pub(crate) const MAX_NEEDLES: usize = 4;

/// Literals of which every matching name contains at least one, in ASCII
/// lower case.
#[derive(Clone)]
pub(crate) struct Needles {
    finders: Vec<Finder<'static>>,
    /// Names outside ASCII can match without containing a literal.
    other_scripts: bool,
    /// Case folding also equates `ſ` with `s` and the Kelvin sign with `k`.
    folds: bool,
}

impl Needles {
    pub fn new<T: AsRef<[u8]>>(literals: &[T], other_scripts: bool) -> Self {
        debug_assert!((1..=MAX_NEEDLES).contains(&literals.len()));
        Self {
            finders: literals
                .iter()
                .map(|n| Finder::new(n.as_ref()).into_owned())
                .collect(),
            other_scripts,
            folds: literals
                .iter()
                .any(|n| n.as_ref().iter().any(|b| matches!(b, b's' | b'k'))),
        }
    }

    pub fn finders(&self) -> &[Finder<'static>] {
        &self.finders
    }

    /// Whether names outside ASCII among these could match without a hit.
    pub fn check_other_scripts(&self, raw: &[u8]) -> bool {
        self.other_scripts
            || (self.folds
                && (memmem::find(raw, "ſ".as_bytes()).is_some()
                    || memmem::find(raw, "\u{212a}".as_bytes()).is_some()))
    }
}

/// The next occurrence of each needle, only ever moving forward.
struct Hits<'a> {
    needles: &'a Needles,
    lower: &'a [u8],
    next: [usize; MAX_NEEDLES],
}

impl Hits<'_> {
    fn within(&mut self, name: &Range<usize>) -> bool {
        self.needles
            .finders
            .iter()
            .zip(&mut self.next)
            .any(|(finder, next)| {
                if *next < name.start {
                    *next = finder
                        .find(&self.lower[name.start..])
                        .map_or(usize::MAX, |n| name.start + n);
                }
                // Hits in row headers or in parent names are outside.
                name.end
                    .checked_sub(finder.needle().len())
                    .is_some_and(|last| *next <= last)
            })
    }
}

#[derive(Clone, Copy)]
struct Component {
    start: u32,
    end: u32,
    /// Not valid Unicode; stored as UTF-16 units.
    wide: bool,
}

impl Component {
    fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }

    fn decode(self, raw: &[u8]) -> io::Result<Cow<'_, OsStr>> {
        // The flag and the length precede the name.
        let mut pos = self.start as usize - 3;
        let mut wide = OsString::new();
        Ok(match decode_component(raw, &mut pos, &mut wide)? {
            Some(text) => Cow::Borrowed(OsStr::new(text)),
            None => Cow::Owned(wide),
        })
    }
}

/// The path built last. Siblings keep the ancestors they share.
#[derive(Default)]
struct PathText {
    text: String,
    ends: Vec<usize>,
    wide: PathBuf,
}

pub(crate) struct Row<'a> {
    pub row_id: u32,
    pub directory: bool,
    /// The name contains a needle. Rows without one are only passed on if
    /// they could match anyway.
    pub hit: bool,
    /// The path is the one of an ancestor in the row before it, or of that
    /// row itself, plus this name.
    pub nested: bool,
    raw: &'a [u8],
    lower: &'a [u8],
    components: &'a [Component],
    path: &'a mut PathText,
}

impl<'a> Row<'a> {
    fn last(&self) -> Component {
        *self.components.last().expect("a row has a name")
    }

    pub fn depth(&self) -> usize {
        self.components.len()
    }

    /// The name cannot be matched as text.
    pub fn wide(&self) -> bool {
        self.last().wide
    }

    /// UTF-8 bytes of the name. Meaningless for a wide name.
    pub fn bytes(&self) -> &'a [u8] {
        &self.raw[self.last().range()]
    }

    /// `bytes` in ASCII lower case.
    pub fn lower(&self) -> &'a [u8] {
        &self.lower[self.last().range()]
    }

    pub fn text(&self) -> io::Result<Option<&'a str>> {
        if self.wide() {
            return Ok(None);
        }
        std::str::from_utf8(self.bytes())
            .map(Some)
            .map_err(|_| io::ErrorKind::InvalidData.into())
    }

    pub fn name(&self) -> io::Result<Cow<'a, OsStr>> {
        self.last().decode(self.raw)
    }

    pub fn path(&mut self) -> io::Result<&Path> {
        if self.components.iter().any(|c| c.wide) {
            self.path.wide = PathBuf::new();
            for c in self.components {
                self.path.wide.push(c.decode(self.raw)?);
            }
            return Ok(&self.path.wide);
        }
        let PathText { text, ends, .. } = &mut *self.path;
        text.truncate(ends.last().copied().unwrap_or(0));
        for c in &self.components[ends.len()..] {
            let name = std::str::from_utf8(&self.raw[c.range()])
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if !text.is_empty() {
                text.push('\\');
            }
            text.push_str(name);
            ends.push(text.len());
        }
        Ok(Path::new(text.as_str()))
    }
}

/// Buffers reused from block to block.
#[derive(Default)]
pub(crate) struct RowScan {
    lower: Vec<u8>,
    components: Vec<Component>,
    path: PathText,
}

impl RowScan {
    /// Visit the rows that can match. Wide names are always visited: they
    /// make a result partial instead of matching.
    pub fn search<B>(
        &mut self,
        block_id: usize,
        raw: &[u8],
        needles: Option<&Needles>,
        f: &mut impl FnMut(Row<'_>) -> io::Result<ControlFlow<B>>,
    ) -> io::Result<ControlFlow<B>> {
        self.lower.clear();
        self.lower.extend_from_slice(raw);
        self.lower.make_ascii_lowercase();
        let hits = needles.map(|needles| Hits {
            needles,
            lower: &self.lower,
            next: [0; MAX_NEEDLES],
        });
        walk(
            block_id,
            raw,
            &self.lower,
            hits,
            &mut self.components,
            &mut self.path,
            f,
        )
    }

    /// Visit every row. `Row::lower` is not lowered.
    pub fn all<B>(
        &mut self,
        block_id: usize,
        raw: &[u8],
        f: &mut impl FnMut(Row<'_>) -> io::Result<ControlFlow<B>>,
    ) -> io::Result<ControlFlow<B>> {
        walk(
            block_id,
            raw,
            raw,
            None,
            &mut self.components,
            &mut self.path,
            f,
        )
    }
}

fn walk<B>(
    block_id: usize,
    raw: &[u8],
    lower: &[u8],
    mut hits: Option<Hits<'_>>,
    components: &mut Vec<Component>,
    path: &mut PathText,
    f: &mut impl FnMut(Row<'_>) -> io::Result<ControlFlow<B>>,
) -> io::Result<ControlFlow<B>> {
    let damaged = || io::Error::from(io::ErrorKind::InvalidData);
    let short = |at: usize| match raw.get(at..at + 2) {
        Some(b) => Ok(usize::from(u16::from_le_bytes([b[0], b[1]]))),
        None => Err(damaged()),
    };
    let count = short(0)?;
    if count == 0 || count > BLOCK_SIZE || u32::try_from(raw.len()).is_err() {
        return Err(damaged());
    }
    let base = u32::try_from(block_id * BLOCK_SIZE).map_err(|_| damaged())?;
    let other_scripts = hits
        .as_ref()
        .is_some_and(|h| h.needles.check_other_scripts(raw));
    components.clear();
    path.ends.clear();
    let mut pos = 2;
    for idx in 0..count {
        let shared = short(pos)?;
        let added = short(pos + 2)?;
        pos += 4;
        if shared > components.len() || added == 0 {
            return Err(damaged());
        }
        components.truncate(shared);
        path.ends.truncate(shared);
        for _ in 0..added {
            let len = short(pos + 1)?;
            let (len, wide) = match raw[pos] {
                COMP_UTF8 => (len, false),
                COMP_WIDE => (len * 2, true),
                _ => return Err(damaged()),
            };
            let start = pos + 3;
            pos = start + len;
            if pos > raw.len() {
                return Err(damaged());
            }
            components.push(Component {
                start: start as u32,
                end: pos as u32,
                wide,
            });
        }
        let flags = *raw.get(pos).ok_or_else(damaged)?;
        pos += 1;
        let last = components[components.len() - 1];
        let name = last.range();
        let hit = hits.as_mut().is_some_and(|h| h.within(&name));
        if !hit && !last.wide && hits.is_some() && !(other_scripts && !raw[name].is_ascii()) {
            continue;
        }
        let row = Row {
            row_id: base + idx as u32,
            directory: flags & ROW_FLAG_DIRECTORY != 0,
            hit,
            nested: added == 1,
            raw,
            lower,
            components,
            path,
        };
        if let ControlFlow::Break(b) = f(row)? {
            return Ok(ControlFlow::Break(b));
        }
    }
    if pos != raw.len() {
        return Err(damaged());
    }
    Ok(ControlFlow::Continue(()))
}

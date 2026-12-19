//! Local launcher lookup. No I/O or action execution while typing.
#![forbid(unsafe_code)]
use flowgo_core::applications::VersionFamily;
use flowgo_core::{Destination as D, Glyph, Home, Preferences, Target};
use pinyin::ToPinyin;
use std::collections::{HashMap, HashSet};

pub mod mixed;
mod ranking;
mod tools;
type Label = fn(&'static str) -> &'static str;
use flowgo_core::search::{MatchMode, normalize};

// Names, pinyin and keywords occupy ranks 0–4. Higher ranks are fallbacks.
const LAST_DIRECT: u8 = 4;
// Favorites only outrank stronger non-favorite hits on exact/prefix/pinyin matches.
const LAST_FAVORITE_PROMOTED: u8 = 1;

fn prefer_direct<T>(mode: MatchMode, hits: &mut Vec<T>, direct: impl Fn(&T) -> bool) {
    if mode == MatchMode::Strict && hits.iter().any(&direct) {
        hits.retain(direct);
    }
}

struct Record {
    target: Target,
    shared_program: bool,
    title: String,
    full: String,
    initials: String,
    tokens: Vec<String>,
    keywords: String,
}

fn romanize(s: &str) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    for ch in s.chars().filter(|c| !c.is_whitespace()) {
        if let Some(py) = ch.to_pinyin() {
            full.push_str(py.plain());
            initials.push(py.plain().as_bytes()[0] as char);
        } else {
            full.push(ch);
            initials.push(ch);
        }
    }
    (full, initials)
}
/// Keep the original name and its pinyin searchable when a built-in changes display language.
pub fn rename_builtin(target: &mut Target, title: &str) {
    if title != target.title {
        let (full, initials) = romanize(&target.title);
        target
            .keywords
            .push_str(&format!(" {} {full} {initials}", target.title));
        target.title = title.into();
    }
}
impl Record {
    fn new(target: Target) -> Self {
        let title = normalize(&target.title);
        let (full, initials) = romanize(&title);
        let tokens = title
            .split_whitespace()
            .filter_map(|word| {
                let py = romanize(word).0;
                (!py.is_empty()).then_some(py)
            })
            .collect();
        let mut keywords = normalize(&target.keywords);
        if matches!(
            target.destination,
            D::Program(_) | D::Link(_) | D::Packaged(_)
        ) {
            keywords.push_str(ranking::app_terms(&title));
        }
        if let D::Program(path) | D::Link(path) = &target.destination
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            keywords.push(' ');
            let filename = normalize(name);
            keywords.push_str(&filename);
            if let Some(stem) = filename.strip_suffix(".exe") {
                let extra = ranking::app_terms(stem);
                if !extra.is_empty() && !keywords.contains(extra) {
                    keywords.push_str(extra);
                }
            }
        }
        Self {
            title,
            full,
            initials,
            tokens,
            keywords,
            target,
            shared_program: false,
        }
    }
    fn score(&self, words: &[(&str, String)], mode: MatchMode) -> Option<u8> {
        words.iter().try_fold(0u8, |worst, (term, py)| {
            self.matches(term, py, mode).map(|rank| worst.max(rank))
        })
    }

    fn matches(&self, term: &str, py: &str, mode: MatchMode) -> Option<u8> {
        if self.title == term {
            return Some(0);
        }
        if self.title.starts_with(term)
            || self.full == py
            || self.initials == term && term.len() >= 2
        {
            return Some(1);
        }
        if self.keywords.split_whitespace().any(|w| w == term) {
            return Some(2);
        }
        if matches!(self.target.destination, D::WindowsSettings) {
            for verb in [
                "调整", "修改", "更改", "设置", "打开", "切换", "调", "改", "换", "连",
            ] {
                if let Some(noun) = term.strip_prefix(verb)
                    && noun.chars().count() >= 2
                    && (self.title.contains(noun)
                        || self.keywords.split_whitespace().any(|k| k == noun))
                {
                    return Some(3);
                }
            }
        }
        if self.title.contains(term) {
            return Some(3);
        }
        if self.full.contains(py) || self.initials.contains(py) || self.keywords.contains(term) {
            return Some(LAST_DIRECT);
        }
        if matches!(self.target.destination, D::SystemAction(_))
            || mode == MatchMode::Strict
                && (self.target.path_command || term.chars().nth(3).is_none())
        {
            return None;
        }
        if term.len() >= 3 && term.is_ascii() && subsequence(&self.full, term, mode) {
            return Some(5);
        }
        if py.is_ascii() && (4..=64).contains(&py.len()) {
            return std::iter::once(&self.full)
                .chain(&self.tokens)
                .filter(|v| v.is_ascii() && v.len().abs_diff(py.len()) <= 1)
                .filter_map(|v| {
                    if ranking::adjacent_typo(py, v) {
                        Some(6)
                    } else if py.len() >= 5 && near(py.as_bytes(), v.as_bytes()) {
                        Some(7)
                    } else {
                        None
                    }
                })
                .min();
        }
        None
    }
}

fn subsequence(text: &str, term: &str, mode: MatchMode) -> bool {
    if mode == MatchMode::Relaxed {
        let mut seq = text.chars();
        return term.chars().all(|wanted| seq.by_ref().any(|c| c == wanted));
    }
    // Each ASCII term may skip two characters in total. Try every start so
    // an earlier, distant occurrence cannot hide a later compact match.
    const MAX_SKIPS: usize = 2;
    text.match_indices(term.as_bytes()[0] as char)
        .any(|(start, _)| {
            let mut seq = text[start..].chars().take(term.len() + MAX_SKIPS);
            term.chars().all(|wanted| seq.by_ref().any(|c| c == wanted))
        })
}

fn near(a: &[u8], b: &[u8]) -> bool {
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let common = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    match (&a[common..], &b[common..]) {
        ([], [_]) | ([_], []) => true,
        ([x, ra @ ..], [y, rb @ ..]) => {
            ra == rb
                || ra == &b[common..]
                || rb == &a[common..]
                || (ra.first() == Some(y) && rb.first() == Some(x) && ra[1..] == rb[1..])
        }
        _ => false,
    }
}

#[derive(Default)]
pub struct Catalog {
    entries: Vec<Record>,
    review_terms: HashSet<String>,
    inferred: Vec<VersionFamily>,
    by_id: HashMap<String, usize>,
}
#[derive(Default)]
pub struct Matches {
    pub items: Vec<Target>,
    pub require_choice: bool,
    pub exact_alias: bool,
    pub tiles: usize,
    pub warning: Option<&'static str>,
}
// Keep all bindings in the catalog. Deduplicate only after ranking, so an
// explicit alias selects its own id. Links may have independent launch options.
fn distinct<'a>(prefs: &'a Preferences) -> impl FnMut(&&'a Target) -> bool {
    let mut programs = HashSet::new();
    let mut ids = HashSet::new();
    move |t| {
        if !ids.insert(t.id.as_str()) {
            return false;
        }
        if prefs.launch_profiles.contains_key(&t.id) {
            return true;
        }
        if let Some(path) = t.search_program() {
            let args = prefs.arguments.get(&t.id).map_or(&[][..], Vec::as_slice);
            programs.insert((path, args))
        } else {
            true
        }
    }
}

impl Catalog {
    pub fn new(targets: impl IntoIterator<Item = Target>) -> Self {
        let mut catalog = Self::default();
        for target in targets {
            if catalog.by_id.contains_key(&target.id) {
                continue;
            }
            catalog
                .by_id
                .insert(target.id.clone(), catalog.entries.len());
            catalog.entries.push(Record::new(target));
        }
        // Query results visit each id once. Only paths with multiple bindings
        // need a second check against the current arguments and launch profiles.
        let mut programs = HashMap::new();
        let mut shared = vec![false; catalog.entries.len()];
        for (i, record) in catalog.entries.iter().enumerate() {
            if let Some(path) = record.target.search_program()
                && let Some(previous) = programs.insert(path, i)
            {
                shared[previous] = true;
                shared[i] = true;
            }
        }
        for (record, repeated) in catalog.entries.iter_mut().zip(shared) {
            record.shared_program = repeated;
        }
        catalog
    }
    /// Keep only search terms for changed entries. They must never be
    /// addressable by ID, returned as targets or exported as launchable apps.
    pub fn with_pending_updates<'a>(mut self, titles: impl Iterator<Item = &'a str>) -> Self {
        for title in titles {
            let name = normalize(title);
            let (full, initials) = romanize(&name);
            self.review_terms.extend(
                ranking::app_terms(&name)
                    .split_whitespace()
                    .map(str::to_owned),
            );
            self.review_terms.extend([name, full, initials]);
        }
        self
    }

    pub fn with_versions(mut self, groups: Vec<VersionFamily>) -> Self {
        self.inferred = groups;
        self
    }
    pub fn targets(&self) -> impl Iterator<Item = &Target> {
        self.entries.iter().map(|r| &r.target)
    }
    pub fn get(&self, id: &str) -> Option<&Target> {
        self.by_id.get(id).map(|&i| &self.entries[i].target)
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn query(&self, input: &str, p: &Preferences, now: u64) -> Matches {
        self.query_with_labels(input, p, now, std::convert::identity)
    }
    pub fn query_with_labels(
        &self,
        input: &str,
        p: &Preferences,
        now: u64,
        label: Label,
    ) -> Matches {
        if input.is_empty() {
            return self.home_in(p, now, &flowgo_core::favorites::Filter::All);
        }
        let raw = input.trim_start();
        if let Some(q) = raw.strip_prefix('?') {
            return web(q, "https://www.bing.com/search?q=", label("搜索网页"));
        }
        if let Some(scope) = p.parameter_input(raw) {
            let Some(id) = scope.target else {
                return web(
                    scope.text,
                    "https://github.com/search?q=",
                    label("搜索 GitHub"),
                );
            };
            let Some(target) = self.get(id).filter(|v| {
                v.configurable && !v.path_command && matches!(v.destination, D::Program(_))
            }) else {
                return warning("参数别名的目标已不可用，请重新核对绑定。");
            };
            if scope.arguments().is_none_or(|args| args.trim().is_empty()) {
                return warning("请输入临时参数，或按退格返回普通搜索。");
            }
            return Matches {
                exact_alias: true,
                ..one(target.clone())
            };
        }
        if raw.trim_end().eq_ignore_ascii_case("gh") && !p.aliases.contains_key("gh") {
            return one(Target::new(
                "temporary:gh",
                "GitHub",
                Glyph::Globe,
                D::Website("https://github.com/".into()),
                "",
            ));
        }
        let (before, _) = raw.split_once(" -- ").unwrap_or((raw, ""));
        let folded = before.to_lowercase();
        let mut term = folded.as_str();
        let mut kind = "";
        if let Some((prefix, rest)) = folded.split_once(' ') {
            match prefix {
                "app" | "d" | "f" | "set" => {
                    kind = prefix;
                    term = rest;
                }
                "w" if p.private => return warning("隐私模式下已暂停窗口检索"),
                "w" if !p.search.windows => return warning("请在设置的搜索结果页开启窗口检索"),
                "w" => return Matches::default(),
                "bm" if p.private => return warning("隐私模式下已暂停书签检索"),
                "bm" if !p.bookmarks.enabled => {
                    return warning("请在设置的功能模块中启用浏览器书签");
                }
                "bm" if p.bookmarks.sources.is_empty() => {
                    return warning("请先在浏览器书签中选择文件并明确授权");
                }
                "bm" => return Matches::default(),
                "clip" if p.private => return warning("隐私模式下已暂停剪贴板历史"),
                "clip" if !p.clipboard.history => {
                    return warning("请在设置的功能模块中启用剪贴板历史");
                }
                "clip" => return Matches::default(),
                "tab" => return Matches::default(),
                "es" | "wf" | "p" | "s" => {
                    return warning("该来源尚未启用");
                }
                _ => (),
            }
        }
        if raw.starts_with('@') {
            return warning("未找到可用的目录别名");
        }
        if let Some(command) = folded.strip_prefix('>') {
            if !p.source_options.path {
                return warning("请先在应用来源中启用 PATH 命令");
            }
            kind = ">";
            term = command;
        } else if let Some(command) = raw.strip_prefix(':') {
            return tools::command(command, p, label);
        }
        let term = term.trim();
        if term.is_empty() && kind.is_empty() {
            return Matches::default();
        }
        let normalized = normalize(term);
        let words: Vec<_> = normalized
            .split_whitespace()
            .map(|s| (s, romanize(s).0))
            .collect();
        let aliases = p.aliases.get(term);
        let usage = ranking::usage(p, now);
        let mut hits = vec![];
        for record in &self.entries {
            let t = &record.target;
            if !match kind {
                ">" => t.path_command && matches!(t.destination, D::Program(_)),
                "app" => {
                    matches!(t.destination, D::Program(_) | D::Link(_) | D::Packaged(_))
                        && !(t.path_command && t.glyph == Glyph::Terminal)
                }
                "d" => matches!(t.destination, D::Folder(_) | D::ThisPc | D::RecycleBin),
                "f" => matches!(t.destination, D::Document(_)),
                "set" => matches!(t.destination, D::Settings | D::WindowsSettings),
                _ => true,
            } {
                continue;
            }
            let bound = aliases.and_then(|v| v.iter().position(|id| id == &t.id));
            if bound.is_none() && !p.listed(&t.id) {
                continue;
            }
            let (priority, rank, position) = if let Some(i) = bound {
                (0, 0, i)
            } else {
                let Some(rank) = record.score(&words, p.search.match_mode) else {
                    continue;
                };
                let fixed = p.favorites.iter().position(|s| s == &t.id);
                (
                    if fixed.is_some() && rank <= LAST_FAVORITE_PROMOTED {
                        1
                    } else {
                        2
                    },
                    rank,
                    fixed.unwrap_or(usize::MAX),
                )
            };
            let affinity = usage.get(t.id.as_str()).copied().unwrap_or_default();
            hits.push((
                (priority, rank, position, std::cmp::Reverse(affinity)),
                record,
            ));
        }
        prefer_direct(p.search.match_mode, &mut hits, |((_, rank, ..), _)| {
            *rank <= LAST_DIRECT
        });
        hits.sort_unstable_by_key(|(score, record)| {
            let t = &record.target;
            (*score, std::cmp::Reverse(t.folder_weight), &t.title, &t.id)
        });
        let mut keep = distinct(p);
        let mut items = Vec::with_capacity(hits.len());
        for (_, record) in hits {
            if !record.shared_program || keep(&&record.target) {
                items.push(record.target.clone());
            }
        }
        if kind != ">" && aliases.is_none() {
            fold_groups(&mut items, p, &self.inferred, 0, term, now);
        }
        if items.is_empty()
            && kind.is_empty()
            && (term.starts_with("https://") || term.starts_with("http://"))
            && !raw.contains(char::is_whitespace)
        {
            items.push(Target::new(
                "temporary:url",
                raw,
                Glyph::Globe,
                D::Website(raw.to_owned()),
                "",
            ));
        }
        if kind.is_empty() && aliases.is_none() {
            tools::augment(&mut items, raw, p, label);
        }
        let warning = aliases.and_then(|_| match p.alias_default(term) {
            None => Some("别名匹配多个目标，请先用方向键或点选目标，再按回车。"),
            Some(id) if items.first().is_none_or(|t| t.id != id) => {
                Some("别名首选目标不可用，请手动选择其他目标。")
            }
            _ => None,
        });
        let pending = matches!(kind, "" | "app")
            && !p.private
            && !normalized.is_empty()
            && aliases.is_none()
            && (self.review_terms.contains(&normalized)
                || normalized.chars().count() >= 4
                    && self
                        .review_terms
                        .iter()
                        .any(|name| name.starts_with(&normalized)));
        Matches {
            items,
            exact_alias: aliases.is_some(),
            require_choice: warning.is_some(),
            warning: warning.or_else(|| {
                pending.then_some("匹配的应用已变化，请在设置 → 应用管理 → 待确认中核对。")
            }),
            ..Default::default()
        }
    }
    pub fn home_in(
        &self,
        p: &Preferences,
        now: u64,
        scope: &flowgo_core::favorites::Filter,
    ) -> Matches {
        if p.home == Home::Minimal {
            return Matches::default();
        }
        let mut keep = distinct(p);
        let mut items: Vec<_> = p
            .favorites
            .iter()
            .filter(|id| {
                (!p.layout.hide_favorites || *scope != flowgo_core::favorites::Filter::All)
                    && scope.includes(&p.collection, id)
            })
            .filter_map(|id| self.get(id))
            .filter(&mut keep)
            .cloned()
            .collect();
        let tiles = if p.home == Home::Grid { items.len() } else { 0 };
        if !p.private && !p.layout.no_history && *scope == flowgo_core::favorites::Filter::All {
            let mut recent: Vec<_> = p.history.iter().collect();
            if p.layout.frequent {
                recent.sort_by_key(|h| std::cmp::Reverse(h.count))
            }
            items.extend(
                recent
                    .into_iter()
                    .filter(|h| {
                        now.saturating_sub(h.last) < 30 * 86400
                            && !p.favorite(&h.id)
                            && p.listed(&h.id)
                    })
                    .filter_map(|h| self.get(&h.id))
                    .filter(&mut keep)
                    .take(p.layout.recent.min(10))
                    .cloned(),
            );
        }
        if p.home == Home::List && *scope == flowgo_core::favorites::Filter::All {
            let fixed = items.len();
            items.extend(
                self.entries
                    .iter()
                    .map(|r| &r.target)
                    .filter(|t| p.listed(&t.id))
                    .filter(keep)
                    .cloned(),
            );
            fold_groups(&mut items, p, &self.inferred, fixed, "", now);
        }
        Matches {
            items,
            tiles,
            require_choice: false,
            exact_alias: false,
            warning: None,
        }
    }
}
// Folding only removes redundant rows. Never redirect a binding or choose a
// fallback when a preferred version is missing, hidden or outside the query.
fn fold_groups(
    items: &mut Vec<Target>,
    p: &Preferences,
    inferred: &[VersionFamily],
    fixed: usize,
    term: &str,
    now: u64,
) {
    if p.version_groups.is_empty() && (!p.auto_versions || inferred.is_empty()) {
        return;
    }
    let exact: HashMap<_, _> = items
        .iter()
        .map(|t| {
            let specific = !term.is_empty()
                && (t.title.to_lowercase() == term
                    || t.keywords.split_whitespace().any(|s| {
                        s.chars().any(|c| c.is_ascii_digit())
                            && term
                                .split_whitespace()
                                .any(|word| s.eq_ignore_ascii_case(word))
                    }));
            (t.id.as_str(), specific)
        })
        .collect();
    let mut collapsed = HashSet::new();
    let automatic = inferred
        .iter()
        .filter(|_| p.auto_versions)
        .map(|family| (family.preferred(p, now).0, &family.members));
    for (preferred, members) in p
        .version_groups
        .iter()
        .map(|(id, members)| (id.as_str(), members))
        .chain(automatic)
    {
        if let Some(preferred_exact) = exact.get(preferred) {
            let specific = !preferred_exact
                && members
                    .iter()
                    .any(|id| exact.get(id.as_str()) == Some(&true));
            collapsed.extend(members.iter().filter(|id| {
                if specific {
                    exact.get(id.as_str()) != Some(&true)
                } else {
                    *id != preferred
                }
            }));
        }
    }
    let mut index = 0;
    items.retain(|item| {
        index += 1;
        index <= fixed || !collapsed.contains(&item.id)
    });
}

fn warning(s: &'static str) -> Matches {
    Matches {
        warning: Some(s),
        ..Default::default()
    }
}
fn one(t: Target) -> Matches {
    Matches {
        items: vec![t],
        ..Default::default()
    }
}
fn web(q: &str, base: &str, title: &str) -> Matches {
    let q = q.trim();
    if q.is_empty() {
        return warning("请输入搜索词，按 Enter 后才会打开浏览器");
    }
    let url = format!("{base}{}", flowgo_core::launch::template::url_component(q));
    one(Target::new(
        "temporary:web",
        format!("{title} · {q}"),
        Glyph::Globe,
        D::Website(url),
        "",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog() -> Catalog {
        Catalog::new(
            ["记事本", "记事本 Plus", "微信", "向导"]
                .map(|s| Target::new(s, s, Glyph::Application, D::Program(s.into()), "")),
        )
    }
    #[test]
    fn multiple_targets_and_missing_defaults_require_an_explicit_choice() {
        let c = catalog();
        let mut p = Preferences::default();
        p.aliases
            .insert("wx".into(), vec!["记事本".into(), "微信".into()]);
        let r = c.query("WX -- demo", &p, 0);
        assert!(r.require_choice && r.exact_alias && r.warning.is_some());
        p.alias_defaults.insert("wx".into(), "记事本".into());
        let r = c.query("app wx", &p, 0);
        assert!(!r.require_choice && r.exact_alias && r.warning.is_none());
        assert_eq!(r.items[0].id, "记事本");
        let filtered = Catalog::new([c.get("微信").unwrap().clone()]);
        let r = filtered.query("wx", &p, 0);
        assert!(r.require_choice && r.warning.is_some());
        assert_eq!(r.items[0].id, "微信");
        assert!(!filtered.query("微", &p, 0).require_choice);
    }
    #[test]
    fn distinct_launch_profiles_respect_menu_only_alias_and_favorite_visibility() {
        use flowgo_core::launch::*;
        let mut p = Preferences {
            home: Home::List,
            ..Default::default()
        };
        let make = |id: &str| {
            Target::new(
                id,
                "demo",
                Glyph::Application,
                D::Program(r"C:\test.exe".into()),
                "",
            )
        };
        let ids = [new_id(), new_id(), new_id()];
        let mut items = vec![make("app:demo")];
        for (i, id) in ids.iter().enumerate() {
            p.launch_profiles.insert(
                id.clone(),
                LaunchProfile {
                    dynamic: false,
                    application: "app:demo".into(),
                    program_id: "app:demo".into(),
                    name: "demo".into(),
                    arguments: vec![],
                    working_dir: None,
                    environment: Default::default(),
                    independent: i < 2,
                    policy: Default::default(),
                },
            );
            items.push(make(id));
        }
        let c = Catalog::new(items);
        let last = &ids[2];
        p.aliases.insert("pick".into(), vec![last.clone()]);
        p.record_success(last, 1);
        assert_eq!(c.query("demo", &p, 2).items.len(), 3);
        assert_eq!(c.query("", &p, 2).items.len(), 3);
        assert_eq!(c.query("pick", &p, 2).items[0].id, *last);
        p.toggle_favorite(last);
        assert_eq!(c.query("", &p, 2).items.len(), 4);
        assert_eq!(c.query("demo", &p, 2).items.len(), 3);
    }
    #[test]
    fn repeated_program_paths_respect_rank_and_live_arguments() {
        let app = |id: &str, path: &str| {
            Target::new(id, "demo", Glyph::Application, D::Program(path.into()), "")
        };
        let catalog = Catalog::new([
            app("a", r"C:\tools\app.exe"),
            app("b", "C:/tools/app.exe"),
            app("c", r"C:\tools\app.exe"),
            app("d", r"D:\tools\app.exe"),
            app("d", r"E:\ignored.exe"),
        ]);
        let ids = |p: &Preferences| {
            catalog
                .query("demo", p, 0)
                .items
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        };
        let mut prefs = Preferences::default();
        assert_eq!(ids(&prefs), ["a", "d"]);
        prefs.aliases.insert("demo".into(), vec!["c".into()]);
        assert_eq!(ids(&prefs), ["c", "d"]);
        prefs.arguments.insert("a".into(), vec!["--private".into()]);
        assert_eq!(ids(&prefs), ["c", "a", "d"]);
        prefs.arguments.clear();
        assert_eq!(ids(&prefs), ["c", "d"]);
    }

    #[test]
    fn folder_weight_only_breaks_ties_after_alias_favorite_and_match_rank() {
        use flowgo_core::applications::FolderWeight;
        let program = |id: &str, weight| {
            let mut target = Target::new(
                id,
                id,
                Glyph::Application,
                D::Program(id.into()),
                "开发工具",
            );
            target.folder_weight = weight;
            target
        };
        let catalog = Catalog::new([
            program("term a", FolderWeight::Lower),
            program("term z", FolderWeight::Higher),
            program("term", FolderWeight::Lower),
            program("term b", FolderWeight::Normal),
        ]);
        let ids = |q: &str, p: &Preferences| {
            catalog
                .query(q, p, 0)
                .items
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        let mut p = Preferences::default();
        assert_eq!(ids("term", &p), ["term", "term z", "term b", "term a"]);
        assert_eq!(ids("开发工具", &p)[0], "term z");
        p.favorites.push("term a".into());
        assert_eq!(ids("term", &p)[0], "term a");
        p.aliases.insert("term".into(), vec!["term b".into()]);
        assert_eq!(ids("term", &p)[0], "term b");
    }

    #[test]
    fn chinese_pinyin_initials_mixed_and_explicit_scopes() {
        let c = catalog();
        let mut p = Preferences::default();
        for q in [
            "记事本",
            "jishiben",
            "jsb",
            "记shi本",
            "记 shi",
            "app jsb",
            "jishibne",
        ] {
            assert_eq!(c.query(q, &p, 0).items[0].id, "记事本", "{q}");
        }
        p.aliases
            .insert("jsb".into(), vec!["向导".into(), "微信".into()]);
        assert_eq!(c.query("jsb", &p, 0).items[0].id, "向导");
        for q in ["@missing jsb", "d jsb", "f jsb", "es jsb"] {
            assert!(c.query(q, &p, 0).items.is_empty());
        }
    }
    #[test]
    fn weixin_shortcut_and_program_share_one_search_result() {
        let exe = std::path::PathBuf::from(r"F:\Apps\Weixin\Weixin.exe");
        let mut link = Target::new(
            "link",
            "微信",
            Glyph::Application,
            D::Link(r"C:\Start\微信.lnk".into()),
            "wx",
        );
        link.shortcut_program = Some(exe.clone());
        let mut desktop_link = Target::new(
            "desktop-link",
            "微信",
            Glyph::Application,
            D::Link(r"C:\Users\Public\Desktop\微信.lnk".into()),
            "wx",
        );
        desktop_link.shortcut_program = Some(exe.clone());
        let program = Target::new(
            "exe",
            "Weixin",
            Glyph::Application,
            D::Program(exe.clone()),
            "wx 微信",
        );
        let catalog = Catalog::new([program, link, desktop_link]);
        let mut p = Preferences::default();
        for q in ["wx", "app wx", "微信"] {
            let hits = catalog.query(q, &p, 0).items;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "desktop-link");
            assert!(mixed::equivalents(&hits, &p).contains(&exe));
        }
        let weixin_hits = catalog.query("weixin", &p, 0).items;
        assert_eq!(weixin_hits.len(), 1);
        assert_eq!(weixin_hits[0].id, "exe");
        p.aliases.insert("wx".into(), vec!["exe".into()]);
        assert_eq!(catalog.query("wx", &p, 0).items[0].id, "exe");
        p.arguments.insert("exe".into(), vec!["--other".into()]);
        assert_eq!(catalog.query("wx", &p, 0).items.len(), 2);
    }

    #[test]
    fn path_commands_are_scoped_and_results_preserve_distinct_arguments() {
        let make = |id, dest| Target::new(id, "demo", Glyph::Application, dest, "");
        let path = D::Program(r"C:\Tools\demo.exe".into());
        let mut cmd = make("app:cli", path.clone());
        cmd.path_command = true;
        cmd.glyph = Glyph::Terminal;
        let catalog = Catalog::new([
            make("builtin", path),
            cmd,
            make("app:other", D::Program(r"D:\Tools\demo.exe".into())),
            make("app:link", D::Link(r"C:\Start\demo.lnk".into())),
        ]);
        let mut p = Preferences {
            home: Home::List,
            ..Default::default()
        };
        p.aliases.insert("pick".into(), vec!["app:cli".into()]);
        for q in ["", "demo", "app demo"] {
            assert_eq!(catalog.query(q, &p, 0).items.len(), 3);
        }
        assert_eq!(catalog.query("pick", &p, 0).items[0].id, "app:cli");
        for q in [">", "> demo", ">demo"] {
            let hits = catalog.query(q, &p, 0);
            assert_eq!(hits.items.len(), 1);
            assert_eq!(hits.items[0].id, "app:cli");
        }
        assert!(catalog.query("> unknown & demo", &p, 0).items.is_empty());
        p.arguments.insert("app:cli".into(), vec!["--other".into()]);
        assert_eq!(catalog.query("demo", &p, 0).items.len(), 4);
        assert_eq!(catalog.query("", &p, 0).items.len(), 4);
        p.source_options.path = false;
        assert!(catalog.query(">demo", &p, 0).items.is_empty());
    }

    #[test]
    fn groups_do_not_replace_aliases_versions_or_fixed_tiles() {
        let a = Target::new(
            "one",
            "Demo Stable",
            Glyph::Application,
            D::Program(r"C:\A.exe".into()),
            "1.2",
        );
        let b = Target::new(
            "two",
            "Demo Preview",
            Glyph::Application,
            D::Program(r"D:\A.exe".into()),
            "2.0",
        );
        let cat = Catalog::new([a.clone(), b.clone()]);
        let mut p = Preferences::default();
        p.version_groups
            .insert("one".into(), ["one".to_owned(), "two".to_owned()].into());
        p.aliases.insert("prev".into(), vec!["two".into()]);
        p.favorites = vec!["two".into()];
        assert_eq!(cat.query("demo", &p, 0).items, [a]);
        for query in ["", "prev", "2.0", "demo preview"] {
            assert_eq!(cat.query(query, &p, 0).items, std::slice::from_ref(&b));
        }
        let partial = Catalog::new([b.clone()]);
        assert_eq!(partial.query("demo", &p, 0).items, [b]);
        p.version_groups.clear();
        assert_eq!(cat.query("demo", &p, 0).items.len(), 2);
    }

    #[test]
    fn inferred_groups_observe_recent_use_and_exact_multiword_versions() {
        let a = Target::new(
            "a",
            "Demo",
            Glyph::Application,
            D::Program(r"C:\Demo\2.1\demo.exe".into()),
            "2.1",
        );
        let b = Target::new(
            "b",
            "Demo",
            Glyph::Application,
            D::Program(r"C:\Demo\2.10\demo.exe".into()),
            "2.10",
        );
        let cat = Catalog::new([a.clone(), b.clone()]).with_versions(vec![VersionFamily {
            newest: "b".into(),
            members: ["a".into(), "b".into()].into(),
        }]);
        let mut p = Preferences {
            favorites: vec!["b".into()],
            ..Default::default()
        };
        assert_eq!(cat.query("demo", &p, 10).items, std::slice::from_ref(&b));
        assert_eq!(
            cat.query("demo 2.1", &p, 10).items,
            std::slice::from_ref(&a)
        );
        p.record_success("a", 10);
        assert_eq!(cat.query("demo", &p, 11).items, [a]);
        p.private = true;
        assert_eq!(cat.query("demo", &p, 11).items, [b]);
        p.auto_versions = false;
        assert_eq!(cat.query("demo", &p, 11).items.len(), 2);
    }

    #[test]
    fn home_respects_privacy_and_dedup() {
        let mut p = Preferences {
            favorites: vec!["微信".into()],
            ..Default::default()
        };
        let c = catalog();
        p.record_success("向导", 1);
        p.record_success("微信", 2);
        assert_eq!(c.query("", &p, 3).items.len(), 2);
        p.private = true;
        assert_eq!(c.query("", &p, 3).items.len(), 1);
        p.home = Home::Minimal;
        assert!(c.query("", &p, 3).items.is_empty());
    }
    #[test]
    fn favorite_category_never_adds_history_or_unrelated_apps() {
        use flowgo_core::favorites::Filter;
        let mut p = Preferences {
            favorites: vec!["微信".into(), "向导".into()],
            ..Default::default()
        };
        p.record_success("记事本", 10);
        p.collection.set_group(None, "工作").unwrap();
        p.label_favorite("微信", "即时通讯", "工作").unwrap();
        let c = catalog();
        for home in [Home::Grid, Home::List, Home::Minimal] {
            p.home = home;
            let result = c.home_in(&p, 11, &Filter::Group("工作".into()));
            if home == Home::Minimal {
                assert!(result.items.is_empty());
                continue;
            }
            assert_eq!(result.items.len(), 1);
            assert_eq!(result.items[0].id, "微信");
            assert_eq!(result.tiles, usize::from(home == Home::Grid));
            assert_eq!(c.home_in(&p, 11, &Filter::Unsorted).items[0].id, "向导");
        }
    }
    #[test]
    fn scoped_program_arguments_only_return_the_bound_target() {
        let mut p = Preferences::default();
        let mut program = Target::new(
            "app:sample",
            "示例",
            Glyph::Application,
            D::Program("demo.exe".into()),
            "",
        );
        program.configurable = true;
        p.aliases.insert("vm".into(), vec![program.id.clone()]);
        p.parameter_aliases.insert("vm".into(), program.id.clone());
        let c = Catalog::new([program.clone()]);
        assert!(c.query("vm ", &p, 0).items.is_empty());
        assert!(c.query("vm -- ", &p, 0).items.is_empty());
        assert_eq!(
            c.query("VM --project \"x y\" -- next", &p, 0).items,
            [program]
        );
        assert_eq!(c.query("gh", &p, 0).items[0].id, "temporary:gh");
        assert!(c.query("gh ", &p, 0).items.is_empty());
        assert!(catalog().query("vm unrelated", &p, 0).items.is_empty());
    }
    #[test]
    fn localized_builtins_preserve_original_search_and_custom_names() {
        let mut item = Target::new(
            "notepad",
            "记事本",
            Glyph::Pen,
            D::Program("notepad.exe".into()),
            "",
        );
        rename_builtin(&mut item, "Notepad");
        let mut p = Preferences::default();
        let catalog = Catalog::new([item.clone()]);
        for query in ["Notepad", "记事本", "jishiben", "jsb"] {
            assert_eq!(
                catalog.query(query, &p, 0).items[0].title,
                "Notepad",
                "{query}"
            );
        }
        p.favorites = vec!["notepad".into()];
        p.label_favorite("notepad", "设置", "").unwrap();
        let custom = Catalog::new([p.collection.decorate(item)]);
        for query in ["Notepad", "记事本", "jishiben", "jsb", "设置"] {
            assert_eq!(custom.query(query, &p, 0).items[0].title, "设置", "{query}");
        }
    }
    #[test]
    fn web_template_encodes_the_entire_value() {
        let r = catalog().query("gh a&b +", &Preferences::default(), 0);
        assert_eq!(
            r.items[0].destination,
            D::Website("https://github.com/search?q=a%26b%20%2B".into())
        );
    }

    #[test]
    fn usage_breaks_ties_but_decays_and_never_overrides_match_strength() {
        let c =
            Catalog::new(["Edit A", "Edit B", "Edit C", "Editing"].map(|name| {
                Target::new(name, name, Glyph::Application, D::Program(name.into()), "")
            }));
        let mut p = Preferences::default();
        let now = 40 * 86400;
        let first = |term: &str, p: &Preferences| c.query(term, p, now).items[0].id.clone();
        for _ in 0..16 {
            p.record_success("Edit B", now - 27 * 86400);
        }
        p.record_success("Edit C", now - 600);
        p.record_success("Edit C", now - 600);
        p.record_success("Edit A", now);
        assert_eq!(first("edit", &p), "Edit C");
        assert_eq!(first("Edit B", &p), "Edit B");
        p.private = true;
        assert_eq!(first("edit", &p), "Edit A");
        p.private = false;
        p.layout.no_history = true;
        assert_eq!(first("edit", &p), "Edit A");
        p.layout.no_history = false;
        p.search.smart_ranking = false;
        assert_eq!(first("edit", &p), "Edit A");
        p.search.smart_ranking = true;
        assert_eq!(c.query("edit", &p, now + 31 * 86400).items[0].id, "Edit A");
    }

    #[test]
    fn nex_keeps_contiguous_matches_by_default_and_restores_legacy_order_when_relaxed() {
        let names = [
            "NexBrowser",
            "wlanext",
            "Application Verifier (X64)",
            "CustomInstallExec",
            "LegacyNetUXHost",
            "LicenseManagerShellext",
            "SangforPWEx",
            "SearchIndexer",
        ];
        let catalog = Catalog::new(names.map(|name| {
            let mut app = Target::new(
                name,
                name,
                Glyph::Application,
                D::Program(format!("{name}.exe").into()),
                "",
            );
            app.path_command = !matches!(
                name,
                "NexBrowser" | "Application Verifier (X64)" | "SangforPWEx"
            );
            app
        }));
        let query = |term: &str, p: &Preferences| {
            catalog
                .query(term, p, 0)
                .items
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        let mut p = Preferences::default();
        assert_eq!(query("nex", &p), names[..2]);
        assert_eq!(query("ＮＥＸ", &p), names[..2]);
        assert_eq!(query(">nex", &p), ["wlanext"]);
        let weak = Catalog::new([catalog.get("SangforPWEx").unwrap().clone()]);
        assert!(weak.query("nex", &p, 0).items.is_empty());
        p.search.match_mode = MatchMode::Relaxed;
        assert_eq!(query("nex", &p), names);
        assert_eq!(query(">nex", &p).len(), 5);
    }

    #[test]
    fn strict_fallback_limits_skips_per_word_and_excludes_path_commands() {
        let make =
            |name: &str| Target::new(name, name, Glyph::Application, D::Program(name.into()), "");
        let mut command = make("a-bc-d");
        command.path_command = true;
        let catalog = Catalog::new([
            make("a long abc-d"),
            make("ab--cd"),
            make("a---bcd"),
            command,
        ]);
        let mut p = Preferences::default();
        let items = catalog.query("abcd", &p, 0).items;
        assert_eq!(
            items.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["a long abc-d", "ab--cd"]
        );
        assert!(catalog.query(">abcd", &p, 0).items.is_empty());
        assert_eq!(catalog.query(">bc-", &p, 0).items[0].id, "a-bc-d");
        let combined = Catalog::new([make("abcd editor"), make("abc-d editor")]);
        assert_eq!(combined.query("abcd edi", &p, 0).items.len(), 1);
        p.search.match_mode = MatchMode::Relaxed;
        assert_eq!(catalog.query("abcd", &p, 0).items.len(), 4);
        assert_eq!(combined.query("abcd edi", &p, 0).items.len(), 2);
    }

    #[test]
    fn shorthand_and_typo_matching_only_promote_relevant_programs() {
        let c = Catalog::new(
            [
                "WeChat",
                "WeChat Uninstall",
                "Google Chrome",
                "Visual Studio Code",
                "Edge",
            ]
            .map(|name| Target::new(name, name, Glyph::Application, D::Program(name.into()), "")),
        );
        let p = Preferences::default();
        for (q, id) in [
            ("wx", "WeChat"),
            ("微信", "WeChat"),
            ("vscode", "Visual Studio Code"),
            ("谷歌浏览器", "Google Chrome"),
            ("chorme", "Google Chrome"),
            ("edgr", "Edge"),
        ] {
            assert_eq!(c.query(q, &p, 0).items[0].id, id, "{q}");
        }
        assert_eq!(c.query("wx", &p, 0).items.len(), 1);
    }

    #[test]
    fn typo_matches_single_and_multiword_titles_without_beating_exact_alias_or_prefix() {
        let chrome = Target::new(
            "chrome",
            "Google Chrome",
            Glyph::Application,
            D::Program("chrome.exe".into()),
            "",
        );
        let c = Catalog::new(
            ["记事本", "记事本 Plus", "微信", "向导"]
                .into_iter()
                .map(|s| Target::new(s, s, Glyph::Application, D::Program(s.into()), ""))
                .chain([chrome]),
        );
        let mut p = Preferences::default();
        assert_eq!(c.query("wei信", &p, 0).items[0].id, "微信");
        assert_eq!(c.query("记shi本", &p, 0).items[0].id, "记事本");
        assert_eq!(c.query("记 shi", &p, 0).items[0].id, "记事本");

        let typo_zh: Vec<_> = c
            .query("jishibne", &p, 0)
            .items
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(typo_zh, ["记事本", "记事本 Plus"]);
        assert_eq!(c.query("chorme", &p, 0).items[0].id, "chrome");

        p.favorites.push("chrome".into());
        p.aliases.insert("chorme".into(), vec!["记事本".into()]);
        let strict = c.query("chorme", &p, 0);
        assert!(strict.exact_alias);
        assert_eq!(strict.items.len(), 1);
        assert_eq!(strict.items[0].id, "记事本");
        p.search.match_mode = MatchMode::Relaxed;
        let ranked = c.query("chorme", &p, 0);
        assert!(ranked.exact_alias);
        assert_eq!(ranked.items[0].id, "记事本");
        assert_eq!(ranked.items[1].id, "chrome");
    }

    #[test]
    fn offline_home_layouts_rank_dedup_and_respect_privacy() {
        let c = catalog();
        let mut p = Preferences {
            favorites: vec!["微信".into()],
            ..Default::default()
        };
        p.record_success("向导", 10);
        p.record_success("记事本", 20);
        p.record_success("微信", 30);

        p.home = Home::Grid;
        let grid = c.query("", &p, 40);
        assert_eq!(grid.tiles, 1);
        let grid_ids: Vec<_> = grid.items.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(grid_ids, ["微信", "记事本", "向导"]);

        p.home = Home::List;
        let list = c.query("", &p, 40);
        assert_eq!(list.tiles, 0);
        let list_ids: Vec<_> = list.items.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(list_ids, ["微信", "记事本", "向导", "记事本 Plus"]);

        p.private = true;
        let private_list = c.query("", &p, 40);
        let private_ids: Vec<_> = private_list.items.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(private_ids, ["微信", "记事本", "记事本 Plus", "向导"]);

        p.home = Home::Minimal;
        assert!(c.query("", &p, 40).items.is_empty());
    }

    #[test]
    fn favorite_keyword_match_does_not_outrank_exact_title() {
        let catalog = Catalog::new([
            Target::new(
                "settings",
                "设置",
                Glyph::Settings,
                D::Settings,
                "flowgo settings",
            ),
            Target::new(
                "app:flowgo",
                "flowGo",
                Glyph::Application,
                D::Program(r"C:\Apps\flowgo.exe".into()),
                "",
            ),
            Target::new("other", "说明", Glyph::Settings, D::Settings, "flowgo"),
        ]);
        let p = Preferences::default();
        let ids: Vec<_> = catalog
            .query("flowgo", &p, 0)
            .items
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, ["app:flowgo", "settings", "other"]);
        for q in ["设置", "shezhi", "sz"] {
            assert_eq!(catalog.query(q, &p, 0).items[0].id, "settings", "{q}");
        }
    }
}

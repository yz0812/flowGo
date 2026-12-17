//! Dispatch one launcher input to built-in and external plugins.
use crate::{
    Context, Item, Manifest, Mode, Plugin, Query, Reply,
    manifest::{Cmd, Rule, compile, valid_keyword},
};
use flowgo_core::{PluginAction, PluginTarget, Target};
use regex::Regex;

/// Prefixes owned by the launcher itself.
const RESERVED: &[&str] = &[
    "app", "d", "f", "set", "w", "bm", "clip", "tab", "es", "wf", "p", "s",
];

pub struct ExternalJob {
    pub plugin: String,
    pub query: Query,
}

#[derive(Default)]
pub struct Dispatch {
    /// The input used a plugin keyword followed by a space: skip the application catalog.
    pub exclusive: bool,
    /// Built-in rows shown above catalog results.
    pub top: Vec<Target>,
    /// Built-in rows shown after catalog results.
    pub bottom: Vec<Target>,
    /// Work for external hosts. Keyword and regex rows go on top, over rows at the bottom.
    pub jobs: Vec<ExternalJob>,
}

struct External {
    manifest: Manifest,
    regex: Vec<(String, Regex, usize, usize)>,
    over: Vec<(String, usize, usize)>,
}

#[derive(Default)]
pub struct Registry {
    builtins: Vec<Box<dyn Plugin>>,
    externals: Vec<External>,
}

struct Binding {
    keyword: String,
    plugin: String,
    feature: String,
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

impl Registry {
    pub fn with_builtins() -> Self {
        Self {
            builtins: crate::builtin::all(),
            externals: vec![],
        }
    }

    /// Replace the external plugin set. Manifests must already be validated.
    pub fn set_externals(&mut self, manifests: Vec<Manifest>) {
        self.externals = manifests
            .into_iter()
            .filter(|m| m.validate().is_ok())
            .map(|manifest| {
                let mut regex = vec![];
                let mut over = vec![];
                for f in &manifest.features {
                    for c in &f.cmds {
                        match c {
                            Cmd::Rule(Rule::Regex {
                                pattern,
                                min_length,
                                max_length,
                                ..
                            }) => {
                                if let Ok(r) = compile(pattern) {
                                    regex.push((
                                        f.code.clone(),
                                        r,
                                        min_length.unwrap_or(1),
                                        max_length.unwrap_or(1000),
                                    ));
                                }
                            }
                            Cmd::Rule(Rule::Over {
                                min_length,
                                max_length,
                                ..
                            }) => over.push((
                                f.code.clone(),
                                min_length.unwrap_or(1),
                                max_length.unwrap_or(1000),
                            )),
                            Cmd::Keyword(_) => {}
                        }
                    }
                }
                External {
                    manifest,
                    regex,
                    over,
                }
            })
            .collect();
    }

    pub fn builtin_manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.builtins.iter().map(|b| b.manifest())
    }
    pub fn external_manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.externals.iter().map(|e| &e.manifest)
    }
    pub fn external(&self, id: &str) -> Option<&Manifest> {
        self.external_manifests().find(|m| m.id == id)
    }

    fn bindings(&self, cx: &Context) -> Vec<Binding> {
        let settings = &cx.prefs.plugins;
        let mut out = vec![];
        let mut push = |plugin: &str, declared: Vec<(String, String)>| {
            if !settings.enabled(plugin) {
                return;
            }
            let mut features: Vec<&String> = declared.iter().map(|(f, _)| f).collect();
            features.dedup();
            for (feature, keyword) in &declared {
                if settings.keywords.contains_key(&format!("{plugin}/{feature}")) {
                    continue;
                }
                out.push(Binding {
                    keyword: keyword.to_lowercase(),
                    plugin: plugin.into(),
                    feature: feature.clone(),
                });
            }
            for feature in features {
                if let Some(list) = settings.keywords.get(&format!("{plugin}/{feature}")) {
                    for keyword in list.iter().filter(|k| valid_keyword(k)) {
                        out.push(Binding {
                            keyword: keyword.to_lowercase(),
                            plugin: plugin.into(),
                            feature: feature.clone(),
                        });
                    }
                }
            }
        };
        for b in &self.builtins {
            push(&b.manifest().id, b.keywords(cx));
        }
        for e in &self.externals {
            push(&e.manifest.id, e.manifest.keywords());
        }
        out.retain(|b| !RESERVED.contains(&b.keyword.as_str()) && !cx.prefs.aliases.contains_key(&b.keyword));
        out
    }

    /// True when `word` is an active plugin keyword (used by the launcher router).
    pub fn is_keyword(&self, word: &str, cx: &Context) -> bool {
        let word = word.to_lowercase();
        self.bindings(cx).iter().any(|b| b.keyword == word)
    }

    fn builtin(&self, id: &str) -> Option<&dyn Plugin> {
        self.builtins
            .iter()
            .find(|b| b.manifest().id == id)
            .map(|b| b.as_ref())
    }

    fn convert(plugin: &str, feature: &str, items: Vec<Item>, start: &mut usize) -> Vec<(u8, Target)> {
        items
            .into_iter()
            .take(crate::MAX_ITEMS)
            .filter_map(|item| {
                let score = item.score;
                *start += 1;
                item.into_target(plugin, feature, *start).map(|t| (score, t))
            })
            .collect()
    }

    /// Run built-in plugins and plan external work.
    pub fn dispatch(&self, input: &str, cx: &Context) -> Dispatch {
        self.run(input, cx, true)
    }
    /// Plan external work only. Cheap: no plugin code runs.
    pub fn plan(&self, input: &str, cx: &Context) -> Dispatch {
        self.run(input, cx, false)
    }
    fn run(&self, input: &str, cx: &Context, builtins: bool) -> Dispatch {
        let raw = input.trim();
        let mut out = Dispatch::default();
        if raw.is_empty() || raw.len() > 4096 {
            return out;
        }
        let (head, rest) = match raw.split_once(char::is_whitespace) {
            Some((h, r)) => (h, Some(r.trim())),
            None => (raw, None),
        };
        let lower = head.to_lowercase();
        let mut scored: Vec<(u8, Target)> = vec![];
        let mut counter = 0;
        if let Some(b) = self.bindings(cx).into_iter().find(|b| b.keyword == lower) {
            let q = Query {
                feature: b.feature.clone(),
                keyword: head.into(),
                text: rest.unwrap_or("").into(),
                mode: Mode::Keyword,
            };
            out.exclusive = rest.is_some();
            if let Some(p) = self.builtin(&b.plugin) {
                if builtins {
                    scored.extend(Self::convert(&b.plugin, &b.feature, p.query(&q, cx), &mut counter));
                }
            } else {
                out.jobs.push(ExternalJob {
                    plugin: b.plugin,
                    query: q,
                });
            }
            if out.exclusive {
                scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
                out.top = scored.into_iter().map(|(_, t)| t).collect();
                return out;
            }
        }
        for b in self.builtins.iter().filter(|_| builtins) {
            let id = &b.manifest().id;
            if !cx.prefs.plugins.enabled(id) {
                continue;
            }
            let items = b.direct(raw, cx);
            if !items.is_empty() {
                scored.extend(Self::convert(id, "direct", items, &mut counter));
            }
        }
        let len = chars(raw);
        for e in &self.externals {
            let id = &e.manifest.id;
            if !cx.prefs.plugins.enabled(id) {
                continue;
            }
            for (feature, re, min, max) in &e.regex {
                if (*min..=*max).contains(&len) && re.is_match(raw) {
                    out.jobs.push(ExternalJob {
                        plugin: id.clone(),
                        query: Query {
                            feature: feature.clone(),
                            keyword: String::new(),
                            text: raw.into(),
                            mode: Mode::Regex,
                        },
                    });
                }
            }
            for (feature, min, max) in &e.over {
                if (*min..=*max).contains(&len) {
                    out.jobs.push(ExternalJob {
                        plugin: id.clone(),
                        query: Query {
                            feature: feature.clone(),
                            keyword: String::new(),
                            text: raw.into(),
                            mode: Mode::Over,
                        },
                    });
                }
            }
        }
        scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        for (score, t) in scored {
            if score >= 30 {
                out.top.push(t);
            } else {
                out.bottom.push(t);
            }
        }
        out
    }

    /// Run a built-in callback. External callbacks are routed by their hosts.
    pub fn action(&self, target: &PluginTarget, cx: &Context) -> Option<Reply> {
        let PluginAction::Callback { id, value } = &target.action else {
            return None;
        };
        if !cx.prefs.plugins.enabled(&target.plugin) {
            return None;
        }
        Some(self.builtin(&target.plugin)?.action(&target.feature, id, value, cx))
    }

    /// Keywords declared by a plugin before user overrides, as `(feature, keyword)`.
    pub fn declared(&self, id: &str, cx: &Context) -> Vec<(String, String)> {
        match self.builtin(id) {
            Some(b) => b.keywords(cx),
            None => self.external(id).map(Manifest::keywords).unwrap_or_default(),
        }
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.builtin(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Destination as D, Preferences};

    fn run(input: &str, p: &Preferences) -> Dispatch {
        Registry::with_builtins().dispatch(input, &Context { prefs: p, english: false })
    }

    #[test]
    fn keywords_are_exclusive_only_with_a_space_and_respect_settings() {
        let mut p = Preferences::default();
        let d = run("uuid", &p);
        assert!(!d.exclusive && !d.top.is_empty());
        let d = run("md5 abc", &p);
        assert!(d.exclusive);
        assert_eq!(d.top[0].destination, D::Copy("900150983cd24fb0d6963f7d28e17f72".into()));
        p.plugins.disabled.insert("builtin.hash".into());
        assert!(run("md5 abc", &p).top.is_empty());
        p.plugins.disabled.clear();
        p.plugins.keywords.insert("builtin.hash/md5".into(), vec!["m5".into()]);
        assert!(run("md5 abc", &p).top.is_empty());
        assert!(run("m5 abc", &p).exclusive);
        p.aliases.insert("m5".into(), vec!["x".into()]);
        assert!(!run("m5 abc", &p).exclusive);
    }

    #[test]
    fn direct_recognition_and_externals() {
        let p = Preferences::default();
        let d = run("1+2*3", &p);
        assert_eq!(d.top[0].destination, D::Copy("7".into()));
        assert!(run("notepad", &p).top.is_empty());
        let mut r = Registry::with_builtins();
        let m = Manifest::parse(
            r#"{"id":"x.ip","name":"IP","runtime":"node","main":"m.js","features":[{"code":"ip","cmds":["lookup",
            {"type":"regex","match":"^\\d{1,3}(\\.\\d{1,3}){3}$"},{"type":"over","minLength":3,"maxLength":5}]}]}"#,
        )
        .unwrap();
        r.set_externals(vec![m]);
        let cx = Context { prefs: &p, english: false };
        let d = r.dispatch("8.8.8.8", &cx);
        assert_eq!(d.jobs.len(), 1);
        assert_eq!(d.jobs[0].query.mode, Mode::Regex);
        assert_eq!(r.dispatch("abcd", &cx).jobs[0].query.mode, Mode::Over);
        let d = r.dispatch("lookup 1.1.1.1", &cx);
        assert!(d.exclusive && d.jobs[0].query.text == "1.1.1.1");
        assert!(!r.is_keyword("app", &cx));
    }
}

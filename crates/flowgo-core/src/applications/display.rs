//! Ordered launcher filters. A display rule is never a grant or a launch binding.
use super::{AppState, Application, Health, SourceKind};
use crate::{Discovery, Preferences};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Condition {
    Application(String),
    Directory(PathBuf),
    Wildcard(String),
    Regex(String),
    Publisher(String),
    Source(SourceKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    Show,
    Hide,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRule {
    pub name: String,
    pub enabled: bool,
    pub condition: Condition,
    pub action: Visibility,
    pub expires: Option<u64>,
}

impl DisplayRule {
    pub fn active(&self, stamp: u64) -> bool {
        self.enabled && self.expires.is_none_or(|end| stamp < end)
    }
}

#[derive(Clone, Debug)]
enum Matcher {
    Direct,
    Directory(PathBuf),
    Filename(Arc<Regex>),
    Company(String),
}

#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub struct CompiledRule {
    rule: DisplayRule,
    #[serde(skip)]
    matcher: Matcher,
}

impl PartialEq for CompiledRule {
    fn eq(&self, other: &Self) -> bool {
        self.rule == other.rule
    }
}
impl Eq for CompiledRule {}

fn valid_text(s: &str, limit: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= limit && !s.chars().any(char::is_control)
}

fn filename(pattern: &str) -> Result<Matcher, &'static str> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(256 * 1024)
        .dfa_size_limit(256 * 1024)
        .build()
        .map(|re| Matcher::Filename(Arc::new(re)))
        .map_err(|_| "文件名表达式无效或过于复杂")
}

impl TryFrom<DisplayRule> for CompiledRule {
    type Error = &'static str;
    fn try_from(rule: DisplayRule) -> Result<Self, Self::Error> {
        if !valid_text(&rule.name, 48) {
            return Err("请输入 1 至 48 个字符的规则名称");
        }
        if matches!(rule.expires, Some(0 | 253_402_214_401..)) {
            return Err("到期时间超出范围");
        }
        let matcher = match &rule.condition {
            Condition::Application(id) if valid_text(id, 256) => Matcher::Direct,
            Condition::Source(_) => Matcher::Direct,
            Condition::Directory(dir)
                if dir.is_absolute()
                    && dir.to_str().is_some_and(|s| valid_text(s, 1024))
                    && !dir.components().any(|v| matches!(v, Component::ParentDir)) =>
            {
                Matcher::Directory(PathBuf::from(dir.to_string_lossy().to_lowercase()))
            }
            Condition::Directory(_) => return Err("请填写完整的程序目录，不能包含上级目录引用"),
            Condition::Publisher(company) if valid_text(company, 128) => {
                Matcher::Company(company.to_lowercase())
            }
            Condition::Wildcard(glob) if valid_text(glob, 256) && !glob.contains(['/', '\\']) => {
                let escaped = regex::escape(glob).replace(r"\*", ".*").replace(r"\?", ".");
                filename(&format!(r"\A{escaped}\z"))?
            }
            Condition::Regex(expr) if valid_text(expr, 256) => filename(expr)?,
            _ => return Err("请检查匹配条件的内容和长度"),
        };
        Ok(Self { rule, matcher })
    }
}

impl CompiledRule {
    pub fn rule(&self) -> &DisplayRule {
        &self.rule
    }
    /// Raw hits for previews include paused rules and overridden matches.
    pub fn matches(&self, app: &Application) -> bool {
        match &self.matcher {
            Matcher::Direct => match &self.rule.condition {
                Condition::Application(id) => *id == app.target.id,
                Condition::Source(kind) => app.sources.iter().any(|s| s.kind == *kind),
                _ => false,
            },
            Matcher::Company(name) => app.metadata.company.trim().to_lowercase() == *name,
            Matcher::Directory(root) => app
                .program
                .parent()
                .and_then(Path::to_str)
                .is_some_and(|dir| Path::new(&dir.to_lowercase()).starts_with(root)),
            Matcher::Filename(re) => app
                .program
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| re.is_match(s)),
        }
    }
}

/// Validate before compiling. Limit the number of patterns even in imported documents.
#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<DisplayRule>")]
pub struct DisplayRules(Vec<CompiledRule>);

impl TryFrom<Vec<DisplayRule>> for DisplayRules {
    type Error = &'static str;
    fn try_from(rules: Vec<DisplayRule>) -> Result<Self, Self::Error> {
        if rules.len() > Self::LIMIT {
            return Err("最多可设置 64 条展示规则");
        }
        rules
            .into_iter()
            .map(CompiledRule::try_from)
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

impl DisplayRules {
    pub const LIMIT: usize = 64;
    pub fn entries(&self) -> &[CompiledRule] {
        &self.0
    }
    pub fn to_vec(&self) -> Vec<DisplayRule> {
        self.0.iter().map(|r| r.rule.clone()).collect()
    }
    /// Editing one pattern should not recompile every other expression for each keystroke.
    pub fn with_rule(
        &self,
        index: Option<usize>,
        rule: CompiledRule,
    ) -> Result<Self, &'static str> {
        let mut next = self.clone();
        if let Some(i) = index {
            *next.0.get_mut(i).ok_or("规则已变化，请重新选择")? = rule;
        } else if next.0.len() < Self::LIMIT {
            next.0.push(rule);
        } else {
            return Err("最多可设置 64 条展示规则");
        }
        Ok(next)
    }
    pub fn next_expiry(&self, stamp: u64) -> Option<u64> {
        self.0
            .iter()
            .filter(|r| r.rule.active(stamp))
            .filter_map(|r| r.rule.expires)
            .min()
    }
}

impl Application {
    pub fn state(&self, p: &Preferences) -> AppState {
        self.state_at(p, crate::now())
    }

    pub fn state_at(&self, p: &Preferences, stamp: u64) -> AppState {
        self.decision(p, stamp).0
    }

    /// The index identifies only a rule that actually determines display.
    pub fn decision(&self, p: &Preferences, stamp: u64) -> (AppState, Option<usize>) {
        let id = &self.target.id;
        if p.hidden_apps.contains(id) {
            return (AppState::Hidden, None);
        }
        if self.health != Health::Available || self.primary_unavailable(p) {
            return (AppState::Broken, None);
        }
        if p.approved_apps.contains(id) {
            return (AppState::Included, None);
        }
        let hit = p
            .display_rules
            .entries()
            .iter()
            .enumerate()
            .find(|(_, r)| r.rule.active(stamp) && r.matches(self));
        if let Some((i, rule)) = hit
            && rule.rule.action == Visibility::Hide
        {
            return (AppState::Hidden, Some(i));
        }
        if self.changed || self.elevated || p.discovery == Discovery::Review {
            return (AppState::Review, None);
        }
        if let Some((i, _)) = hit {
            return (AppState::Included, Some(i));
        }
        if !self.recommended
            && (p.discovery == Discovery::Smart
                || self.sources.iter().any(|s| match s.kind {
                    SourceKind::ProgramFiles | SourceKind::UserPrograms | SourceKind::Indexed => {
                        true
                    }
                    SourceKind::Folder if p.discovery == Discovery::Custom => {
                        p.folder_rule(&s.root).smart
                    }
                    _ => false,
                }))
        {
            if !self.sources.is_empty()
                && self.sources.iter().all(|s| s.artifact_reason().is_some())
                && !p.bound(id)
            {
                (AppState::FileOnly, None)
            } else {
                (AppState::Review, None)
            }
        } else {
            (AppState::Included, None)
        }
    }
}

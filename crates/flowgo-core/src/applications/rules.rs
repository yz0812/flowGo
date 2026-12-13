use super::Source;
use crate::Preferences;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    Legacy,
    Shortcuts,
    Registered,
    Packaged,
    Running,
    System,
    ControlPanel,
    ProgramFiles,
    UserPrograms,
    Path,
    Pinned,
    Indexed,
    Folder,
    Manual,
}

impl SourceKind {
    pub const SWITCHES: [Self; 11] = [
        Self::Shortcuts,
        Self::Registered,
        Self::Packaged,
        Self::System,
        Self::ProgramFiles,
        Self::UserPrograms,
        Self::Path,
        Self::Pinned,
        Self::Running,
        Self::ControlPanel,
        Self::Indexed,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "原有来源",
            Self::Shortcuts => "开始菜单与桌面",
            Self::Registered => "安装记录",
            Self::Packaged => "打包应用",
            Self::Running => "已运行应用",
            Self::System => "系统工具",
            Self::ControlPanel => "控制面板与管理工具",
            Self::ProgramFiles => "Program Files",
            Self::UserPrograms => "用户安装目录",
            Self::Path => "PATH 命令",
            Self::Pinned => "任务栏固定项",
            Self::Indexed => "已授权索引目录",
            Self::Folder => "自定义目录",
            Self::Manual => "手动指定",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceOptions {
    pub system: bool,
    pub registered: bool,
    pub packaged: bool,
    pub running: bool,
    pub control_panel: bool,
    pub program_files: bool,
    pub user_programs: bool,
    pub path: bool,
    pub pinned: bool,
}

impl Default for SourceOptions {
    // Older documents did not authorize the additional scans.
    fn default() -> Self {
        Self {
            system: true,
            registered: false,
            packaged: false,
            running: false,
            control_panel: false,
            program_files: false,
            user_programs: false,
            path: false,
            pinned: false,
        }
    }
}

impl SourceOptions {
    pub fn fresh() -> Self {
        Self {
            system: true,
            registered: true,
            packaged: true,
            running: true,
            control_panel: true,
            program_files: true,
            user_programs: true,
            path: true,
            pinned: true,
        }
    }
}

impl Preferences {
    pub fn source_switch(&mut self, kind: SourceKind) -> Option<&mut bool> {
        Some(match kind {
            SourceKind::Shortcuts => &mut self.shortcuts,
            SourceKind::System => &mut self.source_options.system,
            SourceKind::Registered => &mut self.source_options.registered,
            SourceKind::Packaged => &mut self.source_options.packaged,
            SourceKind::Running => &mut self.source_options.running,
            SourceKind::ControlPanel => &mut self.source_options.control_panel,
            SourceKind::ProgramFiles => &mut self.source_options.program_files,
            SourceKind::UserPrograms => &mut self.source_options.user_programs,
            SourceKind::Path => &mut self.source_options.path,
            SourceKind::Pinned => &mut self.source_options.pinned,
            SourceKind::Indexed => &mut self.indexed_apps,
            _ => return None,
        })
    }
    pub fn same_folder_scan(&self, next: &Self) -> bool {
        self.folders == next.folders
            && (self.folder_rules == next.folder_rules
                || self.folders.iter().all(|root| {
                    let old = self.folder_rule(root);
                    let new = next.folder_rule(root);
                    old == FolderRule {
                        name: old.name.clone(),
                        category: old.category.clone(),
                        template: old.template.clone(),
                        weight: old.weight,
                        ..new
                    }
                }))
    }

    pub fn folder_rule(&self, root: &Path) -> FolderRule {
        self.folder_rules.get(root).cloned().unwrap_or(FolderRule {
            depth: 4,
            ..Default::default()
        })
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum FolderWeight {
    Lower,
    #[default]
    Normal,
    Higher,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FolderRule {
    pub weight: FolderWeight,
    pub category: String,
    pub template: String,
    pub name: String,
    pub enabled: bool,
    pub depth: usize,
    pub exe: bool,
    pub lnk: bool,
    pub include: String,
    pub exclude: String,
    pub smart: bool,
    pub track: bool,
}

impl Default for FolderRule {
    fn default() -> Self {
        Self {
            name: String::new(),
            weight: FolderWeight::Normal,
            category: String::new(),
            template: String::new(),
            enabled: true,
            depth: 2,
            exe: true,
            lnk: true,
            include: String::new(),
            exclude: String::new(),
            smart: true,
            track: true,
        }
    }
}

fn patterns(value: &str) -> impl Iterator<Item = &str> {
    value
        .split([';', '；'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// Bounded patterns, no recursion. '?' consumes one Unicode character.
fn wildcard(pattern: &str, text: &str) -> bool {
    let pattern = pattern
        .to_lowercase()
        .replace('/', "\\")
        .chars()
        .collect::<Vec<_>>();
    let text = text.chars().collect::<Vec<_>>();
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < text.len() {
        match pattern.get(i) {
            Some('*') => {
                i += 1;
                star = Some((i, j));
            }
            Some(c) if *c == '?' || *c == text[j] => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((back, n)) => {
                    i = back;
                    j = n + 1;
                    star = Some((i, j));
                }
                None => return false,
            },
        }
    }
    pattern[i..].iter().all(|c| *c == '*')
}

impl FolderRule {
    pub const MAX_DEPTH: usize = 8;
    pub fn valid(&self) -> bool {
        self.validate_display().is_ok()
            && self.depth <= Self::MAX_DEPTH
            && (self.exe || self.lnk)
            && self.name.chars().count() <= 64
            && !self.name.chars().any(char::is_control)
            && [&self.include, &self.exclude].iter().all(|s| {
                s.chars().count() <= 512
                    && !s.chars().any(char::is_control)
                    && patterns(s).count() <= 32
            })
    }

    pub fn validate_display(&self) -> Result<(), &'static str> {
        if self.category.chars().count() > 32 || self.category.chars().any(char::is_control) {
            return Err("分类最多 32 个字符，不支持控制字符。");
        }
        if self.template.chars().count() > 96
            || self.template.chars().any(char::is_control)
            || self.expand("名称", "目录").is_none()
        {
            return Err("显示名模板最多 96 个字符，仅支持 {name}、{folder}、{category}。");
        }
        Ok(())
    }

    /// Parse the template once. Placeholders in user-supplied values stay literal.
    fn expand(&self, name: &str, folder: &str) -> Option<String> {
        let mut remaining = self.template.trim();
        let mut output = String::new();
        while let Some((text, start)) = remaining.split_once('{') {
            if text.contains('}') {
                return None;
            }
            let (key, rest) = start.split_once('}')?;
            output.push_str(text);
            output.push_str(match key {
                "name" => name,
                "folder" => folder,
                "category" => self.category.trim(),
                _ => return None,
            });
            remaining = rest;
        }
        if remaining.contains('}') {
            return None;
        }
        output.push_str(remaining);
        Some(output)
    }

    pub fn title<'a>(&self, name: &'a str, root: &Path) -> std::borrow::Cow<'a, str> {
        if self.template.trim().is_empty() {
            return name.into();
        }
        let folder = root.file_name().unwrap_or_default().to_string_lossy();
        match self.expand(name, &folder) {
            Some(value) if !value.trim().is_empty() => {
                std::borrow::Cow::Owned(value.trim().chars().take(128).collect())
            }
            _ => name.into(),
        }
    }

    fn matches(&self, relative: &Path, dir: bool) -> bool {
        if self.include.is_empty() && self.exclude.is_empty() {
            return true;
        }
        let path = relative.to_string_lossy().replace('/', "\\").to_lowercase();
        let name = path.rsplit('\\').next().unwrap_or("");
        let hit = |pattern: &str| {
            wildcard(
                pattern,
                if pattern.contains(['/', '\\']) {
                    &path
                } else {
                    name
                },
            )
        };
        if patterns(&self.exclude).any(hit) {
            return false;
        }
        let mut include = patterns(&self.include).peekable();
        dir || include.peek().is_none() || include.any(hit)
    }

    pub fn allows_dir(&self, relative: &Path) -> bool {
        self.enabled && relative.components().count() <= self.depth && self.matches(relative, true)
    }

    pub fn allows_file(&self, relative: &Path) -> bool {
        self.enabled
            && relative.extension().is_some_and(|ext| {
                (self.exe && ext.eq_ignore_ascii_case("exe"))
                    || (self.lnk && ext.eq_ignore_ascii_case("lnk"))
            })
            && relative.components().count() <= self.depth + 1
            && self.matches(relative, false)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub root: PathBuf,
    pub kind: SourceKind,
    pub rule: FolderRule,
}

impl Scope {
    pub fn retains(&self, source: &Source) -> bool {
        if self.root != source.root
            || !(source.kind == self.kind || source.kind == SourceKind::Legacy)
        {
            return false;
        }
        if matches!(
            self.kind,
            SourceKind::Running | SourceKind::Packaged | SourceKind::Indexed
        ) {
            return false;
        }
        if self.kind == SourceKind::Registered {
            return source.kind == self.kind
                && source.path.is_absolute()
                && source
                    .path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        }
        if self.kind == SourceKind::Manual {
            return source.path == self.root;
        }
        let Ok(relative) = source.path.strip_prefix(&self.root) else {
            return false;
        };
        relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            && self.rule.allows_file(relative)
            && relative
                .ancestors()
                .skip(1)
                .all(|p| self.rule.allows_dir(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_exclusions_and_type_filters_apply_to_saved_sources() {
        let mut scope = Scope {
            root: r"C:\tools".into(),
            kind: SourceKind::Folder,
            rule: FolderRule {
                include: "工?.EXE; *.lnk".into(),
                exclude: r"build\*；temp; 工甲.exe".into(),
                depth: 1,
                ..Default::default()
            },
        };
        let source = |name: &str| Source {
            root: r"C:\tools".into(),
            kind: SourceKind::Folder,
            path: Path::new(r"C:\tools").join(name),
        };
        for path in [
            r"build\工具.exe",
            r"temp\test.lnk",
            r"a\b\工具.exe",
            "工甲.exe",
            "工乙.msi",
            "tool.exe",
            r"..\工具.exe",
        ] {
            assert!(!scope.retains(&source(path)), "{path}");
        }
        assert!(scope.retains(&source(r"bin\工具.exe")));
        assert!(scope.retains(&source("link.lnk")));
        scope.rule.depth = 0;
        scope.rule.lnk = false;
        assert!(!scope.retains(&source(r"bin\工具.exe")));
        assert!(!scope.retains(&source("link.lnk")));
        assert!(scope.retains(&source("工具.exe")));
        scope.rule.enabled = false;
        assert!(!scope.retains(&source("工具.exe")));
        scope.rule.exe = false;
        assert!(!scope.rule.valid());
    }
}

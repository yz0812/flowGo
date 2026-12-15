//! Explicit local name-index scopes. Application folders and remote accesses are independent.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub fn share_cache_name(name: &str) -> bool {
    name.strip_prefix("share-v1-")
        .and_then(|v| v.strip_suffix(".cache"))
        .is_some_and(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Root {
    pub path: PathBuf,
    pub identity: String,
    pub alias: String,
}

impl Root {
    /// The drive groups existing scopes for display. Directory identity must
    /// still be verified separately before every scan.
    pub fn drive(&self) -> Option<u8> {
        let Component::Prefix(prefix) = self.path.components().next()? else {
            return None;
        };
        match prefix.kind() {
            std::path::Prefix::Disk(drive) => Some(drive.to_ascii_uppercase()),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct IndexSettings {
    pub enabled: bool,
    pub roots: Vec<Root>,
    pub excluded: Vec<PathBuf>,
    pub history: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub use_journal: bool,
}

fn normal(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|c| match c {
            Component::Prefix(p) => matches!(p.kind(), std::path::Prefix::Disk(_)),
            Component::RootDir => true,
            Component::Normal(n) => n
                .to_str()
                .is_some_and(|s| !s.contains([':', '\0']) && !s.ends_with([' ', '.'])),
            _ => false,
        })
}

/// Component-wise Windows comparison for *excluding* paths, also when the casing differs.
/// Never use this helper to grant access to a path supplied by a client.
pub fn covered(path: &Path, parent: &Path) -> bool {
    let mut components = path.components();
    parent.components().all(|p| {
        components.next().is_some_and(|s| {
            s.as_os_str().to_string_lossy().to_lowercase()
                == p.as_os_str().to_string_lossy().to_lowercase()
        })
    })
}

impl IndexSettings {
    pub fn valid(&self) -> bool {
        self.roots.iter().enumerate().all(|(i, r)| {
            normal(&r.path)
                && r.identity.starts_with("dir:")
                && !r.alias.is_empty()
                && r.alias.chars().count() <= 64
                && r.alias
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                && !self.roots[..i].iter().any(|other| {
                    other.alias.to_lowercase() == r.alias.to_lowercase()
                        || other.identity == r.identity
                        || covered(&other.path, &r.path)
                        || covered(&r.path, &other.path)
                })
        }) && self.excluded.iter().all(|p| {
            normal(p)
                && self
                    .roots
                    .iter()
                    .any(|r| covered(p, &r.path) && !covered(&r.path, p))
        })
    }
    pub fn revoke(&mut self, id: &str) {
        if let Some(r) = self.roots.iter().find(|r| r.identity == id) {
            self.excluded.retain(|p| !covered(p, &r.path));
        }
        self.roots.retain(|r| r.identity != id);
    }
    pub fn excludes(&self, path: &Path) -> bool {
        self.excluded.iter().any(|p| covered(path, p))
    }
}

/// A bare launcher alias opens its authorized directory. Explicit file prefixes
/// and the professional browser keep their existing query grammar.
#[derive(Debug, PartialEq, Eq)]
pub enum DirectoryQuery<'a> {
    Open(&'a Root),
    Search(&'a Root),
    Unavailable(DirectoryError),
}

#[derive(Debug, PartialEq, Eq)]
pub enum DirectoryError {
    Disabled,
    MissingAlias,
    Unknown(String),
    Unavailable(String),
}

impl IndexSettings {
    pub fn directory_query(&self, input: &str) -> Option<DirectoryQuery<'_>> {
        let query = input.trim().strip_prefix('@')?;
        let alias = query.split_whitespace().next().unwrap_or_default();
        if !self.enabled {
            return Some(DirectoryQuery::Unavailable(DirectoryError::Disabled));
        }
        if alias.is_empty() || query.starts_with(char::is_whitespace) {
            return Some(DirectoryQuery::Unavailable(DirectoryError::MissingAlias));
        }
        let key = alias.to_lowercase();
        let mut matches = self
            .roots
            .iter()
            .filter(|root| root.alias.to_lowercase() == key);
        let Some(root) = matches.next() else {
            return Some(DirectoryQuery::Unavailable(DirectoryError::Unknown(
                alias.into(),
            )));
        };
        if matches.next().is_some() || self.excludes(&root.path) {
            return Some(DirectoryQuery::Unavailable(DirectoryError::Unavailable(
                alias.into(),
            )));
        }
        if query == alias {
            Some(DirectoryQuery::Open(root))
        } else {
            Some(DirectoryQuery::Search(root))
        }
    }
}
impl Root {
    pub fn launcher_target(&self) -> crate::Target {
        use crate::{Destination, Glyph, Target};
        let title = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.alias);
        Target::new(
            format!("temporary:directory:{}", self.identity),
            title,
            Glyph::Folder,
            Destination::Folder(self.path.clone()),
            "",
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Path,
    Size,
    Modified,
    Created,
}

/// A single folder level is always relative to the request's authorized root.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub relative: PathBuf,
    pub identity: String,
}

impl Folder {
    pub fn valid(&self) -> bool {
        self.identity.starts_with("dir:")
            && self.identity.len() <= 160
            && self.relative.components().all(|part| match part {
                Component::Normal(name) => name
                    .to_str()
                    .is_some_and(|s| !s.contains([':', '\0']) && !s.ends_with([' ', '.'])),
                _ => false,
            })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Request {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
    pub input: String,
    pub category: Category,
    pub root: Option<String>,
    pub sort: Sort,
    pub reverse: bool,
    pub min_bytes: u64,
    pub modified_days: u32,
    pub offset: usize,
    pub limit: usize,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            input: String::new(),
            folder: None,
            category: Category::All,
            root: None,
            sort: Sort::Name,
            reverse: false,
            min_bytes: 0,
            modified_days: 0,
            offset: 0,
            limit: 250,
        }
    }
}
impl Request {
    pub fn valid_scope(&self) -> bool {
        self.folder
            .as_ref()
            .is_none_or(|f| f.valid() && self.root.as_ref().is_some_and(|r| r.starts_with("dir:")))
    }

    /// Keep relative time filters, sort and the scope, never the current page.
    pub fn bookmark(&self) -> Self {
        Self {
            offset: 0,
            limit: 250,
            ..self.clone()
        }
    }
    pub fn has_conditions(&self) -> bool {
        !self.input.trim().is_empty()
            || self.category != Category::All
            || self.root.is_some()
            || self.min_bytes != 0
            || self.modified_days != 0
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_alias_is_a_directory_and_keywords_stay_scoped() {
        use DirectoryQuery::*;
        let root = Root {
            path: r"D:\Samples\工作资料".into(),
            identity: "dir:sample".into(),
            alias: "Work".into(),
        };
        let mut p = IndexSettings {
            enabled: true,
            roots: vec![root.clone()],
            ..Default::default()
        };
        assert_eq!(p.directory_query("  @WORK  "), Some(Open(&root)));
        assert_eq!(p.directory_query("@work 合同"), Some(Search(&root)));
        assert_eq!(
            p.directory_query("@work\text:rs dm:today"),
            Some(Search(&root))
        );
        assert_eq!(p.directory_query("f @work"), None);
        assert_eq!(p.directory_query("work"), None);
        for input in ["@", "@ work", "@work2", "@work/subdir", "@missing 合同"] {
            assert!(matches!(p.directory_query(input), Some(Unavailable(_))));
        }
        let t = root.launcher_target();
        assert!(!t.persistent() && t.destination.path() == Some(root.path.as_path()));
        assert!(!t.id.contains("工作资料"));
        p.enabled = false;
        assert!(matches!(p.directory_query("@work"), Some(Unavailable(_))));
        p.enabled = true;
        p.revoke(&root.identity);
        assert!(matches!(
            p.directory_query("@work 合同"),
            Some(Unavailable(_))
        ));
    }

    #[test]
    fn scope_intersections_and_names_are_component_aware() {
        let mut config = IndexSettings::default();
        config.roots.push(Root {
            path: r"D:\项目".into(),
            identity: "dir:1".into(),
            alias: "demo".into(),
        });
        config.excluded.push(r"D:\项目\Build".into());
        assert!(config.valid() && config.excludes(Path::new(r"d:\项目\build\file")));
        assert!(!config.excludes(Path::new(r"D:\项目\build2\a")));
        config.roots.push(Root {
            path: r"d:\项目\src".into(),
            identity: "dir:2".into(),
            alias: "src".into(),
        });
        assert!(!config.valid());
        config.roots[1].path = r"D:\项目副本".into();
        assert!(config.valid());
        config.revoke("dir:1");
        assert!(config.valid() && config.excluded.is_empty());
    }
}

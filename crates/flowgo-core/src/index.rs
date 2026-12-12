//! Explicit local name-index scopes. Application folders and remote accesses are independent.
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Root {
    pub path: PathBuf,
    pub identity: String,
    pub alias: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct IndexSettings {
    pub enabled: bool,
    pub roots: Vec<Root>,
    pub excluded: Vec<PathBuf>,
    pub history: bool,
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

#[cfg(test)]
mod tests {
    use super::*;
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

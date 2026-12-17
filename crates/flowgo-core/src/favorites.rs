//! Named favorites are presentation metadata on existing target IDs. Nothing
//! here changes a program name, executable, launch binding or command line.
use crate::{Preferences, Target, bookmarks::safe_text};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Label {
    pub name: String,
    pub category: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Collection {
    pub groups: Vec<String>,
    pub labels: BTreeMap<String, Label>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unsorted,
    Group(String),
}

impl Filter {
    pub fn title(&self) -> &str {
        match self {
            Self::All => "全部收藏",
            Self::Unsorted => "默认",
            Self::Group(group) => group,
        }
    }
    pub fn named(category: &str) -> Self {
        if category.is_empty() {
            Self::Unsorted
        } else {
            Self::Group(category.into())
        }
    }
    pub fn includes(&self, collection: &Collection, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Unsorted => collection.category(id).is_empty(),
            Self::Group(group) => collection.category(id) == group,
        }
    }
    pub fn available(&self, c: &Collection) -> bool {
        !matches!(self, Self::Group(name) if !c.groups.contains(name))
    }
}

fn valid_label(s: &str, len: usize) -> bool {
    s.trim() == s && safe_text(s) && s.chars().count() <= len
}
fn valid_group(s: &str) -> bool {
    !matches!(s, "" | "全部" | "全部收藏" | "未分类") && valid_label(s, 24)
}
impl Collection {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.labels.is_empty()
    }
    pub fn category(&self, id: &str) -> &str {
        self.labels
            .get(id)
            .map_or("", |label| label.category.as_str())
    }
    pub fn display<'a>(&'a self, id: &str, fallback: &'a str) -> &'a str {
        self.labels
            .get(id)
            .map(|l| l.name.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
    }
    pub fn decorate(&self, mut target: Target) -> Target {
        let display = self.display(&target.id, &target.title);
        if display != target.title {
            target.keywords.push(' ');
            target.keywords.push_str(&target.title);
            target.title = display.into();
        }
        target
    }
    pub fn valid(&self, ids: &[String]) -> bool {
        let mut seen = BTreeSet::new();
        self.groups.len() <= 64
            && self
                .groups
                .iter()
                .all(|name| valid_group(name) && seen.insert(name.to_lowercase()))
            && self.labels.iter().all(|(id, l)| {
                !id.starts_with("temporary:")
                    && ids.contains(id)
                    && valid_label(&l.name, 64)
                    && (l.category.is_empty() || self.groups.contains(&l.category))
            })
    }
    pub fn filters(&self) -> impl Iterator<Item = Filter> + '_ {
        [Filter::All, Filter::Unsorted]
            .into_iter()
            .chain(self.groups.iter().cloned().map(Filter::Group))
    }
    pub fn set_group(
        &mut self,
        previous: Option<&str>,
        name: &str,
    ) -> Result<String, &'static str> {
        let name = name.trim();
        // Older settings can already contain a user group called 默认 or Default.
        // Reserve the display name for new edits without invalidating those files.
        if !valid_group(name)
            || (previous != Some(name) && (name == "默认" || name.eq_ignore_ascii_case("Default")))
        {
            return Err("请填写 1 至 24 个字符的分类名，不能使用保留名称。");
        }
        if self
            .groups
            .iter()
            .any(|g| Some(g.as_str()) != previous && g.to_lowercase() == name.to_lowercase())
        {
            return Err("分类名称已存在。");
        }
        if let Some(old) = previous {
            let group = self
                .groups
                .iter_mut()
                .find(|g| g.as_str() == old)
                .ok_or("分类已移除。")?;
            *group = name.into();
            for label in self.labels.values_mut().filter(|l| l.category == old) {
                label.category = name.into();
            }
        } else {
            if self.groups.len() >= 64 {
                return Err("最多创建 64 个分类。");
            }
            self.groups.push(name.into());
        }
        Ok(name.into())
    }
    pub fn delete_group(&mut self, name: &str) {
        self.groups.retain(|s| s != name);
        self.labels.retain(|_, l| {
            if l.category == name {
                l.category.clear();
            }
            !l.category.is_empty() || !l.name.is_empty()
        });
    }
    pub fn move_group(&mut self, name: &str, by: isize) {
        if let Some(i) = self.groups.iter().position(|n| n == name)
            && let Some(next) = i.checked_add_signed(by)
            && next < self.groups.len()
        {
            self.groups.swap(i, next);
        }
    }
    pub fn move_label(&mut self, old: &str, new: &str) {
        if let Some(value) = self.labels.remove(old) {
            self.labels.insert(new.into(), value);
        }
    }
}

impl Preferences {
    pub fn label_favorite(
        &mut self,
        id: &str,
        name: &str,
        category: &str,
    ) -> Result<(), &'static str> {
        if !self.favorite(id) || id.starts_with("temporary:") {
            return Err("收藏已移除。");
        }
        let name = name.trim();
        if !valid_label(name, 64) {
            return Err("收藏显示名最多 64 个字符，不能包含控制字符。");
        }
        if !category.is_empty() && !self.collection.groups.iter().any(|s| s == category) {
            return Err("分类已变化，请重新选择。");
        }
        if name.is_empty() && category.is_empty() {
            self.collection.labels.remove(id);
        } else {
            self.collection.labels.insert(
                id.into(),
                Label {
                    name: name.into(),
                    category: category.into(),
                },
            );
        }
        Ok(())
    }
    /// Move between stable IDs. Use only matching slots for a filtered list, so
    /// unrelated favorites keep their position even when categories interleave.
    pub fn move_favorite(&mut self, id: &str, to: &str, scope: &Filter) -> bool {
        let slots: Vec<_> = self
            .favorites
            .iter()
            .enumerate()
            .filter_map(|(i, k)| scope.includes(&self.collection, k).then_some(i))
            .collect();
        let pos = |key: &str| slots.iter().position(|i| self.favorites[*i] == key);
        let (Some(from), Some(dest)) = (pos(id), pos(to)) else {
            return false;
        };
        if from == dest {
            return false;
        }
        for i in from.min(dest)..from.max(dest) {
            let index = if from < dest {
                i
            } else {
                from - 1 - (i - dest)
            };
            self.favorites.swap(slots[index], slots[index + 1]);
        }
        true
    }
    pub fn replace_favorite(&mut self, id: &str, new: &str) -> Result<(), &'static str> {
        if new.is_empty() || new.starts_with("temporary:") || self.favorite(new) {
            return Err("目标不可用或已在收藏中。");
        }
        let slot = self
            .favorites
            .iter_mut()
            .find(|v| v.as_str() == id)
            .ok_or("收藏已移除。")?;
        *slot = new.into();
        self.collection.move_label(id, new);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prefs() -> Preferences {
        Preferences {
            favorites: ["a", "b", "c", "d", "e"].map(String::from).into(),
            ..Default::default()
        }
    }
    #[test]
    fn filtered_drag_both_directions_leaves_other_groups_in_place() {
        let mut p = prefs();
        p.collection.set_group(None, "工作").unwrap();
        let work = Filter::Group("工作".into());
        for id in ["a", "c", "e"] {
            p.label_favorite(id, "", "工作").unwrap();
        }
        assert!(p.move_favorite("e", "a", &work));
        assert_eq!(p.favorites, ["e", "b", "a", "d", "c"]);
        assert!(p.move_favorite("e", "c", &work));
        assert_eq!(p.favorites, ["a", "b", "c", "d", "e"]);
        assert!(!p.move_favorite("a", "d", &work));
        assert!(!p.move_favorite("bad", "a", &Filter::All));
        assert!(p.move_favorite("a", "c", &Filter::All));
        assert_eq!(p.favorites, ["b", "c", "a", "d", "e"]);
    }
    #[test]
    fn default_group_keeps_existing_membership_and_legacy_names() {
        let mut p = prefs();
        assert_eq!(Filter::named("").title(), "默认");
        assert!(p.collection.set_group(None, " 默认 ").is_err());
        assert!(p.collection.set_group(None, "default").is_err());
        p.collection.groups.push("默认".into());
        p.label_favorite("a", "", "默认").unwrap();
        assert!(p.collection.valid(&p.favorites));
        assert!(!Filter::Unsorted.includes(&p.collection, "a"));
        p.collection.delete_group("默认");
        assert!(Filter::Unsorted.includes(&p.collection, "a"));
    }

    #[test]
    fn groups_and_repair_preserve_names_but_not_other_bindings() {
        let mut p = prefs();
        p.collection.set_group(None, "Dev").unwrap();
        p.collection.set_group(None, "常用").unwrap();
        assert!(p.collection.set_group(None, "dev").is_err());
        assert!(p.collection.set_group(None, " 未分类 ").is_err());
        assert!(p.collection.set_group(None, "invalid\nname").is_err());
        p.collection.move_group("常用", -1);
        assert_eq!(p.collection.groups, ["常用", "Dev"]);
        p.label_favorite("a", "工作终端", "Dev").unwrap();
        p.label_favorite("b", "", "Dev").unwrap();
        p.collection.set_group(Some("Dev"), "工作").unwrap();
        assert_eq!(p.collection.category("a"), "工作");
        p.aliases.insert("old".into(), vec!["a".into()]);
        assert!(p.replace_favorite("a", "d").is_err());
        assert!(p.replace_favorite("a", "temporary:file:x").is_err());
        p.replace_favorite("a", "new").unwrap();
        assert_eq!(p.aliases["old"], ["a"]);
        assert_eq!(p.collection.category("new"), "工作");
        p.collection.delete_group("工作");
        assert_eq!(p.collection.display("new", "fallback"), "工作终端");
        assert_eq!(p.collection.category("new"), "");
        assert!(p.favorite("b") && !p.collection.labels.contains_key("b"));
        assert!(p.collection.valid(&p.favorites));
        p.toggle_favorite("new");
        assert!(!p.collection.labels.contains_key("new"));
    }
    #[test]
    fn renamed_targets_keep_original_search_terms_and_identity() {
        use crate::{Destination, Glyph};
        let mut p = prefs();
        p.label_favorite("a", "系统偏好", "").unwrap();
        let original = Target::new(
            "a",
            "设置",
            Glyph::Settings,
            Destination::Settings,
            "settings",
        );
        let item = p.collection.decorate(original.clone());
        assert_eq!(item.id, original.id);
        assert_eq!(item.destination, original.destination);
        assert_eq!(item.title, "系统偏好");
        assert!(item.keywords.contains("设置"));
    }
}

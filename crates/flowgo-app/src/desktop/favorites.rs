use super::*;
use flowgo_ui::language::tr;

impl Desktop {
    pub(super) fn manage_favorites(&mut self, id: Option<String>) {
        self.launcher.close_menu();
        if let Some(port) = &self.port {
            port.send(Message::ManageFavorites(id));
        }
    }
    fn on_home(&self, id: &str) -> bool {
        self.launcher.effective_query().is_empty()
            && self.prefs.favorite(id)
            && self.launcher.category.includes(&self.prefs.collection, id)
            && self.launcher.results.items.iter().any(|item| {
                item.id == id && item.persistent() && self.catalog.get(id) == Some(item)
            })
    }
    pub(super) fn move_favorite(&mut self, id: &str, to: &str) -> Result<(), String> {
        let mut p = self.prefs.clone();
        if !self.on_home(id)
            || !self.on_home(to)
            || !p.move_favorite(id, to, &self.launcher.category)
        {
            return Err(tr("收藏位置已变化，请重新选择。").into());
        }
        self.commit(p)
    }
    pub(super) fn assign_favorite(&mut self, id: &str, group: &str) -> Result<(), String> {
        if !self.on_home(id) {
            return Err(tr("收藏已变化，请重新选择。").into());
        }
        if self.prefs.collection.category(id) == group {
            return Ok(());
        }
        let mut p = self.prefs.clone();
        let label = self.prefs.collection.display(id, "");
        p.label_favorite(id, label, group).map_err(tr)?;
        self.commit(p)
    }
    pub(super) fn replace_favorite(
        &mut self,
        old: &str,
        id: &str,
        title: &str,
    ) -> Result<(), String> {
        if self.scanning || self.rescanning.is_some() || self.indexed.busy {
            return Err(tr("正在刷新来源，请稍后重试。").into());
        }
        if self.catalog.get(old).is_some() || !self.prefs.favorite(old) {
            return Err(tr("原目标已恢复或收藏已移除。").into());
        }
        let target = self
            .catalog
            .get(id)
            .filter(|t| t.persistent() && t.title == title && !self.prefs.favorite(id))
            .ok_or(tr("新目标已变化或已在收藏中，请重新选择。"))?;
        self.check_display(target, now())?;
        self.check_app_source(target)?;
        if is_profile(id) {
            let profile = self
                .prefs
                .launch_profiles
                .get(id)
                .ok_or(tr("启动配置已移除。"))?;
            let app = self.profile_app(profile)?;
            if target.destination.path() != Some(app.program.as_path()) {
                return Err(tr("启动目标已变化。").into());
            }
            flowgo_providers::verify(&app.target).map_err(|_| tr("应用已变化，请重新选择。"))?;
        }
        flowgo_providers::verify(target).map_err(|_| tr("目标已变化，请重新选择。"))?;
        let mut p = self.prefs.clone();
        p.replace_favorite(old, id).map_err(tr)?;
        self.commit(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_requires_matching_live_candidate_and_only_migrates_favorite() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        let mut p = Preferences {
            favorites: vec!["missing".into()],
            ..Default::default()
        };
        p.collection.set_group(None, "常用").unwrap();
        p.label_favorite("missing", "配置中心", "常用").unwrap();
        let mut d = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            p,
            None,
            None,
        );
        d.rebuild();
        d.scanning = true;
        assert!(d.replace_favorite("missing", "settings", "设置").is_err());
        d.scanning = false;
        assert!(d.replace_favorite("missing", "settings", "已变化").is_err());
        assert!(
            d.replace_favorite("missing", "temporary:window:1", "设置")
                .is_err()
        );
        assert!(d.replace_favorite("other", "settings", "设置").is_err());
        assert!(d.prefs.favorite("missing"));
        d.replace_favorite("missing", "settings", "设置").unwrap();
        assert_eq!(d.store.load()?.favorites, ["settings"]);
        assert_eq!(d.catalog.get("settings").unwrap().title, "配置中心");
        assert_eq!(
            d.catalog.query("设置", &d.prefs, now()).items[0].id,
            "settings"
        );
        assert_eq!(
            d.programs.iter().find(|v| v.0 == "settings").unwrap().1,
            "设置"
        );
        assert_eq!(d.prefs.collection.category("settings"), "常用");
        assert!(!d.prefs.collection.labels.contains_key("missing"));
        assert!(d.replace_favorite("settings", "missing", "x").is_err());
        d.assign_favorite("settings", "").unwrap();
        assert_eq!(d.prefs.collection.category("settings"), "");
        assert_eq!(d.catalog.get("settings").unwrap().title, "配置中心");
        d.launcher.prefill("设置".into());
        assert!(d.assign_favorite("settings", "常用").is_err());
        drop(d);
        std::fs::remove_dir_all(root)
    }
}

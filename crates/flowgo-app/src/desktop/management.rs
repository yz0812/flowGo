//! The desktop remains the only writer. Build a candidate from committed
//! preferences on each pass, including after a human approval.
use super::*;
use flowgo_core::{Accent, bookmarks::safe_text, favorites::Filter, quick::valid_alias};
use flowgo_mcp::{Client, DesktopReply, DesktopRequest, Result, settings_schema};
use serde_json::{Value, json};

const INVALID: &str = "INVALID_PARAMS";
const STALE: &str = "VERSION_CONFLICT";
const MISSING: &str = "APP_UNAVAILABLE";

fn settings(p: &Preferences) -> Value {
    let accent = match p.accent {
        Accent::Custom([r, g, b]) => json!(format!("#{r:02X}{g:02X}{b:02X}")),
        other => json!(other),
    };
    json!({
        "appearance":p.appearance,"accent":accent,"language":p.language,
        "shortcut":p.shortcut,"autostart":p.autostart,"hide_on_blur":p.hide_on_blur,
        "home":p.home,"columns":p.layout.columns,"recent":p.layout.recent,
        "frequent":p.layout.frequent,"hide_favorites":p.layout.hide_favorites,
        "no_history":p.layout.no_history,"files":p.search.files,"grouped":p.search.grouped,
        "match_mode":p.search.match_mode,"smart_ranking":p.search.smart_ranking,"windows":p.search.windows,
        "window_scope":p.search.window_scope
    })
}

fn patch(p: &mut Preferences, a: &Value) -> Result<()> {
    let mut supplied = false;
    // Never deserialize Preferences or accept a generic path to a field.
    macro_rules! assign {
        ($($name:literal => $field:expr),+ $(,)?) => {$(
            if let Some(v)=a.get($name) {
                $field = serde_json::from_value(v.clone()).map_err(|_|INVALID)?;
                supplied=true;
            }
        )+}
    }
    assign!(
        "appearance"=>p.appearance,"language"=>p.language,
        "autostart"=>p.autostart,"hide_on_blur"=>p.hide_on_blur,"home"=>p.home,
        "columns"=>p.layout.columns,"recent"=>p.layout.recent,"frequent"=>p.layout.frequent,
        "hide_favorites"=>p.layout.hide_favorites,"no_history"=>p.layout.no_history,
        "files"=>p.search.files,"grouped"=>p.search.grouped,"smart_ranking"=>p.search.smart_ranking,
        "match_mode"=>p.search.match_mode,
        "windows"=>p.search.windows,"window_scope"=>p.search.window_scope,
    );
    if let Some(v) = a.get("shortcut") {
        let shortcut: Shortcut = serde_json::from_value(v.clone()).map_err(|_| INVALID)?;
        let next_chord = shortcut.chord();
        if let Some(owner) =
            p.conflicting_hotkey_slot(flowgo_core::hotkeys::HotkeySlot::Launcher, next_chord)
        {
            let previous = p.launcher_hotkey();
            p.set_hotkey_chord(owner, Some(previous));
        }
        p.set_hotkey_chord(flowgo_core::hotkeys::HotkeySlot::Launcher, Some(next_chord));
        supplied = true;
    }
    if let Some(color) = a.get("accent") {
        let text = color.as_str().ok_or(INVALID)?;
        p.accent = if text.starts_with('#') {
            Accent::parse_hex(text).ok_or(INVALID)?
        } else {
            serde_json::from_value(color.clone()).map_err(|_| INVALID)?
        };
        supplied = true;
    }
    if !supplied || !p.layout.valid() || !p.hotkeys.valid(p.shortcut) {
        return Err(INVALID);
    }
    Ok(())
}

fn ordinary(p: &Preferences, name: &str, id: &str) -> bool {
    p.aliases
        .get(name)
        .is_some_and(|ids| ids.len() == 1 && ids[0] == id)
        && !p.quick_aliases.contains_key(name)
        && !p.parameter_aliases.contains_key(name)
}

fn alias(p: &mut Preferences, id: &str, a: &Value) -> Result<()> {
    let parse = |v: &Value| {
        v.as_str()
            .map(str::to_lowercase)
            .filter(|s| valid_alias(s) && safe_text(s))
            .ok_or(INVALID)
    };
    let name = parse(&a["alias"])?;
    let previous = a.get("previous_alias").map(parse).transpose()?;
    let remove = a["action"] == "remove";
    if remove && previous.is_some() {
        return Err(INVALID);
    }
    if let Some(old) = if remove {
        Some(&name)
    } else {
        previous.as_ref()
    } {
        if !ordinary(p, old, id) {
            return Err("ALIAS_CONFLICT");
        }
        p.aliases.remove(old);
        p.alias_defaults.remove(old);
    }
    if !remove {
        if p.aliases.contains_key(&name) && !ordinary(p, &name, id) {
            return Err("ALIAS_CONFLICT");
        }
        p.aliases.insert(name, vec![id.to_owned()]);
    }
    Ok(())
}

fn display(p: &mut Preferences, app: &Application, a: &Value) -> Result<()> {
    let id = &app.target.id;
    if a.get("display_name").is_none() && a.get("hidden").is_none() {
        return Err(INVALID);
    }
    if let Some(name) = a["display_name"].as_str() {
        if !safe_text(name) || name.trim() != name || name.chars().count() > 64 {
            return Err(INVALID);
        }
        if name.is_empty() {
            p.app_names.remove(id);
        } else {
            p.app_names.insert(id.clone(), name.into());
        }
    }
    if let Some(hidden) = a["hidden"].as_bool() {
        if hidden {
            p.hidden_apps.insert(id.clone());
        } else {
            p.hidden_apps.remove(id);
            if app.state(p) != AppState::Included {
                return Err(MISSING);
            }
        }
    }
    Ok(())
}

fn favorite(p: &mut Preferences, id: &str, a: &Value) -> Result<()> {
    let position = a["position"]
        .as_u64()
        .and_then(|i| i.checked_sub(1))
        .map(|i| i as usize);
    match a["action"].as_str() {
        Some("remove") if position.is_none() => {
            if p.favorite(id) {
                p.toggle_favorite(id);
            }
            return Ok(());
        }
        Some("add") => {
            if !p.favorite(id) {
                p.toggle_favorite(id)
            }
        }
        Some("move") if position.is_some() && p.favorite(id) => (),
        _ => return Err(INVALID),
    }
    if let Some(i) = position {
        let to = p.favorites.get(i).ok_or(INVALID)?.clone();
        p.move_favorite(id, &to, &Filter::All);
    }
    Ok(())
}

fn manageable(app: &Application, p: &Preferences) -> bool {
    app.state(p) == AppState::Included || p.hidden_apps.contains(&app.target.id)
}

fn title(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

fn page(rows: impl Iterator<Item = Value>, a: &Value, version: u32) -> Value {
    let limit = a["max_results"].as_u64().unwrap_or(50) as usize;
    let offset = a["offset"].as_u64().unwrap_or_default() as usize;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut partial = false;
    for row in rows.skip(offset).take(limit + 1) {
        bytes += row.to_string().len();
        if items.len() == limit || bytes > flowgo_mcp::PATH_BYTES {
            partial = true;
            break;
        }
        items.push(row);
    }
    json!({"version":version,"items":items,"partial":partial,"next_offset":offset+items.len()})
}

impl Desktop {
    fn managed_apps(&self, client: Client, a: &Value) -> Value {
        let p = &self.prefs;
        let query = a["query"].as_str().unwrap_or_default().to_lowercase();
        // Resolve ordinary aliases once, instead of scanning every binding for every app.
        let mut by_app = std::collections::HashMap::<&str, Vec<&str>>::new();
        for (name, ids) in &p.aliases {
            if let [id] = ids.as_slice()
                && ordinary(p, name, id)
            {
                by_app.entry(id).or_default().push(name);
            }
        }
        let rows = self
            .applications
            .iter()
            .filter(|app| manageable(app, p))
            .filter_map(|app| {
                let id = &app.target.id;
                let name = app.display(p);
                let names = by_app.get(id.as_str()).map_or(&[][..], Vec::as_slice);
                if !query.is_empty()
                    && !name.to_lowercase().contains(&query)
                    && !app.target.title.to_lowercase().contains(&query)
                    && !names.iter().any(|s| s.contains(&query))
                {
                    return None;
                }
                Some(json!({
                    "app_id":client.app_id(id), "title":title(&name),
                    "original_title":title(&app.target.title),
                    "hidden":p.hidden_apps.contains(id),
                    "aliases":&names[..names.len().min(100)], "aliases_partial":names.len()>100
                }))
            });
        page(rows, a, self.mcp_version)
    }
    fn managed_favorites(&self, client: Client, a: &Value) -> Value {
        let p = &self.prefs;
        let rows = p.favorites.iter().enumerate().map(|(i, id)| {
            let target = self.catalog.get(id);
            let name = p.collection.display(id, target.map_or("", |t|t.title.as_str()));
            json!({"app_id":client.app_id(id), "title":title(name), "position":i+1, "available":target.is_some()})
        });
        page(rows, a, self.mcp_version)
    }
    pub(super) fn manage(&mut self, req: &DesktopRequest, open: bool) -> Result<DesktopReply> {
        if self.read_only || self.server.is_none() || !req.current() {
            return Err("CANCELLED");
        }
        let a = req.args();
        let client = req.client();
        let p = &self.prefs;
        if p.private && !matches!(req.tool(), "get_settings" | "update_settings") {
            return Err("PRIVATE_MODE");
        }
        match req.tool() {
            "get_settings" => {
                return Ok(DesktopReply::Done(
                    json!({"version":self.mcp_version,"settings":settings(p),"options":settings_schema()}),
                ));
            }
            "list_managed_apps" => return Ok(DesktopReply::Done(self.managed_apps(client, a))),
            "list_favorites" => return Ok(DesktopReply::Done(self.managed_favorites(client, a))),
            _ => (),
        }
        if a["version"] != self.mcp_version {
            return Err(STALE);
        }
        if open && self.settings.editing_preferences(p) {
            return Err("SETTINGS_BUSY");
        }
        let mut next = p.clone();
        let mut review_target = None;
        let (before, after, review) = match req.tool() {
            "update_settings" => {
                patch(&mut next, a)?;
                if self.settings.portable && p.autostart != next.autostart {
                    return Err("PORTABLE_MODE");
                }
                let sensitive = p.autostart != next.autostart
                    || p.launcher_hotkey() != next.launcher_hotkey()
                    || p.layout.no_history != next.layout.no_history
                    || p.search.windows != next.search.windows
                    || p.search.window_scope != next.search.window_scope;
                (settings(p), settings(&next), sensitive)
            }
            "set_favorite" => {
                let id = if a["action"] == "add" {
                    self.applications
                        .iter()
                        .find(|app| {
                            client.app_id(&app.target.id) == a["app_id"]
                                && app.state(p) == AppState::Included
                        })
                        .map(|app| &app.target.id)
                } else {
                    p.favorites
                        .iter()
                        .find(|id| client.app_id(id) == a["app_id"])
                }
                .ok_or(MISSING)?;
                let position = |prefs: &Preferences| json!({"position":prefs.favorites.iter().position(|s|s==id).map(|i|i+1)});
                favorite(&mut next, id, a)?;
                (position(p), position(&next), false)
            }
            "set_app_display" | "set_app_alias" => {
                let app = self
                    .applications
                    .iter()
                    .find(|app| client.app_id(&app.target.id) == a["app_id"] && manageable(app, p))
                    .ok_or(MISSING)?;
                let id = &app.target.id;
                if req.tool() == "set_app_display" {
                    let state = |prefs: &Preferences| json!({"display_name":prefs.app_names.get(id),"hidden":prefs.hidden_apps.contains(id)});
                    display(&mut next, app, a)?;
                    (state(p), state(&next), false)
                } else {
                    if app.state(p) != AppState::Included {
                        return Err(MISSING);
                    }
                    alias(&mut next, id, a)?;
                    review_target = Some(format!(
                        "{} · {}",
                        title(&app.display(p)),
                        &client.app_id(id)[..8]
                    ));
                    let state = |prefs: &Preferences| {
                        let mut names = Vec::new();
                        for key in ["previous_alias", "alias"] {
                            if let Some(name) = a[key].as_str().map(str::to_lowercase)
                                && ordinary(prefs, &name, id)
                                && !names.contains(&name)
                            {
                                names.push(name);
                            }
                        }
                        json!({"aliases":names})
                    };
                    (state(p), state(&next), true)
                }
            }
            _ => return Err(INVALID),
        };
        let mut changes = json!({});
        let mut lines = vec![];
        for (key, old) in before.as_object().unwrap() {
            let new = &after[key];
            if old != new {
                changes[key] = json!({"from":old,"to":new});
                let label = match key.as_str() {
                    "autostart" => tr("开机启动"),
                    "shortcut" => tr("唤醒快捷键"),
                    "windows" => tr("窗口检索"),
                    "match_mode" => tr("匹配模式"),
                    "window_scope" => tr("检索范围"),
                    "no_history" => tr("停用使用历史"),
                    "aliases" => tr("管理普通别名"),
                    _ => key,
                };
                lines.push(format!("{label} · {old} → {new}"));
            }
        }
        let dry_run = a["dry_run"] == true;
        let apply = !dry_run && !lines.is_empty();
        if apply {
            if review {
                if let Some(target) = review_target {
                    lines.insert(0, target);
                }
                match req.approval() {
                    None => return Ok(DesktopReply::Review(lines)),
                    Some(approved) if approved != lines => return Err(STALE),
                    _ => (),
                }
            }
            req.claim_commit()?;
            self.commit(next).map_err(|_| "SAVE_FAILED")?;
        }
        Ok(DesktopReply::Done(
            json!({"applied":apply,"dry_run":dry_run,"changes":changes,
            "requires_approval":review,"version":self.mcp_version}),
        ))
    }
}

#[cfg(test)]
mod tests;

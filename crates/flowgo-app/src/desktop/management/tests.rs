use super::*;
use flowgo_mcp::{Grant, Server};
use std::{fs, time::Duration};

fn invoke(d: &mut Desktop, client: Client, tool: &str, args: Value) -> Result<Value> {
    let r = d.mcp.clone();
    let (tx, rx) = mpsc::channel();
    let (ready, review) = mpsc::channel();
    r.on_desktop(move |request| tx.send(request).unwrap());
    r.on_review(move || ready.send(()).unwrap());
    thread::scope(|scope| {
        let worker = scope.spawn(|| r.call(client, "test", tool, &args));
        loop {
            let req = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let response = d.manage(&req, true);
            let ask = matches!(response, Ok(DesktopReply::Review(_)));
            req.reply(response);
            if !ask {
                break;
            }
            review.recv_timeout(Duration::from_secs(3)).unwrap();
            let pending = r.pending().unwrap();
            assert_eq!(pending.pattern, tool);
            assert!(!pending.changes.is_empty());
            r.answer(pending.id, true);
        }
        worker.join().unwrap().map(|out| out.data)
    })
}

#[test]
fn approved_and_immediate_edits_use_the_real_store() -> io::Result<()> {
    let root = std::env::temp_dir().join(Operation::begin().id());
    fs::create_dir(&root)?;
    let mut d = Desktop::new(
        root.clone(),
        Log::open(root.join("logs")),
        Store::new(&root),
        Preferences::default(),
        None,
        None,
    );
    let path = root.join("SampleEditor.exe");
    fs::write(&path, b"fixture")?;
    let app = flowgo_providers::inspect_program(&path)?;
    let id = app.target.id.clone();
    let mut p = d.prefs.clone();
    p.approved_apps.insert(id.clone());
    let mut duplicate = app.clone();
    duplicate.target.id = "app:other".into();
    d.applications.extend([app, duplicate]);
    d.commit(p).unwrap();
    d.server = Some(Server::start(&d.mcp, Some(0), None)?);
    let mut grant = Grant::software("test".into());
    grant.extra[7] = true;
    let (client, _) = d.mcp.create(grant).unwrap();
    let call = |d: &mut Desktop, tool: &str, mut args: Value| {
        if tool.starts_with("set_") || tool == "update_settings" {
            args["version"] = json!(d.mcp_version);
        }
        invoke(d, client, tool, args).unwrap()
    };
    let initial = call(&mut d, "get_settings", json!({}));
    assert_eq!(
        initial["settings"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        initial["options"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>()
    );
    assert!(initial["settings"].get("folders").is_none());
    assert_eq!(initial["settings"]["match_mode"], "Strict");
    let preview = call(
        &mut d,
        "update_settings",
        json!({"columns":5,"windows":true,"dry_run":true}),
    );
    assert_eq!(preview["requires_approval"], true);
    assert_eq!(preview["applied"], false);
    assert_eq!(d.prefs.layout.columns, 6);
    let version = d.mcp_version;
    assert_eq!(
        invoke(
            &mut d,
            client,
            "update_settings",
            json!({"version":version,"columns":5,"accent":"#gggggg"})
        ),
        Err(INVALID)
    );
    assert_eq!(d.prefs.layout.columns, 6);
    let changed = call(
        &mut d,
        "update_settings",
        json!({"columns":5,"appearance":"Dark","accent":"#0294ab","windows":true,"match_mode":"Relaxed"}),
    );
    assert_eq!(changed["applied"], true);
    assert_eq!(d.prefs.layout.columns, 5);
    assert_eq!(d.prefs.accent, Accent::Custom([2, 148, 171]));
    assert!(d.prefs.search.windows);
    assert_eq!(
        d.prefs.search.match_mode,
        flowgo_core::search::MatchMode::Relaxed
    );
    assert_eq!(
        invoke(
            &mut d,
            client,
            "update_settings",
            json!({"version":version,"columns":4})
        ),
        Err(STALE)
    );
    let apps = call(&mut d, "list_managed_apps", json!({}));
    assert!(
        !apps
            .to_string()
            .contains(&root.file_name().unwrap().to_string_lossy().to_string())
    );
    assert_ne!(apps["items"][0]["app_id"], apps["items"][1]["app_id"]);
    let handle = &apps["items"][0]["app_id"];
    assert_eq!(handle, &client.app_id(&id));
    call(
        &mut d,
        "set_app_alias",
        json!({"app_id":handle,"alias":"code","action":"set"}),
    );
    assert_eq!(d.prefs.alias_default("code"), Some(id.as_str()));
    assert!(d.prefs.quick_aliases.is_empty());
    call(
        &mut d,
        "set_app_alias",
        json!({"app_id":handle,"alias":"ed","previous_alias":"code","action":"set"}),
    );
    assert!(!d.prefs.aliases.contains_key("code"));
    call(
        &mut d,
        "set_app_alias",
        json!({"app_id":handle,"alias":"ed","action":"remove"}),
    );
    call(
        &mut d,
        "set_favorite",
        json!({"app_id":handle,"action":"add","position":1}),
    );
    let favorites = call(&mut d, "list_favorites", json!({}));
    assert_eq!(&favorites["items"][0]["app_id"], handle);
    call(
        &mut d,
        "set_favorite",
        json!({"app_id":handle,"action":"move","position":2}),
    );
    assert_eq!(d.prefs.favorites[1], id);
    call(
        &mut d,
        "set_favorite",
        json!({"app_id":handle,"action":"remove"}),
    );
    assert!(!d.prefs.favorite(&id));
    call(
        &mut d,
        "set_app_display",
        json!({"app_id":handle,"display_name":"编辑器","hidden":true}),
    );
    assert!(d.prefs.hidden_apps.contains(&id));
    assert_eq!(d.prefs.app_names[&id], "编辑器");
    call(
        &mut d,
        "set_app_display",
        json!({"app_id":handle,"display_name":"","hidden":false}),
    );
    assert!(!d.prefs.hidden_apps.contains(&id));
    assert!(!d.prefs.app_names.contains_key(&id));
    d.settings.draft.layout.columns = 4;
    let version = d.mcp_version;
    assert_eq!(
        invoke(
            &mut d,
            client,
            "update_settings",
            json!({"version":version,"columns":7})
        ),
        Err("SETTINGS_BUSY")
    );
    assert_eq!(d.settings.draft.layout.columns, 4);
    assert_eq!(Store::new(&root).load()?, d.prefs);
    drop(d);
    fs::remove_dir_all(root)
}

#[test]
fn special_or_conflicting_aliases_are_not_replaced() {
    let mut p = Preferences::default();
    p.aliases
        .insert("multi".into(), vec!["a".into(), "b".into()]);
    p.aliases.insert("single".into(), vec!["b".into()]);
    p.aliases.insert("params".into(), vec!["a".into()]);
    p.parameter_aliases.insert("params".into(), "a".into());
    for key in ["multi", "single", "params"] {
        for action in ["set", "remove"] {
            assert_eq!(
                alias(&mut p, "a", &json!({"action":action,"alias":key})),
                Err("ALIAS_CONFLICT")
            );
        }
    }
    assert_eq!(
        alias(&mut p, "a", &json!({"action":"set","alias":"APP"})),
        Err(INVALID)
    );
}

//! Only these settings and operations cross the desktop boundary.
use serde_json::{Value, json};

pub const MANAGEMENT: [&str; 7] = [
    "get_settings",
    "update_settings",
    "list_managed_apps",
    "set_app_display",
    "set_app_alias",
    "list_favorites",
    "set_favorite",
];

pub fn settings_schema() -> Value {
    let flag = json!({"type":"boolean"});
    json!({
        "appearance":{"type":"string","enum":["System","Dark","Light"]},
        "accent":{"type":"string","description":"Green, Indigo, Violet, Amber, Windows or #RRGGBB",
            "pattern":"^(Green|Indigo|Violet|Amber|Windows|#[0-9a-fA-F]{6})$"},
        "language":{"type":"string","enum":["System","SimplifiedChinese","English"]},
        "shortcut":{"type":"string","enum":["AltSpace","CtrlSpace","CtrlShiftSpace","AltQ"]},
        "autostart":flag, "hide_on_blur":flag,
        "home":{"type":"string","enum":["Grid","List","Minimal"]},
        "columns":{"type":"integer","minimum":4,"maximum":7},
        "recent":{"type":"integer","minimum":0,"maximum":10},
        "frequent":flag, "hide_favorites":flag, "no_history":flag,
        "files":{"type":"boolean","description":"Include indexed files in ordinary search. Does not change indexing."},
        "grouped":flag, "smart_ranking":flag, "windows":flag,
        "match_mode":{"type":"string","enum":["Strict","Relaxed"],"description":"Strict limits fuzzy matches. Relaxed allows gaps for queries of three or more characters."},
        "window_scope":{"type":"string","enum":["Included","CurrentUser"]}
    })
}

pub(crate) fn schemas() -> Vec<Value> {
    let id = json!({"type":"string","minLength":1,"maxLength":64,"description":"Opaque app_id from this client's current session."});
    let alias = json!({"type":"string","minLength":1,"maxLength":32});
    let mut page = json!({"offset":{"type":"integer","minimum":0,"default":0},
        "max_results":{"type":"integer","minimum":1,"maximum":100,"default":50}});
    let favorites = page.clone();
    page["query"] =
        json!({"type":"string","description":"Optional title or ordinary alias substring."});
    let tools = [
        ("get_settings", vec![], json!({})),
        ("update_settings", vec!["version"], settings_schema()),
        ("list_managed_apps", vec![], page),
        (
            "set_app_display",
            vec!["version", "app_id"],
            json!({"app_id":id,
            "display_name":{"type":"string","maxLength":64,"description":"Empty string restores the original name."},"hidden":{"type":"boolean"}}),
        ),
        (
            "set_app_alias",
            vec!["version", "app_id", "action", "alias"],
            json!({"app_id":id,
            "action":{"type":"string","enum":["set","remove"]},"alias":alias,
            "previous_alias":{"description":"Rename this existing ordinary alias when setting a new one.","type":"string","minLength":1,"maxLength":32}}),
        ),
        ("list_favorites", vec![], favorites),
        (
            "set_favorite",
            vec!["version", "app_id", "action"],
            json!({"app_id":id,
            "action":{"type":"string","enum":["add","remove","move"]},
            "position":{"type":"integer","minimum":1,"description":"One-based favorite position. Required for move, optional for add."}}),
        ),
    ];
    tools.into_iter().map(|(name, required, mut props)| {
        let write = required.contains(&"version");
        if write {
            props["version"]=json!({"type":"integer","minimum":0,"description":"Version from a recent get/list call. Read again on VERSION_CONFLICT."});
            props["dry_run"]=json!({"type":"boolean","default":false,"description":"Preview only. No approval prompt or persistent changes."});
        }
        json!({"name":name,"annotations":{"readOnlyHint":!write,"destructiveHint":write,"openWorldHint":false},
            "inputSchema":{"type":"object","required":required,"properties":props,"additionalProperties":false}})
    }).collect()
}

pub fn description(name: &str) -> &'static str {
    match name {
        "search_in_folder" => {
            "Search an authorized folder by pattern. Use ext:rs for extensions, * for wildcards, offset for paging. Content requires separate access."
        }
        "list_folder" => {
            "List direct children of an authorized folder. Check truncated before requesting another page."
        }
        "count" => {
            "Count matches under an authorized folder without listing paths. Omit pattern to count all entries."
        }
        "search_everywhere" => {
            "Search names in authorized roots only. Use at least two characters. No content predicates. May require desktop approval."
        }
        "index_changes" => {
            "Read authorized index history by action or time. Check partial for unavailable entries. Deleted paths are not disclosed."
        }
        "read_file" => {
            "Read text from an authorized path. Use start_line with max_lines or tail_lines, never both modes."
        }
        "grep" => {
            "Search file contents with a regex. Narrow candidates with filter, e.g. ext:rs. Check truncation before paging."
        }
        "server_diagnostics" => {
            "Check this session's index status, grants, errors and per-tool counters without exposing credentials."
        }
        "get_file_info" => "Look up an indexed path in an authorized root.",
        "get_folder_tree" => "List authorized indexed descendants up to max_depth. Check partial.",
        "get_folder_size" => {
            "Sum logical sizes of indexed descendants up to max_depth. Check partial."
        }
        "search_recent" => "List authorized descendants in descending modification time.",
        "get_index_status" => "Check coverage of this client's authorized roots.",
        "list_volumes" => "List volumes containing verified roots granted to this client.",
        "find_duplicates" => {
            "Group authorized files by size and SHA-256. Requires content permission. Check partial."
        }
        "search_apps" => {
            "Find visible application titles only. To manage apps use list_managed_apps."
        }
        "search_bookmarks" => "Find authorized bookmark titles. URLs are not returned.",
        "search_documents" => {
            "Find text in authorized documents. Returns first matching line per file and available PDF page numbers."
        }
        "get_settings" => {
            "Read available flowGo preferences, allowed values and version before calling update_settings."
        }
        "update_settings" => {
            "Patch one or more flowGo settings atomically, e.g. appearance=Dark. Shortcut, startup, history and window search changes require desktop approval."
        }
        "list_managed_apps" => {
            "Find included or manually hidden apps and their session IDs, display names and ordinary aliases. Disambiguate duplicate titles before editing."
        }
        "set_app_display" => {
            "Set display_name or hidden on a managed app. Cannot bypass application review."
        }
        "set_app_alias" => {
            "Set, rename or remove a single-target ordinary alias. Requires desktop approval. Existing special or conflicting bindings are protected."
        }
        "list_favorites" => {
            "List favorite titles, positions and session IDs in order. Page with offset."
        }
        "set_favorite" => {
            "Add an included app, remove a favorite or move it to a one-based position. Refresh list_favorites after edits."
        }
        _ => "",
    }
}

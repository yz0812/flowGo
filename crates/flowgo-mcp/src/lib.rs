//! Desktop-owned query tools and explicitly authorized preference edits.
#![forbid(unsafe_code)]

mod execute;
mod management;
mod policy;
pub use management::{MANAGEMENT, description, settings_schema};
pub use policy::{DesktopReply, DesktopRequest};
mod server;
mod wire;
pub use execute::Output;
pub use server::{Server, forward_stdio};
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod tests_support;
pub use policy::{Global, Grant, Registry, Review, ServiceSettings, Stats};
use serde_json::{Value, json};

pub const NAMES: [&str; 8] = [
    "search_in_folder",
    "list_folder",
    "count",
    "search_everywhere",
    "index_changes",
    "read_file",
    "grep",
    "server_diagnostics",
];
pub const EXTRA: [&str; 10] = [
    "get_file_info",
    "get_folder_tree",
    "get_folder_size",
    "search_recent",
    "get_index_status",
    "list_volumes",
    "find_duplicates",
    "search_apps",
    "search_bookmarks",
    "search_documents",
];
fn all_tools() -> Vec<Value> {
    let mut v = tools();
    v.extend(execute::extra::schemas());
    v.extend(management::schemas());
    for t in &mut v {
        let name = t["name"].as_str().unwrap().to_owned();
        t["description"] = json!(description(&name));
        for (key, property) in t["inputSchema"]["properties"].as_object_mut().unwrap() {
            if property.get("description").is_some() {
                continue;
            }
            let help = match key.as_str() {
                "folder" => "Absolute folder within an authorized root.",
                "path" => "Absolute path within an authorized root.",
                "pattern" if name == "grep" => {
                    "Regular expression for the content of matching text files."
                }
                "pattern" => "Name pattern or file query, e.g. ext:rs or *.md.",
                "query" => "Text to search for, at least two characters.",
                "filter" => "Candidate file filter, e.g. ext:rs;toml.",
                "offset" => "Zero-based number of entries to skip.",
                "max_results" => "Maximum rows to return on this page.",
                "exclude" => "One or more excluded name patterns.",
                "timeout_ms" => "Time limit in milliseconds, including any approval wait.",
                "start_line" => "First line, starting at 1. Do not combine with tail_lines.",
                "tail_lines" => "Read the final lines instead of starting at start_line.",
                "max_depth" => "Maximum traversal depth relative to the folder.",
                "since" | "until" => "Timestamp in RFC 3339 format.",
                "no_history" => {
                    "Stop recording usage and hide history. Changing this requires confirmation."
                }
                "windows" => "Include open windows in search. Requires desktop confirmation.",
                "window_scope" => "Search windows of included apps or the current user's apps.",
                "autostart" => "Start flowGo at sign-in. Requires desktop confirmation.",
                "shortcut" => "Global shortcut for showing flowGo. Requires desktop confirmation.",
                "columns" => "Number of columns in the home grid.",
                "recent" => "Maximum recent items on the home screen.",
                "frequent" => "Show frequently used apps on the home screen.",
                "hidden" => "Set true to hide or false to restore a manually hidden app.",
                "alias" => {
                    "Unique ordinary alias. No spaces, reserved prefixes or quick execution."
                }
                _ => continue,
            };
            property["description"] = json!(help);
        }
    }
    v
}
pub const VERSION: &str = "2025-11-25";
pub const SUPPORTED_VERSIONS: [&str; 4] = [VERSION, "2025-06-18", "2025-03-26", "2024-11-05"];
pub const INSTRUCTIONS: &str = "flowGo provides an instant local Windows file index and desktop controls. Prefer flowgo tools over slow recursive disk scans (find, dir /s, Get-ChildItem -Recurse) for locating files across drives or outside the current project, counting/sizing folders, searching PDF/Office contents (with OCR), finding SHA-256 duplicates, tracking recent changes, looking up installed apps or bookmarks, or managing flowGo settings/favorites/aliases.";

pub(crate) fn supports_version(version: &str) -> bool {
    SUPPORTED_VERSIONS.contains(&version)
}
/// Agent skill installed next to client MCP entries. It routes file lookups to these tools.
pub const SKILL: &str = include_str!("../skill/SKILL.md");
/// Folder name under each client's skills root, matching the `name` in [`SKILL`].
pub const SKILL_NAME: &str = "flowgo";
pub type Result<T> = std::result::Result<T, &'static str>;

pub const PATH_BYTES: usize = 512 * 1024;
pub const TEXT_BYTES: usize = 128 * 1024;
pub const LINE_CHARS: usize = 16_384;
pub const FILE_BYTES: usize = 8 * 1024 * 1024;
pub const GREP_BYTES: usize = 64 * 1024 * 1024;
pub const GREP_FILES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Names,
    GlobalNames,
    Content,
    History,
    Diagnostics,
    Management,
}

/// Minimum grant only. Content predicates require an additional check on
/// the parsed query tree, and are forbidden for GlobalNames.
pub fn access(name: &str) -> Option<Access> {
    Some(match name {
        "get_file_info" | "get_folder_tree" | "get_folder_size" | "search_recent"
        | "get_index_status" | "list_volumes" | "search_in_folder" | "list_folder" | "count" => {
            Access::Names
        }
        "search_everywhere" => Access::GlobalNames,
        "index_changes" => Access::History,
        "search_apps" | "search_bookmarks" => Access::Diagnostics,
        "find_duplicates" | "search_documents" | "read_file" | "grep" => Access::Content,
        "server_diagnostics" => Access::Diagnostics,
        _ if MANAGEMENT.contains(&name) => Access::Management,
        _ => return None,
    })
}

pub fn tools() -> Vec<Value> {
    let string = json!({"type":"string"});
    let flag = json!({"type":"boolean","default":false});
    let exclude = json!({"oneOf":[string,{"type":"array","items":string}]});
    let offset = json!({"type":"integer","minimum":0,"default":0});
    let limit = |default, maximum| json!({"type":"integer","minimum":1,"maximum":maximum,"default":default});
    let timeout = limit(10000, 300000);
    let mut search = json!({
        "pattern":string, "exclude":exclude,
        "sort":{"type":"string","enum":["name","path","size","modified","created"],"default":"name"},
        "descending":flag,"match_case":flag,"match_whole_word":flag,"match_regex":flag,
        "offset":offset,"max_results":limit(50,2000),"timeout_ms":timeout
    });
    let make = |name: &str, required: &[&str], properties: Value| {
        json!({
            "name":name,"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    };
    search["folder"] = string.clone();
    let folder = make("search_in_folder", &["folder", "pattern"], search.clone());
    search.as_object_mut().unwrap().remove("folder");
    search["pattern"]["minLength"] = json!(2);
    let mut read = make(
        "read_file",
        &["path"],
        json!({
            "path":string, "start_line":{"type":"integer","minimum":1,"default":1},
            "tail_lines":{"type":"integer","minimum":1,"maximum":4000},
            "max_lines":limit(2000,4000),"line_numbers":flag
        }),
    );
    read["inputSchema"]["not"] = json!({"required":["start_line","tail_lines"]});
    vec![
        folder,
        make(
            "list_folder",
            &["folder"],
            json!({"folder":string,"exclude":exclude,"offset":offset,
            "max_results":limit(500,2000),"timeout_ms":timeout}),
        ),
        make(
            "count",
            &["folder"],
            json!({"folder":string,"pattern":{"type":"string","default":""},"exclude":exclude}),
        ),
        make("search_everywhere", &["pattern"], search),
        make(
            "index_changes",
            &[],
            json!({
                "action":{"type":"string","enum":["created","modified","deleted","renamed","moved","any"]},
                "path":string,"name":string,"since":string,"until":string,"max_results":limit(50,2000)
            }),
        ),
        read,
        make(
            "grep",
            &["pattern", "folder"],
            json!({
                "pattern":string,"folder":string,"filter":string,"exclude":exclude,
                "output_mode":{"type":"string","enum":["content","filesWithMatches","count"],"default":"content"},
                "head_limit":limit(200,2000),"context_lines":{"type":"integer","minimum":0,"maximum":5,"default":0},
                "case_insensitive":flag,"timeout_ms":timeout
            }),
        ),
        make("server_diagnostics", &[], json!({})),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn skill_names_itself_and_only_references_real_tools() {
        let skill = SKILL.replace(
            "
", "
",
        );
        let head = skill
            .strip_prefix(
                "---
",
            )
            .and_then(|s| {
                s.split_once(
                    "
---
",
                )
            });
        let (front, body) = head.expect("SKILL.md frontmatter");
        assert!(front.lines().any(|l| l == format!("name: {SKILL_NAME}")));
        let description = front.lines().find_map(|l| l.strip_prefix("description: "));
        assert!(description.is_some_and(|d| !d.is_empty() && d.len() <= 1024));
        let all = all_tools();
        let known: BTreeSet<String> = all
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect();
        let mut fields: BTreeSet<String> = all
            .iter()
            .flat_map(|t| t["inputSchema"]["properties"].as_object().unwrap().keys())
            .cloned()
            .collect();
        fields.extend(
            [
                "next_offset",
                "truncated_reason",
                "original_title",
                "aliases_partial",
                "requires_approval",
                "node_modules",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        let mut mentioned = BTreeSet::new();
        for word in body.split('`').skip(1).step_by(2) {
            if word.contains('_') && word.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                mentioned.insert(word);
            }
        }
        let unknown: Vec<_> = mentioned
            .iter()
            .filter(|w| !known.contains(**w) && !fields.contains(**w))
            .collect();
        assert!(unknown.is_empty(), "unknown tools in SKILL.md: {unknown:?}");
        for tool in NAMES.iter().chain(&EXTRA).chain(&MANAGEMENT) {
            assert!(body.contains(&format!("`{tool}`")), "missing tool {tool}");
        }
    }
    #[test]
    fn every_declared_tool_has_a_read_only_boundary() {
        let tools = tools();
        let mut names = BTreeSet::new();
        for t in &tools {
            let name = t["name"].as_str().unwrap();
            assert!(names.insert(name) && access(name).is_some());
            assert_eq!(t["annotations"]["readOnlyHint"], true);
            let schema = &t["inputSchema"];
            for key in schema["required"].as_array().unwrap() {
                assert!(schema["properties"].get(key.as_str().unwrap()).is_some());
            }
        }
        assert_eq!(names.len(), 8);
        assert_eq!(access("grep"), Some(Access::Content));
        assert_ne!(access("search_everywhere"), access("count"));
        assert_eq!(access("open"), None);
    }
    #[test]
    fn transport_examples_match_the_contract() {
        let examples: Value = serde_json::from_str(include_str!("../contract.json")).unwrap();
        for case in examples["cases"].as_array().unwrap() {
            let request = &case["request"];
            let tool = tools()
                .into_iter()
                .find(|t| t["name"] == request["params"]["name"])
                .unwrap();
            let args = &request["params"]["arguments"];
            assert_eq!(request["jsonrpc"], "2.0");
            assert_eq!(request["id"], case["response"]["id"]);
            assert_eq!(request["method"], "tools/call");
            for key in tool["inputSchema"]["required"].as_array().unwrap() {
                assert!(args.get(key.as_str().unwrap()).is_some());
            }
            for key in args.as_object().unwrap().keys() {
                assert!(tool["inputSchema"]["properties"].get(key).is_some());
            }
        }
    }
}

#[test]
fn all_query_and_management_tools_have_consistent_metadata() {
    let all = all_tools();
    assert_eq!(all.len(), 25);
    for (tool, &name) in all
        .iter()
        .zip(NAMES.iter().chain(&EXTRA).chain(&MANAGEMENT))
    {
        assert_eq!(tool["name"], name);
        assert!(access(name).is_some());
        assert!(!tool["description"].as_str().unwrap().is_empty());
        let write = matches!(
            name,
            "update_settings" | "set_app_display" | "set_app_alias" | "set_favorite"
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], !write);
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            tool["inputSchema"]["properties"].get("dry_run").is_some(),
            write
        );
    }
}

//! Desktop-owned, read-only tools. No action, launch or settings-write API.
#![forbid(unsafe_code)]

mod execute;
mod policy;
mod server;
mod wire;
pub use execute::Output;
pub use server::{Server, forward_stdio};
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod tests_support;
pub use policy::{Client, Global, Grant, Registry, Review, Stats};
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
    v
}
pub const VERSION: &str = "2025-11-25";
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

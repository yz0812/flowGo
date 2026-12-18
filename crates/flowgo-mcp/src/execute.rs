use crate::{
    Client, GREP_BYTES, GREP_FILES, Global, PATH_BYTES, Registry, Result, VERSION, policy::Call,
};
use chrono::{DateTime, Utc};
use flowgo_files::{
    ChangeKind, Entry,
    query::{Category, Error, NameFilter, Page, Request, Sort},
    text::Content,
};
use flowgo_platform::windows::{ScopedFile, directory_identity};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) mod extra;
mod text;

#[derive(Debug)]
pub struct Output {
    pub data: Value,
    pub body: Option<String>,
}
impl From<Value> for Output {
    fn from(data: Value) -> Self {
        Self { data, body: None }
    }
}

const INVALID: &str = "INVALID_PARAMS";
fn string<'a>(args: &'a Value, k: &str) -> &'a str {
    args[k].as_str().unwrap_or_default()
}
fn num(args: &Value, k: &str) -> usize {
    args[k].as_u64().unwrap_or_default() as usize
}
fn flag(args: &Value, k: &str) -> bool {
    args[k] == true
}
fn terms(v: &Value) -> impl Iterator<Item = &str> {
    v.as_str()
        .into_iter()
        .chain(v.as_array().into_iter().flatten().filter_map(Value::as_str))
}
fn valid_text(s: &str) -> bool {
    s.len() <= 4096 && !s.chars().any(char::is_control)
}
fn normalize(name: &str, args: &Value) -> Result<Value> {
    static SCHEMAS: OnceLock<Vec<Value>> = OnceLock::new();
    let tool = SCHEMAS
        .get_or_init(crate::all_tools)
        .iter()
        .find(|t| t["name"] == name)
        .ok_or("UNKNOWN_TOOL")?;
    let schema = &tool["inputSchema"];
    let properties = schema["properties"].as_object().unwrap();
    let mut values = args.as_object().ok_or(INVALID)?.clone();
    if values.keys().any(|k| !properties.contains_key(k))
        || schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| !values.contains_key(k.as_str().unwrap()))
        || (values.contains_key("tail_lines") && values.contains_key("start_line"))
    {
        return Err(INVALID);
    }
    for (key, property) in properties {
        let Some(value) = values.get(key) else {
            if let Some(default) = property.get("default") {
                values.insert(key.clone(), default.clone());
            }
            continue;
        };
        let legal = match property["type"].as_str() {
            Some("integer") => value.as_u64().is_some_and(|i| {
                i >= property["minimum"].as_u64().unwrap_or(0)
                    && i <= property["maximum"].as_u64().unwrap_or(u32::MAX as u64)
            }),
            Some("boolean") => value.is_boolean(),
            Some("string") => value.as_str().is_some_and(|s| {
                valid_text(s)
                    && property["maxLength"]
                        .as_u64()
                        .is_none_or(|n| s.chars().count() <= n as usize)
                    && s.trim().chars().count() >= num(property, "minLength")
                    && property["enum"]
                        .as_array()
                        .is_none_or(|set| set.contains(value))
            }),
            _ if key == "exclude" => {
                value.as_str().is_some_and(valid_text)
                    || value.as_array().is_some_and(|a| {
                        a.len() <= 32 && a.iter().all(|v| v.as_str().is_some_and(valid_text))
                    })
            }
            _ => false,
        };
        if !legal {
            return Err(INVALID);
        }
    }
    Ok(Value::Object(values))
}
fn body(s: &str) -> bool {
    s.to_ascii_lowercase().contains("content:")
}
fn timestamp(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
fn pattern(text: &str, insensitive: bool) -> Result<Regex> {
    RegexBuilder::new(text)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .case_insensitive(insensitive)
        .build()
        .map_err(|_| INVALID)
}

impl Registry {
    pub fn call(&self, id: Client, request: &str, tool: &str, arguments: &Value) -> Result<Output> {
        self.prepare(id, request, tool, arguments)?()
    }

    pub(crate) fn prepare(
        &self,
        id: Client,
        request: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<impl FnOnce() -> Result<Output> + use<>> {
        let a = normalize(tool, arguments)?;
        let content = tool != "grep" && body(string(&a, "pattern"));
        if terms(&a["exclude"]).any(body) || body(string(&a, "filter")) {
            return Err(INVALID);
        }
        let job = self.begin(
            id,
            request,
            tool,
            content,
            if crate::MANAGEMENT.contains(&tool) {
                35_000
            } else {
                a["timeout_ms"].as_u64().unwrap_or(10000)
            },
        )?;
        let name = tool.to_owned();
        Ok(move || {
            let out = job.execute(&name, &a, content);
            let bytes = out
                .as_ref()
                .map(|v| v.data.to_string().len() + v.body.as_ref().map_or(0, String::len))
                .unwrap_or(0);
            job.finish(out.as_ref().err().copied(), bytes)?;
            out
        })
    }
}

fn counts(names: &[&str], values: &[u64]) -> serde_json::Map<String, Value> {
    names
        .iter()
        .zip(values)
        .map(|(&name, &count)| (name.to_owned(), json!(count)))
        .collect()
}

impl Call {
    fn execute(&self, tool: &str, a: &Value, content: bool) -> Result<Output> {
        self.status()?;
        if crate::MANAGEMENT.contains(&tool) {
            return self.manage(a);
        }
        if crate::EXTRA.contains(&tool) {
            return self.extra(tool, a);
        }
        if tool == "server_diagnostics" {
            let stats = self.stats()?;
            let index = if !self.index.enabled {
                "off"
            } else if self.coverage_count() == 0 {
                "unavailable"
            } else if self.coverage_count() == self.grant.roots.len() {
                "ready"
            } else {
                "partial"
            };
            return Ok(json!({"server":"flowGo","version":env!("CARGO_PKG_VERSION"),"protocol":VERSION,
                "index":index,"roots_ready":self.coverage_count(),"history":self.index.history && self.grant.history,
                "global_search":match self.grant.global {Global::Allow=>"allow",Global::Ask=>"ask",Global::Deny=>"deny"},
                "calls":stats.calls,"succeeded":stats.succeeded,"denied":stats.denied,"last_error":stats.last_error,
                "average_ms":stats.average_ms(),"p95_ms":stats.p95_ms(),"bytes":stats.bytes,
                "by_tool":counts(&crate::NAMES, &stats.by_tool),
                "additional_calls":counts(&crate::EXTRA, &stats.by_extra),
                "management_calls":counts(&crate::MANAGEMENT, &stats.by_management),
                "last_tool":stats.last_tool}).into());
        }
        if tool == "read_file" {
            return self.read(a);
        }
        if !self.index.enabled {
            return Err("INDEX_DISABLED");
        }
        if self.coverage_count() == 0 {
            return Err("INDEX_NOT_READY");
        }
        if tool == "index_changes" {
            return self.history(a);
        }
        let page = self.candidates(tool, a, content)?;
        if tool == "grep" {
            return self.grep(a, page);
        }
        if tool == "count" {
            if page.partial {
                return Err("INDEX_INCOMPLETE");
            }
            return Ok(json!({"folder":a["folder"],"count":page.total}).into());
        }
        let list = tool == "list_folder";
        let mut items = vec![];
        let mut remaining = PATH_BYTES;
        for hit in page.items {
            self.status()?;
            let e = &hit.entry;
            let mut item = json!({"name":hit.name(),"kind":if e.directory {"folder"}else{"file"},
                "size":if e.directory{0}else{e.size},"modified":e.modified.map(timestamp),"created":e.created.map(timestamp)});
            if !list {
                item["path"] = json!(hit.path);
            }
            let Some(left) = remaining.checked_sub(item.to_string().len() + 1) else {
                break;
            };
            remaining = left;
            items.push(item);
        }
        let offset = num(a, "offset");
        let mut data = json!({"offset":offset,"count":items.len(),"total":page.total,
            "truncated":offset.saturating_add(items.len())<page.total,"partial":page.partial});
        if tool != "search_everywhere" {
            data["folder"] = a["folder"].clone();
        }
        data[if list { "items" } else { "results" }] = Value::Array(items);
        Ok(data.into())
    }
    fn candidates(&self, tool: &str, a: &Value, content: bool) -> Result<Page> {
        let grep = tool == "grep";
        let global = tool == "search_everywhere";
        let clock = SystemTime::now();
        let text = string(a, if grep { "filter" } else { "pattern" });
        let folder = Path::new(string(a, "folder"));
        let mut view = self.view.clone();
        if global {
            if text.chars().count() > 160 {
                return Err(INVALID);
            }
            self.check_global(text)?;
            for c in &view.coverage {
                self.root(&c.root.path)?;
            }
        } else {
            let root = self.root(folder)?;
            view.coverage.retain(|c| &c.root == root);
            if !view.coverage.iter().any(|c| c.visible()) {
                return Err("INDEX_NOT_READY");
            }
            if directory_identity(folder).is_err() {
                return Err("FOLDER_UNAVAILABLE");
            }
        }
        let exclusions = terms(&a["exclude"])
            .filter(|s| !s.is_empty())
            .map(|s| NameFilter::parse(s, clock).map_err(|_| INVALID))
            .collect::<Result<Vec<_>>>()?;
        let mut req = Request {
            input: text.into(),
            category: if grep
                || content
                || matches!(
                    tool,
                    "get_folder_size" | "find_duplicates" | "search_documents" | "search_recent"
                )
            {
                Category::Files
            } else {
                Category::All
            },
            root: if global {
                None
            } else {
                Some(view.coverage[0].root.identity.clone())
            },
            sort: match string(a, "sort") {
                "path" => Sort::Path,
                "size" => Sort::Size,
                "created" => Sort::Created,
                "modified" => Sort::Modified,
                _ => Sort::Name,
            },
            reverse: flag(a, "descending"),
            offset: num(a, "offset"),
            limit: if grep {
                GREP_FILES
            } else {
                num(a, "max_results").max(1)
            },
            ..Default::default()
        };
        let special =
            flag(a, "match_regex") || flag(a, "match_case") || flag(a, "match_whole_word");
        let name_filter = if special {
            if content || text.starts_with('@') {
                return Err(INVALID);
            }
            req.input.clear();
            let mut expr = if flag(a, "match_regex") {
                text.to_owned()
            } else {
                regex::escape(text)
            };
            if flag(a, "match_whole_word") {
                expr = format!(r"\b(?:{expr})\b");
            }
            Some(pattern(&expr, !flag(a, "match_case"))?)
        } else {
            None
        };
        let predicate = if content {
            let spec = Content::parse(&req, &view).map_err(|_| INVALID)?;
            req.input = spec.filter.input;
            Some(pattern(&regex::escape(&spec.pattern), true)?)
        } else {
            None
        };
        let max_depth = a["max_depth"].as_u64().map(|d| d as usize);
        let mut depth_skipped = false;
        let mut bytes = 0;
        let mut files = 0;
        let mut err = None;
        let result = view.search_filtered(&req, clock, &self.ticket, |root, rel, entry| {
            let path = root.path.join(rel);
            if !self.allowed(root, &path)
                || (!global && (!path.starts_with(folder) || path == folder))
                || (tool == "list_folder" && path.parent() != Some(folder))
                || (tool == "search_documents"
                    && !flowgo_files::FileView::supports_extract(&path, false))
                || name_filter
                    .as_ref()
                    .is_some_and(|re| !re.is_match(&rel.file_name().unwrap().to_string_lossy()))
                || exclusions.iter().any(|ex| {
                    path.ancestors().take_while(|p| *p != root.path).any(|p| {
                        if p == path {
                            ex.matches(p, entry)
                        } else {
                            p.strip_prefix(&root.path)
                                .ok()
                                .and_then(|r| {
                                    view.coverage
                                        .iter()
                                        .find(|c| &c.root == root)?
                                        .entries
                                        .get(r)
                                })
                                .is_some_and(|e| ex.matches(p, &e))
                        }
                    })
                })
            {
                return Ok(false);
            }
            if let Some(depth) = max_depth
                && path
                    .strip_prefix(folder)
                    .map_or(true, |p| p.components().count() > depth)
            {
                if tool == "get_folder_size" && !entry.directory {
                    depth_skipped = true;
                }
                return Ok(false);
            }
            if let Some(re) = &predicate {
                if files >= GREP_FILES {
                    err = Some("BUDGET_EXCEEDED");
                    return Err(Error::Limit);
                }
                files += 1;
                return match self.load_text(&path, &mut bytes) {
                    Ok((text, _, _)) => Ok(re.is_match(&text)),
                    Err(e @ ("BUDGET_EXCEEDED" | "TIMEOUT" | "CANCELLED")) => {
                        err = Some(e);
                        Err(Error::Limit)
                    }
                    Err(_) => Ok(false),
                };
            }
            Ok(visible(&path, root, entry))
        });
        self.status()?;
        if let Some(e) = err {
            return Err(e);
        }
        for c in &view.coverage {
            self.root(&c.root.path)?;
        }
        let mut page = result.map_err(|e| match e {
            Error::Unavailable => "INDEX_NOT_READY",
            Error::UnknownRoot => "PATH_DENIED",
            Error::Cancelled => "CANCELLED",
            _ => INVALID,
        })?;
        page.partial |= depth_skipped;
        Ok(page)
    }
    fn history(&self, a: &Value) -> Result<Output> {
        if !self.index.history {
            return Err("HISTORY_DISABLED");
        }
        let filter = a["path"].as_str().map(Path::new);
        if let Some(p) = filter {
            self.root(p)?;
        }
        let time = |s: &str| -> Result<Option<SystemTime>> {
            a[s].as_str()
                .map(|s| {
                    DateTime::parse_from_rfc3339(s)
                        .map(SystemTime::from)
                        .map_err(|_| INVALID)
                })
                .transpose()
        };
        let (since, until) = (time("since")?, time("until")?);
        if since.zip(until).is_some_and(|(s, t)| s > t) {
            return Err(INVALID);
        }
        let name = string(a, "name").to_lowercase();
        let mut items = vec![];
        let mut budget = PATH_BYTES;
        let mut truncated = false;
        let action = string(a, "action");
        if action == "deleted" {
            return Err("HISTORY_UNAVAILABLE");
        }
        for change in self.view.changes.iter() {
            self.status()?;
            let kind = match change.kind {
                ChangeKind::Added => "created",
                ChangeKind::Modified => "modified",
                ChangeKind::Renamed => "renamed",
                ChangeKind::Moved => "moved",
                ChangeKind::Removed => continue,
            };
            if !matches!(action, "" | "any") && action != kind {
                continue;
            }
            let Some(stamp) = UNIX_EPOCH.checked_add(Duration::from_secs(change.observed)) else {
                continue;
            };
            if since.is_some_and(|s| stamp < s) || until.is_some_and(|t| stamp > t) {
                continue;
            }
            let Some(c) = self
                .view
                .coverage
                .iter()
                .find(|c| c.visible() && c.root.identity == change.root)
            else {
                continue;
            };
            let p = c.root.path.join(&change.path);
            let Some((number, created)) = change.object else {
                continue;
            };
            if filter.is_some_and(|f| !p.starts_with(f))
                || !self.allowed(&c.root, &p)
                || !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&name))
                || !c.entries.get(&change.path).is_some_and(|e| {
                    e.number.zip(e.created) == change.object && visible(&p, &c.root, &e)
                })
                || flowgo_platform::windows::history_number(&p) != Some(number)
                || std::fs::symlink_metadata(&p).and_then(|m| m.created()).ok() != Some(created)
            {
                continue;
            }
            self.root(&p)?;
            let item = json!({"path":p,"action":kind,"time":timestamp(stamp)});
            let size = item.to_string().len() + 1;
            if items.len() >= num(a, "max_results") || size > budget {
                truncated = true;
                break;
            }
            budget -= size;
            items.push(item);
        }
        Ok(
            json!({"count":items.len(),"truncated":truncated,"events":items,
            "partial":true,"coverage":"currently_visible_objects","removed_paths_hidden":true})
            .into(),
        )
    }
}

fn visible(path: &Path, root: &flowgo_core::index::Root, e: &Entry) -> bool {
    if e.directory {
        directory_identity(path).is_ok()
    } else {
        ScopedFile::open(&root.path, &root.identity, path).is_ok()
    }
}

use super::*;
use crate::EXTRA;
pub(crate) fn schemas() -> Vec<Value> {
    let string = json!({"type":"string"});
    let exclude = json!({"oneOf":[string,{"type":"array","items":string}]});
    let max_results = json!({"type":"integer","minimum":1,"maximum":2000,"default":50});
    EXTRA.iter().map(|&name|{
        let path=json!({"type":"string","minLength":1});
        let term=json!({"type":"string","minLength":2});
        let (required,props)=match name{
            "get_file_info"=>(vec!["path"],json!({"path":path})),
            "get_index_status"|"list_volumes"=>(vec![],json!({})),
            "search_apps"|"search_bookmarks"=>(vec!["query"],json!({"query":term})),
            "search_documents"=>(vec!["folder","query"],json!({"folder":path,"query":term,"max_results":max_results,"exclude":exclude})),
            "get_folder_tree"|"get_folder_size"=>(vec!["folder"],json!({"folder":path,"max_depth":{"type":"integer","minimum":1,"maximum":64,"default":16},"exclude":exclude})),
            "search_recent"=>(vec!["folder"],json!({"folder":path,"max_results":max_results,"exclude":exclude})),
            "find_duplicates"=>(vec!["folder"],json!({"folder":path,"exclude":exclude})),
            _=>(vec!["folder"],json!({"folder":path})),
        };
        json!({"name":name,"annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
        "inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}})
    }).collect()
}
impl Call {
    pub(super) fn extra(&self, tool: &str, a: &Value) -> Result<Output> {
        let q = string(a, "query").to_lowercase();
        if matches!(tool, "search_apps" | "search_bookmarks") {
            let rows = self.titles(tool)?;
            let found: Vec<_> = rows
                .iter()
                .filter(|v| v.to_lowercase().contains(&q))
                .take(101)
                .collect();
            return Ok(
                json!({"titles":&found[..found.len().min(100)],"partial":found.len()>100}).into(),
            );
        }
        if !self.index.enabled {
            return Err("INDEX_DISABLED");
        }
        if matches!(tool, "get_index_status" | "list_volumes") {
            let mut roots = vec![];
            for c in self.view.coverage.iter().filter(|c| c.visible()) {
                self.root(&c.root.path)?;
                roots.push(json!({"folder":c.root.path,"ready":true}));
            }
            let partial = roots.len() < self.grant.roots.len();
            if tool == "list_volumes" {
                let drives: std::collections::BTreeSet<_> = self
                    .view
                    .coverage
                    .iter()
                    .filter(|c| c.visible())
                    .filter_map(|c| c.root.drive())
                    .map(|v| format!("{}:", v as char))
                    .collect();
                return Ok(json!({"volumes":drives,"partial":partial}).into());
            }
            return Ok(json!({"roots":roots,"partial":partial,"enabled":true}).into());
        }
        if tool == "get_file_info" {
            let path = Path::new(string(a, "path"));
            let root = self.root(path)?;
            let hit = self.view.selected_file(path).map_err(|_| "PATH_DENIED")?;
            if !visible(path, root, &hit.entry) {
                return Err("PATH_DENIED");
            }
            return Ok(json!({"directory":hit.entry.directory,"bytes":hit.entry.size,"modified":hit.entry.modified.map(timestamp)}).into());
        }
        let mut args = if tool == "search_recent" {
            json!({"folder":a["folder"],"max_results":a["max_results"],"sort":"modified","descending":true})
        } else {
            json!({"folder":a["folder"],"max_results":2000,"sort":"path"})
        };
        if let Some(exclude) = a.get("exclude") {
            args["exclude"] = exclude.clone();
        }
        if let Some(max_depth) = a.get("max_depth") {
            args["max_depth"] = max_depth.clone();
        }
        let page = self.candidates(tool, &args, false)?;
        let mut partial = page.partial || page.items.len() < page.total;
        let folder = Path::new(string(a, "folder"));
        let mut rows = vec![];
        let mut remaining = PATH_BYTES;
        let mut push = |v: Value| {
            if let Some(left) = remaining.checked_sub(v.to_string().len() + 1) {
                remaining = left;
                rows.push(v);
                true
            } else {
                false
            }
        };
        match tool {
            "get_folder_size" => {
                let bytes: u128 = page
                    .items
                    .iter()
                    .filter(|h| !h.entry.directory)
                    .map(|h| h.entry.size as u128)
                    .sum();
                return Ok(json!({"bytes":bytes.min(u64::MAX as u128) as u64,"partial":partial||bytes>u64::MAX as u128}).into());
            }
            "find_duplicates" => {
                let (groups, incomplete) = self.view.duplicates(&page.items, &self.ticket);
                partial |= incomplete;
                for g in groups {
                    if !push(json!(
                        g.iter().map(|&i| &page.items[i].path).collect::<Vec<_>>()
                    )) {
                        partial = true;
                        break;
                    }
                }
            }
            "search_documents" => {
                let limit = num(a, "max_results").max(1);
                let mut matched = 0usize;
                let mut budget = GREP_BYTES as u64;
                for h in page.items.iter().filter(|h| !h.entry.directory) {
                    self.status()?;
                    if !flowgo_files::FileView::supports_extract(&h.path, false) {
                        continue;
                    }
                    if h.entry.size > crate::FILE_BYTES as u64 {
                        partial = true;
                        continue;
                    }
                    if h.entry.size > budget {
                        partial = true;
                        break;
                    }
                    budget -= h.entry.size;
                    let doc = match self.view.extract(h, &self.ticket, false) {
                        Ok(doc) => doc,
                        Err(e) => {
                            if e.kind() != std::io::ErrorKind::Unsupported {
                                partial = true;
                            }
                            continue;
                        }
                    };
                    self.status()?;
                    partial |= doc.pdf.as_ref().is_some_and(flowgo_files::PdfInfo::partial);
                    if let Some((i, line)) = doc
                        .text
                        .lines()
                        .enumerate()
                        .find(|(_, s)| s.to_lowercase().contains(&q))
                    {
                        if matched >= limit {
                            partial = true;
                            break;
                        }
                        let excerpt: String = line.chars().take(400).collect();
                        partial |= excerpt.len() < line.len();
                        let mut item = json!({"path":h.path,"line":i+1,"text":excerpt});
                        if let Some(p) = doc.pdf.as_ref().and_then(|info| info.location(i)) {
                            item["page"] = json!(p.number);
                            item["source"] = json!(if p.source == flowgo_files::PdfSource::Ocr {
                                "ocr"
                            } else {
                                "text"
                            });
                        }
                        if !push(item) {
                            partial = true;
                            break;
                        }
                        matched += 1;
                    }
                }
            }
            "get_folder_tree" | "search_recent" => {
                for h in &page.items {
                    if !push(
                        json!({"path":h.path,"depth":h.path.strip_prefix(folder).map_or(0,|p|p.components().count()),"directory":h.entry.directory,"modified":h.entry.modified.map(timestamp)}),
                    ) {
                        partial = true;
                        break;
                    }
                }
            }
            _ => return Err(INVALID),
        }
        self.status()?;
        Ok(json!({"items":rows,"partial":partial}).into())
    }
}

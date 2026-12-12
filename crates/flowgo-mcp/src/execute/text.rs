use super::{
    Call, GREP_BYTES, INVALID, Output, Page, Result, ScopedFile, Value, flag, json, num, pattern,
    string,
};
use crate::{FILE_BYTES, LINE_CHARS, TEXT_BYTES};
use flowgo_files::text::decode;
use std::{collections::VecDeque, io::Read, path::Path};

fn clip(line: &str) -> (&str, bool) {
    if line.len() > LINE_CHARS
        && let Some((end, _)) = line.char_indices().nth(LINE_CHARS)
    {
        return (&line[..end], true);
    }
    (line, false)
}
impl Call {
    pub(super) fn load_text(
        &self,
        path: &Path,
        used: &mut usize,
    ) -> Result<(String, &'static str, usize)> {
        self.status()?;
        let root = self.root(path)?;
        let mut file =
            ScopedFile::open(&root.path, &root.identity, path).map_err(|_| "PATH_DENIED")?;
        let size = file.metadata().map_err(|_| "READ_FAILED")?.len();
        if size > FILE_BYTES as u64 {
            return Err("FILE_TOO_LARGE");
        }
        if size as usize > GREP_BYTES.saturating_sub(*used) {
            return Err("BUDGET_EXCEEDED");
        }
        let mut bytes = Vec::with_capacity(size as usize);
        let mut buffer = [0u8; 16 * 1024];
        loop {
            self.status()?;
            let n = file.read(&mut buffer).map_err(|_| "READ_FAILED")?;
            if n == 0 {
                break;
            }
            *used += n;
            if *used > GREP_BYTES || bytes.len() + n > FILE_BYTES {
                return Err("BUDGET_EXCEEDED");
            }
            bytes.extend_from_slice(&buffer[..n]);
        }
        let (value, encoding) = decode(&bytes).map_err(|_| "BINARY_CONTENT")?;
        self.status()?;
        Ok((value, encoding, bytes.len()))
    }
    pub(super) fn read(&self, a: &Value) -> Result<Output> {
        let path = Path::new(string(a, "path"));
        let (text, encoding, size) = self.load_text(path, &mut 0)?;
        let total = text.lines().count();
        let tail = num(a, "tail_lines");
        let start = if tail == 0 {
            num(a, "start_line")
        } else {
            total.saturating_sub(tail) + 1
        };
        if start > total.max(1) {
            return Err("LINE_OUT_OF_RANGE");
        }
        let max = if tail == 0 { num(a, "max_lines") } else { tail };
        let numbers = flag(a, "line_numbers");
        let mut result = String::new();
        let mut count = 0;
        let mut clipped = 0;
        for line in text.lines().skip(start - 1).take(max) {
            self.status()?;
            let (line, cut) = clip(line);
            let prefix = if numbers {
                format!("{}: ", start + count)
            } else {
                String::new()
            };
            if result.len() + prefix.len() + line.len() + usize::from(count > 0) > TEXT_BYTES {
                break;
            }
            if count > 0 {
                result.push('\n');
            }
            result.push_str(&prefix);
            result.push_str(line);
            clipped += usize::from(cut);
            count += 1;
        }
        let next = (start + count <= total).then_some(start + count);
        Ok(Output {
            data: json!({"path":path,"size":size,"total_lines":total,"start_line":start,"lines_returned":count,
            "next_start_line":next,"truncated":next.is_some(),"clipped_lines":clipped,
            "encoding":encoding,"line_numbers":numbers}),
            body: Some(result),
        })
    }
    pub(super) fn grep(&self, a: &Value, page: Page) -> Result<Output> {
        let re = pattern(string(a, "pattern"), flag(a, "case_insensitive"))?;
        let mode = string(a, "output_mode");
        let context = num(a, "context_lines");
        let head = num(a, "head_limit");
        let mut out = Vec::new();
        let mut bytes = 0;
        let mut scanned = 0;
        let mut skipped = 0;
        let mut remaining = TEXT_BYTES;
        let mut clipped = 0;
        let mut why = if page.total > page.items.len() {
            Some("candidates")
        } else if page.partial {
            Some("index")
        } else {
            None
        };
        'files: for hit in page.items {
            self.status()?;
            let (text, _, _) = match self.load_text(&hit.path, &mut bytes) {
                Ok(t) => t,
                Err("BUDGET_EXCEEDED") => {
                    why = Some("bytes");
                    break;
                }
                Err(e @ ("TIMEOUT" | "CANCELLED")) => return Err(e),
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            scanned += 1;
            let mut count = 0;
            let mut previous: VecDeque<&str> = VecDeque::new();
            let mut lines = text.lines().enumerate();
            while let Some((i, line)) = lines.next() {
                if i % 256 == 0 {
                    self.status()?;
                }
                if re.is_match(line) {
                    count += 1;
                    if mode == "filesWithMatches" {
                        break;
                    }
                    if mode == "content" {
                        if out.len() == head {
                            why = Some("head_limit");
                            break 'files;
                        }
                        let (snippet, cut) = clip(line);
                        let mut item = json!({"path":hit.path,"line":i+1,"text":snippet});
                        let mut cuts = usize::from(cut);
                        if context != 0 {
                            item["before"] =
                                json!(previous.iter().map(|l| clip(l).0).collect::<Vec<_>>());
                            cuts += previous.iter().filter(|l| clip(l).1).count();
                            let after = lines
                                .clone()
                                .take(context)
                                .map(|(_, l)| clip(l))
                                .collect::<Vec<_>>();
                            item["after"] = json!(after.iter().map(|(l, _)| l).collect::<Vec<_>>());
                            cuts += after.iter().filter(|(_, cut)| *cut).count();
                        }
                        let cost = item.to_string().len() + 1;
                        if cost > remaining {
                            why = Some("output");
                            break 'files;
                        }
                        remaining -= cost;
                        clipped += cuts;
                        out.push(item);
                    }
                }
                if context != 0 {
                    if previous.len() == context {
                        previous.pop_front();
                    }
                    previous.push_back(line);
                }
            }
            if count == 0 || mode == "content" {
                continue;
            }
            if out.len() == head {
                why = Some("head_limit");
                break;
            }
            let mut item = json!({"path":hit.path});
            if mode == "count" {
                item["count"] = json!(count);
            }
            let cost = item.to_string().len() + 1;
            if cost > remaining {
                why = Some("output");
                break;
            }
            remaining -= cost;
            out.push(item);
        }
        let key = match mode {
            "content" => "matches",
            "count" => "counts",
            "filesWithMatches" => "files",
            _ => return Err(INVALID),
        };
        let mut value = json!({"count":out.len(),"candidates":page.total,"files_scanned":scanned,"files_skipped":skipped,
            "bytes_scanned":bytes,"clipped_lines":clipped,"truncated":why.is_some(),"truncated_reason":why});
        value[key] = Value::Array(out);
        Ok(value.into())
    }
}

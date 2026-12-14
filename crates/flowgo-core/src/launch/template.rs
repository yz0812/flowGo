//! Templates operate on already parsed arguments. Neither braces nor quotes in
//! a substituted value are ever interpreted again.
use super::LaunchProfile;

pub const VARIABLES: &[(&str, &str)] = &[
    ("app_dir", "{app_dir} · 应用所在目录"),
    ("query", "{query} · 搜索内容"),
    ("input", "{input} · 原始输入"),
    ("text", "{text} · 输入文本"),
    ("selection", "{selection} · 搜索框选中文本"),
    ("clipboard", "{clipboard} · 剪贴板文本"),
    ("path", "{path} · 程序完整路径"),
    ("parent", "{parent} · 程序上级目录"),
    ("name", "{name} · 程序名（不含扩展名）"),
    ("filename", "{filename} · 文件名"),
    ("ext", "{ext} · 扩展名"),
    ("uri", "{uri} · 程序文件 URI"),
    ("url", "{url} · 编码后的查询分量"),
    ("desktop", "{desktop} · 桌面"),
    ("documents", "{documents} · 文档"),
    ("downloads", "{downloads} · 下载"),
    ("date", "{date} · 本地日期"),
    ("time", "{time} · 本地时间"),
    ("env:NAME", "{env:NAME} · 环境变量（替换 NAME）"),
];
const INVALID: &str = "动态参数格式有误，请使用 {name} 等变量，字面花括号写成 {{ 或 }}。";
const LIMIT: &str = "替换后的启动参数过长或包含非法字符。";

fn known(key: &str) -> bool {
    if let Some(name) = key.strip_prefix("env:") {
        return !name.is_empty()
            && name.len() <= 128
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    }
    VARIABLES.iter().any(|(k, _)| *k == key)
}

fn substitute<'a>(
    arguments: &'a [String],
    mut read: impl FnMut(&'a str) -> Result<String, &'static str>,
) -> Result<Vec<String>, &'static str> {
    let mut budget = 8193usize;
    let mut result = Vec::with_capacity(arguments.len());
    for raw in arguments {
        let mut tail = raw.as_str();
        let mut out = String::new();
        while let Some(pos) = tail.find(['{', '}']) {
            out.push_str(&tail[..pos]);
            tail = &tail[pos..];
            if tail.starts_with("{{") || tail.starts_with("}}") {
                out.push(tail.as_bytes()[0] as char);
                tail = &tail[2..];
                continue;
            }
            let (key, rest) = tail
                .strip_prefix('{')
                .and_then(|s| s.split_once('}'))
                .ok_or(INVALID)?;
            if !known(key) {
                return Err("动态参数含未知变量，请核对名称。");
            }
            let value = read(key)?;
            if out.len() + value.len() >= budget || value.contains(['\r', '\n', '\0']) {
                return Err(LIMIT);
            }
            out.push_str(&value);
            tail = rest;
        }
        out.push_str(tail);
        budget = budget.checked_sub(out.len() + 1).ok_or(LIMIT)?;
        result.push(out);
    }
    Ok(result)
}

pub fn url_component(input: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            encoded.push(b as char);
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    encoded
}

pub fn validate(arguments: &[String]) -> Result<(), &'static str> {
    substitute(arguments, |_| Ok(String::new())).map(drop)
}

impl LaunchProfile {
    pub(super) fn validate_template(&self) -> Result<(), &'static str> {
        substitute(&self.arguments, |key| {
            if let Some(name) = key.strip_prefix("env:")
                && self.environment.is_credential(name)
            {
                return Err("凭据变量不能用于启动参数。");
            }
            Ok(String::new())
        })
        .map(drop)
    }
    /// The result is transient. Never store it in preferences or in a window snapshot.
    pub fn expand(
        &self,
        read: impl FnMut(&str) -> Result<String, &'static str>,
    ) -> Result<Self, &'static str> {
        self.validate()?;
        let mut out = self.clone();
        if self.dynamic {
            out.arguments = substitute(&self.arguments, read)?;
            out.dynamic = false;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_are_never_split_reparsed_or_evaluated_twice() {
        let args = vec![
            "{{literal}}".into(),
            "--file={path}".into(),
            "".into(),
            "{env:ABC}-{date}".into(),
        ];
        let out = substitute(&args, |key| match key {
            "path" => Ok(r#"C:\A B\{clipboard} "x" --more"#.into()),
            "env:ABC" => Ok("中文".into()),
            "date" => Ok("2026-01-01".into()),
            _ => unreachable!(),
        })
        .unwrap();
        assert_eq!(
            out,
            [
                "{literal}",
                r#"--file=C:\A B\{clipboard} "x" --more"#,
                "",
                "中文-2026-01-01"
            ]
        );
    }
    #[test]
    fn bad_templates_and_expansion_overflows_are_rejected() {
        for bad in [
            "{",
            "}",
            "{unknown}",
            "{env:}",
            "{env:INVALID KEY}",
            "a{date}}",
            "{x{date}}",
        ] {
            assert!(validate(&[bad.into()]).is_err(), "{bad}");
        }
        let args = ["{query}".to_string(), "{date}".to_string()];
        for value in ["x".repeat(4096), "\0".into(), "\n".into()] {
            assert!(substitute(&args, |_| Ok(value.clone())).is_err());
        }
        assert_eq!(substitute(&args, |_| Err("missing")), Err("missing"));
        for (name, _) in VARIABLES {
            assert!(validate(&[format!("{{{name}}}")]).is_ok());
        }
    }
}

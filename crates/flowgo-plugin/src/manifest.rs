//! `plugin.json`: uTools-style `features[].cmds` with keyword, regex and over triggers.
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    /// Compiled into flowGo. Not accepted from plugin.json files.
    Builtin,
    Wasm,
    Node,
    Python,
    Executable,
}
impl Runtime {
    pub fn label(self) -> &'static str {
        match self {
            Self::Builtin => "内置",
            Self::Wasm => "WASM",
            Self::Node => "Node.js",
            Self::Python => "Python",
            Self::Executable => "可执行程序",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Rule {
    Regex {
        #[serde(default)]
        label: String,
        #[serde(rename = "match")]
        pattern: String,
        #[serde(default, rename = "minLength")]
        min_length: Option<usize>,
        #[serde(default, rename = "maxLength")]
        max_length: Option<usize>,
    },
    Over {
        #[serde(default)]
        label: String,
        #[serde(default, rename = "minLength")]
        min_length: Option<usize>,
        #[serde(default, rename = "maxLength")]
        max_length: Option<usize>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cmd {
    Keyword(String),
    Rule(Rule),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub code: String,
    #[serde(default)]
    pub explain: String,
    #[serde(default)]
    pub cmds: Vec<Cmd>,
}

fn api_default() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default = "api_default")]
    pub api: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub logo: Option<String>,
    pub runtime: Runtime,
    #[serde(default)]
    pub main: String,
    pub features: Vec<Feature>,
    #[serde(default)]
    pub permissions: Vec<String>,
}

pub const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_REGEX: usize = 256 * 1024;

pub(crate) fn valid_keyword(k: &str) -> bool {
    !k.is_empty() && k.chars().count() <= 16 && !k.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn relative(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty()
        && p.len() <= 260
        && !p.contains(':')
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

pub(crate) fn compile(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .size_limit(MAX_REGEX)
        .dfa_size_limit(MAX_REGEX)
        .build()
        .map_err(|_| format!("正则无效：{pattern}"))
}

impl Manifest {
    /// Built-in manifests are declared in code with keyword commands only.
    pub fn builtin(id: &str, name: &str, description: &str, features: &[(&str, &str, &[&str])]) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            api: crate::API_VERSION,
            description: description.into(),
            author: "flowGo".into(),
            logo: None,
            runtime: Runtime::Builtin,
            main: String::new(),
            features: features
                .iter()
                .map(|(code, explain, kws)| Feature {
                    code: (*code).into(),
                    explain: (*explain).into(),
                    cmds: kws.iter().map(|k| Cmd::Keyword((*k).into())).collect(),
                })
                .collect(),
            permissions: vec![],
        }
    }

    /// (feature, keyword) pairs declared in the manifest.
    pub fn keywords(&self) -> Vec<(String, String)> {
        self.features
            .iter()
            .flat_map(|f| {
                f.cmds.iter().filter_map(move |c| match c {
                    Cmd::Keyword(k) => Some((f.code.clone(), k.clone())),
                    Cmd::Rule(_) => None,
                })
            })
            .collect()
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let m: Self = serde_json::from_str(text).map_err(|e| format!("plugin.json 格式错误：{e}"))?;
        m.validate()?;
        Ok(m)
    }

    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("plugin.json");
        let meta = std::fs::metadata(&path).map_err(|_| "找不到 plugin.json".to_string())?;
        if meta.len() > MAX_MANIFEST {
            return Err("plugin.json 超过 64 KiB".into());
        }
        let text = std::fs::read_to_string(&path).map_err(|_| "无法读取 plugin.json".to_string())?;
        let m = Self::parse(&text)?;
        if !dir.join(&m.main).is_file() {
            return Err(format!("找不到入口文件 {}", m.main));
        }
        Ok(m)
    }

    pub fn entry(&self, dir: &Path) -> PathBuf {
        dir.join(&self.main)
    }

    pub fn validate(&self) -> Result<(), String> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && !self.id.starts_with('.')
            && !self.id.starts_with("builtin.")
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
        if !id_ok {
            return Err("id 只能包含小写字母、数字、点、横线和下划线，且不能以 builtin. 开头".into());
        }
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return Err("name 不能为空且不超过 64 字节".into());
        }
        if self.api != crate::API_VERSION {
            return Err(format!("插件需要 API {}，当前 flowGo 支持 API {}", self.api, crate::API_VERSION));
        }
        if self.runtime == Runtime::Builtin {
            return Err("runtime 必须是 wasm、node、python 或 executable".into());
        }
        if !relative(&self.main) {
            return Err("main 必须是插件目录内的相对路径".into());
        }
        let ext_ok = match self.runtime {
            Runtime::Wasm => self.main.ends_with(".wasm"),
            Runtime::Node => self.main.ends_with(".js") || self.main.ends_with(".mjs") || self.main.ends_with(".cjs"),
            Runtime::Python => self.main.ends_with(".py"),
            Runtime::Executable => self.main.to_ascii_lowercase().ends_with(".exe"),
            Runtime::Builtin => false,
        };
        if !ext_ok {
            return Err("main 的扩展名与 runtime 不匹配".into());
        }
        if let Some(logo) = &self.logo
            && !(relative(logo) && logo.to_ascii_lowercase().ends_with(".png"))
        {
            return Err("logo 必须是插件目录内的 PNG 文件".into());
        }
        if self.features.is_empty() || self.features.len() > 32 {
            return Err("features 需要 1～32 项".into());
        }
        let mut codes = std::collections::BTreeSet::new();
        for f in &self.features {
            if f.code.is_empty() || f.code.len() > 64 || f.code.contains(['/', ':']) || !codes.insert(&f.code) {
                return Err(format!("feature code 无效或重复：{}", f.code));
            }
            if f.cmds.is_empty() || f.cmds.len() > 32 {
                return Err(format!("{} 的 cmds 需要 1～32 项", f.code));
            }
            for c in &f.cmds {
                match c {
                    Cmd::Keyword(k) if !valid_keyword(k) => {
                        return Err(format!("关键字无效：{k}（不能含空白，最多 16 个字符）"));
                    }
                    Cmd::Rule(Rule::Regex { pattern, min_length, max_length, .. }) => {
                        if pattern.len() > 1024 {
                            return Err("正则不能超过 1024 字节".into());
                        }
                        compile(pattern)?;
                        range(*min_length, *max_length)?;
                    }
                    Cmd::Rule(Rule::Over { min_length, max_length, .. }) => range(*min_length, *max_length)?,
                    Cmd::Keyword(_) => {}
                }
            }
        }
        if self.permissions.len() > 16 || self.permissions.iter().any(|p| p.len() > 32) {
            return Err("permissions 无效".into());
        }
        Ok(())
    }
}

fn range(min: Option<usize>, max: Option<usize>) -> Result<(), String> {
    match (min, max) {
        (Some(a), Some(b)) if a > b => Err("minLength 不能大于 maxLength".into()),
        (_, Some(b)) if b > 10_000 => Err("maxLength 不能超过 10000".into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"{
      "id": "com.example.hello", "name": "Hello", "version": "1.0.0", "api": 1,
      "runtime": "node", "main": "main.js",
      "features": [{"code": "hello", "explain": "x", "cmds": ["hi", "你好",
        {"type": "regex", "label": "IPv4", "match": "^\\d{1,3}(\\.\\d{1,3}){3}$", "minLength": 7},
        {"type": "over", "label": "any", "minLength": 1, "maxLength": 200}]}]
    }"#;

    #[test]
    fn sample_parses_and_reports_keywords() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert_eq!(m.keywords(), vec![("hello".into(), "hi".into()), ("hello".into(), "你好".into())]);
        assert_eq!(m.features[0].cmds.len(), 4);
    }

    #[test]
    fn rejects_unsafe_or_inconsistent_manifests() {
        for (from, to) in [
            (r#""id": "com.example.hello""#, r#""id": "../x""#),
            (r#""id": "com.example.hello""#, r#""id": "builtin.calc""#),
            (r#""main": "main.js""#, r#""main": "..\\main.js""#),
            (r#""main": "main.js""#, r#""main": "C:\\main.js""#),
            (r#""main": "main.js""#, r#""main": "main.py""#),
            (r#""api": 1"#, r#""api": 2"#),
            (r#""runtime": "node""#, r#""runtime": "builtin""#),
            (r#""hi""#, r#""h i""#),
            (r#""^\\d{1,3}(\\.\\d{1,3}){3}$""#, r#""(""#),
            (r#""minLength": 1, "maxLength": 200"#, r#""minLength": 9, "maxLength": 2"#),
        ] {
            let bad = SAMPLE.replacen(from, to, 1);
            assert_ne!(bad, SAMPLE, "{from}");
            assert!(Manifest::parse(&bad).is_err(), "{to}");
        }
        assert!(Manifest::parse(&SAMPLE.replacen(r#""api": 1,"#, r#""api": 1, "extra": 1,"#, 1)).is_err());
    }
}

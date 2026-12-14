//! Read dynamic values only for an explicit new process, after verifying its owner.
//! Resolved data is never stored in the catalog, settings, history or a picker.
use super::{
    Application, Desktop, LaunchProfile,
    windows::{KnownFolder, known_folder},
};
use chrono::Local;
use flowgo_core::launch::template::url_component;
use flowgo_ui::language::tr;
use std::{borrow::Cow, path::Path};

pub(super) struct Inputs<'a> {
    pub query: &'a str,
    pub selection: Option<&'a str>,
    pub clipboard: &'a dyn Fn() -> Option<String>,
}

fn program_value(path: &Path, key: &str) -> Option<String> {
    let text = match key {
        "path" => path.as_os_str(),
        "app_dir" | "parent" => path.parent()?.as_os_str(),
        "filename" => path.file_name()?,
        "ext" => path.extension()?,
        "name" => path.file_stem()?,
        "uri" => {
            let path = path.to_str()?;
            let (drive, tail) = path.split_once(":\\")?;
            if drive.len() != 1 || !drive.as_bytes()[0].is_ascii_alphabetic() {
                return None;
            }
            let parts = tail.split('\\').map(url_component).collect::<Vec<_>>();
            return Some(format!("file:///{drive}:/{}", parts.join("/")));
        }
        _ => return None,
    };
    text.to_str().map(str::to_owned)
}

fn resolve(
    app: &Application,
    v: &LaunchProfile,
    inputs: Inputs<'_>,
    private: bool,
) -> Result<LaunchProfile, &'static str> {
    if !app.ordinary_program() || v.policy.administrator {
        return Err("动态参数仅支持普通权限的本机应用。");
    }
    let now = Local::now();
    let mut clipboard = None;
    v.expand(|key| {
        let value = match key {
            "query" => inputs.query.trim().to_owned(),
            "input" | "text" => inputs.query.to_owned(),
            "url" => url_component(inputs.query.trim()),
            "selection" => inputs
                .selection
                .ok_or("请在启动器的搜索框中选择文本。")?
                .into(),
            "clipboard" if private => return Err("隐私模式下不读取剪贴板。"),
            "clipboard" => clipboard
                .get_or_insert_with(inputs.clipboard)
                .as_ref()
                .filter(|s| !s.is_empty())
                .ok_or("剪贴板没有可用文本。")?
                .clone(),
            "date" => now.format("%Y-%m-%d").to_string(),
            "time" => now.format("%H:%M:%S").to_string(),
            "desktop" | "documents" | "downloads" => known_folder(match key {
                "desktop" => KnownFolder::Desktop,
                "documents" => KnownFolder::Documents,
                _ => KnownFolder::Downloads,
            })
            .ok_or("无法读取 Windows 用户目录。")?,
            _ if key.starts_with("env:") => flowgo_actions::environment_value(app, v, &key[4..])?,
            _ => program_value(&app.program, key).ok_or("无法读取程序路径或文件名。")?,
        };
        if value.is_empty() {
            return Err("缺少动态参数值，请在启动器中输入内容。");
        }
        Ok(value)
    })
}

impl Desktop {
    pub(super) fn process_profile<'a>(
        &self,
        app: &Application,
        profile: &'a LaunchProfile,
        inputs: Inputs<'_>,
    ) -> Result<Cow<'a, LaunchProfile>, String> {
        if !profile.dynamic {
            return Ok(profile.effective(&self.prefs).map_err(tr)?);
        }
        let profile = flowgo_actions::verify_launch(app, &self.prefs, profile)
            .map_err(|(hint, _)| tr(hint))?;
        if profile.policy.mode == flowgo_core::launch::WindowMode::Only {
            return Err(tr("仅激活不能传递动态参数。").into());
        }
        Ok(Cow::Owned(
            resolve(app, &profile, inputs, self.prefs.private).map_err(tr)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::launch::{Variable, new_id};
    use std::{cell::Cell, fs, io};

    #[test]
    fn runtime_expansion_is_lazy_non_recursive_and_private() -> io::Result<()> {
        let root = std::env::temp_dir().join(new_id().replace(':', "-"));
        fs::create_dir(&root)?;
        let path = root.join("示例 app#.exe");
        fs::write(&path, b"fixture")?;
        let app = flowgo_providers::inspect_program(&path)?;
        let mut v = LaunchProfile {
            application: app.target.id.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "示例".into(),
            dynamic: true,
            arguments: vec![
                "{query}".into(),
                "{selection}".into(),
                "{url}".into(),
                "{name}".into(),
                "{uri}".into(),
                "{env:example}".into(),
            ],
            environment: Default::default(),
            policy: Default::default(),
            working_dir: None,
            independent: true,
        };
        v.environment.variables.push(Variable {
            name: "EXAMPLE".into(),
            value: Some("{clipboard}".into()),
        });
        let count = Cell::new(0);
        let clipboard = || {
            count.set(count.get() + 1);
            Some("x {query}".into())
        };
        let inputs = || Inputs {
            query: " a ?& ",
            selection: Some("词"),
            clipboard: &clipboard,
        };
        let out = resolve(&app, &v, inputs(), false).unwrap();
        assert!(!out.dynamic && v.dynamic);
        assert_eq!(
            out.arguments[0..4],
            ["a ?&", "词", "a%20%3F%26", "示例 app#"]
        );
        assert!(out.arguments[4].ends_with("/%E7%A4%BA%E4%BE%8B%20app%23.exe"));
        assert_eq!(out.arguments[5], "{clipboard}");
        v.environment.variables[0].value = None;
        assert!(resolve(&app, &v, inputs(), false).is_err());
        v.arguments = vec!["{clipboard}{clipboard}".into()];
        assert!(resolve(&app, &v, inputs(), true).is_err());
        assert_eq!(count.get(), 0);
        let out = resolve(&app, &v, inputs(), false).unwrap();
        assert_eq!(out.arguments, ["x {query}x {query}"]);
        assert_eq!(count.get(), 1);
        v.policy.administrator = true;
        assert!(resolve(&app, &v, inputs(), false).is_err());
        assert_eq!(count.get(), 1);
        fs::remove_dir_all(root)
    }
}

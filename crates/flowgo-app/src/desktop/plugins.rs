//! Plugin coordination for the launcher: built-in results are computed synchronously
//! inside `view`, external plugins (WASM / stdio) run on a worker thread and their
//! results are merged later through `Launcher::supplement`.
mod hosts;

use super::{Desktop, Message, Port};
use flowgo_core::{Generation, PluginAction, PluginTarget, Preferences, Target, Ticket};
use flowgo_plugin::{Context, Item, Manifest, Mode, Query, Registry, Reply, Runtime, builtin};
use flowgo_ui::language::{english, tr};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

/// External execution backends. Implemented by the WASM and stdio hosts.
pub(super) trait Host: Send + Sync {
    fn query(&self, dir: &Path, m: &Manifest, q: &Query, timeout: Duration) -> Result<Vec<Item>, String>;
    fn action(&self, dir: &Path, m: &Manifest, feature: &str, id: &str, value: &str, timeout: Duration)
    -> Result<Reply, String>;
    /// Work done once after install (WASM precompilation). Runs off the UI thread.
    fn prepare(&self, _dir: &Path, _m: &Manifest) -> Result<(), String> {
        Ok(())
    }
    /// Apply runtime settings such as interpreter paths.
    fn configure(&self, _p: &Preferences) {}
    fn unload(&self, id: &str);
    fn status(&self, id: &str) -> Option<String>;
}

#[derive(Clone)]
pub(super) struct Installed {
    pub manifest: Manifest,
    pub dir: PathBuf,
}

pub(super) struct Answer {
    ticket: Ticket,
    input: String,
    top: Vec<Target>,
    bottom: Vec<Target>,
}

pub(super) enum ActionAnswer {
    Reply(String, Result<Reply, String>),
}

struct Batch {
    ticket: Ticket,
    input: String,
    jobs: Vec<(Installed, Query)>,
}

#[derive(Default)]
struct Cached {
    input: String,
    top: Vec<Target>,
    bottom: Vec<Target>,
}

pub(super) struct Plugins {
    pub registry: Registry,
    pub installed: BTreeMap<String, Installed>,
    /// Folders that failed to load, with the reason, for the settings page.
    pub problems: Vec<(PathBuf, String)>,
    pub root: PathBuf,
    wasm: Option<Arc<dyn Host>>,
    rpc: Option<Arc<dyn Host>>,
    generation: Generation,
    queue: Option<mpsc::Sender<Batch>>,
    cache: Cached,
}

impl Plugins {
    pub fn new(root: &Path, p: &Preferences) -> Self {
        let wasm = hosts::Wasm::new(root, english()).map(|h| Arc::new(h) as Arc<dyn Host>);
        let rpc: Arc<dyn Host> = Arc::new(hosts::Rpc::new(root, p));
        let mut me = Self {
            registry: Registry::with_builtins(),
            installed: BTreeMap::new(),
            problems: vec![],
            root: root.join("plugins"),
            wasm,
            rpc: Some(rpc),
            generation: Generation::default(),
            queue: None,
            cache: Cached::default(),
        };
        me.reload();
        me
    }

    /// Push runtime paths to the hosts after preferences change.
    pub fn configure(&self, p: &Preferences) {
        for h in [&self.wasm, &self.rpc].into_iter().flatten() {
            h.configure(p);
        }
    }

    fn host(&self, runtime: Runtime) -> Option<Arc<dyn Host>> {
        match runtime {
            Runtime::Wasm => self.wasm.clone(),
            Runtime::Node | Runtime::Python | Runtime::Executable => self.rpc.clone(),
            Runtime::Builtin => None,
        }
    }

    pub fn host_status(&self, id: &str) -> Option<String> {
        let m = &self.installed.get(id)?.manifest;
        let host = self.host(m.runtime);
        match host {
            Some(h) => h.status(id),
            None => Some(tr("此运行时不可用").into()),
        }
    }

    /// Rescan the plugin folder. Each sub-folder with a valid plugin.json is one plugin.
    pub fn reload(&mut self) {
        for id in self.installed.keys() {
            if let Some(h) = self.host(self.installed[id].manifest.runtime) {
                h.unload(id);
            }
        }
        self.installed.clear();
        self.problems.clear();
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten().take(256) {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                match Manifest::load(&dir) {
                    Ok(m) if dir.file_name().and_then(|n| n.to_str()) == Some(m.id.as_str()) => {
                        self.installed.insert(m.id.clone(), Installed { manifest: m, dir });
                    }
                    Ok(_) => self.problems.push((dir, tr("文件夹名称必须与插件 id 相同").into())),
                    Err(e) => self.problems.push((dir, e)),
                }
            }
        }
        self.registry
            .set_externals(self.installed.values().map(|i| i.manifest.clone()).collect());
        self.cache = Cached::default();
    }

    fn cx<'a>(p: &'a Preferences) -> Context<'a> {
        Context { prefs: p, english: english() }
    }

    /// Built-in rows plus cached external rows for this exact input.
    pub fn view(&self, input: &str, p: &Preferences) -> (bool, Vec<Target>, Vec<Target>) {
        if p.private && input.trim().is_empty() {
            return (false, vec![], vec![]);
        }
        let mut d = self.registry.dispatch(input, &Self::cx(p));
        if self.cache.input == input {
            d.top.extend(self.cache.top.iter().cloned());
            d.bottom.extend(self.cache.bottom.iter().cloned());
        }
        (d.exclusive, d.top, d.bottom)
    }

    pub fn exclusive(&self, input: &str, p: &Preferences) -> bool {
        self.registry.plan(input, &Self::cx(p)).exclusive
    }

    /// Plan and queue external work for the current input. Stale answers are dropped by ticket.
    pub fn start(&mut self, input: &str, p: &Preferences, port: Option<&Port>) {
        let ticket = self.generation.begin();
        if self.cache.input != input {
            self.cache = Cached::default();
        }
        let plan = self.registry.plan(input, &Self::cx(p));
        let jobs: Vec<_> = plan
            .jobs
            .into_iter()
            .filter_map(|j| Some((self.installed.get(&j.plugin)?.clone(), j.query)))
            .filter(|(i, _)| self.host(i.manifest.runtime).is_some())
            .collect();
        if jobs.is_empty() {
            return;
        }
        let Some(port) = port else {
            return;
        };
        if self.queue.is_none() {
            let (tx, rx) = mpsc::channel::<Batch>();
            let port = port.clone();
            let wasm = self.wasm.clone();
            let rpc = self.rpc.clone();
            let spawned = thread::Builder::new()
                .name("flowgo-plugins".into())
                .spawn(move || worker(rx, port, wasm, rpc));
            if spawned.is_err() {
                return;
            }
            self.queue = Some(tx);
        }
        let batch = Batch {
            ticket,
            input: input.to_owned(),
            jobs,
        };
        if self.queue.as_ref().is_some_and(|q| q.send(batch).is_err()) {
            self.queue = None;
        }
    }

    pub fn accept(&mut self, answer: Answer, current: &str) -> bool {
        if !answer.ticket.current() || answer.input != current {
            return false;
        }
        self.cache = Cached {
            input: answer.input,
            top: answer.top,
            bottom: answer.bottom,
        };
        true
    }

    pub fn cancel(&mut self) {
        self.generation.cancel();
        self.cache = Cached::default();
    }

    pub fn run_external_action(&self, t: &PluginTarget, port: Option<&Port>) -> Result<(), String> {
        let PluginAction::Callback { id, value } = &t.action else {
            return Err(tr("插件操作不可用").into());
        };
        let installed = self.installed.get(&t.plugin).cloned().ok_or(tr("插件已卸载"))?;
        let host = self.host(installed.manifest.runtime).ok_or(tr("此运行时不可用"))?;
        let port = port.ok_or(tr("插件操作不可用"))?.clone();
        let (feature, id, value, plugin) = (t.feature.clone(), id.clone(), value.clone(), t.plugin.clone());
        thread::Builder::new()
            .name("flowgo-plugin-action".into())
            .spawn(move || {
                let r = host.action(&installed.dir, &installed.manifest, &feature, &id, &value, Duration::from_secs(5));
                port.send(Message::PluginAction(ActionAnswer::Reply(plugin, r)));
            })
            .map(|_| ())
            .map_err(|_| tr("插件操作不可用").into())
    }

    /// Install a plugin folder by copying it into the plugin root.
    pub fn install(&mut self, from: &Path) -> Result<Manifest, String> {
        let m = Manifest::load(from)?;
        let dest = self.root.join(&m.id);
        if dest.exists() {
            if let Some(h) = self.host(m.runtime) {
                h.unload(&m.id);
            }
            std::fs::remove_dir_all(&dest).map_err(|e| format!("{} · {e}", tr("无法替换旧版本")))?;
        }
        copy_dir(from, &dest, 0).map_err(|e| format!("{} · {e}", tr("复制插件失败")))?;
        self.reload();
        if let Some(host) = self.host(m.runtime) {
            let manifest = m.clone();
            let _ = thread::Builder::new()
                .name("flowgo-plugin-prepare".into())
                .spawn(move || {
                    let _ = host.prepare(&dest, &manifest);
                });
        }
        Ok(m)
    }

    /// Rows for the settings page: built-ins first, then installed plugins.
    pub fn infos(&self, p: &Preferences) -> Vec<flowgo_ui::settings::PluginInfo> {
        use flowgo_plugin::manifest::{Cmd, Rule};
        use flowgo_ui::settings::{FeatureInfo, PluginInfo};
        let cx = Self::cx(p);
        let info = |m: &Manifest, builtin: bool| {
            let declared = self.registry.declared(&m.id, &cx);
            PluginInfo {
                id: m.id.clone(),
                name: m.name.clone(),
                version: if builtin { String::new() } else { m.version.clone() },
                description: m.description.clone(),
                runtime: tr(m.runtime.label()).into(),
                builtin,
                features: m
                    .features
                    .iter()
                    .map(|f| FeatureInfo {
                        code: f.code.clone(),
                        explain: f.explain.clone(),
                        keywords: declared
                            .iter()
                            .filter(|(code, _)| *code == f.code)
                            .map(|(_, k)| k.clone())
                            .collect(),
                        triggers: f
                            .cmds
                            .iter()
                            .filter_map(|c| match c {
                                Cmd::Rule(Rule::Regex { label, .. }) => {
                                    Some(if label.is_empty() { tr("正则匹配").into() } else { label.clone() })
                                }
                                Cmd::Rule(Rule::Over { label, .. }) => {
                                    Some(if label.is_empty() { tr("任意文本").into() } else { label.clone() })
                                }
                                Cmd::Keyword(_) => None,
                            })
                            .collect(),
                    })
                    .collect(),
                permissions: m.permissions.clone(),
                status: if builtin { None } else { self.host_status(&m.id) },
            }
        };
        let mut out: Vec<_> = self.registry.builtin_manifests().map(|m| info(m, true)).collect();
        out.extend(self.installed.values().map(|i| info(&i.manifest, false)));
        out
    }

    pub fn uninstall(&mut self, id: &str) -> Result<(), String> {
        let i = self.installed.get(id).cloned().ok_or(tr("插件已卸载"))?;
        if let Some(h) = self.host(i.manifest.runtime) {
            h.unload(id);
        }
        // Only folders directly inside the plugin root are removed.
        if i.dir.parent() != Some(self.root.as_path()) {
            return Err(tr("插件位置异常，已拒绝删除").into());
        }
        std::fs::remove_dir_all(&i.dir).map_err(|e| e.to_string())?;
        self.reload();
        Ok(())
    }
}

fn copy_dir(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    if depth > 8 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            // node_modules is copied too: plugins may need their dependencies at runtime.
            copy_dir(&entry.path(), &target, depth + 1)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn worker(rx: mpsc::Receiver<Batch>, port: Port, wasm: Option<Arc<dyn Host>>, rpc: Option<Arc<dyn Host>>) {
    while let Ok(mut batch) = rx.recv() {
        // Coalesce keystrokes: only the newest batch matters.
        while let Ok(next) = rx.try_recv() {
            batch = next;
        }
        let process = batch.jobs.iter().any(|(i, _)| i.manifest.runtime != Runtime::Wasm);
        if process {
            thread::sleep(Duration::from_millis(40));
            if !batch.ticket.current() {
                continue;
            }
        }
        let mut top = vec![];
        let mut bottom = vec![];
        let mut counter = 1000;
        for (installed, query) in &batch.jobs {
            if !batch.ticket.current() {
                break;
            }
            let (host, timeout) = match installed.manifest.runtime {
                Runtime::Wasm => (&wasm, Duration::from_millis(50)),
                _ => (&rpc, Duration::from_millis(300)),
            };
            let Some(host) = host else { continue };
            let Ok(items) = host.query(&installed.dir, &installed.manifest, query, timeout) else {
                continue;
            };
            let mut items: Vec<_> = items.into_iter().take(flowgo_plugin::MAX_ITEMS).collect();
            items.sort_by_key(|i| std::cmp::Reverse(i.score));
            for item in items {
                counter += 1;
                if let Some(t) = item.into_target(&installed.manifest.id, &query.feature, counter) {
                    if query.mode == Mode::Over {
                        bottom.push(t);
                    } else {
                        top.push(t);
                    }
                }
            }
            // Publish progressively so a slow plugin never hides a fast one.
            port.send(Message::Plugins(Answer {
                ticket: batch.ticket.clone(),
                input: batch.input.clone(),
                top: top.clone(),
                bottom: bottom.clone(),
            }));
        }
    }
}

/// Glue on Desktop.
impl Desktop {
    pub(super) fn plugin_answer(&mut self, answer: Answer) {
        let current = self.launcher.effective_query().into_owned();
        if !self.plugins.accept(answer, &current) || !self.active {
            return;
        }
        if self.has_mixed_query() {
            self.update_mixed_local(self.local_results());
        } else {
            self.launcher.supplement(self.local_results(), None);
        }
    }

    fn confirm(&self, ui: &mut cpui::Ui<'_>, text: &str) -> bool {
        let Some(owner) = super::handle(ui) else {
            return false;
        };
        flowgo_platform::windows::system_actions::confirm(owner.get(), text, english())
    }

    /// Validate, show what the plugin declares, then copy it into the plugin folder.
    pub(super) fn install_plugin(&mut self, ui: &mut cpui::Ui<'_>, dir: &Path) -> Result<(), String> {
        if self.read_only {
            return Err(tr("当前处于只读安全模式，未更改配置。").into());
        }
        let m = Manifest::load(dir)?;
        let mut text = format!(
            "{} {} {}
{} · {}
",
            tr("安装插件"),
            m.name,
            m.version,
            m.id,
            tr(m.runtime.label())
        );
        if !m.description.is_empty() {
            text.push_str(&format!("{}
", m.description));
        }
        let keywords: Vec<String> = m.keywords().into_iter().map(|(_, k)| k).collect();
        if !keywords.is_empty() {
            text.push_str(&format!("{} {}
", tr("关键字："), keywords.join(" / ")));
        }
        if !m.permissions.is_empty() {
            text.push_str(&format!("{} {}
", tr("声明的权限："), m.permissions.join("、")));
        }
        if m.runtime != Runtime::Wasm {
            text.push_str(tr("进程插件以当前用户权限运行，可以访问文件和网络。只安装可信来源的插件。"));
        }
        if self.plugins.installed.contains_key(&m.id) {
            text.push_str(&format!("
{}", tr("将替换已安装的同名插件。")));
        }
        if !self.confirm(ui, &text) {
            return Ok(());
        }
        let m = self.plugins.install(dir)?;
        self.plugins.configure(&self.prefs);
        self.settings.feedback = Some(format!("{} · {}", tr("插件已安装"), m.name));
        Ok(())
    }

    pub(super) fn uninstall_plugin(&mut self, ui: &mut cpui::Ui<'_>, id: &str) -> Result<(), String> {
        if self.read_only {
            return Err(tr("当前处于只读安全模式，未更改配置。").into());
        }
        let name = self
            .plugins
            .installed
            .get(id)
            .map(|i| i.manifest.name.clone())
            .ok_or(tr("插件已卸载"))?;
        if !self.confirm(ui, &format!("{} {name}?", tr("确定要卸载插件"))) {
            return Ok(());
        }
        self.plugins.uninstall(id)?;
        self.settings.feedback = Some(format!("{} · {name}", tr("插件已卸载")));
        Ok(())
    }

    pub(super) fn plugin_reply(&mut self, answer: ActionAnswer) {
        let ActionAnswer::Reply(plugin, result) = answer;
        match result {
            Ok(reply) => self.apply_reply(&plugin, reply),
            Err(e) => self.launcher.notice = Some(format!("{} · {e}", tr("插件操作失败"))),
        }
    }

    pub(super) fn apply_reply(&mut self, plugin: &str, reply: Reply) {
        if let Some(text) = reply.copy.filter(|t| !t.is_empty() && t.len() <= 1 << 20) {
            self.pending_copy = Some(text);
        }
        if reply.hide {
            if let Some(port) = &self.port {
                port.send(Message::Hide);
            }
            return;
        }
        if !reply.items.is_empty() {
            let items: Vec<Target> = reply
                .items
                .into_iter()
                .enumerate()
                .filter_map(|(i, item)| item.into_target(plugin, "reply", 2000 + i))
                .collect();
            self.launcher.replace(
                flowgo_ui::launcher::Results {
                    items,
                    ..Default::default()
                },
                false,
            );
        }
    }

    /// Enter on a plugin row (other than copy / open, which use the standard paths).
    pub(super) fn plugin_action(&mut self, ui: &mut cpui::Ui<'_>, item: &Target, t: &PluginTarget) -> Result<(), String> {
        if !self.prefs.plugins.enabled(&t.plugin) {
            return Err(tr("插件已停用").into());
        }
        match &t.action {
            PluginAction::Paste(text) => {
                let pasted = self.clips.paste.take().and_then(|target| {
                    let owner = super::handle(ui)?;
                    target
                        .insert(owner, text, |p| self.prefs.clipboard.accepts_owner(p))
                        .ok()
                });
                if pasted.is_none() {
                    ui.copy_text(text.clone());
                    self.launcher.notice = Some(tr("原窗口不支持回填，已复制到剪贴板").into());
                }
                self.finish_open(ui, item, false);
                Ok(())
            }
            PluginAction::Callback { id, value } if t.plugin == builtin::WORKSPACE && id == "run" => {
                self.run_workspace(value)?;
                self.finish_open(ui, item, false);
                Ok(())
            }
            PluginAction::Callback { id, value } if self.plugins.registry.is_builtin(&t.plugin) => {
                if t.plugin == builtin::KILL && id == "kill" {
                    let owner = super::handle(ui).ok_or(tr("插件操作不可用"))?;
                    let text = format!("{} {value}?", tr("确定要结束全部同名进程"));
                    if !flowgo_platform::windows::system_actions::confirm(owner.get(), &text, english()) {
                        return Ok(());
                    }
                }
                let reply = self
                    .plugins
                    .registry
                    .action(t, &Context { prefs: &self.prefs, english: english() })
                    .ok_or(tr("插件操作不可用"))?;
                if let Some(text) = reply.copy.clone() {
                    ui.copy_text(text);
                }
                let hide = reply.hide;
                self.apply_reply(&t.plugin, Reply { copy: None, ..reply });
                if hide {
                    self.finish_open(ui, item, false);
                }
                Ok(())
            }
            PluginAction::Callback { .. } => {
                self.plugins.run_external_action(t, self.port.as_ref())?;
                self.launcher.notice = Some(tr("插件正在处理…").into());
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Destination as D;

    fn examples() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins")
    }

    #[test]
    fn installed_examples_are_planned_and_answer_through_their_hosts() {
        let root = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        std::fs::create_dir_all(root.join("tools")).unwrap();
        let wasmc = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/flowgo-wasmc.exe");
        let have_wasmc = std::fs::copy(&wasmc, root.join("tools/flowgo-wasmc.exe")).is_ok();
        let prefs = Preferences::default();
        let mut plugins = Plugins::new(&root, &prefs);
        plugins.install(&examples().join("hello-wasm")).unwrap();
        plugins.install(&examples().join("hello-node")).unwrap();
        assert_eq!(plugins.installed.len(), 2);
        assert!(plugins.problems.is_empty());
        let cx = Plugins::cx(&prefs);

        // Keyword + space is exclusive and planned for the external host.
        let plan = plugins.registry.plan("rev abc", &cx);
        assert!(plan.exclusive && plan.jobs.len() == 1);
        assert!(plugins.exclusive("hello world", &prefs));
        // Regex trigger without a keyword stays shared with the catalog.
        let plan = plugins.registry.plan("10.0.0.1", &cx);
        assert!(!plan.exclusive && plan.jobs.iter().any(|j| j.plugin == "com.flowgo.hello-node"));

        if have_wasmc {
            let job = &plugins.registry.plan("rev abc", &cx).jobs[0];
            let i = &plugins.installed[&job.plugin];
            let host = plugins.host(i.manifest.runtime).unwrap();
            let items = host.query(&i.dir, &i.manifest, &job.query, Duration::from_secs(30)).unwrap();
            let t = items.into_iter().next().unwrap().into_target(&i.manifest.id, "rev", 1).unwrap();
            assert_eq!(t.destination, D::Copy("cba".into()));
            let looped = &plugins.registry.plan("loop x", &cx).jobs[0];
            assert!(host.query(&i.dir, &i.manifest, &looped.query, Duration::from_millis(50)).is_err());
        }
        if std::process::Command::new("node").arg("--version").output().is_ok() {
            let job = &plugins.registry.plan("hello world", &cx).jobs[0];
            let i = &plugins.installed[&job.plugin];
            let host = plugins.host(i.manifest.runtime).unwrap();
            let items = host.query(&i.dir, &i.manifest, &job.query, Duration::from_secs(10)).unwrap();
            assert!(!items.is_empty());
        }

        // Disabled plugins are not planned; uninstall removes the folder.
        let mut off = prefs.clone();
        off.plugins.disabled.insert("com.flowgo.hello-wasm".into());
        assert!(plugins.registry.plan("rev abc", &Plugins::cx(&off)).jobs.is_empty());
        plugins.uninstall("com.flowgo.hello-wasm").unwrap();
        assert!(!root.join("plugins/com.flowgo.hello-wasm").exists());
        drop(plugins);
        let _ = std::fs::remove_dir_all(&root);
    }
}

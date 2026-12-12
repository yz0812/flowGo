use super::*;
use flowgo_files::query::{Error, Hit, Page, Request};
use flowgo_files::text::{Content, Report, explicit};
use flowgo_ui::files::{Browser, Intent as FileIntent};
use std::time::SystemTime;

pub(super) fn file_window() -> Window {
    Window::named("files")
}

#[derive(Default)]
pub(super) struct FileOps {
    pub browser: Browser,
    pub quick: Option<Page>,
    queue: Option<mpsc::Sender<Job>>,
    short: Generation,
    full: Generation,
    preview: Generation,
    pub previous: Option<PathBuf>,
    shown: bool,
}
enum Job {
    Content(Ticket, FileView, Content, bool),
    Search(Ticket, FileView, Request, bool),
    Preview(Ticket, FileView, Hit),
}
pub(super) enum Answer {
    Text(Result<Report, Error>),
    Page(bool, Result<Page, Error>),
    Preview(PathBuf, Result<String, io::ErrorKind>),
}
impl FileOps {
    fn queue(&mut self, port: &Port, job: Job) -> io::Result<()> {
        if self.queue.is_none() {
            let (tx, rx) = mpsc::channel();
            let port = port.clone();
            thread::Builder::new()
                .name("flowgo-local-search".into())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        let (ticket, result) = match job {
                            Job::Content(ticket, view, spec, regex) => {
                                if !ticket.current() {
                                    continue;
                                }
                                let report = view.find_text(&spec, regex, &ticket);
                                (ticket, Answer::Text(report))
                            }
                            Job::Search(ticket, view, request, quick) => {
                                if !ticket.current() {
                                    continue;
                                }
                                let page = view.search(&request, SystemTime::now(), &ticket);
                                (ticket, Answer::Page(quick, page))
                            }
                            Job::Preview(ticket, view, hit) => {
                                if !ticket.current() {
                                    continue;
                                }
                                let text = view.preview(&hit).map_err(|e| e.kind());
                                (ticket, Answer::Preview(hit.path, text))
                            }
                        };
                        if ticket.current() {
                            if port.tx.send(Message::File(ticket, result)).is_err() {
                                break;
                            }
                            port.wake.wake();
                        }
                    }
                })?;
            self.queue = Some(tx);
        }
        self.queue
            .as_ref()
            .unwrap()
            .send(job)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
    pub(super) fn hide(&mut self) {
        self.short.cancel();
        self.quick = None;
        self.previous = None;
    }
    pub(super) fn close(&mut self) {
        self.shown = false;
        self.full.cancel();
        self.preview.cancel();
        self.browser.begin(Default::default(), None);
    }
}
impl Drop for FileOps {
    fn drop(&mut self) {
        self.short.cancel();
        self.full.cancel();
        self.preview.cancel();
    }
}

pub(super) fn loading(p: &Preferences) -> Results {
    let warning = if !p.files.enabled {
        "文件索引已关闭"
    } else if p.files.roots.is_empty() {
        "尚未添加文件索引目录"
    } else {
        "正在检索本机文件…"
    };
    Results {
        warning: Some(warning.into()),
        ..Default::default()
    }
}
impl Desktop {
    fn file_job(&mut self, job: Job) -> Result<(), String> {
        let port = self.port.as_ref().ok_or("文件检索尚未就绪")?;
        self.file_ops.queue(port, job).map_err(|e| {
            self.failure(
                Module::Search,
                Stage::Start,
                Code::SearchFailed,
                &e,
                "无法启动文件检索",
            )
        })
    }
    fn can_search(&self) -> bool {
        self.prefs.files.enabled && !self.prefs.files.roots.is_empty()
    }
    pub(super) fn query_files(&mut self, quick: bool) {
        let ops = &mut self.file_ops;
        if !quick && !ops.shown {
            return;
        }
        let (ticket, request) = if quick {
            let ticket = ops.short.begin();
            ops.quick = None;
            let Some(request) = Request::shortcut(&self.launcher.effective_query()) else {
                return;
            };
            (ticket, request)
        } else {
            ops.preview.cancel();
            if explicit(&ops.browser.request.input) {
                ops.full.cancel();
                ops.browser.invalidate();
                return;
            }
            (ops.full.begin(), ops.browser.request.clone())
        };
        if !self.can_search() {
            return;
        }
        if self.files.coverage.is_empty() {
            return;
        }
        if let Err(msg) = self.file_job(Job::Search(ticket, self.files.clone(), request, quick)) {
            if quick {
                self.launcher.notice = Some(msg);
            } else {
                self.file_ops.browser.notice = Some(msg);
            }
        }
    }
    pub(super) fn file_answer(&mut self, reply: Answer) {
        let ops = &mut self.file_ops;
        match reply {
            Answer::Text(report) => ops.browser.accept_text(report),
            Answer::Page(true, page) => {
                let mut result = Results::default();
                match page {
                    Ok(page) => {
                        result.items = page.items.iter().map(Hit::as_target).collect();
                        if page.partial {
                            result.warning = Some("部分目录尚未就绪，当前结果可能不完整".into());
                        }
                        ops.quick = Some(page);
                    }
                    Err(e) => result.warning = Some(e.to_string()),
                }
                self.launcher.replace(result, false);
                if let Some(path) = ops.previous.take()
                    && let Some(i) = self
                        .launcher
                        .results
                        .items
                        .iter()
                        .position(|t| t.destination.path() == Some(&path))
                {
                    self.launcher.selected = i;
                }
            }
            Answer::Page(false, page) => ops.browser.accept(page),
            Answer::Preview(path, result) => {
                if ops
                    .browser
                    .selected
                    .and_then(|i| ops.browser.hit(i))
                    .is_some_and(|h| h.path == path)
                {
                    ops.browser.text = Some(result.unwrap_or_else(|e| match e {
                        io::ErrorKind::Unsupported => "此类型仅提供文件信息。".into(),
                        io::ErrorKind::InvalidData => {
                            "文件已改变或不属于可预览的 UTF-8 文本。".into()
                        }
                        _ => "暂时无法读取，文件或目录状态已变更。".into(),
                    }));
                }
            }
        }
    }
    pub(super) fn reload_files(&mut self, reset: bool) {
        if reset {
            self.file_ops.browser.invalidate();
        }
        self.file_ops.preview.cancel();
        self.file_ops.browser.text = None;
        self.query_files(false);
        if self.active && Request::shortcut(&self.launcher.effective_query()).is_some() {
            self.refresh(!reset);
        }
    }
    pub(super) fn open_files(&mut self, ui: &mut Ui<'_>) {
        let text = self.launcher.effective_query();
        let request = Request::shortcut(&text).unwrap_or_else(|| Request {
            input: text.into_owned(),
            ..Default::default()
        });
        let wanted = self
            .file_ops
            .quick
            .as_ref()
            .and_then(|page| page.items.get(self.launcher.selected))
            .map(|h| h.path.clone());
        self.file_ops.shown = true;
        self.file_ops.browser.begin(request, wanted);
        self.query_files(false);
        ui.open_window(
            file_window(),
            window("flowGo 文件搜索", 1160, 780, &self.prefs).min_size(820, 490),
        );
        if !self.launcher.pinned {
            self.hide(false);
            ui.hide_window();
        }
    }
    pub(super) fn show_file_query(&mut self, app: &mut AppControl<'_>, input: String) {
        self.file_ops.shown = true;
        self.file_ops.browser.begin(
            Request {
                input,
                ..Default::default()
            },
            None,
        );
        self.query_files(false);
        app.open_window(
            file_window(),
            window("flowGo 文件搜索", 1160, 780, &self.prefs).min_size(820, 490),
        );
        if self.active && !self.launcher.pinned {
            self.hide(false);
            app.hide_window(Window::MAIN);
        }
    }
    pub(super) fn index_settings(&mut self) {
        self.settings.page = 6;
        self.settings.filter.clear();
        self.settings.reset_app_editor();
        if let Some(port) = &self.port {
            port.send(Message::Event(DesktopEvent::Settings));
        }
    }
    pub(super) fn file_ui(&mut self, ui: &mut Ui<'_>) {
        let Some(event) =
            self.file_ops
                .browser
                .show(ui, &self.prefs, &self.files, self.index_paused)
        else {
            return;
        };
        let result = self.file_intent(ui, event);
        self.file_ops.browser.notice = result.err();
    }
    fn file_intent(&mut self, ui: &mut Ui<'_>, event: FileIntent) -> Result<(), String> {
        let (i, action) = match event {
            FileIntent::ReadText(regex) => {
                let browser = &mut self.file_ops.browser;
                let content =
                    Content::parse(&browser.request, &self.files).map_err(|e| e.to_string())?;
                let ticket = self.file_ops.full.begin();
                if let Err(e) =
                    self.file_job(Job::Content(ticket, self.files.clone(), content, regex))
                {
                    self.file_ops.browser.invalidate();
                    return Err(e);
                }
                return Ok(());
            }
            FileIntent::Query => {
                self.query_files(false);
                return Ok(());
            }
            FileIntent::Settings => {
                self.index_settings();
                return Ok(());
            }
            FileIntent::Save(text) => {
                let mut p = self.prefs.clone();
                if p.private || self.read_only {
                    return Err("当前模式不保存搜索。".into());
                }
                if p.saved_searches.contains(&text) {
                    p.saved_searches.retain(|s| s != &text);
                } else {
                    p.saved_searches.push(text);
                }
                return self.commit(p);
            }
            FileIntent::Preview(i) => {
                let hit = self.file_ops.browser.hit(i).ok_or("选择已失效")?.clone();
                let ticket = self.file_ops.preview.begin();
                self.file_ops.browser.text = Some("正在读取…".into());
                return self.file_job(Job::Preview(ticket, self.files.clone(), hit));
            }
            FileIntent::Open(i) => (i, Action::Open),
            FileIntent::Locate(i) => (i, Action::Locate),
            FileIntent::Copy(i) => (i, Action::Copy),
        };
        let hit = self.file_ops.browser.hit(i).ok_or("选择已失效")?;
        self.files
            .verify_hit(hit)
            .map_err(|_| "结果已失效，请更新索引")?;
        let out = perform(&hit.as_target(), action, &[]).map_err(|e| {
            self.failure(
                Module::Action,
                Stage::Execute,
                Code::LaunchFailed,
                &e,
                "操作失败，请核实文件和系统关联",
            )
        })?;
        if let Outcome::Copy(text) = out {
            ui.copy_text(text);
        }
        Ok(())
    }
}

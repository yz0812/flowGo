use super::{
    Application, Destination, Health, Manager, Preferences, SettingEvent, Status, TABS, Ui,
    aliases, badge, divider, field,
};
use crate::settings::{
    Settings,
    sources::{notice, section},
};
use flowgo_core::{Generation, Ticket, applications::DirectoryUsage};
use std::{
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

pub(in crate::settings) struct UsagePage {
    id: String,
    destination: Destination,
    program: PathBuf,
    program_id: Option<String>,
    scan: Generation,
    state: Measurement,
}
enum Measurement {
    Idle,
    Pending,
    Cancelled,
    Done(DirectoryUsage, u64),
    Failed(String),
}

impl Drop for UsagePage {
    fn drop(&mut self) {
        self.scan.cancel();
    }
}

impl UsagePage {
    pub(super) fn new(app: &Application) -> Self {
        Self {
            id: app.target.id.clone(),
            destination: app.target.destination.clone(),
            program: app.program.clone(),
            program_id: app.program_id.clone(),
            scan: Generation::default(),
            state: Measurement::Idle,
        }
    }
    fn same(&self, app: &Application) -> bool {
        self.id == app.target.id
            && self.destination == app.target.destination
            && self.program == app.program
            && self.program_id == app.program_id
    }
    fn cancel(&mut self) {
        self.scan.cancel();
        self.state = Measurement::Cancelled;
    }
}

impl Settings {
    pub fn open_app_usage(&mut self, app: &Application) {
        self.page = 5;
        self.manager.usage = Some(UsagePage::new(app));
    }
    pub fn close_app_usage(&mut self) {
        self.manager.usage = None;
    }
    pub fn begin_measurement(&mut self, app: &Application) -> Option<Ticket> {
        let page = self.manager.usage.as_mut()?;
        if self.page != 5
            || !page.same(app)
            || app.usage_root().is_none()
            || app.primary_unavailable(&self.draft)
        {
            return None;
        }
        let ticket = page.scan.begin();
        page.state = Measurement::Pending;
        Some(ticket)
    }
    pub fn finish_measurement(&mut self, ticket: &Ticket, result: Result<DirectoryUsage, String>) {
        if ticket.current()
            && let Some(page) = self.manager.usage.as_mut()
            && matches!(page.state, Measurement::Pending)
        {
            page.state = match result {
                Ok(totals) => Measurement::Done(totals, flowgo_core::now()),
                Err(msg) => Measurement::Failed(msg),
            };
        }
    }
    pub fn validate_measurement(&mut self, apps: &[Application]) {
        if let Some(page) = &mut self.manager.usage
            && matches!(page.state, Measurement::Pending | Measurement::Done(..))
            && !apps.iter().any(|a| {
                page.same(a) && a.usage_root().is_some() && !a.primary_unavailable(&self.draft)
            })
        {
            page.cancel();
        }
    }
}

pub(in crate::settings) fn date(stamp: u64) -> String {
    if !(1..=253_402_214_400).contains(&stamp) {
        return crate::language::tr("暂无记录").into();
    }
    chrono::DateTime::<chrono::Local>::from(UNIX_EPOCH + Duration::from_secs(stamp))
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn recorded(p: &Preferences, id: &str, now: u64) -> (String, String) {
    if p.private {
        return ("已隐藏".into(), "已隐藏".into());
    }
    p.history
        .iter()
        .find(|v| v.id == id && v.last <= now && now - v.last < 30 * 86400)
        .map_or_else(
            || ("暂无记录".into(), "暂无记录".into()),
            |v| (format!("{} 次", v.count), date(v.last)),
        )
}

fn size(n: u64) -> String {
    for (unit, multiplier) in [
        ("TiB", 1u64 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if n >= multiplier {
            return format!("{:.1} {unit}", n as f64 / multiplier as f64);
        }
    }
    format!("{n} B")
}

fn metric(ui: &mut Ui<'_>, label: &str, value: &str, detail: &str) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .min_h(77)
        .p(10)
        .gap(4)
        .bg(t.background)
        .rounded(8)
        .border(1, t.border)
        .children(|ui| {
            ui.text(label)
                .text_size(12)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(label);
            ui.text(value)
                .font_bold()
                .text_size(15)
                .w_fill()
                .truncate()
                .tooltip(value);
            ui.text(detail)
                .text_size(11)
                .muted()
                .w_fill()
                .truncate()
                .tooltip(detail);
        });
}

fn details(ui: &mut Ui<'_>, app: &Application, p: &Preferences) {
    let (count, last) = recorded(p, &app.target.id, flowgo_core::now());
    let issue = match app.health {
        Health::Missing => "目标已移除",
        Health::Unavailable => "来源或工作目录不可用",
        Health::Unsupported => "快捷方式无法解析",
        Health::Available if app.primary_unavailable(p) => "主要来源不可用",
        Health::Available if app.changed => "入口的身份或配置已变化",
        Health::Available if app.elevated => "请求管理员权限",
        _ => "未发现入口异常",
    };
    let names = aliases(app, p);
    let args = p.arguments.get(&app.target.id).map_or_else(
        || app.arguments.clone(),
        |args| flowgo_actions::display_arguments(args),
    );
    let profile = format!(
        "别名 {} · 参数 {}",
        if names.is_empty() { "无" } else { &names },
        if args.is_empty() { "无" } else { &args }
    );
    let version = if app.metadata.version.is_empty() {
        "未提供"
    } else {
        &app.metadata.version
    };
    let (target, dir) = match &app.target.destination {
        Destination::Packaged(id) => (id.clone(), "Windows 管理的打包应用".into()),
        _ => (
            app.program.to_string_lossy().into_owned(),
            app.program
                .parent()
                .map_or_else(|| "未提供".to_owned(), |dir| dir.display().to_string()),
        ),
    };
    section(
        ui,
        "本机使用记录与目标信息",
        if p.private {
            "隐私模式 · 使用记录已隐藏"
        } else {
            "仅本机记录"
        },
        |ui| {
            ui.column().w_fill().px(14).py(10).gap(7).children(|ui| {
                for (left, l, right, r) in [
                    ("成功启动", count.as_str(), "上次使用", last.as_str()),
                    (
                        "首次发现",
                        &date(app.metadata.first_seen),
                        "当前版本",
                        version,
                    ),
                    ("启动配置", &profile, "入口异常", issue),
                ] {
                    ui.row().w_fill().gap(14).children(|ui| {
                        ui.column().w_fill().children(|ui| field(ui, left, l));
                        ui.column().w_fill().children(|ui| field(ui, right, r));
                    });
                }
                field(ui, "实际目标", &target);
                field(ui, "程序目录", &dir);
            });
            divider(ui);
            ui.row().w_fill().px(14).py(8).children(|ui| {
                ui.text("次数来自本机保留的成功启动记录。隐私模式下不显示次数和上次使用时间。")
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .line_clamp(2);
            });
        },
    );
}

impl UsagePage {
    fn meter(&mut self, ui: &mut Ui<'_>, available: bool) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut event = None;
        let pending = matches!(self.state, Measurement::Pending);
        let done = matches!(self.state, Measurement::Done(..));
        let status = if !available {
            "没有可核验的本机程序目录".to_owned()
        } else {
            match &self.state {
                Measurement::Idle => "点击统计后才读取目录元数据".into(),
                Measurement::Pending => "正在统计，离开此页面会取消任务".into(),
                Measurement::Cancelled => "已取消，未保留部分结果".into(),
                Measurement::Done(_, time) => format!("统计完成 · {}", date(*time)),
                Measurement::Failed(message) => message.clone(),
            }
        };
        ui.column().w_fill().bg(t.surface).rounded(10).border(1,t.border).children(|ui|{
            ui.row().w_fill().px(14).py(9).items_center().gap(8).bg(t.muted).rounded(10).children(|ui|{
                ui.column().w_fill().gap(3).children(|ui|{
                    ui.text("程序目录占用统计").text_size(13).font_semibold();
                    ui.text(&status).text_size(12).w_fill().line_clamp(2).tooltip(&status).text_color(if matches!(self.state,Measurement::Failed(_)){t.danger}else{t.muted_foreground});
                });
                if ui.button("取消统计").outline().disabled(!pending).clicked() {self.cancel();}
                if ui.button(if done {"重新统计"} else {"统计目录"}).primary().disabled(pending||!available).clicked() {
                    event=Some(SettingEvent::MeasureApp(self.id.clone()));
                }
            });
            divider(ui);
            ui.column().w_fill().p(12).gap(10).children(|ui| {
                let mut values=["—".to_string(),"—".to_string(),"—".to_string(),"—".to_string()];
                if available && let Measurement::Done(v,_)=self.state {
                    values=[v.directories.to_string(),v.files.to_string(),size(v.bytes),format!("{} / {}",v.skipped,v.errors)];
                }
                ui.row().w_fill().gap(8).children(|ui|{
                    metric(ui,"目录数",&values[0],"子目录");
                    metric(ui,"文件数",&values[1],"可读文件项");
                    metric(ui,"文件逻辑大小",&values[2],"按目录项累计");
                    metric(ui,"跳过 / 失败",&values[3],"重解析点 / 不可读");
                });
                notice(ui,"仅读取元数据。共享目录可能包含其他应用，硬链接会重复计入。逻辑大小不等于磁盘实际占用。");
            });
        });
        event
    }
}

impl Manager {
    pub(super) fn usage_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
    ) -> Option<SettingEvent> {
        let page = self.usage.as_mut()?;
        let t = ui.theme();
        let app = s.applications.iter().find(|app| page.same(app));
        let mut back = false;
        let mut event = None;
        ui.row()
            .w_fill()
            .h(66)
            .items_center()
            .px(22)
            .gap(10)
            .children(|ui| {
                if let Some(app) = app {
                    let display_name = app.display(p);
                    badge(ui, display_name.as_ref(), 38);
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(display_name.as_ref())
                            .text_size(17)
                            .font_bold()
                            .w_fill()
                            .truncate()
                            .tooltip(display_name.as_ref());
                        ui.text("应用管理 · 使用记录与目录占用")
                            .text_size(12)
                            .muted();
                    });
                    if let Some((_, label)) = TABS.iter().find(|(state, _)| *state == app.state(p))
                    {
                        ui.text(label).text_size(12).text_color(t.accent);
                    }
                } else {
                    ui.text("当前应用已变化，请返回重新选择。").w_fill();
                }
                if ui.button("返回应用管理").outline().clicked() {
                    back = true;
                }
            });
        divider(ui);
        if let Some(app) = app {
            ui.key(("usage",&app.target.id),|ui|{
                ui.scroll().fill().children(|ui|{
                    ui.column().w_fill().px(22).py(14).gap(12).children(|ui|{
                        details(ui,app,p);
                        event=page.meter(ui,app.usage_root().is_some()&&!app.primary_unavailable(p));
                        ui.row().w_fill().p(14).bg(t.surface).rounded(10).border(1,t.border).items_center().gap(10).children(|ui|{
                            ui.column().gap(4).w_fill().children(|ui|{
                                ui.text("系统已安装应用管理").font_semibold().text_size(13);
                                ui.text("打开 Windows 的已安装应用设置，由你决定是否卸载。flowGo 不会移除任何程序。").text_size(12).muted().w_fill().line_clamp(3);
                            });
                            if ui.button("打开系统应用管理").outline().clicked(){event=Some(SettingEvent::OpenWindowsApps);}
                        });
                    });
                });
            });
        }
        if back {
            self.usage = None;
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn privacy_and_expired_records_hide_usage() {
        let mut p = Preferences::default();
        let now = flowgo_core::now();
        p.record_success("demo", now - 10);
        assert_eq!(recorded(&p, "demo", now).0, "1 次");
        assert_eq!(recorded(&p, "demo", now + 30 * 86400).0, "暂无记录");
        p.private = true;
        assert_eq!(
            recorded(&p, "demo", now),
            ("已隐藏".into(), "已隐藏".into())
        );
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(date(u64::MAX), "暂无记录");
    }
}

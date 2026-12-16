use super::*;
mod bindings;
pub(super) use bindings::Binding;
use flowgo_core::Home;

fn excluded(data: &Data, name: &str) -> bool {
    data.exclude
        .split(';')
        .any(|s| s.trim().eq_ignore_ascii_case(name))
}
impl Desktop {
    pub(in crate::desktop) fn sync_gestures(&mut self) {
        let mut s = std::mem::take(&mut self.studio);
        if let Err(e) = s.listen(self) {
            self.settings.error = Some(e)
        }
        self.studio = s;
    }
    pub(in crate::desktop) fn gesture(&mut self, app: &mut AppControl<'_>, i: usize, target: u8) {
        if self.hotkey.paused() || self.prefs.private || self.read_only {
            return;
        }
        let Some((name, full)) = windows::foreground_context() else {
            return;
        };
        let s = &mut self.studio;
        if (i >= 3 && full && !s.data.allow_fullscreen) || excluded(&s.data, &name) {
            return;
        }
        match target {
            1 => self.event(app, DesktopEvent::Toggle),
            n @ (2 | 3) => {
                s.reset();
                s.owner = name;
                s.panel = n;
                if n == 3 && s.data.read_selection {
                    s.value =
                        windows::tasks::selected_text(|p| self.prefs.clipboard.accepts_owner(p))
                            .filter(|v| flowgo_core::clipboard::safe_text(v))
                            .unwrap_or_default();
                }
                s.paste = if n == 3 {
                    windows::tasks::PasteTarget::remember(|p| self.prefs.clipboard.accepts_owner(p))
                } else {
                    None
                };
                s.position = true;
                self.present(
                    app,
                    window(),
                    self.window("flowGo", 580, 460)
                        .min_size(450, 340)
                        .decorations(false),
                );
            }
            4 => self.show_file_query(app, String::new()),
            5 => self.open_studio(app, Page::Flow, vec![]),
            6 => self.open_studio(app, Page::Sources, vec![]),
            7 => {
                let paste = windows::tasks::PasteTarget::remember(|p| {
                    self.prefs.clipboard.accepts_owner(p)
                });
                self.open_studio(app, Page::Model, vec![]);
                self.studio.paste = paste;
            }
            8 => self.open_studio(app, Page::Store, vec![]),
            9..=u8::MAX => {
                if let Some(binding) = s.data.bindings.get(&target).cloned() {
                    binding.open(self, app);
                }
            }
            _ => (),
        }
    }
}
impl Studio {
    pub(in crate::desktop) fn hotkey_allowed(&self) -> bool {
        self.data.exclude.trim().is_empty()
            || windows::foreground_context().is_some_and(|(name, _)| !excluded(&self.data, &name))
    }
    fn listen(&mut self, d: &Desktop) -> R<()> {
        let mask = self.data.gestures.map(|v| v > 0);
        if !mask.contains(&true)
            || d.read_only
            || d.prefs.private
            || !d.prefs.onboarded
            || d.hotkey.paused()
        {
            self.generation.cancel();
            self.listeners = None;
            return Ok(());
        }
        let p = d.port.clone().ok_or_else(bad)?;
        let generation = Generation::default();
        let t = generation.begin();
        let defaults = self.data.gestures;
        let overrides = self.data.region_targets.clone();
        let listener = windows::Gestures::start(
            mask,
            if self.data.interval == 0 {
                300
            } else {
                self.data.interval
            },
            self.data.regions.clone(),
            self.data.dwell,
            move |i, location| {
                // Resolve on the source display even if the pointer moves before delivery.
                let target = location
                    .and_then(|(display, zone)| overrides.get(display)?.get(zone as usize).copied())
                    .filter(|v| *v != 0)
                    .unwrap_or(defaults[i]);
                p.send(Message::Gesture(t.clone(), i, target))
            },
        )
        .map_err(ioerr)?;
        self.generation.cancel();
        self.generation = generation;
        self.listeners = Some(listener);
        Ok(())
    }
    pub(super) fn panels(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.row().gap(8).children(|ui| {
            if button(ui, "分类面板", "Categories") {
                self.panel = 2
            }
            if button(ui, "超级面板", "Super panel") {
                self.panel = 3
            }
        });
        if self.panel != 0 {
            self.clear_page();
            self.filter = Default::default();
            self.owner.clear();
            self.paste = None;
            return Ok(());
        }
        hint(
            ui,
            l(
                "点击切换绑定。托盘暂停快捷键会同时暂停所有手势。",
                "Click to cycle bindings. Pause shortcuts from the tray to suspend gestures.",
            ),
        );
        let mut bindings = self.data.bindings.clone();
        bindings::choose(ui, d, &self.data, &mut self.input, &mut bindings)?;
        let mut gestures = self.data.gestures;
        let mut interval = self.data.interval;
        let mut fullscreen = self.data.allow_fullscreen;
        let mut read_selection = self.data.read_selection;
        ui.checkbox(
            &mut read_selection,
            l(
                "唤起超级面板时读取前台选区（仅本次面板）",
                "Read the focused selection when opening the super panel",
            ),
        );
        hint(
            ui,
            l(
                "只读取支持辅助功能的非密码选区。排除应用、敏感文本和无法核实的目标会跳过。",
                "Only accessible non-password selections. Excluded apps, sensitive text and unverifiable targets are skipped.",
            ),
        );
        let labels = [
            l("双击 Ctrl", "Double Ctrl"),
            l("双击 Shift", "Double Shift"),
            l("双击 Alt", "Double Alt"),
            l("中键", "Middle button"),
            l("长按右键", "Hold right button"),
            l("鼠标侧键", "Side button"),
            l("外侧边缘", "Outer edge"),
            l("屏幕四角", "Corners"),
            l("双击桌面空白", "Double-click desktop"),
        ];
        let targets = [
            l("关闭", "Off"),
            l("主搜索", "Launcher"),
            l("分类面板", "Categories"),
            l("超级面板", "Super panel"),
            l("文件搜索", "Files"),
            Page::Flow.name(),
            Page::Sources.name(),
            Page::Model.name(),
            Page::Store.name(),
        ];
        let title = |code: u8| {
            targets
                .get(code as usize)
                .map(|v| v.to_string())
                .or_else(|| bindings.get(&code).map(|v| v.title(d)))
                .unwrap_or_else(|| l("目标不可用", "Unavailable").into())
        };
        ui.grid_cols(3).w_fill().gap(8).children(|ui| {
            for (name, v) in labels.iter().zip(&mut gestures) {
                if ui
                    .button(format!("{name} · {}", title(*v)))
                    .outline()
                    .w_fill()
                    .clicked()
                {
                    *v = bindings::cycle(*v, &bindings)
                }
            }
        });
        if ui
            .button(format!(
                "{} · {} ms",
                l("触发间隔", "Delay"),
                interval.max(300)
            ))
            .clicked()
        {
            interval = match interval {
                0 | 300 => 450,
                450 => 600,
                _ => 300,
            }
        }
        let mut regions = self.data.regions.clone();
        let mut region_targets = self.data.region_targets.clone();
        let mut dwell = self.data.dwell;
        if gestures[6] > 0 || gestures[7] > 0 {
            if ui
                .button(format!(
                    "{} · {} ms",
                    l("边角停留", "Edge dwell"),
                    if dwell == 0 { interval.max(300) } else { dwell }
                ))
                .outline()
                .clicked()
            {
                dwell = match dwell {
                    0 => 500,
                    500 => 800,
                    800 => 1200,
                    1200 => 200,
                    _ => 0,
                }
            }
            if let Some(screen) = windows::cursor_display() {
                hint(
                    ui,
                    &format!(
                        "{} · {}",
                        l(
                            "当前鼠标所在显示器，移至目标屏幕配置",
                            "Configure the display under the cursor"
                        ),
                        screen
                    ),
                );
                let mut bits = regions.get(&screen).copied().unwrap_or(255);
                let mut local = region_targets.get(&screen).copied().unwrap_or_default();
                hint(
                    ui,
                    l(
                        "勾选启用区域。点击入口可单独设置，默认跟随上方边缘或四角。关闭整类手势时，该类区域全部暂停。",
                        "Enable zones and click to change their targets. Default follows the edge or corner binding. Turning a gesture off suspends its zones.",
                    ),
                );
                ui.grid_cols(2).gap(6).w_fill().children(|ui| {
                    for (i, label) in [
                        l("左边", "Left"),
                        l("右边", "Right"),
                        l("上边", "Top"),
                        l("下边", "Bottom"),
                        l("左上角", "Top left"),
                        l("右上角", "Top right"),
                        l("左下角", "Bottom left"),
                        l("右下角", "Bottom right"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let mut on = bits & (1 << i) != 0;
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            if ui.checkbox(&mut on, *label).changed() {
                                bits ^= 1 << i;
                            }
                            let slot = if i < 4 { 6 } else { 7 };
                            let selected = local[i] as usize;
                            let caption = if selected == 0 {
                                format!("{} · {}", l("默认", "Default"), title(gestures[slot]))
                            } else {
                                title(local[i])
                            };
                            if ui
                                .button(caption)
                                .w_fill()
                                .outline()
                                .disabled(!on || gestures[slot] == 0)
                                .clicked()
                            {
                                local[i] = bindings::cycle(local[i], &bindings);
                            }
                        });
                    }
                });
                if local == [0; 8] {
                    region_targets.remove(&screen);
                } else {
                    region_targets.insert(screen.clone(), local);
                }
                if bits != 255 {
                    regions.insert(screen, bits);
                } else {
                    regions.remove(&screen);
                }
            }
        }
        if (!regions.is_empty() || !region_targets.is_empty())
            && button(ui, "恢复所有屏幕边角区域", "Restore all display regions")
        {
            regions.clear();
            region_targets.clear();
        }
        ui.checkbox(
            &mut fullscreen,
            l(
                "允许全屏时触发鼠标手势",
                "Allow mouse gestures in full screen",
            ),
        );
        field(
            ui,
            l("排除应用，以 ; 分隔", "Exclude apps (;)"),
            &mut self.value,
        );
        let apply =
            self.value != self.data.exclude && button(ui, "保存排除名单", "Save exclusions");
        let mut remove = None;
        for (key, binding) in &bindings {
            if ui
                .button(format!(
                    "{} · {}",
                    l("移除绑定", "Remove binding"),
                    binding.title(d)
                ))
                .outline()
                .clicked()
            {
                remove = Some(*key)
            }
        }
        if let Some(key) = remove {
            bindings.remove(&key);
            for v in gestures
                .iter_mut()
                .chain(region_targets.values_mut().flatten())
            {
                if *v == key {
                    *v = 0
                }
            }
        }
        if bindings != self.data.bindings
            || gestures != self.data.gestures
            || regions != self.data.regions
            || region_targets != self.data.region_targets
            || dwell != self.data.dwell
            || interval != self.data.interval
            || apply
            || fullscreen != self.data.allow_fullscreen
            || read_selection != self.data.read_selection
        {
            let exclude = if apply {
                self.value.clone()
            } else {
                self.data.exclude.clone()
            };
            let old = self.data.clone();
            self.save(d, |s| {
                s.bindings = bindings;
                s.gestures = gestures;
                s.regions = regions;
                s.region_targets = region_targets;
                s.dwell = dwell;
                s.interval = interval;
                s.exclude = exclude;
                s.read_selection = read_selection;
                s.allow_fullscreen = fullscreen
            })?;
            if let Err(e) = self.listen(d) {
                self.save(d, |s| *s = old)?;
                return Err(e);
            }
        }
        ui.text(l("首页内容", "Home")).font_semibold();
        let mut p = d.prefs.clone();
        ui.row().gap(6).children(|ui| {
            for (h, name) in [
                (Home::Grid, l("宫格", "Grid")),
                (Home::List, l("列表", "List")),
                (Home::Minimal, l("极简", "Minimal")),
            ] {
                if ui.button(name).outline().clicked() {
                    p.home = h
                }
            }
            if ui
                .button(format!("{} · {}", l("列数", "Columns"), p.layout.columns))
                .clicked()
            {
                p.layout.columns = if p.layout.columns >= 7 {
                    4
                } else {
                    p.layout.columns + 1
                }
            }
            if ui
                .button(format!("{} · {}", l("最近项目", "Recent"), p.layout.recent))
                .clicked()
            {
                p.layout.recent = (p.layout.recent + 1) % 11
            }
        });
        ui.checkbox(
            &mut p.layout.hide_favorites,
            l("隐藏首页收藏", "Hide favorites on home"),
        );
        ui.checkbox(
            &mut p.layout.frequent,
            l("按使用次数排列推荐", "Sort recommendations by use count"),
        );
        ui.checkbox(
            &mut p.layout.no_history,
            l("停止记录最近使用", "Stop recording recent items"),
        );
        bindings::home(ui, d, &mut p);
        if button(ui, "清空最近使用", "Clear recent items") {
            p.history.clear()
        }
        for h in d.prefs.history.iter().take(10) {
            if let Some(t) = d.catalog.get(&h.id)
                && ui.button(format!("−  {}", t.title)).outline().clicked()
            {
                p.history.retain(|x| x.id != h.id)
            }
        }
        if p != d.prefs {
            d.commit(p)?
        }
        ui.text(l(
            "超级面板 · 指定应用的优先收藏",
            "Super panel · app-specific favorite",
        ))
        .font_semibold();
        field(ui, l("前台程序 .exe", "Foreground .exe"), &mut self.name);
        if self.name.ends_with(".exe") {
            for id in &d.prefs.favorites {
                if let Some(t) = d.catalog.get(id)
                    && ui.button(&t.title).clicked()
                {
                    let name = self.name.to_lowercase();
                    self.save(d, |s| {
                        s.context.insert(name, id.clone());
                    })?;
                }
            }
        }
        for (name, id) in self.data.context.clone() {
            if ui
                .button(format!(
                    "− {name}   ·   {}",
                    d.catalog.get(&id).map_or("?", |t| t.title.as_str())
                ))
                .clicked()
            {
                self.save(d, |s| {
                    s.context.remove(&name);
                })?
            }
        }
        Ok(())
    }
    pub(super) fn panel_ui(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) {
        if self.position
            && let Some(id) = handle(ui)
            && let Ok(area) = WorkArea::at_cursor()
        {
            let w = (580 * area.dpi as i32 / 96).min(area.width);
            let h = (460 * area.dpi as i32 / 96).min(area.height);
            let (x, y) = windows::cursor_position().unwrap_or((area.left, area.top));
            let _ = windows::place_window(
                id,
                (x - w / 2).clamp(area.left, area.left + area.width - w),
                (y - 24).clamp(area.top, area.top + area.height - h),
                w,
                h,
            );
            self.position = false;
        }
        if ui.input().preedit.is_empty() && ui.take_key(cpui::Key::Escape) {
            self.reset();
            ui.close_window();
            return;
        }
        ui.scroll().fill().p(18).gap(10).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(&self.owner).w_fill().font_semibold();
                if button(ui, "固定 / 取消", "Pin / unpin")
                    && let Some(id) = handle(ui)
                    && windows::set_pinned(id, !self.pinned).is_ok()
                {
                    self.pinned = !self.pinned
                }
                if button(ui, "效率中心", "Hub") {
                    if self.pinned
                        && let Some(id) = handle(ui)
                    {
                        let _ = windows::set_pinned(id, false);
                        self.pinned = false
                    }
                    self.panel = 0;
                    self.paste = None;
                    self.switch(Page::Panel)
                }
            });
            if self.panel == 0 {
                return;
            }
            field(ui, l("筛选收藏", "Filter favorites"), &mut self.input);
            if self.panel == 2 {
                ui.grid_cols(3).w_fill().gap(6).children(|ui| {
                    for group in d.prefs.collection.filters() {
                        if ui.button(group.title()).outline().clicked() {
                            self.filter = group
                        }
                    }
                });
            } else {
                area(
                    ui,
                    l("选区或手动粘贴文本", "Selection or pasted text"),
                    &mut self.value,
                );
                if button(ui, "复制文本", "Copy text") {
                    ui.copy_text(self.value.clone())
                }
                if button(ui, "翻译 / 整理", "Translate / format") {
                    let text = std::mem::take(&mut self.value);
                    self.panel = 0;
                    self.switch(Page::Model);
                    self.input = text;
                }
                if button(ui, "搜索文本", "Search text")
                    && !self.value.trim().is_empty()
                    && let Some(p) = &d.port
                {
                    p.send(Message::Event(DesktopEvent::Show(self.value.clone())));
                }
            }
            let mut ids = d.prefs.favorites.clone();
            if self.panel == 3
                && let Some(id) = self.data.context.get(&self.owner.to_lowercase())
            {
                ids.sort_by_key(|v| v != id)
            }
            let mut selected = None;
            ui.grid_cols(3).w_fill().gap(8).children(|ui| {
                for id in ids {
                    if (self.panel == 3 || self.filter.includes(&d.prefs.collection, &id))
                        && let Some(t) = d.catalog.get(&id)
                        && t.title.to_lowercase().contains(&self.input.to_lowercase())
                        && ui.button(&t.title).w_fill().outline().clicked()
                    {
                        selected = Some(t.clone())
                    }
                }
            });
            if let Some(t) = selected {
                if let Err(e) = self.open_favorite(d, ui, &t) {
                    self.notice = e
                } else if !self.pinned {
                    self.reset();
                    ui.close_window()
                }
            }
            if !self.notice.is_empty() {
                hint(ui, &self.notice)
            }
        });
    }
    pub(super) fn open_favorite(&self, d: &mut Desktop, ui: &mut Ui<'_>, t: &Target) -> R<()> {
        if !d.prefs.favorite(&t.id) || d.catalog.get(&t.id) != Some(t) {
            return Err(bad());
        }
        d.check_display(t, now())?;
        d.check_app_source(t)?;
        if t.configurable {
            let launch = d.workspace_launch(&t.id).ok_or_else(bad)?;
            match d.dispatch_program(
                t,
                Action::Open,
                launch.profile.arguments,
                false,
                task_windows::Input::Manual(&|| None),
            )? {
                task_windows::DispatchOutcome::Picker => {
                    d.port
                        .as_ref()
                        .ok_or_else(bad)?
                        .send(Message::Event(DesktopEvent::Wake));
                    return Err(l(
                        "存在多个目标，请在主搜索中选择。",
                        "Choose a window in the launcher.",
                    )
                    .into());
                }
                task_windows::DispatchOutcome::Activated => (),
                task_windows::DispatchOutcome::Launch(prepared) => {
                    d.run_prepared_program(prepared)?
                }
            }
        } else {
            match perform(t, Action::Open, &[]).map_err(ioerr)? {
                Outcome::Settings => d
                    .port
                    .as_ref()
                    .ok_or_else(bad)?
                    .send(Message::Event(DesktopEvent::Settings)),
                Outcome::Copy(s) => ui.copy_text(s),
                Outcome::Opened => (),
                _ => return Err(bad()),
            }
        }
        let mut p = d.prefs.clone();
        p.record_success(&t.id, now());
        d.commit(p)
    }
}

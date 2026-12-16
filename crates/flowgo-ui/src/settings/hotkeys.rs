use super::*;
use flowgo_core::hotkeys::{self, HotkeyChord, HotkeySlot};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct InternalConflict {
    target: HotkeySlot,
    owner: HotkeySlot,
    chord: HotkeyChord,
    can_swap: bool,
}

#[derive(Default)]
pub(super) struct Editor {
    pub recording: Option<HotkeySlot>,
    pub invalid_hint: bool,
    pub internal_conflict: Option<InternalConflict>,
    pub failed_slot: Option<HotkeySlot>,
}

impl Editor {
    pub(super) fn clear_transient(&mut self) {
        self.recording = None;
        self.invalid_hint = false;
        self.internal_conflict = None;
    }
}

fn slot_title(slot: HotkeySlot) -> &'static str {
    match slot {
        HotkeySlot::Launcher => tr("唤醒主搜索"),
        HotkeySlot::Files => tr("全局文件搜索"),
        HotkeySlot::Clipboard => tr("全局剪贴板历史"),
        HotkeySlot::Studio => tr("全局效率中心"),
    }
}

fn slot_description(
    slot: HotkeySlot,
    status: HotkeyStatus,
    pending_conflict: bool,
) -> &'static str {
    if pending_conflict {
        return tr("当前被其他软件占用 · 关闭占用软件后可重新检测，或直接覆盖占用");
    }
    match status {
        HotkeyStatus::Active => match slot {
            HotkeySlot::Launcher => tr("已启用 · 按下快捷键可呼出或收起 flowGo"),
            _ => tr("已生效"),
        },
        HotkeyStatus::ActiveOverride => match slot {
            HotkeySlot::Launcher => tr("已通过覆盖模式生效 · 已接管冲突快捷键"),
            _ => tr("已覆盖生效"),
        },
        HotkeyStatus::Unavailable => {
            tr("当前被其他软件占用 · 关闭占用软件后可重新检测，或直接覆盖占用")
        }
        HotkeyStatus::Paused => match slot {
            HotkeySlot::Launcher => tr("已暂停 · 点击上方按钮或从托盘恢复"),
            _ => tr("已暂停"),
        },
        HotkeyStatus::ResumeFailed => tr("恢复失败 · 当前被其他软件占用"),
        HotkeyStatus::Unbound => match slot {
            HotkeySlot::Launcher => tr("未设置"),
            HotkeySlot::Files => tr("随时直接打开文件搜索窗口"),
            HotkeySlot::Clipboard => tr("随时打开剪贴板历史记录"),
            HotkeySlot::Studio => tr("随时打开效率中心面板"),
        },
    }
}

fn to_chord(shortcut: cpui::Shortcut) -> Option<HotkeyChord> {
    if shortcut.mods.cmd {
        return None;
    }
    let key = match shortcut.key {
        cpui::KeyCode::Char(c) => {
            let upper = c.to_ascii_uppercase();
            if upper.is_ascii_alphanumeric() {
                upper as u16
            } else {
                return None;
            }
        }
        cpui::KeyCode::Named(key) => match key {
            Key::Space => hotkeys::VK_SPACE,
            Key::PageUp => hotkeys::VK_PRIOR,
            Key::PageDown => hotkeys::VK_NEXT,
            Key::End => hotkeys::VK_END,
            Key::Home => hotkeys::VK_HOME,
            Key::Left => hotkeys::VK_LEFT,
            Key::Up => hotkeys::VK_UP,
            Key::Right => hotkeys::VK_RIGHT,
            Key::Down => hotkeys::VK_DOWN,
            Key::Insert => hotkeys::VK_INSERT,
            Key::Delete => hotkeys::VK_DELETE,
            Key::F1 => hotkeys::VK_F1,
            Key::F2 => hotkeys::VK_F2,
            Key::F3 => hotkeys::VK_F3,
            Key::F4 => hotkeys::VK_F4,
            Key::F5 => hotkeys::VK_F5,
            Key::F6 => hotkeys::VK_F6,
            Key::F7 => hotkeys::VK_F7,
            Key::F8 => hotkeys::VK_F8,
            Key::F9 => hotkeys::VK_F9,
            Key::F10 => hotkeys::VK_F10,
            Key::F11 => hotkeys::VK_F11,
            Key::F12 => hotkeys::VK_F12,
            _ => return None,
        },
    };
    Some(HotkeyChord::new(
        shortcut.mods.ctrl,
        shortcut.mods.alt,
        shortcut.mods.shift,
        key,
    ))
}

impl Settings {
    pub fn set_hotkey_conflict(&mut self, slot: Option<HotkeySlot>) {
        self.hotkeys.failed_slot = slot;
    }

    pub fn clear_hotkey_ui(&mut self) {
        self.hotkeys.clear_transient();
    }

    fn apply_or_stage_chord(&mut self, slot: HotkeySlot, chord: HotkeyChord) {
        if self.draft.hotkey_chord(slot) == Some(chord) {
            return;
        }
        if let Some(owner) = self.draft.conflicting_hotkey_slot(slot, chord) {
            self.hotkeys.internal_conflict = Some(InternalConflict {
                target: slot,
                owner,
                chord,
                can_swap: self.draft.hotkey_chord(slot).is_some(),
            });
            return;
        }
        self.hotkeys.internal_conflict = None;
        self.draft.set_hotkey_chord(slot, Some(chord));
        if self.hotkeys.failed_slot == Some(slot) {
            self.hotkeys.failed_slot = None;
        }
    }

    fn capture_recorded_shortcut(&mut self, ui: &mut Ui<'_>, read_only: bool) {
        let Some(slot) = self.hotkeys.recording else {
            return;
        };
        if read_only {
            self.hotkeys.recording = None;
            return;
        }
        if !ui.input().preedit.is_empty() {
            return;
        }
        // Prevent bare Space/Enter from activating focused buttons while recording.
        let _ = ui.take_key(Key::Space);
        let _ = ui.take_key(Key::Enter);
        let pressed = ui.input().shortcuts.clone();
        for shortcut in pressed {
            if shortcut == cpui::Shortcut::new(Key::Escape) {
                ui.take_key(Key::Escape);
                self.hotkeys.recording = None;
                self.hotkeys.invalid_hint = false;
                return;
            }
            if slot != HotkeySlot::Launcher
                && (shortcut == cpui::Shortcut::new(Key::Backspace)
                    || shortcut == cpui::Shortcut::new(Key::Delete))
            {
                ui.take_key(Key::Backspace);
                ui.take_key(Key::Delete);
                self.draft.set_hotkey_chord(slot, None);
                self.hotkeys.recording = None;
                self.hotkeys.invalid_hint = false;
                self.hotkeys.internal_conflict = None;
                if self.hotkeys.failed_slot == Some(slot) {
                    self.hotkeys.failed_slot = None;
                }
                return;
            }
            match to_chord(shortcut).filter(|c| c.valid()) {
                Some(chord) => {
                    self.hotkeys.recording = None;
                    self.hotkeys.invalid_hint = false;
                    self.apply_or_stage_chord(slot, chord);
                    return;
                }
                None => {
                    self.hotkeys.invalid_hint = true;
                }
            }
        }
    }

    pub(super) fn hotkeys_page(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
        event: &mut Option<SettingEvent>,
    ) {
        self.capture_recorded_shortcut(ui, status.read_only);
        let t = ui.theme();

        if self.hotkeys.recording.is_some() {
            ui.text(tr(
                "点击右侧按钮后直接按下组合键，按 Esc 取消；可选快捷键按 Backspace 可清除。",
            ))
            .text_size(12)
            .text_color(crate::accent_text(t))
            .w_fill();
        }
        if self.hotkeys.invalid_hint {
            ui.text(tr(
                "请至少包含 Ctrl 或 Alt 修饰键，且不要使用 Alt+F4 等系统保留快捷键。",
            ))
            .text_size(12)
            .text_color(t.danger)
            .w_fill();
        }
        if let Some(conflict) = self.hotkeys.internal_conflict {
            let key_label = conflict.chord.label();
            let owner_name = slot_title(conflict.owner);
            let blocked_mandatory = conflict.owner == HotkeySlot::Launcher && !conflict.can_swap;
            let message = if blocked_mandatory {
                tr("该快捷键与主唤醒快捷键相同，且当前项未绑定可交换的按键，请更换组合键。")
                    .to_owned()
            } else if conflict.can_swap {
                language::hotkey_internal_swap(&key_label, owner_name)
            } else {
                language::hotkey_internal_conflict(&key_label, owner_name)
            };
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .rounded(10)
                .bg(t.surface)
                .border(1, t.danger)
                .children(|ui| {
                    ui.text(&message).text_color(t.danger).w_fill();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.spacer();
                        if !blocked_mandatory
                            && conflict.can_swap
                            && ui.button(tr("交换快捷键")).primary().small().clicked()
                        {
                            let old_target = self.draft.hotkey_chord(conflict.target);
                            self.draft.set_hotkey_chord(conflict.owner, old_target);
                            self.draft
                                .set_hotkey_chord(conflict.target, Some(conflict.chord));
                            if self.hotkeys.failed_slot == Some(conflict.target)
                                || self.hotkeys.failed_slot == Some(conflict.owner)
                            {
                                self.hotkeys.failed_slot = None;
                            }
                            self.hotkeys.internal_conflict = None;
                        }
                        if !blocked_mandatory
                            && conflict.owner != HotkeySlot::Launcher
                            && ui
                                .button(tr("覆盖绑定"))
                                .when(!conflict.can_swap, |b| b.primary())
                                .when(conflict.can_swap, |b| b.outline())
                                .small()
                                .clicked()
                        {
                            self.draft.set_hotkey_chord(conflict.owner, None);
                            self.draft
                                .set_hotkey_chord(conflict.target, Some(conflict.chord));
                            if self.hotkeys.failed_slot == Some(conflict.target)
                                || self.hotkeys.failed_slot == Some(conflict.owner)
                            {
                                self.hotkeys.failed_slot = None;
                            }
                            self.hotkeys.internal_conflict = None;
                        }
                        if ui.button(tr("取消")).outline().small().clicked() {
                            self.hotkeys.internal_conflict = None;
                        }
                    });
                });
        }

        group(ui, tr("全局快捷键"), |ui| {
            for (index, slot) in HotkeySlot::ALL.into_iter().enumerate() {
                if index != 0 {
                    divider(ui);
                }
                let slot_status = status.hotkey_slots[slot.index()];
                let pending_conflict = self.hotkeys.failed_slot == Some(slot);
                let recording = self.hotkeys.recording == Some(slot);
                let current_chord = self.draft.hotkey_chord(slot);

                settings_row(
                    ui,
                    slot_title(slot),
                    slot_description(slot, slot_status, pending_conflict),
                    70,
                    |ui| {
                        if slot == HotkeySlot::Launcher {
                            let mut preset_choice = if self.draft.hotkeys.launcher.is_none() {
                                Some(self.draft.shortcut)
                            } else {
                                None
                            };
                            let before_preset = preset_choice;
                            let mut options: Vec<(Option<Shortcut>, String)> = Vec::new();
                            if let Some(custom) = self.draft.hotkeys.launcher {
                                options
                                    .push((None, language::hotkey_custom_option(&custom.label())));
                            }
                            for &(preset, text) in &HOTKEYS {
                                options.push((Some(preset), text.to_owned()));
                            }
                            ui.select(&mut preset_choice, &options)
                                .w(180)
                                .disabled(status.read_only)
                                .aria_label(tr("全局唤醒快捷键"));
                            if preset_choice != before_preset
                                && let Some(preset) = preset_choice
                            {
                                self.hotkeys.recording = None;
                                self.hotkeys.invalid_hint = false;
                                self.apply_or_stage_chord(HotkeySlot::Launcher, preset.chord());
                            }
                            let record_label = if recording {
                                tr("按下组合键…")
                            } else {
                                tr("自定义录键")
                            };
                            if ui
                                .button(record_label)
                                .when(recording, |b| b.primary())
                                .when(!recording, |b| b.outline())
                                .small()
                                .disabled(status.read_only)
                                .clicked()
                            {
                                self.hotkeys.recording = if recording { None } else { Some(slot) };
                                self.hotkeys.invalid_hint = false;
                                self.hotkeys.internal_conflict = None;
                            }
                        } else {
                            let key_text = if recording {
                                tr("按下组合键…").to_owned()
                            } else if let Some(chord) = current_chord {
                                chord.label()
                            } else {
                                tr("设置快捷键").to_owned()
                            };
                            if ui
                                .button(&key_text)
                                .when(recording, |b| b.primary())
                                .when(!recording, |b| b.outline())
                                .small()
                                .disabled(status.read_only)
                                .clicked()
                            {
                                self.hotkeys.recording = if recording { None } else { Some(slot) };
                                self.hotkeys.invalid_hint = false;
                                self.hotkeys.internal_conflict = None;
                            }
                            if current_chord.is_some()
                                && ui
                                    .button(tr("清除"))
                                    .ghost()
                                    .small()
                                    .disabled(status.read_only)
                                    .clicked()
                            {
                                self.draft.set_hotkey_chord(slot, None);
                                if self.hotkeys.recording == Some(slot) {
                                    self.hotkeys.recording = None;
                                }
                                if self.hotkeys.failed_slot == Some(slot) {
                                    self.hotkeys.failed_slot = None;
                                }
                            }
                        }
                    },
                );

                let conflicted = matches!(
                    slot_status,
                    HotkeyStatus::Unavailable | HotkeyStatus::ResumeFailed
                ) || pending_conflict;
                if conflicted && current_chord.is_some() {
                    ui.row()
                        .w_fill()
                        .px(16)
                        .pb(12)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            ui.spacer();
                            if ui
                                .button(tr("重新检测"))
                                .outline()
                                .small()
                                .disabled(status.read_only)
                                .clicked()
                            {
                                *event = Some(SettingEvent::RetryHotkey(slot));
                            }
                            if ui
                                .button(tr("覆盖占用"))
                                .primary()
                                .small()
                                .disabled(status.read_only)
                                .clicked()
                            {
                                *event = Some(SettingEvent::OverrideHotkey(slot));
                            }
                            if pending_conflict
                                && slot_status.is_active()
                                && ui
                                    .button(tr("恢复原键"))
                                    .ghost()
                                    .small()
                                    .disabled(status.read_only)
                                    .clicked()
                            {
                                *event = Some(SettingEvent::RevertHotkey(slot));
                            }
                        });
                } else if slot_status == HotkeyStatus::ActiveOverride {
                    ui.row()
                        .w_fill()
                        .px(16)
                        .pb(12)
                        .gap(8)
                        .items_center()
                        .children(|ui| {
                            ui.spacer();
                            if ui
                                .button(tr("切换回标准模式"))
                                .outline()
                                .small()
                                .disabled(status.read_only)
                                .clicked()
                            {
                                *event = Some(SettingEvent::DisableOverride(slot));
                            }
                        });
                }
            }

            divider(ui);
            let paused = matches!(
                status.hotkey,
                HotkeyStatus::Paused | HotkeyStatus::ResumeFailed
            );
            settings_row(
                ui,
                if paused {
                    tr("恢复全局快捷键")
                } else {
                    tr("暂停全局快捷键")
                },
                if paused {
                    tr("已暂停 · 点击上方按钮或从托盘恢复")
                } else {
                    tr("按下快捷键可呼出或收起 flowGo")
                },
                62,
                |ui| {
                    if ui
                        .button(if paused {
                            tr("恢复快捷键")
                        } else {
                            tr("暂停快捷键")
                        })
                        .outline()
                        .small()
                        .clicked()
                    {
                        *event = Some(SettingEvent::TogglePauseHotkeys);
                    }
                    if ui
                        .button(tr("恢复默认快捷键"))
                        .outline()
                        .small()
                        .disabled(status.read_only)
                        .clicked()
                    {
                        self.hotkeys.clear_transient();
                        self.hotkeys.failed_slot = None;
                        self.draft.shortcut = Shortcut::default();
                        self.draft.hotkeys = Default::default();
                    }
                },
            );

            divider(ui);
            settings_row(
                ui,
                tr("更多触发方式"),
                tr("在效率中心配置双击 Ctrl/Shift/Alt、鼠标手势与屏幕边角触发"),
                62,
                |ui| {
                    if ui
                        .button(tr("打开效率中心"))
                        .outline()
                        .small()
                        .disabled(status.read_only || self.draft.private)
                        .clicked()
                    {
                        *event = Some(SettingEvent::Studio);
                    }
                },
            );
        });

        if status
            .hotkey_slots
            .iter()
            .any(|&s| s == HotkeyStatus::ActiveOverride)
        {
            ui.text(tr(
                "覆盖模式通过低级键盘监听优先响应，不会记录任何按键；聚焦管理员权限窗口时受 Windows 安全限制可能无法触发。",
            ))
            .text_size(12)
            .muted()
            .w_fill();
        }

        group(ui, tr("启动器内快捷键"), |ui| {
            let items = [
                (tr("打开操作菜单"), "Ctrl + K"),
                (tr("收藏或取消收藏"), "Ctrl + D"),
                (tr("打开文件搜索"), "Ctrl + F"),
                (tr("开关预览面板"), crate::preview::hotkey(&self.draft)),
                (tr("固定或取消固定窗口"), "Ctrl + P"),
                (tr("打开设置窗口"), "Ctrl + ,"),
                (tr("打开效率中心或查找资料"), "Ctrl + J"),
                (tr("复制路径或内容"), "Ctrl + Shift + C"),
                (tr("快速选择第 1–9 项"), "Alt + 1..9"),
                (tr("返回上一级、清空搜索或隐藏窗口"), "Esc"),
            ];
            for (i, (label, keys)) in items.into_iter().enumerate() {
                if i != 0 {
                    divider(ui);
                }
                settings_row(ui, label, "", 44, |ui| {
                    ui.kbd(keys);
                });
            }
        });

        group(ui, tr("文件搜索与窗口快捷键"), |ui| {
            let items = [
                (tr("多选模式或管理启动配置"), "Ctrl + M"),
                (tr("保存当前文件搜索"), "Ctrl + S"),
                (tr("切换文件搜索标签页"), "Ctrl + Tab"),
                (tr("进入选中文件夹"), "Alt + →"),
                (tr("新建窗口（窗口选择器）"), "Ctrl + N"),
                (tr("回填至原编辑框"), "Ctrl + Shift + V"),
            ];
            for (i, (label, keys)) in items.into_iter().enumerate() {
                if i != 0 {
                    divider(ui);
                }
                settings_row(ui, label, "", 44, |ui| {
                    ui.kbd(keys);
                });
            }
        });
    }
}

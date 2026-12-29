//! Own native registrations only while shortcuts are enabled.
use super::*;
use flowgo_core::hotkeys::{HotkeyChord, HotkeySlot};
use flowgo_ui::{language, settings::HotkeyStatus};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Binding {
    _listener: Hotkey,
    id: Arc<()>,
    overridden: bool,
}

impl Binding {
    pub(super) fn register(chord: HotkeyChord, slot: HotkeySlot, port: Port) -> io::Result<Self> {
        Self::listen(chord.win32_modifiers(), u32::from(chord.key), move |id| {
            port.send(Message::Hotkey(slot, id))
        })
    }

    pub(super) fn register_override(
        chord: HotkeyChord,
        slot: HotkeySlot,
        ignore_fullscreen: Arc<AtomicBool>,
        port: Port,
    ) -> io::Result<Self> {
        Self::listen_override(
            chord.win32_modifiers(),
            u32::from(chord.key),
            ignore_fullscreen,
            move |id| port.send(Message::Hotkey(slot, id)),
        )
    }

    pub(super) fn register_with_policy(
        chord: HotkeyChord,
        allow_override: bool,
        slot: HotkeySlot,
        ignore_fullscreen: Arc<AtomicBool>,
        port: Port,
    ) -> io::Result<Self> {
        match Self::register(chord, slot, port.clone()) {
            Ok(binding) => Ok(binding),
            Err(_error) if allow_override => {
                Self::register_override(chord, slot, ignore_fullscreen, port)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn is_override(&self) -> bool {
        self.overridden
    }

    fn listen(
        modifiers: u32,
        key: u32,
        wake: impl Fn(Arc<()>) + Send + 'static,
    ) -> io::Result<Self> {
        let id = Arc::new(());
        let source = id.clone();
        let listener = Hotkey::register(modifiers, key, move || wake(source.clone()))?;
        Ok(Self {
            _listener: listener,
            id,
            overridden: false,
        })
    }

    fn listen_override(
        modifiers: u32,
        key: u32,
        ignore_fullscreen: Arc<AtomicBool>,
        wake: impl Fn(Arc<()>) + Send + 'static,
    ) -> io::Result<Self> {
        let id = Arc::new(());
        let source = id.clone();
        let listener = Hotkey::register_override_with_fullscreen(
            modifiers,
            key,
            ignore_fullscreen,
            move || wake(source.clone()),
        )?;
        Ok(Self {
            _listener: listener,
            id,
            overridden: true,
        })
    }
}

#[derive(Default)]
enum SlotState {
    #[default]
    Unbound,
    Unavailable,
    Active(Binding),
    Paused,
    ResumeFailed,
}

impl SlotState {
    fn status(&self) -> HotkeyStatus {
        match self {
            Self::Unbound => HotkeyStatus::Unbound,
            Self::Unavailable => HotkeyStatus::Unavailable,
            Self::Active(binding) if binding.is_override() => HotkeyStatus::ActiveOverride,
            Self::Active(_) => HotkeyStatus::Active,
            Self::Paused => HotkeyStatus::Paused,
            Self::ResumeFailed => HotkeyStatus::ResumeFailed,
        }
    }

    fn accepts(&self, id: &Arc<()>) -> bool {
        matches!(self, Self::Active(binding) if Arc::ptr_eq(&binding.id, id))
    }
}

pub(super) struct Session {
    slots: [SlotState; 3],
    paused: bool,
    ignore_fullscreen: Arc<AtomicBool>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            slots: [
                SlotState::Unavailable,
                SlotState::Unbound,
                SlotState::Unbound,
            ],
            paused: false,
            ignore_fullscreen: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Session {
    pub(super) fn ignore_fullscreen(&self) -> Arc<AtomicBool> {
        self.ignore_fullscreen.clone()
    }

    pub(super) fn set_ignore_fullscreen(&self, ignore: bool) {
        self.ignore_fullscreen.store(ignore, Ordering::Relaxed);
    }
    pub(super) fn status(&self) -> HotkeyStatus {
        self.slot_status(HotkeySlot::Launcher)
    }

    pub(super) fn slot_status(&self, slot: HotkeySlot) -> HotkeyStatus {
        self.slots[slot.index()].status()
    }

    pub(super) fn all_statuses(&self) -> [HotkeyStatus; 3] {
        HotkeySlot::ALL.map(|slot| self.slot_status(slot))
    }

    pub(super) fn active(&self) -> bool {
        matches!(
            self.slots[HotkeySlot::Launcher.index()],
            SlotState::Active(_)
        )
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    // A queued notification can outlive a pause, failed settings save or rebind.
    pub(super) fn accepts(&self, slot: HotkeySlot, id: &Arc<()>) -> bool {
        self.slots[slot.index()].accepts(id)
    }

    pub(super) fn install_slot(&mut self, slot: HotkeySlot, binding: Binding) {
        // A successful trial registration during pause must not enable the hotkey.
        self.slots[slot.index()] = if self.paused {
            SlotState::Paused
        } else {
            SlotState::Active(binding)
        };
    }

    pub(super) fn activate_slot(&mut self, slot: HotkeySlot, binding: Binding) {
        if slot == HotkeySlot::Launcher {
            self.paused = false;
        }
        self.slots[slot.index()] = SlotState::Active(binding);
    }

    pub(super) fn clear_slot(&mut self, slot: HotkeySlot) {
        self.slots[slot.index()] = if slot == HotkeySlot::Launcher {
            SlotState::Unavailable
        } else {
            SlotState::Unbound
        };
    }

    pub(super) fn mark_unavailable(&mut self, slot: HotkeySlot) {
        if !self.paused {
            self.slots[slot.index()] = SlotState::Unavailable;
        }
    }

    #[cfg(test)]
    fn request(
        &mut self,
        paused: bool,
        register: impl FnOnce() -> io::Result<Binding>,
    ) -> io::Result<()> {
        if paused {
            self.paused = true;
            self.slots[HotkeySlot::Launcher.index()] = SlotState::Paused;
        } else if self.paused {
            match register() {
                Ok(binding) => {
                    self.paused = false;
                    self.slots[HotkeySlot::Launcher.index()] = SlotState::Active(binding);
                }
                Err(error) => {
                    self.slots[HotkeySlot::Launcher.index()] = SlotState::ResumeFailed;
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    pub(super) fn pause_all(&mut self, prefs: &Preferences) {
        self.paused = true;
        for slot in HotkeySlot::ALL {
            self.slots[slot.index()] =
                if slot == HotkeySlot::Launcher || prefs.hotkey_chord(slot).is_some() {
                    SlotState::Paused
                } else {
                    SlotState::Unbound
                };
        }
    }

    pub(super) fn resume_optional_slots(&mut self, prefs: &Preferences, port: &Port) {
        if self.paused {
            return;
        }
        for slot in [HotkeySlot::Files, HotkeySlot::Clipboard] {
            if let Some(chord) = prefs.hotkey_chord(slot) {
                match Binding::register_with_policy(
                    chord,
                    prefs.hotkeys.override_enabled(slot),
                    slot,
                    self.ignore_fullscreen.clone(),
                    port.clone(),
                ) {
                    Ok(binding) => self.slots[slot.index()] = SlotState::Active(binding),
                    Err(_) => self.slots[slot.index()] = SlotState::Unavailable,
                }
            } else {
                self.slots[slot.index()] = SlotState::Unbound;
            }
        }
    }

    pub(super) fn resume_all(
        &mut self,
        prefs: &Preferences,
        port: &Port,
    ) -> Result<(), (HotkeySlot, HotkeyChord, io::Error)> {
        if !self.paused {
            return Ok(());
        }
        let launcher_chord = prefs.launcher_hotkey();
        match Binding::register_with_policy(
            launcher_chord,
            prefs.hotkeys.launcher_override,
            HotkeySlot::Launcher,
            self.ignore_fullscreen.clone(),
            port.clone(),
        ) {
            Ok(binding) => {
                self.paused = false;
                self.slots[HotkeySlot::Launcher.index()] = SlotState::Active(binding);
            }
            Err(error) => {
                self.slots[HotkeySlot::Launcher.index()] = SlotState::ResumeFailed;
                return Err((HotkeySlot::Launcher, launcher_chord, error));
            }
        }
        let mut first_error = None;
        for slot in [HotkeySlot::Files, HotkeySlot::Clipboard] {
            if let Some(chord) = prefs.hotkey_chord(slot) {
                match Binding::register_with_policy(
                    chord,
                    prefs.hotkeys.override_enabled(slot),
                    slot,
                    self.ignore_fullscreen.clone(),
                    port.clone(),
                ) {
                    Ok(binding) => self.slots[slot.index()] = SlotState::Active(binding),
                    Err(error) => {
                        self.slots[slot.index()] = SlotState::ResumeFailed;
                        if first_error.is_none() {
                            first_error = Some((slot, chord, error));
                        }
                    }
                }
            } else {
                self.slots[slot.index()] = SlotState::Unbound;
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl Desktop {
    pub(super) fn start_hotkeys(&mut self, port: &Port) {
        self.hotkey
            .set_ignore_fullscreen(self.prefs.hotkeys.ignore_in_fullscreen);
        if self.prefs.hotkeys_paused {
            self.hotkey.pause_all(&self.prefs);
            if let Some(tray) = &self.tray {
                tray.set_hotkey_paused(true);
            }
            return;
        }
        let mut conflict_msg: Option<(HotkeySlot, String)> = None;
        match hotkey::Binding::register_with_policy(
            self.prefs.launcher_hotkey(),
            self.prefs.hotkeys.launcher_override,
            HotkeySlot::Launcher,
            self.hotkey.ignore_fullscreen(),
            port.clone(),
        ) {
            Ok(h) => self.hotkey.install_slot(HotkeySlot::Launcher, h),
            Err(e) => {
                self.log_failure(Module::Desktop, Stage::Register, Code::HotkeyConflict, &e);
                let msg =
                    language::hotkey_conflict_startup_msg(&self.prefs.launcher_hotkey_label());
                self.launcher.notice = Some(msg.clone());
                conflict_msg = Some((HotkeySlot::Launcher, msg));
            }
        }
        for slot in [HotkeySlot::Files, HotkeySlot::Clipboard] {
            if let Some(chord) = self.prefs.hotkey_chord(slot) {
                match hotkey::Binding::register_with_policy(
                    chord,
                    self.prefs.hotkeys.override_enabled(slot),
                    slot,
                    self.hotkey.ignore_fullscreen(),
                    port.clone(),
                ) {
                    Ok(h) => self.hotkey.install_slot(slot, h),
                    Err(e) => {
                        self.log_failure(
                            Module::Desktop,
                            Stage::Register,
                            Code::HotkeyConflict,
                            &e,
                        );
                        self.hotkey.mark_unavailable(slot);
                        if conflict_msg.is_none() {
                            conflict_msg =
                                Some((slot, language::hotkey_conflict_startup_msg(&chord.label())));
                        }
                    }
                }
            }
        }
        if let Some((slot, msg)) = conflict_msg {
            self.settings.error = Some(msg);
            self.settings.set_hotkey_conflict(Some(slot));
        }
    }

    pub(super) fn set_hotkey_paused(&mut self, paused: bool, app: &mut AppControl<'_>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.read_only {
            return;
        }
        if paused && !self.save_pause_state(true, self.prefs.index_paused) {
            return;
        }
        let result = if paused {
            self.hotkey.pause_all(&self.prefs);
            Ok(())
        } else {
            self.hotkey.resume_all(&self.prefs, &port)
        };

        if !self.hotkey.paused() && !self.save_pause_state(false, self.prefs.index_paused) {
            self.hotkey.pause_all(&self.prefs);
            return;
        }
        if let Some(tray) = &self.tray {
            tray.set_hotkey_paused(self.hotkey.paused());
        }
        match result {
            Ok(()) => {
                if !paused {
                    self.launcher.notice = None;
                    self.settings.error = None;
                    self.settings.set_hotkey_conflict(None);
                }
            }
            Err((slot, chord, error)) => {
                self.log_failure(
                    Module::Desktop,
                    Stage::Register,
                    Code::HotkeyConflict,
                    &error,
                );
                self.settings.error =
                    Some(language::hotkey_conflict_still_busy_msg(&chord.label()));
                self.settings.set_hotkey_conflict(Some(slot));
                self.settings.page = flowgo_ui::settings::PAGE_HOTKEYS;
                self.open_settings(app);
            }
        }
    }

    fn commit_single_hotkey(
        &mut self,
        slot: HotkeySlot,
        mut next: Preferences,
        binding: Binding,
        feedback: String,
    ) {
        if slot == HotkeySlot::Launcher {
            next.hotkeys_paused = false;
        }
        if next != self.prefs {
            self.history_saver.cancel_and_wait();
            if let Err(e) = self.store.save(&next) {
                self.settings.error = Some(self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    tr("保存失败，已保留原配置"),
                ));
                self.settings.saved = false;
                return;
            }
            self.mcp_version = self.mcp_version.wrapping_add(1);
            self.prefs = next;
        }
        self.settings.draft = self.prefs.clone();
        let was_paused = self.hotkey.paused();
        self.hotkey.activate_slot(slot, binding);
        if was_paused && !self.hotkey.paused() {
            if let Some(port) = self.port.clone() {
                self.hotkey.resume_optional_slots(&self.prefs, &port);
            }
            if let Some(tray) = &self.tray {
                tray.set_hotkey_paused(false);
            }
        }
        if self.hotkey.active() {
            self.launcher.notice = None;
        }
        self.settings.error = None;
        self.settings.set_hotkey_conflict(None);
        self.settings.feedback = Some(feedback);
        self.settings.saved = true;
    }

    pub(super) fn retry_hotkey(&mut self, slot: HotkeySlot) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.read_only {
            self.settings.error = Some(tr("当前处于只读安全模式，未更改配置。").into());
            return;
        }
        let Some(chord) = self
            .settings
            .draft
            .hotkey_chord(slot)
            .or_else(|| self.prefs.hotkey_chord(slot))
        else {
            return;
        };
        let mut next = self.prefs.clone();
        next.set_hotkey_chord(slot, Some(chord));
        next.hotkeys.set_override(slot, false);
        if !next.hotkeys.valid(next.shortcut)
            && self
                .settings
                .draft
                .hotkeys
                .valid(self.settings.draft.shortcut)
        {
            let mut draft = self.settings.draft.clone();
            draft.hotkeys.set_override(slot, false);
            match self.commit(draft) {
                Ok(()) => {
                    self.settings.error = None;
                    self.settings.set_hotkey_conflict(None);
                    self.settings.feedback = Some(language::hotkey_active_msg(&chord.label()));
                    self.settings.saved = true;
                }
                Err(e) => {
                    self.settings.error = Some(e);
                    self.settings.saved = false;
                }
            }
            return;
        }
        match Binding::register(chord, slot, port) {
            Ok(binding) => {
                self.commit_single_hotkey(
                    slot,
                    next,
                    binding,
                    language::hotkey_active_msg(&chord.label()),
                );
            }
            Err(e) => {
                self.log_failure(Module::Desktop, Stage::Register, Code::HotkeyConflict, &e);
                self.settings.set_hotkey_conflict(Some(slot));
                self.settings.error =
                    Some(language::hotkey_conflict_still_busy_msg(&chord.label()));
                self.settings.saved = false;
            }
        }
    }

    pub(super) fn override_hotkey(&mut self, slot: HotkeySlot) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.read_only {
            self.settings.error = Some(tr("当前处于只读安全模式，未更改配置。").into());
            return;
        }
        let Some(chord) = self
            .settings
            .draft
            .hotkey_chord(slot)
            .or_else(|| self.prefs.hotkey_chord(slot))
        else {
            return;
        };
        let mut next = self.prefs.clone();
        next.set_hotkey_chord(slot, Some(chord));
        if !next.hotkeys.valid(next.shortcut) {
            if !self
                .settings
                .draft
                .hotkeys
                .valid(self.settings.draft.shortcut)
            {
                return;
            }
            let mut draft = self.settings.draft.clone();
            let allow_override = Binding::register(chord, slot, port).is_err();
            draft.hotkeys.set_override(slot, allow_override);
            match self.commit(draft) {
                Ok(()) => {
                    self.settings.error = None;
                    self.settings.set_hotkey_conflict(None);
                    self.settings.feedback = Some(if allow_override {
                        language::hotkey_override_msg(&chord.label())
                    } else {
                        language::hotkey_active_msg(&chord.label())
                    });
                    self.settings.saved = true;
                }
                Err(e) => {
                    self.settings.error = Some(e);
                    self.settings.saved = false;
                }
            }
            return;
        }
        if let Ok(binding) = Binding::register(chord, slot, port.clone()) {
            next.hotkeys.set_override(slot, false);
            self.commit_single_hotkey(
                slot,
                next,
                binding,
                language::hotkey_active_msg(&chord.label()),
            );
            return;
        }
        match Binding::register_override(chord, slot, self.hotkey.ignore_fullscreen(), port) {
            Ok(binding) => {
                next.hotkeys.set_override(slot, true);
                self.commit_single_hotkey(
                    slot,
                    next,
                    binding,
                    language::hotkey_override_msg(&chord.label()),
                );
            }
            Err(e) => {
                self.log_failure(Module::Desktop, Stage::Register, Code::HotkeyConflict, &e);
                self.settings.set_hotkey_conflict(Some(slot));
                self.settings.error = Some(language::hotkey_override_failed_msg(&chord.label()));
                self.settings.saved = false;
            }
        }
    }

    pub(super) fn disable_hotkey_override(&mut self, slot: HotkeySlot) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.read_only {
            self.settings.error = Some(tr("当前处于只读安全模式，未更改配置。").into());
            return;
        }
        let Some(chord) = self.prefs.hotkey_chord(slot) else {
            return;
        };
        let mut next = self.prefs.clone();
        next.hotkeys.set_override(slot, false);
        if next != self.prefs {
            if let Err(e) = self.store.save(&next) {
                self.settings.error = Some(self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    tr("保存失败，已保留原配置"),
                ));
                self.settings.saved = false;
                return;
            }
            self.mcp_version = self.mcp_version.wrapping_add(1);
            self.prefs = next;
        }
        self.settings.draft = self.prefs.clone();
        self.hotkey.clear_slot(slot);
        match Binding::register(chord, slot, port) {
            Ok(binding) => {
                self.hotkey.activate_slot(slot, binding);
                if self.hotkey.active() {
                    self.launcher.notice = None;
                }
                self.settings.error = None;
                self.settings.set_hotkey_conflict(None);
                self.settings.feedback = Some(language::hotkey_standard_msg(&chord.label()));
                self.settings.saved = true;
            }
            Err(e) => {
                self.log_failure(Module::Desktop, Stage::Register, Code::HotkeyConflict, &e);
                self.hotkey.mark_unavailable(slot);
                self.settings.set_hotkey_conflict(Some(slot));
                self.settings.error =
                    Some(language::hotkey_conflict_still_busy_msg(&chord.label()));
                self.settings.saved = false;
            }
        }
    }

    pub(super) fn revert_hotkey(&mut self, slot: HotkeySlot) {
        let saved = self.prefs.hotkey_chord(slot);
        self.settings.draft.set_hotkey_chord(slot, saved);
        self.settings
            .draft
            .hotkeys
            .set_override(slot, self.prefs.hotkeys.override_enabled(slot));
        if !self
            .settings
            .draft
            .hotkeys
            .valid(self.settings.draft.shortcut)
        {
            self.settings.draft.shortcut = self.prefs.shortcut;
            self.settings.draft.hotkeys = self.prefs.hotkeys.clone();
        }
        self.settings.error = None;
        self.settings.set_hotkey_conflict(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_releases_registration_and_resume_rejects_stale_notifications() -> io::Result<()> {
        // Temporary, uncommon chords only. No keyboard input is generated.
        let bind = || Binding::listen(7, 0x86, |_| {}); // Ctrl+Alt+Shift+F23
        let old = bind()?;
        let id = old.id.clone();
        let mut session = Session::default();
        session.install_slot(HotkeySlot::Launcher, old);
        assert!(session.accepts(HotkeySlot::Launcher, &id));
        assert!(bind().is_err());
        session.request(true, || unreachable!())?;
        assert!(!session.accepts(HotkeySlot::Launcher, &id));
        let other = bind()?;
        assert!(session.request(false, bind).is_err());
        assert!(session.status() == HotkeyStatus::ResumeFailed);
        assert!(session.paused());
        drop(other);
        session.install_slot(HotkeySlot::Launcher, bind()?);
        assert!(session.paused());
        session.request(false, bind)?;
        assert!(session.active() && !session.accepts(HotkeySlot::Launcher, &id));
        session.request(false, || unreachable!())?;
        assert!(bind().is_err());
        drop(session);
        drop(bind()?);
        Ok(())
    }

    #[test]
    fn conflicting_or_uncommitted_replacement_keeps_original() -> io::Result<()> {
        let bind = |key| Binding::listen(7, key, |_| {});
        let old = bind(0x85)?; // Ctrl+Alt+Shift+F22
        let id = old.id.clone();
        let mut session = Session::default();
        session.install_slot(HotkeySlot::Launcher, old);
        let trial = bind(0x84)?;
        assert!(bind(0x84).is_err());
        assert!(!session.accepts(HotkeySlot::Launcher, &trial.id));
        drop(trial);
        assert!(session.accepts(HotkeySlot::Launcher, &id));
        assert!(bind(0x85).is_err());
        session.install_slot(HotkeySlot::Launcher, bind(0x84)?);
        assert!(!session.accepts(HotkeySlot::Launcher, &id));
        drop(bind(0x85)?);
        Ok(())
    }

    #[test]
    fn override_fallback_when_occupied_and_upgrade_back_to_standard() -> io::Result<()> {
        let chord = HotkeyChord::new(true, true, true, 0x82); // Ctrl+Alt+Shift+F19
        let occupied = Hotkey::register(chord.win32_modifiers(), u32::from(chord.key), || {})?;
        let (tx, _rx) = mpsc::sync_channel(4);
        let port = Port {
            tx,
            wake: Waker::new(|| {}),
        };

        assert!(
            Binding::register_with_policy(
                chord,
                false,
                HotkeySlot::Launcher,
                Arc::new(AtomicBool::new(false)),
                port.clone()
            )
            .is_err()
        );
        let overridden = Binding::register_with_policy(
            chord,
            true,
            HotkeySlot::Launcher,
            Arc::new(AtomicBool::new(false)),
            port.clone(),
        )?;
        assert!(overridden.is_override());
        let mut session = Session::default();
        session.activate_slot(HotkeySlot::Launcher, overridden);
        assert!(session.status() == HotkeyStatus::ActiveOverride);

        // Once the external app exits, standard registration succeeds again.
        drop(occupied);
        let upgraded = Binding::register_with_policy(
            chord,
            true,
            HotkeySlot::Launcher,
            Arc::new(AtomicBool::new(false)),
            port,
        )?;
        assert!(!upgraded.is_override());
        session.activate_slot(HotkeySlot::Launcher, upgraded);
        assert!(session.status() == HotkeyStatus::Active);
        Ok(())
    }

    #[test]
    fn optional_slot_bind_accept_and_clear() -> io::Result<()> {
        let chord = HotkeyChord::new(true, true, true, 0x83); // Ctrl+Alt+Shift+F20
        let (tx, _rx) = mpsc::sync_channel(4);
        let port = Port {
            tx,
            wake: Waker::new(|| {}),
        };
        let mut session = Session::default();
        assert!(session.slot_status(HotkeySlot::Files) == HotkeyStatus::Unbound);

        let binding = Binding::register(chord, HotkeySlot::Files, port)?;
        let id = binding.id.clone();
        session.install_slot(HotkeySlot::Files, binding);
        assert!(session.slot_status(HotkeySlot::Files) == HotkeyStatus::Active);
        assert!(session.accepts(HotkeySlot::Files, &id));

        session.clear_slot(HotkeySlot::Files);
        assert!(session.slot_status(HotkeySlot::Files) == HotkeyStatus::Unbound);
        assert!(!session.accepts(HotkeySlot::Files, &id));
        Ok(())
    }
}

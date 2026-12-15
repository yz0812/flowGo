//! Own the native registration only while the shortcut is enabled.
use super::*;
use flowgo_ui::settings::HotkeyStatus;
use std::sync::Arc;

pub(super) struct Binding {
    _listener: Hotkey,
    id: Arc<()>,
}

impl Binding {
    pub(super) fn register(key: Shortcut, port: Port) -> io::Result<Self> {
        let (mods, key) = match key {
            Shortcut::AltSpace => (1, 32),
            Shortcut::CtrlSpace => (2, 32),
            Shortcut::CtrlShiftSpace => (6, 32),
            Shortcut::AltQ => (1, 81),
        };
        Self::listen(mods, key, move |id| port.send(Message::Hotkey(id)))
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
        })
    }
}

#[derive(Default)]
pub(super) enum Session {
    #[default]
    Unavailable,
    Active(Binding),
    Paused,
    ResumeFailed,
}

impl Session {
    pub(super) fn status(&self) -> HotkeyStatus {
        match self {
            Self::Unavailable => HotkeyStatus::Unavailable,
            Self::Active(_) => HotkeyStatus::Active,
            Self::Paused => HotkeyStatus::Paused,
            Self::ResumeFailed => HotkeyStatus::ResumeFailed,
        }
    }

    pub(super) fn active(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    pub(super) fn paused(&self) -> bool {
        matches!(self, Self::Paused | Self::ResumeFailed)
    }

    // A queued notification can outlive a pause, failed settings save or rebind.
    pub(super) fn accepts(&self, id: &Arc<()>) -> bool {
        matches!(self,Self::Active(binding) if Arc::ptr_eq(&binding.id,id))
    }

    pub(super) fn install(&mut self, binding: Binding) {
        // A successful trial registration during pause must not enable the hotkey.
        *self = if self.paused() {
            Self::Paused
        } else {
            Self::Active(binding)
        };
    }

    fn request(
        &mut self,
        paused: bool,
        register: impl FnOnce() -> io::Result<Binding>,
    ) -> io::Result<()> {
        if paused {
            *self = Self::Paused;
        } else if self.paused() {
            match register() {
                Ok(binding) => *self = Self::Active(binding),
                Err(error) => {
                    *self = Self::ResumeFailed;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl Desktop {
    pub(super) fn set_hotkey_paused(&mut self, paused: bool, app: &mut AppControl<'_>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        let result = self
            .hotkey
            .request(paused, || Binding::register(self.prefs.shortcut, port));
        self.sync_gestures();
        if let Some(tray) = &self.tray {
            tray.set_hotkey_paused(self.hotkey.paused());
        }
        if let Err(error) = result {
            self.log_failure(
                Module::Desktop,
                Stage::Register,
                Code::HotkeyConflict,
                &error,
            );
            self.open_settings(app);
        }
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
        let mut session = Session::Active(old);
        assert!(session.accepts(&id));
        assert!(bind().is_err());
        session.request(true, || unreachable!())?;
        assert!(!session.accepts(&id));
        let other = bind()?;
        assert!(session.request(false, bind).is_err());
        assert!(session.status() == HotkeyStatus::ResumeFailed);
        assert!(session.paused());
        drop(other);
        session.install(bind()?);
        assert!(session.paused());
        session.request(false, bind)?;
        assert!(session.active() && !session.accepts(&id));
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
        let mut session = Session::Active(old);
        let trial = bind(0x84)?;
        assert!(bind(0x84).is_err());
        assert!(!session.accepts(&trial.id));
        drop(trial);
        assert!(session.accepts(&id));
        assert!(bind(0x85).is_err());
        session.install(bind(0x84)?);
        assert!(!session.accepts(&id));
        drop(bind(0x85)?);
        Ok(())
    }
}

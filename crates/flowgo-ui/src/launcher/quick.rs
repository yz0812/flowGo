//! An exact match can arm only at the end of one uninterrupted typed prefix.
use super::{Duration, Icon, Instant, Launcher, Preferences, Ui, keycap};
use crate::language::{self, tr};
use cpui::{Input, Shortcut};
use flowgo_core::quick::{Grant, Trigger};
use flowgo_platform::windows::KeyboardFrame;

#[derive(Debug, PartialEq, Eq)]
pub struct QuickRequest {
    pub name: String,
    pub grant: Grant,
    generation: u64,
}

struct Pending {
    request: QuickRequest,
    start: Instant,
    duration: Duration,
}

#[derive(Default)]
pub(super) struct Quick {
    typed: String,
    generation: u64,
    pending: Option<Pending>,
}

pub(super) enum Edit {
    Idle,
    Typed(String),
    Interrupt,
}

impl Edit {
    pub(super) fn read(input: &Input, keyboard: KeyboardFrame, composing: bool) -> Self {
        if composing
            || !input.preedit.is_empty()
            || input.preedit_cursor.is_some()
            || input.command
            || input.shift
            || !input.keys.is_empty()
            || input.pressed
            || input.secondary
            || input.middle_pressed
            || input.down
            || input.scroll != 0.
            || input.dropped_text.is_some()
            || !input.dropped.is_empty()
        {
            return Self::Interrupt;
        }
        match keyboard {
            KeyboardFrame::Idle if input.text.is_empty() && input.shortcuts.is_empty() => {
                Self::Idle
            }
            KeyboardFrame::Direct(n)
                if n > 0
                    && n <= 32
                    && input.shortcuts.len() == n
                    && input
                        .text
                        .chars()
                        .map(Shortcut::new)
                        .eq(input.shortcuts.iter().copied()) =>
            {
                Self::Typed(input.text.clone())
            }
            _ => Self::Interrupt,
        }
    }
}

impl Quick {
    pub(super) fn changed(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
    }
    pub(super) fn reset(&mut self) {
        self.changed();
        self.typed.clear();
    }

    pub(super) fn has_prefix(&self, query: &str) -> bool {
        self.typed == query
    }

    pub(super) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn name(&self) -> Option<&str> {
        self.pending.as_ref().map(|v| v.request.name.as_str())
    }

    pub(super) fn render(&self, ui: &mut Ui<'_>, now: Instant) {
        let Some(wait) = &self.pending else {
            return;
        };
        let left = wait
            .duration
            .saturating_sub(now.saturating_duration_since(wait.start));
        if left.is_zero() {
            return;
        }
        let t = ui.theme();
        let ms = left.as_micros().div_ceil(1000);
        ui.column()
            .w_fill()
            .h(46)
            .px(18)
            .py(6)
            .gap(5)
            .bg(t.secondary)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(23)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        ui.icon(Icon::Clock).size(14).text_color(t.accent);
                        ui.text(language::quick_delay(ms))
                            .w_fill()
                            .text_size(12)
                            .font_semibold()
                            .text_color(crate::accent_text(t));
                        keycap(ui, "Esc");
                        ui.text(tr("取消"))
                            .text_size(12)
                            .text_color(crate::accent_text(t));
                    });
                let fraction = left.as_secs_f32() / wait.duration.as_secs_f32();
                let width = ((ui.window_size().0 - 40.) * fraction).round() as i32;
                ui.row()
                    .w_fill()
                    .h(4)
                    .rounded(2)
                    .bg(t.border)
                    .children(|ui| {
                        ui.row()
                            .w(width.max(1))
                            .h(4)
                            .rounded(2)
                            .bg(t.accent)
                            .children(|_| {});
                    });
            });
        ui.request_repaint_after(left.min(Duration::from_millis(32)));
    }
}

impl Launcher {
    pub fn interrupt_quick(&mut self) {
        self.quick.reset();
    }

    pub fn quick_current(&self, p: &Preferences, request: &QuickRequest) -> bool {
        let grant = &request.grant;
        self.quick.generation == request.generation
            && self.query.to_lowercase() == request.name
            && self.filter == 0
            && !self.composing
            && self.menu.is_none()
            && self.picker.is_none()
            && !self.user_selected
            && self.selected == 0
            && self.results.exact_alias
            && !self.results.require_choice
            && self.results.directory.is_none()
            && self
                .results
                .items
                .first()
                .is_some_and(|t| grant.target.matches(t))
            && p.quick_aliases.get(&request.name) == Some(grant)
            && p.grant_valid(&request.name, grant)
    }

    pub(super) fn advance_quick(
        &mut self,
        p: &Preferences,
        edit: Edit,
        now: Instant,
    ) -> Option<Box<QuickRequest>> {
        match edit {
            Edit::Interrupt => self.quick.reset(),
            Edit::Typed(s) => {
                self.quick.pending = None;
                self.quick.typed.push_str(&s);
                if self.quick.typed != self.query || self.query.chars().count() > 32 {
                    self.quick.reset();
                    return None;
                }
                let name = self.query.to_lowercase();
                let Some(grant) = p.quick_aliases.get(&name) else {
                    if !p
                        .quick_aliases
                        .range(name.clone()..)
                        .next()
                        .is_some_and(|(s, _)| s.starts_with(&name))
                    {
                        self.quick.reset();
                    }
                    return None;
                };
                let request = QuickRequest {
                    name,
                    grant: grant.clone(),
                    generation: self.quick.generation,
                };
                if !self.quick_current(p, &request) {
                    self.quick.reset();
                    return None;
                }
                let duration = match grant.trigger {
                    Trigger::Delay(ms) => Duration::from_millis(ms.into()),
                    Trigger::Immediate => Duration::ZERO,
                };
                self.quick.pending = Some(Pending {
                    request,
                    start: now,
                    duration,
                });
            }
            Edit::Idle => {
                if self.quick.typed != self.query {
                    self.quick.reset();
                }
            }
        }
        let wait = self.quick.pending.as_ref()?;
        if !self.quick_current(p, &wait.request) {
            self.quick.reset();
            return None;
        }
        if now.saturating_duration_since(wait.start) < wait.duration {
            return None;
        }
        self.quick.typed.clear();
        self.quick.pending.take().map(|v| Box::new(v.request))
    }
}

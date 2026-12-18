use super::{
    App, Context, D, Intent, Launcher, Offscreen, Preferences, Results, Shortcut, Target, Ui,
    applications, palette, save,
};
use flowgo_core::quick::{Grant, Trigger};
use flowgo_platform::windows::KeyboardFrame;
use std::{
    io,
    time::{Duration, Instant},
};

struct Preview {
    launcher: Launcher,
    prefs: Preferences,
    keyboard: KeyboardFrame,
    item: Target,
    intents: Vec<Intent>,
}

impl App for Preview {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let event = self.launcher.show_with_keyboard(
            ui,
            &self.prefs,
            std::mem::replace(&mut self.keyboard, KeyboardFrame::Idle),
            |query| Results {
                items: vec![self.item.clone()],
                exact_alias: self.prefs.aliases.contains_key(query),
                ..Default::default()
            },
        );
        if let Some(intent) = event {
            self.intents.push(intent);
        }
    }
}

struct Demo {
    app: Preview,
    ctx: Context,
    surface: Offscreen,
    start: Instant,
}

impl Demo {
    fn new(dark: bool, scale: f32, trigger: Trigger) -> io::Result<Self> {
        let mut app = applications().remove(0);
        app.program = r"D:\Samples\SynthTerm.exe".into();
        app.arguments.clear();
        app.target.destination = D::Program(app.program.clone());
        let mut prefs = Preferences::default();
        prefs
            .aliases
            .insert("vm".into(), vec![app.target.id.clone()]);
        let item = app.launch_target(&prefs);
        let target = prefs.quick_target("vm", &[app]).unwrap();
        prefs
            .quick_aliases
            .insert("vm".into(), Grant { target, trigger });
        let mut demo = Self {
            app: Preview {
                launcher: Launcher::default(),
                prefs,
                keyboard: KeyboardFrame::Idle,
                item,
                intents: vec![],
            },
            ctx: Context::new(palette(dark)),
            surface: Offscreen::new(flowgo_ui::WIDTH as f32, 212., scale)
                .map_err(|e| io::Error::other(e.to_string()))?,
            start: Instant::now(),
        };
        demo.app.launcher.resume(demo.start);
        for _ in 0..4 {
            demo.frame(0);
        }
        Ok(demo)
    }
    fn frame(&mut self, ms: u64) {
        self.ctx.input.time = Some(self.start + Duration::from_millis(ms));
        self.ctx.frame(&mut self.surface, &mut self.app);
    }
    fn type_at(&mut self, s: &str, ms: u64) {
        self.app.keyboard = KeyboardFrame::Direct(s.chars().count());
        self.ctx
            .input
            .shortcuts
            .extend(s.chars().map(Shortcut::new));
        self.ctx.input.text.push_str(s);
        self.frame(ms);
    }
    fn countdown(&mut self) {
        self.type_at("v", 10);
        self.type_at("m", 20);
        self.frame(120);
        self.frame(120);
        assert!(self.app.intents.is_empty());
        assert_eq!(self.app.launcher.query, "vm");
        assert_eq!(self.app.launcher.height(&self.app.prefs), 212);
    }
}

pub(super) fn render(dark: bool, scale: f32) -> io::Result<()> {
    let mut demo = Demo::new(dark, scale, Trigger::Delay(400))?;
    demo.countdown();
    save(&demo.surface, &format!("quick-launch-{}", scale * 100.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;

    #[test]
    fn argument_editing_keeps_the_scope_until_backspace_on_empty_text() -> io::Result<()> {
        for alias in ["gh", "vm"] {
            let mut d = Demo::new(false, 1., Trigger::Immediate)?;
            d.app.prefs.quick_aliases.clear();
            d.app
                .prefs
                .parameter_aliases
                .insert("vm".into(), d.app.item.id.clone());
            d.type_at(alias, 5);
            d.type_at(" ", 10);
            d.frame(15);
            assert_eq!(
                d.app.launcher.parameter_input(&d.app.prefs).unwrap().text,
                ""
            );
            d.type_at("x", 20);
            d.frame(25);
            assert_eq!(d.app.launcher.query, format!("{alias} x"));
            d.ctx.input.push_key(Key::Backspace);
            d.frame(30);
            assert_eq!(d.app.launcher.query, format!("{alias} "));
            d.ctx.input.push_key(Key::Backspace);
            d.frame(40);
            assert_eq!(d.app.launcher.query, alias);
            assert!(d.app.launcher.parameter_input(&d.app.prefs).is_none());
            d.type_at(" y", 50);
            d.frame(900);
            assert_eq!(d.app.launcher.query, format!("{alias} y"));
            assert!(d.app.intents.is_empty());
        }
        Ok(())
    }

    #[test]
    fn exact_direct_keypresses_emit_once_at_the_deadline_or_immediately() -> io::Result<()> {
        let mut demo = Demo::new(false, 1., Trigger::Delay(400))?;
        demo.countdown();
        demo.frame(419);
        assert!(demo.app.intents.is_empty());
        demo.frame(420);
        assert!(matches!(demo.app.intents.as_slice(), [Intent::Quick(_)]));
        demo.frame(1000);
        assert_eq!(demo.app.intents.len(), 1);
        let mut demo = Demo::new(false, 1., Trigger::Immediate)?;
        demo.type_at("vm", 10);
        assert!(matches!(demo.app.intents.as_slice(), [Intent::Quick(_)]));
        demo.frame(500);
        assert_eq!(demo.app.intents.len(), 1);
        Ok(())
    }

    #[test]
    fn late_unrelated_file_does_not_restart_or_cancel_a_direct_alias_countdown() -> io::Result<()> {
        let mut d = Demo::new(false, 1., Trigger::Delay(400))?;
        d.countdown();
        let mut items = d.app.launcher.results.items.clone();
        items.push(Target::new(
            "temporary:file:vm",
            "vm.txt",
            flowgo_core::Glyph::File,
            D::Document("vm.txt".into()),
            "",
        ));
        d.app.launcher.supplement(
            Results {
                items,
                exact_alias: true,
                ..Default::default()
            },
            None,
        );
        d.frame(419);
        assert!(d.app.intents.is_empty());
        d.frame(420);
        assert!(matches!(d.app.intents.as_slice(), [Intent::Quick(_)]));
        d.frame(900);
        assert_eq!(d.app.intents.len(), 1);
        Ok(())
    }

    #[test]
    fn interruptions_never_rearm_on_a_later_redraw() -> io::Result<()> {
        for case in 0..13 {
            let mut d = Demo::new(false, 1., Trigger::Delay(400))?;
            d.countdown();
            match case {
                0 => d.app.keyboard = KeyboardFrame::Interrupted,
                1 => d.type_at("x", 150),
                2 => d.ctx.input.push_key(Key::Down),
                3 => d.ctx.input.preedit.push('拼'),
                4 => d.app.prefs.quick_aliases.clear(),
                5 => d.app.launcher.results.items[0].id = "app:other".into(),
                6 => d.app.launcher.prefill("vm".into()),
                7 => {
                    d.app.launcher.suspend(d.start, true);
                    d.app.launcher.resume(d.start);
                }
                8 => d
                    .app
                    .prefs
                    .aliases
                    .get_mut("vm")
                    .unwrap()
                    .push("app:other".into()),
                9 => d.ctx.input.shortcuts.push(Shortcut::command('k')),
                10 => d.ctx.input.push_key(Key::Tab),
                11 => {
                    let results = std::mem::take(&mut d.app.launcher.results);
                    d.app.launcher.replace(results, true);
                }
                _ => d.app.launcher.selected = 1,
            }
            d.frame(170);
            d.frame(440);
            d.frame(900);
            assert!(
                !d.app.intents.iter().any(|v| matches!(v, Intent::Quick(_))),
                "case {case}"
            );
        }
        Ok(())
    }

    #[test]
    fn only_a_direct_prefix_can_arm_even_if_the_result_text_is_identical() -> io::Result<()> {
        for case in 0..10 {
            let mut d = Demo::new(false, 1., Trigger::Immediate)?;
            match case {
                0 => d.ctx.input.text.push_str("vm"),
                1 => {
                    d.ctx.input.shortcuts.push(Shortcut::command('v'));
                    d.ctx.input.text.push_str("vm");
                }
                2 => {
                    d.ctx.input.preedit.push('拼');
                    d.frame(1);
                    d.ctx.input.preedit.clear();
                    d.type_at("vm", 10);
                }
                3 => {
                    d.ctx.input.text.push('v');
                    d.frame(5);
                    d.type_at("m", 10);
                }
                4 => {
                    d.app.keyboard = KeyboardFrame::Interrupted;
                    d.ctx.input.text.push_str("vm");
                    d.ctx.input.shortcuts.extend(['v', 'm'].map(Shortcut::new));
                }
                5 => {
                    d.app
                        .prefs
                        .aliases
                        .insert("vms".into(), vec![d.app.item.id.clone()]);
                    d.type_at("vm", 10);
                }
                6 => {
                    d.ctx.input.text.push_str("vm");
                    d.app.keyboard = KeyboardFrame::Direct(2);
                    d.ctx.input.shortcuts.extend(['v', 'b'].map(Shortcut::new));
                }
                7 => d.type_at("vm -- x", 10),
                8 => {
                    d.app.launcher.prefill("vm".into());
                    d.app.launcher.replace(
                        Results {
                            items: vec![d.app.item.clone()],
                            exact_alias: true,
                            ..Default::default()
                        },
                        false,
                    );
                }
                _ => {
                    d.app
                        .prefs
                        .aliases
                        .get_mut("vm")
                        .unwrap()
                        .push("app:another".into());
                    d.app
                        .prefs
                        .alias_defaults
                        .insert("vm".into(), d.app.item.id.clone());
                    d.type_at("vm", 10);
                }
            }
            d.frame(20);
            d.frame(900);
            assert!(d.app.intents.is_empty(), "case {case}");
        }
        Ok(())
    }

    #[test]
    fn longer_alias_replaces_shorter_timer_and_stale_requests_fail() -> io::Result<()> {
        let mut d = Demo::new(false, 1., Trigger::Immediate)?;
        let mut shorter = d.app.prefs.quick_aliases["vm"].clone();
        shorter.trigger = Trigger::Delay(400);
        d.app
            .prefs
            .aliases
            .insert("v".into(), vec![d.app.item.id.clone()]);
        d.app.prefs.quick_aliases.insert("v".into(), shorter);
        d.type_at("v", 10);
        assert_eq!(d.app.launcher.height(&d.app.prefs), 212);
        d.type_at("m", 110);
        let [Intent::Quick(r)] = &d.app.intents[..] else {
            panic!("missing unique immediate action")
        };
        assert_eq!(r.name, "vm");
        let mut prefs = d.app.prefs.clone();
        prefs.quick_aliases.clear();
        assert!(!d.app.launcher.quick_current(&prefs, r));
        d.app.launcher.prefill("vm".into());
        assert!(!d.app.launcher.quick_current(&d.app.prefs, r));
        d.frame(920);
        assert_eq!(d.app.intents.len(), 1);
        Ok(())
    }

    #[test]
    fn escape_preserves_the_query_and_second_escape_clears_it() -> io::Result<()> {
        let mut demo = Demo::new(false, 1., Trigger::Delay(400))?;
        demo.countdown();
        demo.ctx.input.push_key(Key::Escape);
        demo.frame(130);
        demo.frame(500);
        assert!(demo.app.intents.is_empty());
        assert_eq!(demo.app.launcher.query, "vm");
        demo.ctx.input.push_key(Key::Escape);
        demo.frame(510);
        assert_eq!(demo.app.launcher.query, "");
        Ok(())
    }
}

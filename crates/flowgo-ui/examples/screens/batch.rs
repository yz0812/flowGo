use super::*;
use flowgo_actions::batch::{Operation, Phase};
use flowgo_ui::batch::Review;

pub(super) fn shortcut() -> Screens {
    let files = preview::files(true);
    let mut app = Screens::new("f 项目");
    app.launcher.results.items = (0..5)
        .map(|i| files.browser.hit(i).unwrap().as_target())
        .collect();
    app
}
pub(super) fn confirmation() -> Review {
    let files = preview::files(true);
    let mut plan = Review::new(
        Operation::Open,
        (0..3).map(|i| {
            let hit = files.browser.hit(i).unwrap();
            (hit.as_target(), Some(hit.clone()))
        }),
    )
    .unwrap();
    while plan.phase == Phase::Checking {
        plan.advance(|_, _| Ok(()), |_, _| panic!());
    }
    plan
}
fn show(
    name: &str,
    app: &mut impl App,
    dark: bool,
    scale: f32,
    w: f32,
    h: f32,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut ctx = Context::new(palette(dark));
    let mut surface = Offscreen::new(w, h, scale)?;
    for _ in 0..4 {
        ctx.frame(&mut surface, app);
    }
    save(&surface, &format!("{name}-{}", scale * 100.))?;
    Ok(())
}
pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let mut files = preview::files(true);
    files.browser.batch.rows.extend([1, 2, 4]);
    show("batch-files", &mut files, dark, scale, 1140., 720.)?;
    let mut app = shortcut();
    app.launcher.batch.rows.extend([0, 1]);
    app.launcher.selected = 2;
    show("batch-quick", &mut app, dark, scale, 720., 442.)?;
    app.launcher.batch.plan = Some(confirmation());
    show("batch-confirm", &mut app, dark, scale, 720., 442.)?;
    let plan = app.launcher.batch.plan.as_mut().unwrap();
    plan.confirm();
    let mut pos = 0;
    while plan.phase == Phase::Running {
        plan.advance(
            |_, _| {
                if pos == 1 {
                    Err("目标已变化")
                } else {
                    Ok(())
                }
            },
            |_, _| Ok(()),
        );
        pos += 1;
    }
    show("batch-report", &mut app, dark, scale, 720., 442.)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;
    use std::collections::BTreeSet;

    #[test]
    fn modifier_click_never_opens_and_shift_keyboard_extends_before_review() {
        let mut app = shortcut();
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(720., 442., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.command = true;
        click(&mut ctx, &mut surface, &mut app, 150., 125.);
        ctx.input.command = false;
        assert_eq!(app.intent, None);
        assert_eq!(app.launcher.batch.rows, BTreeSet::from([0]));
        ctx.input.shift = true;
        ctx.input.push_key(Key::Down);
        ctx.frame(&mut surface, &mut app);
        ctx.input.shift = false;
        assert_eq!(app.launcher.batch.rows, BTreeSet::from([0, 1]));
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent.take(), Some(Intent::Batch(Operation::Open)));
        app.launcher.batch.plan = Some(confirmation());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut app);
        assert!(app.launcher.batch.plan.is_none());
        assert!(app.launcher.batch.active());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut app);
        assert!(!app.launcher.batch.active());
        assert_eq!(app.launcher.query, "f 项目");
        assert_eq!(app.intent, None);
    }

    #[test]
    fn keyboard_select_all_stays_on_page_and_esc_keeps_query() {
        let mut files = preview::files(true);
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(1140., 720., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut files);
        }
        ctx.input.shortcuts.push(Shortcut::command('m'));
        ctx.frame(&mut surface, &mut files);
        assert_eq!(files.browser.batch.rows, BTreeSet::from([0]));
        ctx.input.push_shortcut(Shortcut::command('a'));
        ctx.frame(&mut surface, &mut files);
        assert_eq!(files.browser.batch.rows.len(), 5);
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut files);
        assert!(!files.browser.batch.active());
        assert_eq!(files.browser.request.input, "项目资料");
        let select_row = |i| {
            let name = files.browser.hit(i).unwrap().name();
            let label = if flowgo_ui::language::english() {
                format!("Select {name}")
            } else {
                format!("选择 {name}")
            };
            let tree = ctx.accessibility();
            let rect = tree
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (n.role() == cpui::accesskit::Role::CheckBox
                        && n.label() == Some(label.as_str()))
                    .then(|| n.bounds())
                    .flatten()
                })
                .expect("visible row checkbox");
            assert!(
                rect.x0 >= 0.
                    && rect.y0 >= 0.
                    && rect.x1 <= 1140.
                    && rect.y1 <= 720.
                    && rect.x1 > rect.x0
                    && rect.y1 > rect.y0
            );
            (
                (rect.x0 + rect.x1) as f32 / 2.,
                (rect.y0 + rect.y1) as f32 / 2.,
            )
        };
        let first = select_row(0);
        let second = select_row(1);
        assert!((second.1 - first.1 - 34.).abs() < 1.);
        click(&mut ctx, &mut surface, &mut files, first.0, first.1);
        assert_eq!(files.browser.batch.rows, BTreeSet::from([0]));
        click(&mut ctx, &mut surface, &mut files, second.0, second.1);
        assert_eq!(files.browser.batch.rows, BTreeSet::from([0, 1]));
    }
}

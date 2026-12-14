use super::*;
use flowgo_actions::batch::{Operation as BatchOp, Phase, Status as ItemStatus};
use flowgo_files::query::Hit;
use flowgo_ui::batch::{Review, Selection};
use std::time::Duration;

impl Desktop {
    fn selection(&mut self, quick: bool) -> &mut Selection {
        if quick {
            &mut self.launcher.batch
        } else {
            &mut self.file_ops.browser.batch
        }
    }
    pub(super) fn start_batch(&mut self, quick: bool, op: BatchOp) -> Result<(), String> {
        self.current_folder(quick)?;
        let mut frozen = vec![];
        let missing = tr("目标已变化，请重新选择。");
        if quick {
            for &index in &self.launcher.batch.rows {
                let target = self.launcher.results.items.get(index).ok_or(missing)?;
                let hit = if target.id.starts_with("temporary:file:") {
                    let page = self.file_ops.quick.as_ref().ok_or(missing)?;
                    Some(
                        page.items
                            .iter()
                            .find(|h| Some(h.path.as_path()) == target.destination.path())
                            .ok_or(missing)?
                            .clone(),
                    )
                } else {
                    None
                };
                frozen.push((target.clone(), hit));
            }
        } else {
            let browser = &self.file_ops.browser;
            for &index in &browser.batch.rows {
                let hit = browser.hit(index).ok_or(missing)?;
                frozen.push((hit.as_target(), Some(hit.clone())));
            }
        }
        let plan = Review::new(op, frozen).ok_or(tr("所选项目不支持这项批量操作。"))?;
        self.selection(quick).plan = Some(plan);
        Ok(())
    }

    fn verify_batch(
        &self,
        quick: bool,
        op: BatchOp,
        target: &Target,
        snapshot: &Option<Hit>,
    ) -> Result<(), &'static str> {
        if !op.supports_many(target) {
            return Err("不支持此操作");
        }
        if let Some(hit) = snapshot {
            self.current_folder(quick).map_err(|_| "目录身份已变化")?;
            if hit.as_target() != *target
                || !self.prefs.files.enabled
                || self.prefs.files.excludes(&hit.path)
                || !self
                    .prefs
                    .files
                    .roots
                    .iter()
                    .any(|r| r.identity == hit.root && hit.path.starts_with(&r.path))
            {
                return Err("目录授权已变化");
            }
            return self.files.verify_hit(hit).map_err(|_| "已变化或无法访问");
        }
        if target.id.starts_with("temporary:directory:") {
            return files::verify_directory_target(
                &self.prefs,
                &self.launcher.effective_query(),
                target,
            )
            .map_err(|_| "目录身份已变化");
        }
        if !target.persistent() || self.catalog.get(&target.id) != Some(target) {
            return Err("目标已失效");
        }
        if op == BatchOp::Favorite
            && (self.read_only || self.prefs.private || self.prefs.favorite(&target.id))
        {
            return Err(if self.prefs.favorite(&target.id) {
                "已在收藏中"
            } else {
                "当前模式不可保存"
            });
        }
        if let Some(profile) = self.prefs.launch_profiles.get(&target.id) {
            let app = self.profile_app(profile).map_err(|_| "配置已变化")?;
            if target.destination.path() != Some(app.program.as_path()) {
                return Err("应用路径已变化");
            }
            return flowgo_providers::verify(&app.target).map_err(|_| "应用已失效");
        }
        self.check_display(target, now())
            .map_err(|_| "应用已不可用")?;
        self.check_app_source(target)
            .map_err(|_| "应用来源已变化")?;
        flowgo_providers::verify(target).map_err(|_| "目标已变化")
    }

    pub(super) fn advance_batch(&mut self, ui: &mut Ui<'_>, quick: bool) {
        let Some(mut plan) = self.selection(quick).plan.take() else {
            return;
        };
        let phase = plan.phase;
        let op = plan.op;
        if matches!(phase, Phase::Checking | Phase::Running) {
            // Yield between launches, including when one application takes
            // focus. A cancelled plan cannot enter this loop again.
            let start = Instant::now();
            while plan.phase == phase {
                plan.advance(
                    |t, hit| self.verify_batch(quick, op, t, hit),
                    |operation, target| {
                        if operation == BatchOp::Open {
                            perform(target, Action::Open, &[])
                                .map_err(|_| "打开失败，请检查关联")?;
                        }
                        Ok(())
                    },
                );
                if (phase == Phase::Running && op == BatchOp::Open)
                    || start.elapsed() >= Duration::from_millis(5)
                {
                    break;
                }
            }
            if phase == Phase::Running && plan.phase == Phase::Done && op != BatchOp::Open {
                self.finish_batch(ui, quick, &mut plan);
            }
            if plan.phase == Phase::Running && op == BatchOp::Open {
                ui.request_repaint_after(Duration::from_millis(90));
            } else {
                ui.request_repaint();
            }
        }
        self.selection(quick).plan = Some(plan);
    }

    fn finish_batch(&mut self, ui: &mut Ui<'_>, quick: bool, plan: &mut Review) {
        let mut paths = Vec::new();
        let mut prefs = self.prefs.clone();
        for item in &mut plan.items {
            if item.status != ItemStatus::Prepared {
                continue;
            }
            if let Err(e) = self.verify_batch(quick, plan.op, &item.target, &item.snapshot) {
                item.status = ItemStatus::Skipped(e);
                continue;
            }
            item.status = ItemStatus::Success;
            match plan.op {
                BatchOp::CopyPaths => {
                    if let Some(path) = item.target.destination.path().and_then(|p| p.to_str()) {
                        paths.push(path.to_owned());
                    } else {
                        item.status = ItemStatus::Skipped("无法表示此路径");
                    }
                }
                BatchOp::Favorite => prefs.favorites.push(item.target.id.clone()),
                BatchOp::Open => unreachable!(),
            }
        }
        if !paths.is_empty() {
            ui.copy_text(paths.join("\r\n"));
        }
        if plan.op == BatchOp::Favorite
            && self.prefs.favorites != prefs.favorites
            && self.commit(prefs).is_err()
        {
            for item in &mut plan.items {
                if item.status == ItemStatus::Success {
                    item.status = ItemStatus::Failed("保存收藏失败");
                }
            }
        }
    }
}

use super::*;
use flowgo_core::portable::DisplayProfile;
use flowgo_storage::portable::DisplayReview;
use flowgo_ui::settings::DisplayAction;

#[derive(Default)]
pub(super) struct Session {
    jobs: Generation,
    review: Option<(DisplayReview, DisplayProfile)>,
}

pub(super) enum ResultPage {
    Inspect(DisplayReview, DisplayProfile),
    Apply(DisplayProfile, DisplayProfile),
    Saved,
}

impl Desktop {
    pub(super) fn leave_display(&mut self) {
        self.display.jobs.cancel();
        self.display.review = None;
        self.settings.finish_display(None);
    }

    pub(super) fn request_display(&mut self, action: DisplayAction) {
        if action == DisplayAction::Cancel {
            self.leave_display();
            return;
        }
        if self.read_only || !self.settings.version_open() {
            self.leave_display();
            return;
        }
        self.leave_update();
        if self.settings.draft != self.prefs {
            self.leave_display();
            self.settings
                .finish_display(Some(Err(tr("请先保存本机设置，再选择便携目录。").into())));
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let selection = self.display.review.take();
        let ticket = self.display.jobs.begin();
        let local = DisplayProfile::from(&self.prefs);
        let portable = self.settings.portable;
        self.settings
            .finish_display(Some(Ok(tr("正在核对显示设置和目录…").into())));
        let started = thread::Builder::new()
            .name("display-profile".into())
            .spawn(move || {
                let stale = || io::Error::from(io::ErrorKind::InvalidData);
                let result = (|| {
                    if !ticket.current() {
                        return Err(stale());
                    }
                    match action {
                        DisplayAction::Inspect(path) => {
                            Ok(ResultPage::Inspect(DisplayReview::inspect(&path)?, local))
                        }
                        DisplayAction::ProgramDirectory if portable => {
                            let exe = std::env::current_exe()?;
                            Ok(ResultPage::Inspect(
                                DisplayReview::inspect(exe.parent().ok_or_else(stale)?)?,
                                local,
                            ))
                        }
                        DisplayAction::Save | DisplayAction::Apply => {
                            let (review, expected) = selection.ok_or_else(stale)?;
                            if expected != local {
                                return Err(stale());
                            }
                            if action == DisplayAction::Apply {
                                Ok(ResultPage::Apply(review.load()?, local))
                            } else {
                                review.save_if(local, || ticket.current())?;
                                Ok(ResultPage::Saved)
                            }
                        }
                        _ => Err(stale()),
                    }
                })();
                port.send(Message::Display(ticket, result));
            });
        if started.is_err() {
            self.settings
                .finish_display(Some(Err(tr("无法开始检查，请稍后重试。").into())));
        }
    }

    pub(super) fn display_answer(&mut self, result: io::Result<ResultPage>) {
        if self.read_only || !self.settings.version_open() {
            self.leave_display();
            return;
        }
        let current = DisplayProfile::from(&self.prefs);
        let valid = self.settings.draft == self.prefs;
        let notice = match result {
            Ok(ResultPage::Inspect(review, local)) if local == current && valid => {
                self.settings
                    .review_display(review.path().to_owned(), review.display());
                self.display.review = Some((review, local));
                return;
            }
            Ok(ResultPage::Apply(value, local)) if local == current && valid => {
                let mut candidate = self.prefs.clone();
                value.apply(&mut candidate);
                self.commit(candidate)
                    .map(|_| tr("已应用三项显示设置。").into())
            }
            Ok(ResultPage::Saved) => {
                Ok(tr("已保存 display-profile.json，仅包含三项显示设置。").into())
            }
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                Err(tr("显示文件版本不受支持，原文件已保留。").into())
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                Err(tr("目录不可写或包含不受支持的链接，请选择其他目录。").into())
            }
            _ => Err(tr("文件无效、介质不可用或设置已变化。请重新选择目录并核对。").into()),
        };
        self.settings.finish_display(Some(notice));
    }
}

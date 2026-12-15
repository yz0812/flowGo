use super::*;

pub(in crate::desktop::studio) struct Review {
    key: String,
    remote: Version,
    local: Option<Profile>,
    local_head: Option<String>,
    base: Option<Profile>,
    choices: BTreeMap<String, bool>,
    replace: bool,
}

fn local(slot: &str, profiles: &BTreeMap<String, Profile>, active: &Profile) -> Option<Profile> {
    if slot.is_empty() {
        Some(active.clone())
    } else {
        profiles.get(slot).cloned()
    }
}

impl Folder {
    // Follow verified links in both directions. Missing or pruned history
    // falls back to manual review, never to an unrelated local snapshot.
    fn common(
        &self,
        slot: &str,
        local: Option<String>,
        remote: String,
        t: &Ticket,
    ) -> Option<Profile> {
        let mut chain = std::collections::BTreeSet::new();
        let mut cursor = local;
        for _ in 0..32 {
            let Some(key) = cursor else { break };
            if !t.current() || !chain.insert(key.clone()) {
                break;
            }
            let Ok(v) = self.read(&key) else { break };
            if v.slot != slot {
                return None;
            }
            cursor = v.parent;
        }
        let mut key = remote;
        for _ in 0..32 {
            if !t.current() {
                return None;
            }
            let v = self.read(&key).ok()?;
            if v.slot != slot {
                return None;
            }
            if chain.contains(&key) {
                return v.change.profile().cloned();
            }
            key = v.parent?;
        }
        None
    }

    pub(super) fn prepare(
        &self,
        key: String,
        active: Profile,
        profiles: BTreeMap<String, Profile>,
        heads: BTreeMap<String, Head>,
        legacy: Option<Profile>,
        t: &Ticket,
    ) -> R<Review> {
        let _pin = self.pin().map_err(ioerr)?;
        let remote = self.read(&key)?;
        let local_head = heads.get(&remote.slot).map(|h| h.key.clone());
        let base = if local_head.is_none() && !key.starts_with("sync-") {
            legacy
        } else {
            self.common(&remote.slot, local_head.clone(), key.clone(), t)
        };
        if !t.current() {
            return Err(bad());
        }
        let local = local(&remote.slot, &profiles, &active);
        Ok(Review {
            key,
            remote,
            local,
            local_head,
            base,
            choices: BTreeMap::new(),
            replace: false,
        })
    }
}
enum Decision {
    Wait,
    Cancel,
    Apply(Option<Profile>),
}

impl Review {
    fn decision(&mut self, ui: &mut Ui<'_>) -> R<Decision> {
        ui.text(format!(
            "{} · {}",
            label(&self.remote.slot),
            short(&self.key)
        ))
        .font_semibold();
        if button(ui, "取消合并", "Cancel merge") {
            return Ok(Decision::Cancel);
        }
        let Some(remote) = self.remote.change.profile() else {
            if let Some(p) = &self.local {
                hint(
                    ui,
                    &format!(
                        "{}\n{p:?}",
                        l(
                            "收到删除标记。确认后将此命名方案移到独立备份，当前显示设置不变。",
                            "Deletion requested. Confirmation moves this named profile to a backup without changing the active appearance."
                        )
                    ),
                );
                if self.base.as_ref() != Some(p) {
                    hint(
                        ui,
                        l(
                            "本机有不同的改动或无法核对共同版本。",
                            "Local profile diverged or the common version is unavailable.",
                        ),
                    );
                }
            } else {
                hint(
                    ui,
                    l(
                        "本机没有同名方案，可仅记录此删除标记。",
                        "No local profile with this name. Only the deletion marker will be recorded.",
                    ),
                );
            }
            return Ok(
                if button(ui, "确认接收删除标记", "Accept deletion marker") {
                    Decision::Apply(None)
                } else {
                    Decision::Wait
                },
            );
        };
        let restoring = self.local.is_none() && self.local_head.is_some();
        let mut result = remote.clone();
        if let Some(local) = &self.local {
            if self.base.is_none() {
                hint(
                    ui,
                    l(
                        "未找到共同版本，差异逐项确认，默认保留本机值。",
                        "No common version. Review differences individually. Local values are kept by default.",
                    ),
                );
            } else {
                hint(
                    ui,
                    l(
                        "已找到共同版本。自动合并单方改动，冲突默认保留本机值。",
                        "Common version found. One-sided edits merge automatically. Conflicts default to local values.",
                    ),
                );
            }
            ui.checkbox(
                &mut self.replace,
                l("完整采用所选版本", "Use the entire selected version"),
            );
            if !self.replace {
                result = local.clone();
                macro_rules! merge {
                    ($zh:literal, $en:literal, $field:ident $(.$sub:ident)*)=>{{
                        let a=&local.$field$(.$sub)*;
                        let b=&remote.$field$(.$sub)*;
                        let base=self.base.as_ref().map(|v|&v.$field$(.$sub)*);
                        if a!=b {
                            let key=stringify!($field$(.$sub)*);
                            let field=l($zh,$en);
                            let use_remote=if base==Some(a){
                                hint(ui,&format!("{} · {field} · {a:?} → {b:?}",l("采用同步值","Use incoming")));
                                true
                            }else if base==Some(b){
                                hint(ui,&format!("{} · {field} · {a:?}",l("保留本机","Keep local")));
                                false
                            }else{
                                let choice=self.choices.entry(key.into()).or_default();
                                ui.checkbox(choice,format!("{} · {field} · {a:?} → {b:?}",l("冲突，勾选采用同步值","Conflict, check to use incoming")));
                                *choice
                            };
                            if use_remote{result.$field$(.$sub)* = b.clone();}
                        }
                    }};
                }
                merge!("明暗模式", "Appearance", display.appearance);
                merge!("首页", "Home", display.home);
                merge!("失焦隐藏", "Hide on blur", display.hide_on_blur);
                merge!("主题色", "Accent", accent);
                merge!("语言", "Language", language);
                merge!("西文字体", "Latin font", layout.style.latin);
                merge!("中文字体", "Chinese font", layout.style.cjk);
                merge!("等宽字体", "Monospace font", layout.style.mono);
                merge!("输入字号", "Input size", layout.style.input_size);
                merge!("标题字号", "Title size", layout.style.title_size);
                merge!("字重", "Weight", layout.style.weight);
                merge!("路径等宽", "Monospace paths", layout.style.mono_paths);
                merge!("圆角", "Radius", layout.style.radius);
                merge!("图标符号", "Symbols", layout.icons);
                merge!("底色", "Backdrop", layout.backdrop);
                merge!("列数", "Columns", layout.columns);
                merge!("最近使用数量", "Recent items", layout.recent);
                merge!("常用项", "Frequent items", layout.frequent);
                merge!("隐藏收藏", "Hide favorites", layout.hide_favorites);
                merge!("不显示历史", "Hide history", layout.no_history);
            }
            hint(
                ui,
                l("确认后保留双方原始方案。", "Both originals will be kept."),
            );
        } else if restoring {
            hint(
                ui,
                l(
                    "本机曾同步过此方案，目前已不存在。确认后将从所选版本恢复，当前显示设置不变。",
                    "This previously synced profile is missing locally. Restoring the selected version leaves the active appearance unchanged.",
                ),
            );
        } else {
            hint(
                ui,
                l(
                    "将新增本机命名方案，不改变当前显示设置。",
                    "Adds a local named profile without changing the active appearance.",
                ),
            );
        }
        result.validate()?;
        hint(ui, &format!("{result:?}"));
        let apply = if self.remote.slot.is_empty() {
            button(ui, "确认合并并应用", "Merge and apply")
        } else if restoring {
            button(ui, "确认恢复命名方案", "Restore named profile")
        } else {
            button(ui, "确认保存命名方案", "Save named profile")
        };
        Ok(if apply {
            Decision::Apply(Some(result))
        } else {
            Decision::Wait
        })
    }
    fn commit(
        &self,
        folder: &Folder,
        s: &mut Studio,
        d: &mut Desktop,
        result: Option<Profile>,
    ) -> R<()> {
        let _pin = folder.pin().map_err(ioerr)?;
        let slot = &self.remote.slot;
        let verified = folder.read(&self.key)?;
        if &verified.slot != slot
            || verified.change != self.remote.change
            || s.data.sync_log.waiting(&folder.id, slot)
            || self.local_head.as_ref() != s.data.sync_log.head(&folder.id, slot).map(|h| &h.key)
            || self.local != local(slot, &s.data.profiles, &Profile::snapshot(&d.prefs))
        {
            return Err(l(
                "目录、方案或队列已变化，请重新选择。",
                "Folder, profile or queue changed. Select again.",
            )
            .into());
        }
        let head = verified.head(self.key.clone())?;
        let backups = |data: &mut Data| {
            if let Some(old) = &self.local {
                let suffix = flowgo_core::diagnostics::Operation::begin().id();
                data.profiles.insert(format!("local-{suffix}"), old.clone());
                if let Some(remote) = verified.change.profile() {
                    data.profiles
                        .insert(format!("remote-{suffix}"), remote.clone());
                }
            }
        };
        let mark = |data: &mut Data| {
            data.sync_log
                .heads
                .entry(folder.id.clone())
                .or_default()
                .insert(slot.clone(), head);
            if slot.is_empty() {
                data.sync_bases.remove(&folder.id);
            }
        };
        if slot.is_empty() {
            // Save the two originals before touching the independent settings
            // store. Never advance the head if applying those settings failed.
            let active = result.ok_or_else(bad)?;
            s.save_silent(d, backups)?;
            active.apply(d)?;
            s.save_silent(d, mark).map_err(|_| {
                l(
                    "已应用且保留原件，基线保存失败。请重新选择版本核对。",
                    "Applied and backed up, but the baseline could not be saved. Review again.",
                )
                .to_owned()
            })?;
            s.profile = None;
            s.editor = Default::default();
        } else {
            s.save_silent(d, |data| {
                backups(data);
                if let Some(value) = result {
                    data.profiles.insert(slot.clone(), value);
                } else {
                    data.profiles.remove(slot);
                }
                mark(data);
            })?;
        }
        Ok(())
    }
}

impl SyncSession {
    pub(super) fn review_ui(&mut self, s: &mut Studio, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        let Some(review) = self.review.as_mut() else {
            return Ok(());
        };
        let slot = &review.remote.slot;
        if s.data.sync_log.waiting(&self.folder.id, slot)
            || review.local_head.as_ref()
                != s.data.sync_log.head(&self.folder.id, slot).map(|h| &h.key)
            || review.local != local(slot, &s.data.profiles, &Profile::snapshot(&d.prefs))
        {
            self.review = None;
            return Err(l(
                "本机版本已变化或仍有待发项，请处理后重新选择。",
                "Local version changed or pending. Resolve the queue and select again.",
            )
            .into());
        }
        match review.decision(ui)? {
            Decision::Wait => (),
            Decision::Cancel => self.review = None,
            Decision::Apply(result) => {
                let review = self.review.take().ok_or_else(bad)?;
                review.commit(&self.folder, s, d, result)?;
                s.notice = l(
                    "已确认同步版本。其他设备仍需单独确认。",
                    "Version accepted locally. Other devices require separate approval.",
                )
                .into();
            }
        }
        Ok(())
    }
}

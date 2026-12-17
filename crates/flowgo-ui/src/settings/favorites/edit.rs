use super::*;

pub(super) struct Edit {
    id: String,
    value: Label,
    repair: bool,
    search: String,
    candidate: Option<(String, String)>,
    error: Option<&'static str>,
}
impl Edit {
    pub(super) fn new(id: String, p: &Preferences, repair: bool) -> Self {
        Self {
            value: p.collection.labels.get(&id).cloned().unwrap_or_default(),
            id,
            repair,
            search: String::new(),
            candidate: None,
            error: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        p: &mut Preferences,
        s: &Status<'_>,
        close: &mut bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut event = None;
        let old = caption(s, &self.id);
        let missing = old.is_none();
        let submit = ui.input().preedit.is_empty() && ui.take_key(cpui::Key::Enter);
        ui.key("favorite-editor",|ui|{
            ui.scroll().fill().children(|ui|{
                ui.column().w_fill().p(22).gap(14).children(|ui|{
                    group(ui,if self.repair {tr("失效收藏重选本机目标")}else{tr("编辑收藏")},|ui|{
                        ui.column().w_fill().p(18).gap(14).children(|ui|{
                            ui.text(if missing {tr("目标不可用或来源未启用")} else {tr("当前可用")}).text_color(if missing {t.danger}else{crate::accent_text(t)}).text_size(12);
                            ui.text(language::favorite_original(old.unwrap_or(&self.id))).w_fill().truncate().font_semibold();
                            if let Some(path)=location(s,&self.id){
                                ui.text(&path).mono().text_size(12).muted().w_fill().truncate();
                            }
                            if let Some(e)=self.error {ui.text(tr(e)).text_color(t.danger).w_fill();}
                            if self.repair {
                                if !missing {
                                    ui.text(tr("原目标已恢复，可直接返回。")).text_color(crate::accent_text(t));
                                }else if let Some((id,title))=&self.candidate{
                                    ui.text(tr("请确认替换目标。仅保留此收藏的显示名、位置与分类，不迁移别名或启动参数。")).w_fill().line_clamp(3);
                                    ui.text(title).font_semibold().w_fill().truncate();
                                    ui.text(location(s,id).as_deref().unwrap_or(id)).mono().text_size(12).w_fill().line_clamp(3);
                                    if ui.button(tr("确认替换")).primary().disabled(s.read_only).clicked(){
                                        event=Some(SettingEvent::ReplaceFavorite(self.id.clone(),id.clone(),title.clone()));
                                    }
                                    if ui.button(tr("重新选择")).outline().clicked(){self.candidate=None;}
                                }else{
                                    ui.text_input(&mut self.search).placeholder(tr("按原名筛选可用本机目标")).aria_label(tr("筛选替换目标")).icon(Icon::Search).w_fill();
                                    let term=self.search.trim().to_lowercase();
                                    let mut count=0;
                                    for (id,title) in s.programs.iter().filter(|(id,name)| !p.favorite(id) && !id.starts_with("temporary:") && name.to_lowercase().contains(&term)).take(30){
                                        count+=1;
                                        ui.key(id,|ui|{
                                            let path=location(s,id);
                                            settings_row(ui,title,path.as_deref().unwrap_or(id),52,|ui|{
                                                if ui.button(tr("选择")).small().outline().disabled(s.read_only).clicked(){
                                                    self.candidate=Some((id.clone(),title.clone()));
                                                }
                                            });
                                        });
                                    }
                                    if count==0 {ui.text(tr("没有匹配的可用目标。")).muted();}
                                    if count==30 {ui.text(tr("仅显示前 30 项，可继续输入名称。")).muted();}
                                }
                            }else{
                                ui.text(tr("收藏显示名（留空跟随目标）")).font_semibold().text_size(13);
                                ui.row().w_fill().items_center().gap(8).children(|ui|{
                                    ui.text_input(&mut self.value.name).w_fill().max_length(64).aria_label(tr("收藏显示名")).placeholder(old.unwrap_or(tr("自定义名称"))).autofocus().disabled(s.read_only);
                                    if ui.button(tr("恢复原名称")).outline().disabled(s.read_only).clicked(){self.value.name.clear();}
                                });
                                ui.text(tr("所属分类")).font_semibold().text_size(13);
                                let choices = std::iter::once((String::new(), tr("默认")))
                                    .chain(p.collection.groups.iter().map(|g| (g.clone(), language::favorite_category(g))))
                                    .collect::<Vec<_>>();
                                ui.select(&mut self.value.category,&choices).aria_label(tr("所属分类")).w_fill().disabled(s.read_only);
                                ui.text(tr("仅改变收藏显示和搜索名称，不修改原程序或磁盘文件。")).text_size(12).muted().w_fill();
                            }
                            ui.row().w_fill().items_center().gap(10).children(|ui|{
                                ui.spacer();
                                if ui.button(tr("取消")).outline().clicked(){*close=true;}
                                if !self.repair && (ui.button(tr("保存收藏")).primary().disabled(s.read_only).clicked() || submit) && !s.read_only {
                                    match p.label_favorite(&self.id,&self.value.name,&self.value.category) {
                                        Ok(())=>*close=true,
                                        Err(e)=>self.error=Some(e)
                                    }
                                }
                            });
                        });
                    });
                });
            });
        });
        event
    }
}

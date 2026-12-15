//! PNGs are decoded in memory. Only the twelve launcher glyph names can be
//! replaced, never labels, actions, paths or individual application IDs.
use super::*;
use flowgo_ui::launcher::{ICON_SLOTS, IconPack};
use image::{ImageFormat, ImageReader, Limits};
use std::io::Cursor;

type Assets = BTreeMap<String, Artwork>;

pub(super) fn known(name: &str) -> bool {
    ICON_SLOTS.iter().any(|(_, key)| *key == name)
}

pub(super) fn png(bytes: &[u8], icon: bool) -> R<Artwork> {
    bitmap(bytes, icon, ImageFormat::Png)
}
fn bitmap(bytes: &[u8], icon: bool, format: ImageFormat) -> R<Artwork> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(if icon { 512 } else { 480 });
    limits.max_image_height = Some(if icon { 512 } else { 320 });
    limits.max_alloc = Some(8 << 20);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|_| bad())?;
    if icon {
        if image.width() != image.height() || image.width() < 16 {
            return Err(l(
                "图标须为 16～512 像素的正方形图片。",
                "Use a square icon, 16 to 512 pixels.",
            )
            .into());
        }
        if image.width() > 64 {
            image = image.thumbnail_exact(64, 64);
        }
    }
    let width = image.width();
    let height = image.height();
    let mut rgba = image.into_rgba8().into_raw();
    if icon {
        if !rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
            return Err(bad());
        }
    } else {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = pixel[3].min(60);
        }
    }
    Ok(Artwork {
        width,
        height,
        rgba,
    })
}

fn decode(assets: &Assets) -> R<IconPack> {
    assets
        .iter()
        .map(|(name, art)| {
            if !known(name) || art.width != art.height || !(16..=64).contains(&art.width) {
                return Err(bad());
            }
            Ok((name.clone(), art.decode().ok_or_else(bad)?))
        })
        .collect()
}

#[derive(Default)]
pub(in crate::desktop::studio) struct Icons {
    pub(in crate::desktop::studio) path: String,
    index: usize,
    draft: Option<(Assets, IconPack)>,
}
impl Icons {
    pub(in crate::desktop::studio) fn replace(
        &mut self,
        original: String,
        slot: &str,
        art: Artwork,
        current: &Assets,
    ) -> R<()> {
        if self.path != original || ICON_SLOTS[self.index].1 != slot {
            return Err(bad());
        }
        let mut draft = self.draft.as_ref().map_or(current, |(set, _)| set).clone();
        draft.insert(slot.into(), art);
        self.load(draft)
    }
    pub(super) fn load(&mut self, assets: Assets) -> R<()> {
        let pack = decode(&assets)?;
        self.draft = Some((assets, pack));
        Ok(())
    }
    pub(super) fn preview<'a>(&'a self, launcher: &'a Launcher) -> &'a IconPack {
        self.draft
            .as_ref()
            .map_or(&launcher.icons, |(_, pack)| pack)
    }
}

impl Studio {
    pub(in crate::desktop) fn icon_pack(&self) -> IconPack {
        decode(&self.data.images).unwrap_or_default()
    }

    pub(super) fn icon_editor(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.text(l("启动器图标", "Launcher icons")).font_semibold();
        hint(
            ui,
            l(
                "支持本机 PNG、ICO、静态 SVG 和 EXE 图标。图片优先于字符，高对比度和隐私模式下停用自定义图片。",
                "Choose a local PNG, ICO, static SVG or EXE icon. Images take priority over symbols. Disabled in high contrast and private mode.",
            ),
        );
        let names = [
            l("应用", "Apps"),
            l("文件夹", "Folders"),
            l("文件", "Files"),
            l("网页", "Web"),
            l("终端", "Terminal"),
            l("设置", "Settings"),
            l("搜索", "Search"),
            l("计算器", "Calculator"),
            l("下载", "Downloads"),
            l("调色板", "Palette"),
            l("剪刀", "Scissors"),
            l("编辑", "Edit"),
        ];
        let state = &mut self.icon_editor;
        for start in [0, 6] {
            ui.row().gap(6).w_fill().children(|ui| {
                for (index, label) in names.iter().enumerate().skip(start).take(6) {
                    let key = ICON_SLOTS[index].1;
                    ui.column().w_fill().gap(4).center().children(|ui| {
                        if let Some(image) = state.preview(&d.launcher).get(key) {
                            ui.image(image).size(32, 32);
                        } else {
                            ui.text("—").line_height(32).muted();
                        }
                        let b = ui.button(*label).small().w_fill();
                        if (if state.index == index {
                            b.primary()
                        } else {
                            b.outline()
                        })
                        .clicked()
                        {
                            state.index = index;
                        }
                    });
                }
            });
        }
        let slot = ICON_SLOTS[state.index].1;
        field(ui, l("本机图标路径", "Local icon path"), &mut state.path);
        if button(ui, "预览替换所选图标", "Preview replacement") {
            let path = PathBuf::from(&state.path);
            let original = state.path.clone();
            self.task.start(move |ticket| {
                let ext = path
                    .extension()
                    .and_then(|v| v.to_str())
                    .ok_or_else(bad)?
                    .to_ascii_lowercase();
                let art = match ext.as_str() {
                    "svg" => Artwork {
                        width: 64,
                        height: 64,
                        rgba: flowgo_files::worker::svg_icon(&read(&path, 256 << 10)?, &ticket)
                            .map_err(ioerr)?,
                    },
                    "ico" => bitmap(&read(&path, 1 << 20)?, true, ImageFormat::Ico)?,
                    "exe" => {
                        let icon = windows::program_icon(&path).map_err(ioerr)?;
                        Artwork {
                            width: icon.width,
                            height: icon.height,
                            rgba: icon.rgba,
                        }
                    }
                    "png" => png(&read(&path, 1 << 20)?, true)?,
                    _ => return Err(bad()),
                };
                Ok(Answer::Icon(original, slot, art))
            })?;
        }
        if state.preview(&d.launcher).contains_key(slot)
            && button(ui, "恢复所选内置图标", "Restore this built-in icon")
        {
            let mut draft = state
                .draft
                .as_ref()
                .map_or(&self.data.images, |(set, _)| set)
                .clone();
            draft.remove(slot);
            state.load(draft)?;
        }
        if !state.preview(&d.launcher).is_empty()
            && button(ui, "预览恢复全部内置图标", "Preview built-in icons")
        {
            state.load(Assets::new())?;
        }
        if let Some((assets, _)) = &state.draft {
            hint(
                ui,
                l(
                    "上方为图标草稿。应用会替换当前整套 PNG 图标，未列出的类型使用字符或内置图标。",
                    "Preview only. Applying replaces all PNGs. Other categories use symbols or built-in icons.",
                ),
            );
            if button(ui, "应用整套图标", "Apply icon set") {
                let assets = assets.clone();
                self.save(d, |s| s.images = assets)?;
                d.launcher.icons = self.icon_pack();
                self.icon_editor = Default::default();
            } else if button(ui, "放弃图标草稿", "Discard icon changes") {
                self.icon_editor = Default::default();
            }
        }
        Ok(())
    }
}

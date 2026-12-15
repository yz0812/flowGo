use super::*;
use image::{ImageFormat, RgbaImage};
use std::io::Cursor;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    author: String,
    version: u32,
    api: u32,
}
fn rgba(a: &Artwork) -> R<RgbaImage> {
    RgbaImage::from_raw(a.width, a.height, a.rgba.clone()).ok_or_else(bad)
}
pub(super) fn blur(a: &Artwork) -> R<Artwork> {
    let pixels = image::imageops::blur(&rgba(a)?, 2.5);
    Ok(Artwork {
        width: pixels.width(),
        height: pixels.height(),
        rgba: pixels.into_raw(),
    })
}
pub(super) fn write(
    path: &Path,
    name: &str,
    p: &Profile,
    a: Option<&Artwork>,
    icons: &BTreeMap<String, Artwork>,
) -> R<()> {
    if !name_ok(name) {
        return Err(bad());
    }
    p.validate()?;
    let manifest = Manifest {
        id: format!("theme-{:x}", Sha256::digest(name.as_bytes())),
        name: name.into(),
        author: "local".into(),
        version: 1,
        api: if icons.is_empty() && p.layout.style == Default::default() {
            1
        } else {
            2
        },
    };
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    archive
        .start_file("manifest.json", opts)
        .map_err(|_| bad())?;
    serde_json::to_writer(&mut archive, &manifest).map_err(|_| bad())?;
    archive.start_file("theme.json", opts).map_err(|_| bad())?;
    serde_json::to_writer(&mut archive, p).map_err(|_| bad())?;
    if let Some(img) = a {
        let mut png = Cursor::new(Vec::new());
        rgba(img)?
            .write_to(&mut png, ImageFormat::Png)
            .map_err(|_| bad())?;
        archive
            .start_file("background.png", opts)
            .map_err(|_| bad())?;
        archive.write_all(&png.into_inner()).map_err(ioerr)?;
    }
    for (key, icon) in icons {
        if !icons::known(key) || icon.width != icon.height || !(16..=64).contains(&icon.width) {
            return Err(bad());
        }
        let mut png = Cursor::new(Vec::new());
        rgba(icon)?
            .write_to(&mut png, ImageFormat::Png)
            .map_err(|_| bad())?;
        archive
            .start_file(format!("icons/{key}.png"), opts)
            .map_err(|_| bad())?;
        archive.write_all(&png.into_inner()).map_err(ioerr)?;
    }
    let data = archive.finish().map_err(|_| bad())?.into_inner();
    if data.len() > 2 << 20 {
        return Err(bad());
    }
    create(path, "flowtheme", &data)
}
pub(in crate::desktop::studio) struct Bundle {
    pub meta: String,
    pub profile: Profile,
    pub background: Option<Artwork>,
    pub icons: BTreeMap<String, Artwork>,
}

pub(super) fn read_package(path: &Path, ticket: &Ticket) -> R<Bundle> {
    let data = read(path, 2 << 20)?;
    let mut zip = ZipArchive::new(Cursor::new(&data)).map_err(|_| bad())?;
    // The archive reader indexes entries by name. Also compare the on-disk
    // directory count to reject a duplicate hidden by the name index.
    let offset = data
        .len()
        .checked_sub(22 + zip.comment().len())
        .ok_or_else(bad)?;
    let end = &data[offset..];
    if !end.starts_with(b"PK\x05\x06\0\0\0\0")
        || end[8..10] != end[10..12]
        || u16::from_le_bytes([end[10], end[11]]) as usize != zip.len()
        || !(2..=16).contains(&zip.len())
        || zip.offset() != 0
    {
        return Err(bad());
    }
    let mut meta: Option<Manifest> = None;
    let mut profile: Option<Profile> = None;
    let mut art = None;
    let mut icons = BTreeMap::new();
    let mut total = 0;
    let mut icons_dir = false;
    let directory_start = zip.central_directory_start();
    let mut regions = Vec::<std::ops::Range<u64>>::new();
    for i in 0..zip.len() {
        if !ticket.current() {
            return Err(bad());
        }
        let file = zip.by_index(i).map_err(|_| bad())?;
        let name = file.name().to_owned();
        let start = file.header_start();
        let end = file
            .data_start()
            .checked_add(file.compressed_size())
            .ok_or_else(bad)?;
        if start >= file.data_start()
            || end > directory_start
            || regions.iter().any(|r| r.start < end && start < r.end)
        {
            return Err(bad());
        }
        regions.push(start..end);
        if file.encrypted() || file.is_symlink() || name.as_bytes() != file.name_raw() {
            return Err(bad());
        }
        if name == "icons/" && file.is_dir() && file.size() == 0 {
            icons_dir = true;
            continue;
        }
        let slot = name
            .strip_prefix("icons/")
            .and_then(|n| n.strip_suffix(".png"))
            .filter(|n| icons::known(n));
        let limit = match name.as_str() {
            "background.png" => 1 << 20,
            "manifest.json" | "theme.json" => 65536,
            _ if slot.is_some() => 256 << 10,
            _ => return Err(bad()),
        };
        let size = file.size();
        if !file.is_file() || size == 0 || size > limit {
            return Err(bad());
        }
        total += size;
        if total > 3 << 20 {
            return Err(bad());
        }
        let mut bytes = vec![];
        file.take(size + 1).read_to_end(&mut bytes).map_err(ioerr)?;
        if bytes.len() as u64 != size {
            return Err(bad());
        }
        match name.as_str() {
            "manifest.json" if meta.is_none() => {
                meta = Some(serde_json::from_slice(&bytes).map_err(|_| bad())?)
            }
            "theme.json" if profile.is_none() => {
                profile = Some(serde_json::from_slice(&bytes).map_err(|_| bad())?)
            }
            "background.png" if art.is_none() => art = Some(icons::png(&bytes, false)?),
            _ => {
                let key = slot.ok_or_else(bad)?;
                if icons
                    .insert(key.to_string(), icons::png(&bytes, true)?)
                    .is_some()
                {
                    return Err(bad());
                }
            }
        }
    }
    let m = meta.ok_or_else(bad)?;
    let p = profile.ok_or_else(bad)?;
    if !matches!(m.api, 1 | 2)
        || (m.api == 1 && (icons_dir || !icons.is_empty()))
        || m.version == 0
        || !name_ok(&m.name)
        || !name_ok(&m.author)
        || !name_ok(&m.id)
    {
        return Err(bad());
    }
    p.validate()?;
    Ok(Bundle {
        meta: format!(
            "{} · v{} · {} · {} {} · {}",
            m.name,
            m.version,
            m.author,
            icons.len(),
            l("个图标", "icons"),
            l(
                "方案、图标和背景分别确认",
                "Confirm profile, icons and background separately"
            )
        ),
        profile: p,
        background: art,
        icons,
    })
}
#[derive(Default)]
pub(in crate::desktop::studio) struct Editor {
    font_report: Option<String>,
    undo: Vec<Profile>,
    redo: Vec<Profile>,
}
impl Editor {
    pub(super) fn check_fonts(&mut self, p: &Profile) {
        let style = &p.layout.style;
        self.font_report = None;
        if !style.valid() {
            return;
        }
        let missing = [&style.latin, &style.cjk, &style.mono]
            .into_iter()
            .filter(|name| {
                !name.is_empty() && cpui::FontSpec::Name((*name).clone()).check().is_err()
            })
            .map(String::as_str)
            .collect::<Vec<_>>();
        self.font_report = Some(if missing.is_empty() {
            l(
                "字体可用，空白项跟随系统。",
                "Fonts available. Blank names use system defaults.",
            )
            .into()
        } else {
            format!(
                "{}  {}",
                l(
                    "下列字体不可用，将使用后备字体",
                    "Fallback fonts will replace"
                ),
                missing.join(", ")
            )
        });
    }
    pub(super) fn typography(&mut self, ui: &mut Ui<'_>, p: &mut Profile, before: &Profile) {
        let style = &mut p.layout.style;
        ui.text(l("字体与结果行", "Fonts and result rows"))
            .font_semibold();
        hint(
            ui,
            l(
                "只填写本机字体族名，留空跟随系统。先尝试西文字体，再用中文字体补齐缺字。字体族在重启后生效，预览使用当前已加载的字体。",
                "Enter local family names or leave blank for system defaults. Latin is tried first, then CJK. Restart to load new families. The preview uses the current fonts.",
            ),
        );
        field(ui, l("西文字体", "Latin family"), &mut style.latin);
        field(ui, l("中文后备字体", "CJK fallback"), &mut style.cjk);
        field(ui, l("等宽字体", "Monospace family"), &mut style.mono);
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l("搜索框", "Search")).text_size(13);
            ui.select(
                &mut style.input_size,
                &[
                    (16, "16"),
                    (17, "17"),
                    (18, "18"),
                    (19, "19"),
                    (20, "20"),
                    (21, "21"),
                ],
            )
            .w(70)
            .aria_label(l("搜索框字号", "Search font size"));
            ui.text(l("标题", "Title")).text_size(13);
            ui.select(
                &mut style.title_size,
                &[(14, "14"), (15, "15"), (16, "16"), (17, "17")],
            )
            .w(70)
            .aria_label(l("标题字号", "Title size"));
            ui.text(l("字重", "Weight")).text_size(13);
            ui.select(
                &mut style.weight,
                &[(400, "400"), (500, "500"), (600, "600"), (700, "700")],
            )
            .w(80)
            .aria_label(l("标题字重", "Title weight"));
            ui.text(l("圆角", "Radius")).text_size(13);
            ui.select(
                &mut style.radius,
                &[(0, "0"), (4, "4"), (8, "8"), (12, "12"), (16, "16")],
            )
            .w(70)
            .aria_label(l("结果圆角", "Result radius"));
        });
        ui.checkbox(
            &mut style.mono_paths,
            l("搜索结果路径使用等宽字体", "Monospaced result paths"),
        );
        if button(ui, "重置字体和圆角", "Reset typography and radius") {
            *style = Default::default();
        }
        if before.layout.style != *style {
            self.font_report = None;
        }
        if !style.valid() {
            hint(
                ui,
                l(
                    "请填写 64 个字符以内的字体族名，不可使用路径或首尾空格。",
                    "Use family names up to 64 characters without paths or leading/trailing spaces.",
                ),
            );
        } else if button(ui, "检查本机字体", "Check local fonts") {
            self.check_fonts(p)
        }
        if let Some(report) = &self.font_report {
            hint(ui, report);
        }
    }

    pub(super) fn profile_options(ui: &mut Ui<'_>, p: &mut Profile) {
        use flowgo_core::Home;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.select(
                &mut p.language,
                &[
                    (Language::System, l("系统语言", "System language")),
                    (Language::SimplifiedChinese, "简体中文"),
                    (Language::English, "English"),
                ],
            )
            .w(148)
            .aria_label(l("界面语言", "Language"));
            ui.select(
                &mut p.display.home,
                &[
                    (Home::Grid, l("收藏宫格", "Grid")),
                    (Home::List, l("列表", "List")),
                    (Home::Minimal, l("极简", "Minimal")),
                ],
            )
            .w(116)
            .aria_label(l("首页", "Home"));
            ui.checkbox(&mut p.display.hide_on_blur, l("失焦隐藏", "Hide on blur"));
        });
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.select(
                &mut p.display.appearance,
                &[
                    (Appearance::System, l("跟随系统", "System")),
                    (Appearance::Light, l("浅色", "Light")),
                    (Appearance::Dark, l("深色", "Dark")),
                ],
            )
            .w(124)
            .aria_label(l("明暗", "Appearance"));
            ui.select(
                &mut p.layout.backdrop,
                &[
                    (0, l("默认底色", "Default surface")),
                    (1, l("面板底色", "Panel surface")),
                    (2, l("柔和底色", "Muted surface")),
                    (3, "Mica"),
                    (4, "Acrylic"),
                ],
            )
            .w(162)
            .aria_label(l("启动器背景", "Launcher background"));
        });
    }
    pub(super) fn history(&mut self, ui: &mut Ui<'_>, p: &mut Profile, value: &mut String) {
        if !self.undo.is_empty() && button(ui, "撤销编辑", "Undo") {
            self.font_report = None;
            self.redo.push(p.clone());
            *p = self.undo.pop().unwrap();
            value.clear()
        }
        if !self.redo.is_empty() && button(ui, "重做编辑", "Redo") {
            self.font_report = None;
            self.undo.push(p.clone());
            *p = self.redo.pop().unwrap();
            value.clear()
        }
    }
    pub(super) fn record(&mut self, old: Profile, new: &Profile) {
        if old != *new {
            self.redo.clear();
            if self.undo.len() == 32 {
                self.undo.remove(0);
            }
            self.undo.push(old);
        }
    }
}

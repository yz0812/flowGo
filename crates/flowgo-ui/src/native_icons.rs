//! Load only requested icons, off the input thread. Nothing is persisted.
use cpui::{Bitmap, Ui};
use flowgo_core::Destination;
use flowgo_platform::windows;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Cache(RefCell<Option<Worker>>);

// Startup prefetch and all CPUI windows share the same UI thread and worker.
thread_local! { static CACHE: Cache = Cache::default(); }

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum Source {
    Resource(PathBuf),
    Package(String),
    File(String),
    Folder,
}

impl Source {
    fn from_destination(destination: &Destination) -> Option<Self> {
        match destination {
            Destination::Program(path) | Destination::Link(path) => {
                Some(Self::Resource(path.clone()))
            }
            Destination::Packaged(id) => Some(Self::Package(id.clone())),
            Destination::Folder(_) => Some(Self::Folder),
            Destination::Document(path) => Some(Self::file(path)),
            _ => None,
        }
    }

    fn resource_type(path: &Path) -> Option<&'static str> {
        let ext = path.extension()?;
        ["exe", "lnk", "ico"]
            .into_iter()
            .find(|kind| ext.eq_ignore_ascii_case(kind))
    }

    fn file(path: &Path) -> Self {
        // Only these formats carry per-file artwork. Keep drive checks and
        // all filesystem access on the worker, never in list layout.
        if Self::resource_type(path).is_some() && path.is_absolute() {
            return Self::Resource(path.to_owned());
        }
        Self::File(
            path.extension()
                .and_then(|v| v.to_str())
                .filter(|v| v.len() <= 32)
                .unwrap_or_default()
                .to_ascii_lowercase(),
        )
    }

    fn fallback_type(&self) -> Option<&'static str> {
        match self {
            Self::Resource(path) => Self::resource_type(path),
            Self::Package(_) => Some("exe"),
            _ => None,
        }
    }
}

type Key = (Source, u32);

struct Worker {
    requests: SyncSender<Key>,
    results: Receiver<(Key, Option<Bitmap>)>,
    pending: HashSet<Key>,
    ready: HashMap<Key, (Instant, Option<Bitmap>)>,
}

fn load(key: &Source, side: u32) -> Option<Bitmap> {
    let icon = match key {
        Source::Resource(path) => windows::launcher_icon(path),
        Source::Package(id) => windows::package_icon(id),
        Source::File(ext) => windows::file_type_icon(ext, false),
        Source::Folder => windows::file_type_icon("", true),
    }
    .ok()?;
    let source = image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba)?;
    Bitmap::from_rgba(side, side, resample(source, side).into_raw())
}

fn physical_size(side: i32, scale: f32) -> u32 {
    (side as f32 * scale).round().clamp(1., 256.) as u32
}

fn resample(mut source: image::RgbaImage, side: u32) -> image::RgbaImage {
    if source.dimensions() == (side, side) {
        return source;
    }
    // Filter premultiplied colors so the transparent border cannot darken
    // curved edges. CPUI takes straight RGBA.
    for pixel in source.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u16::from(*c) * alpha + 127) / 255) as u8;
        }
    }
    let mut output =
        image::imageops::resize(&source, side, side, image::imageops::FilterType::Triangle);
    for pixel in output.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = (u16::from(*c) * 255 + alpha / 2)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    output
}

impl Worker {
    fn start() -> Option<Self> {
        let (requests, jobs) = mpsc::sync_channel::<Key>(32);
        let (send, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("flowgo-icons".into())
            .spawn(move || {
                for key in jobs {
                    let icon = load(&key.0, key.1);
                    if send.send((key, icon)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests,
            results,
            pending: HashSet::new(),
            ready: HashMap::new(),
        })
    }
}

impl Cache {
    fn image(&self, ui: &mut Ui<'_>, source: Source, side: i32) -> Option<Bitmap> {
        let fallback = source.fallback_type();
        self.get(ui, source, side)
            .or_else(|| self.get(ui, Source::File(fallback?.into()), side))
    }

    fn get(&self, ui: &mut Ui<'_>, source: Source, side: i32) -> Option<Bitmap> {
        let request = (source, physical_size(side, ui.scale_factor()));
        let mut state = self.0.borrow_mut();
        if state.is_none() {
            *state = Worker::start();
        }
        let worker = state.as_mut()?;
        for (key, icon) in worker.results.try_iter() {
            worker.pending.remove(&key);
            if worker.ready.len() >= 512
                && !worker.ready.contains_key(&key)
                && let Some(oldest) = worker
                    .ready
                    .iter()
                    .min_by_key(|(_, (time, _))| *time)
                    .map(|(key, _)| key.clone())
            {
                worker.ready.remove(&oldest);
            }
            worker.ready.insert(key, (Instant::now(), icon));
        }
        let previous = worker.ready.get(&request);
        if let Some((loaded, icon)) = previous
            && loaded.elapsed() < Duration::from_secs(if icon.is_some() { 30 * 60 } else { 30 })
        {
            return icon.clone();
        }
        // Keep the old artwork visible while refreshing an expired entry.
        let stale = previous.and_then(|(_, icon)| icon.clone());
        if !worker.pending.contains(&request) {
            match worker.requests.try_send(request.clone()) {
                Ok(()) => {
                    worker.pending.insert(request);
                }
                Err(mpsc::TrySendError::Full(_)) => {}
                Err(mpsc::TrySendError::Disconnected(_)) => return None,
            }
        }
        ui.request_repaint_after(Duration::from_millis(40));
        stale
    }
}

// Preload only adjacent rows; leave queue capacity for visible requests.
pub(crate) fn prefetch(ui: &Ui<'_>, dest: &Destination, side: i32) {
    prefetch_at(ui.theme(), ui.scale_factor(), dest, side);
}

pub(crate) fn prefetch_at(theme: cpui::Theme, scale: f32, dest: &Destination, side: i32) {
    if crate::contrast::active(theme) {
        return;
    }
    let Some(source) = Source::from_destination(dest) else {
        return;
    };
    CACHE.with(|cache| {
        let mut state = cache.0.borrow_mut();
        if state.is_none() {
            *state = Worker::start();
        }
        let Some(worker) = state.as_mut() else {
            return;
        };
        if worker.pending.len() >= 12 {
            return;
        }
        let request = (source, physical_size(side, scale));
        if !worker.ready.contains_key(&request)
            && !worker.pending.contains(&request)
            && worker.requests.try_send(request.clone()).is_ok()
        {
            worker.pending.insert(request);
        }
    });
}

pub(crate) fn tile_image(ui: &mut Ui<'_>, dest: &Destination, side: i32) -> Option<Bitmap> {
    if crate::contrast::active(ui.theme()) {
        return None;
    }
    CACHE.with(|cache| cache.image(ui, Source::from_destination(dest)?, side))
}

fn draw(ui: &mut Ui<'_>, source: Source, side: i32) {
    let fallback = match &source {
        Source::Folder => cpui::IconName::Folder,
        Source::File(ext) if ext != "exe" => cpui::IconName::FileText,
        _ => cpui::IconName::Modules,
    };
    let t = ui.theme();
    let native = !crate::contrast::active(t);
    if native && let Some(image) = CACHE.with(|cache| cache.image(ui, source, side)) {
        ui.image(&image).size(side, side);
    } else {
        ui.column().size(side, side).center().children(|ui| {
            ui.icon(fallback)
                .size(side * 2 / 3)
                .text_color(t.muted_foreground);
        });
    }
}

pub(crate) fn destination(ui: &mut Ui<'_>, dest: &Destination, side: i32) -> bool {
    if let Some(source) = Source::from_destination(dest) {
        draw(ui, source, side);
        return true;
    }
    false
}

pub(crate) fn application(ui: &mut Ui<'_>, dest: Option<&Destination>, side: i32) {
    if !dest.is_some_and(|d| destination(ui, d, side)) {
        draw(ui, Source::File("exe".into()), side);
    }
}

pub(crate) fn file(ui: &mut Ui<'_>, path: &Path, directory: bool, side: i32) {
    draw(
        ui,
        if directory {
            Source::Folder
        } else {
            Source::file(path)
        },
        side,
    );
}

#[test]
fn cold_prefetch_loads_once_at_monitor_scale_before_first_frame() {
    let path = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
    let dest = Destination::Program(path.clone());
    for _ in 0..2 {
        prefetch_at(cpui::Theme::light(), 2., &dest, 28);
    }
    CACHE.with(|cache| {
        let worker = cache.0.take().unwrap();
        drop(worker.requests);
        let (key, image) = worker.results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(key, (Source::Resource(path), 56));
        assert!(image.is_some());
        assert!(matches!(
            worker.results.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    });
}

#[test]
fn ordinary_files_share_type_icons_without_passing_paths_to_shell() {
    assert_eq!(
        Source::file(Path::new(r"C:\test\one.PDF")),
        Source::File("pdf".into())
    );
    assert_eq!(
        Source::file(Path::new("two.pdf")),
        Source::File("pdf".into())
    );
    assert!(load(&Source::Folder, 32).is_some());
    assert!(load(&Source::File("txt".into()), 32).is_some());
    assert!(load(&Source::Package("invalid".into()), 42).is_none());
}

#[test]
fn file_results_share_artwork_with_apps_but_not_other_files_of_the_same_type() {
    for ext in ["EXE", "LnK", "ico"] {
        let path = PathBuf::from(format!(r"C:\Apps\one.{ext}"));
        let source = Source::file(&path);
        assert_eq!(source, Source::Resource(path.clone()));
        assert_eq!(source.fallback_type().unwrap(), ext.to_ascii_lowercase());
        assert_ne!(
            source,
            Source::file(&path.with_file_name(format!("two.{ext}")))
        );
        assert_eq!(
            Source::from_destination(&Destination::Document(path)),
            Some(source)
        );
    }
    let exe = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
    let link = exe.with_extension("lnk");
    for dest in [Destination::Program(exe), Destination::Link(link)] {
        assert_eq!(
            Source::from_destination(&dest),
            Some(Source::file(dest.path().unwrap()))
        );
    }
    let ico = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("flowgo-app/assets/flowgo.ico");
    assert!(load(&Source::file(&ico), 32).is_some());
}

#[test]
fn worker_handles_system_executables_and_rejects_non_programs() {
    let worker = Worker::start().unwrap();
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("system32");
    for (path, expected) in [
        (system.join("cmd.exe"), true),
        (system.join("kernel32.dll"), false),
        (PathBuf::from(r"\\invalid\share\app.exe"), false),
        (PathBuf::from("relative.lnk"), false),
    ] {
        worker
            .requests
            .send((Source::Resource(path.clone()), 40))
            .unwrap();
        let (key, image) = worker.results.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(key, (Source::Resource(path), 40));
        assert_eq!(image.is_some(), expected);
    }
}

#[test]
fn dpi_sizes_and_transparent_edges() {
    assert_eq!(physical_size(32, 1.25), 40);
    assert_eq!(physical_size(40, 1.25), 50);
    assert_eq!(physical_size(32, 2.), 64);
    let mut source = image::RgbaImage::new(2, 2);
    source.put_pixel(0, 0, image::Rgba([255, 255, 255, 255]));
    let out = resample(source, 1);
    assert_eq!(out.get_pixel(0, 0).0, [255, 255, 255, 64]);
}

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};

use eframe::egui;
use image::{DynamicImage, RgbaImage};

const SIDE: u32 = 240;
const REFRESH: Duration = Duration::from_secs(8);
const MAX_CACHE: usize = 80;
const MAX_READ: u64 = 128 * 1024 * 1024;
const MAX_EMBEDDED: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
}

struct Entry {
    stamp: Option<Stamp>,
    texture: Option<egui::TextureHandle>,
    checked: Instant,
    used: Instant,
}

struct Response {
    path: PathBuf,
    stamp: Option<Stamp>,
    update: Option<Option<egui::ColorImage>>,
}

pub struct Cache {
    entries: HashMap<PathBuf, Entry>,
    working: HashSet<PathBuf>,
    send: mpsc::Sender<Response>,
    receive: mpsc::Receiver<Response>,
}

impl Default for Cache {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self { entries: HashMap::new(), working: HashSet::new(), send, receive }
    }
}

impl Cache {
    pub fn texture(&mut self, ctx: &egui::Context, path: &Path) -> Option<&egui::TextureHandle> {
        let kind = Kind::of(path)?;
        let now = Instant::now();
        while let Ok(response) = self.receive.try_recv() {
            self.working.remove(&response.path);
            let entry = self.entries.entry(response.path).or_insert(Entry {
                stamp: None, texture: None, checked: now, used: now,
            });
            entry.checked = now;
            entry.stamp = response.stamp;
            if let Some(update) = response.update {
                entry.texture = update.map(|pixels| ctx.load_texture("file thumbnail", pixels, egui::TextureOptions::LINEAR));
            }
        }
        while self.entries.len() > MAX_CACHE {
            let oldest = self.entries.iter().min_by_key(|(_, entry)| entry.used).map(|(path, _)| path.clone());
            if let Some(oldest) = oldest { self.entries.remove(&oldest); }
        }

        let previous = self.entries.get_mut(path).map(|entry| {
            entry.used = now;
            (entry.stamp, now.duration_since(entry.checked))
        });
        let stale = previous.is_none_or(|(_, elapsed)| elapsed >= REFRESH);
        if stale && self.working.len() < 2 && self.working.insert(path.to_owned()) {
            let path = path.to_owned();
            let work_path = path.clone();
            let sender = self.send.clone();
            let repaint = ctx.clone();
            let started = std::thread::Builder::new().name("studio-thumbnail".into()).spawn(move || {
                let stamp = file_stamp(&work_path);
                let update = (previous.map(|(stamp, _)| stamp) != Some(stamp)).then(|| {
                    stamp.and_then(|stamp| render(&work_path, kind, stamp))
                });
                let _ = sender.send(Response { path: work_path, stamp, update });
                repaint.request_repaint();
            });
            if started.is_err() { self.working.remove(&path); }
        }
        if let Some((_, elapsed)) = previous {
            ctx.request_repaint_after(REFRESH.saturating_sub(elapsed).max(Duration::from_millis(250)));
        }
        self.entries.get(path)?.texture.as_ref()
    }
}

fn file_stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    metadata.is_file().then(|| Stamp { size: metadata.len(), modified: metadata.modified().ok() })
}

#[derive(Clone, Copy)]
enum Kind {
    Raster,
    Photoshop,
    Svg,
    Layout,
    PhotoCraft,
    Pdf,
    Office,
    OpenRaster,
}

impl Kind {
    fn of(path: &Path) -> Option<Self> {
        Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "tif" | "tiff" | "webp" | "gif" | "bmp" | "ico" | "avif" | "heic" => Self::Raster,
            "psd" | "psb" => Self::Photoshop,
            "svg" => Self::Svg,
            "dcraft" | "designcraft" | "idml" => Self::Layout,
            "pcraft" => Self::PhotoCraft,
            "pdf" => Self::Pdf,
            "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" => Self::Office,
            "ora" => Self::OpenRaster,
            _ => return None,
        })
    }
}

fn render(path: &Path, kind: Kind, stamp: Stamp) -> Option<egui::ColorImage> {
    let pixels = match kind {
        Kind::Pdf => return crate::pdf_viewer::first_page_thumbnail(path).ok(),
        Kind::Layout => layout_thumbnail(path, stamp)?,
        Kind::PhotoCraft => {
            let png = photocraft_format::read_thumbnail_seekable(File::open(path).ok()?, 512 << 20).ok()??;
            decode(&png)?
        }
        Kind::Office => archive_picture(path, &[
            "docProps/thumbnail.jpeg", "docProps/thumbnail.png", "docProps/thumbnail.jpg",
            "Thumbnails/thumbnail.png",
        ])?,
        Kind::OpenRaster => archive_picture(path, &["Thumbnails/thumbnail.png"])?,
        Kind::Svg => {
            let bytes = bounded_read(path, 4 << 20)?;
            let (width, height, pixels) = photocraft_io::svg::rasterize_rgba8(&bytes).ok()?;
            RgbaImage::from_raw(width, height, pixels)?
        }
        Kind::Photoshop => designcraft_images::decode_rgba(&bounded_read(path, MAX_READ)?)?,
        Kind::Raster => {
            let bytes = bounded_read(path, MAX_READ)?;
            decode(&bytes).or_else(|| designcraft_images::decode_rgba(&bytes))?
        }
    };
    let image = DynamicImage::ImageRgba8(pixels).thumbnail(SIDE, SIDE).into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize], image.as_raw(),
    ))
}

fn bounded_read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(MAX_READ);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn archive_picture(path: &Path, names: &[&str]) -> Option<RgbaImage> {
    let mut archive = zip::ZipArchive::new(io::BufReader::new(File::open(path).ok()?)).ok()?;
    for name in names {
        if let Ok(entry) = archive.by_name(name)
            && entry.size() <= MAX_EMBEDDED
        {
            let mut bytes = Vec::new();
            if entry.take(MAX_EMBEDDED + 1).read_to_end(&mut bytes).is_ok()
                && bytes.len() as u64 <= MAX_EMBEDDED
                && let Some(image) = decode(&bytes)
            {
                return Some(image);
            }
        }
    }
    None
}

fn layout_thumbnail(path: &Path, stamp: Stamp) -> Option<RgbaImage> {
    use designcraft_engine::{Session, cmd};
    use designcraft_ui_egui::{ControlRequest, DesignApp, Services, control};
    use serde_json::json;

    let name = path.to_str()?;
    if let Some(preview) = cmd::recent_preview(name) {
        return RgbaImage::from_raw(preview.width, preview.height, preview.rgba);
    }
    if stamp.size > (48 << 20) { return None; }
    let mut editor = DesignApp::new(Session::new(), Services::default());
    editor.run("file.open", json!({"path":name})).ok()?;
    let bounds = editor.session.active()?.doc.page(0)?.bounds();
    let longest = bounds.width().max(bounds.height());
    if !longest.is_finite() || longest <= 0.0 { return None; }
    let scale = (f64::from(SIDE) / longest).min(1.0);
    let (request, _) = ControlRequest::new("ui.render", json!({"page":0,"scale":scale}));
    let control::Outcome::Done(reply) = control::handle(&mut editor, &egui::Context::default(), &request) else { return None };
    decode(&cmd::base64_decode(reply["result"]["pngBase64"].as_str()?))
}

pub fn paint_slot(ui: &egui::Ui, rect: egui::Rect, background: egui::Color32, texture: Option<&egui::TextureHandle>) {
    ui.painter().rect_filled(rect, 6, background);
    if let Some(texture) = texture {
        paint(ui, rect.shrink(3.0), texture);
    }
}

pub fn paint(ui: &egui::Ui, frame: egui::Rect, texture: &egui::TextureHandle) {
    let image_size = texture.size_vec2();
    let scale = (frame.width() / image_size.x).min(frame.height() / image_size.y);
    let rect = egui::Rect::from_center_size(frame.center(), image_size * scale);
    egui::Image::new((texture.id(), rect.size())).corner_radius(4).paint_at(ui, rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn uses_a_real_embedded_office_thumbnail_and_skips_missing_previews() {
        let directory = tempfile::tempdir().unwrap();
        let doc = directory.path().join("Trang 01.docx");
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 16, image::Rgba([10, 70, 150, 255])))
            .write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut bundle = zip::ZipWriter::new(File::create(&doc).unwrap());
        bundle.start_file("docProps/thumbnail.png", zip::write::SimpleFileOptions::default()).unwrap();
        bundle.write_all(png.get_ref()).unwrap();
        bundle.finish().unwrap();

        let stamp = file_stamp(&doc).unwrap();
        let thumbnail = render(&doc, Kind::of(&doc).unwrap(), stamp).unwrap();
        assert_eq!(thumbnail.size[0], 2 * thumbnail.size[1]);
        assert_eq!(thumbnail.pixels[0], egui::Color32::from_rgb(10, 70, 150));
        assert!(Kind::of(Path::new("unsupported.bin")).is_none());
        assert!(render(&directory.path().join("missing.docx"), Kind::Office, stamp).is_none());
    }
}

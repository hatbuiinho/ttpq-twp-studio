use std::{
    fs, io::Cursor, path::{Path, PathBuf}, sync::atomic::{AtomicU64, Ordering},
};

use designcraft_ui_egui::{control, ControlRequest, DesignApp};
use eframe::egui;
use image::{DynamicImage, ImageFormat, ImageReader, RgbaImage};
use serde_json::json;

/// The longest side of an attached picture.
const SIDE: u32 = 1600;

static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct Preview {
    pub title: String,
    pub path: PathBuf,
    pub size: egui::Vec2,
}

pub struct Library {
    directory: tempfile::TempDir,
    textures: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    order: std::collections::VecDeque<PathBuf>,
    full: Option<(PathBuf,egui::TextureHandle)>,
}

impl Library {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self { directory:tempfile::Builder::new().prefix("ttpq-media-").tempdir()?,textures:Default::default(),order:Default::default(),full:None })
    }

    pub fn directory(&self) -> PathBuf { self.directory.path().to_owned() }

    pub fn thumbnail(&mut self, ctx: &egui::Context, preview: &Preview) -> Result<&egui::TextureHandle, String> {
        if !self.textures.contains_key(&preview.path) {
            let image = read(&preview.path)?.thumbnail(512, 512);
            self.textures.insert(preview.path.clone(), texture(ctx, preview, image));
        }
        self.order.retain(|path| path != &preview.path);
        self.order.push_back(preview.path.clone());
        if self.order.len() > 48 && let Some(old) = self.order.pop_front() {
            self.textures.remove(&old);
        }
        Ok(&self.textures[&preview.path])
    }

    pub fn full(&mut self, ctx: &egui::Context, preview: &Preview) -> Result<&egui::TextureHandle, String> {
        if self.full.as_ref().is_none_or(|(path,_)| path != &preview.path) {
            self.full = Some((preview.path.clone(),texture(ctx,preview,read(&preview.path)?)));
        }
        self.full.as_ref().map(|(_,texture)| texture).ok_or_else(|| "Không hiện được ảnh.".into())
    }

    pub fn close_full(&mut self) { self.full = None; }
}

fn texture(ctx: &egui::Context, preview: &Preview, image: DynamicImage) -> egui::TextureHandle {
    let rgba = image.to_rgba8();
    let color = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
    ctx.load_texture(preview.title.clone(),color,egui::TextureOptions::LINEAR)
}

fn read(path: &Path) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::open(path).map_err(|e| e.to_string())?
        .with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

/// The image in a file at its full size. For a PSD, its flattened picture.
pub fn original(path: &Path) -> Result<DynamicImage, String> {
    if !crate::psd::is_psd(path) { return read(path); }
    let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
    let flat = crate::psd::preview_image(path, folder.path())?;
    image::load_from_memory(&flat).map_err(|error| error.to_string())
}

/// Keeps a picture made in an editor, or pasted, as an attachment.
pub fn snapshot(image: RgbaImage, directory: &Path, title: String) -> Result<Preview, String> {
    save(DynamicImage::ImageRgba8(image), directory, title)
}

fn save(image: DynamicImage, directory: &Path, title: String) -> Result<Preview, String> {
    let path = directory.join(format!("{}.png", NEXT.fetch_add(1, Ordering::Relaxed)));
    let image = if image.width().max(image.height()) > SIDE { image.thumbnail(SIDE, SIDE) } else { image };
    let size = egui::vec2(image.width() as f32,image.height() as f32);
    image.save_with_format(&path, ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(Preview {title,path,size})
}

pub fn attachment(path: &Path, directory: &Path) -> Result<Preview, String> {
    let title = path.file_name().and_then(|s| s.to_str()).unwrap_or("Ảnh đính kèm").to_owned();
    if crate::psd::is_psd(path) {
        let output = crate::psd::preview_image(path, directory)?;
        let image = image::load_from_memory(&output).map_err(|e| e.to_string())?;
        return save(image, directory, title);
    }
    save(read(path)?, directory, title)
}

pub struct SelectedImage {
    asset: std::sync::Arc<designcraft_engine::doc::Asset>,
}

impl SelectedImage {
    pub fn current(editor: &DesignApp) -> Option<Self> {
        let state = editor.session.active()?;
        let [id] = state.selection.items.as_slice() else { return None };
        let graphic = state.doc.item(*id)?.graphic()?;
        let asset = state.doc.assets.get(&graphic.asset)?;
        asset.pixels?;
        Some(Self { asset:asset.clone() })
    }

    pub fn preview(self, directory: &Path) -> Result<Preview, String> {
        let (bytes, proxy) = match self.asset.data.load() {
            Ok(bytes) => (bytes, false),
            Err(_) => {
                let proxy = self.asset.proxy.as_ref().ok_or("Liên kết ảnh chưa cập nhật hoặc không còn tệp nguồn.")?;
                (proxy.data.load().map_err(|error| error.to_string())?, true)
            }
        };
        let image = designcraft_images::decode_rgba(bytes.as_slice()).ok_or("Không đọc được ảnh trong khung đã chọn.")?;
        let quality = if proxy { " · bản xem trước" } else { "" };
        save(DynamicImage::ImageRgba8(image), directory, format!("Ảnh gốc trong khung{quality} · {}", self.asset.name))
    }
}

/// What the page shows inside the selected frames: their pictures and the text in and over them.
pub fn selected_frames(editor: &mut DesignApp, directory: &Path) -> Result<Preview, String> {
    use designcraft_doc::SpreadRef;
    use designcraft_render::{Placed, RenderOptions};

    let state = editor.session.active().ok_or("Hãy mở một trang tài liệu.")?;
    let doc = &state.doc;
    let mut area: Option<(SpreadRef, kurbo::Rect)> = None;
    for &id in &state.selection.items {
        let Some((place, item)) = doc.find(id).and_then(|place| doc.item_at(&place).map(|item| (place.clone(), item))) else { continue };
        let bounds = doc.parent_xf(&place).transform_rect_bbox(item.bounds());
        area = Some(match area {
            None => (place.spread, bounds),
            Some((spread, rect)) if spread == place.spread => (spread, rect.union(bounds)),
            Some(_) => return Err("Các khung đang chọn nằm ở nhiều trang đôi. Hãy chọn khung trên cùng một trang đôi.".into()),
        });
    }
    let (spread, rect) = area.ok_or("Chọn một khung trên trang trước.")?;
    let longest = rect.width().max(rect.height());
    if !longest.is_finite() || longest <= 0.0 { return Err("Khung đang chọn chưa có kích thước.".into()); }
    let scale = (f64::from(SIDE) / longest).min(4.0);
    let side = |length: f64| (length * scale).round().max(1.0) as u32;
    let size = (side(rect.width()), side(rect.height()));
    let view = kurbo::Affine::scale(scale) * kurbo::Affine::translate(-rect.origin().to_vec2());
    let placed = [Placed { spread, xf: kurbo::Affine::IDENTITY }];
    let options = RenderOptions { background: Some([255; 4]), printing_only: true, ..Default::default() };
    let title = format!("Khung đang chọn · {}", doc.title);
    let drawn = editor.canvas.renderer.render(doc, &editor.session.cache, &placed, size, view, &options);
    let image = RgbaImage::from_raw(drawn.width, drawn.height, drawn.to_straight()).ok_or("Không chụp được khung đang chọn.")?;
    snapshot(image, directory, title)
}

pub fn spread(editor: &mut DesignApp, ctx: &egui::Context, directory: &Path, title: &str) -> Result<Preview, String> {
    let page = designcraft_ui_egui::canvas::current_page(editor).ok_or("Hãy mở một trang tài liệu.")?;
    spread_at(editor, ctx, directory, title, page)
}

pub fn spread_at(editor: &mut DesignApp, ctx: &egui::Context, directory: &Path, title: &str, page: usize) -> Result<Preview, String> {
    let doc = &editor.session.active().ok_or("Chưa có tài liệu.")?.doc;
    let mut start = 0;
    let mut range = page..page + 1;
    for spread in &doc.spreads {
        let end = start + spread.pages.len();
        if (start..end).contains(&page) { range = start..end; break; }
        start = end;
    }
    let label = if range.len() == 1 { doc.page_name(page) }
        else { format!("{}–{}",doc.page_name(range.start),doc.page_name(range.end-1)) };
    let mut pages = Vec::new();
    for index in range {
        let (request, _) = ControlRequest::new("ui.render", json!({"page":index,"scale":1.0}));
        let control::Outcome::Done(answer) = control::handle(editor, ctx, &request) else {
            return Err("Không lấy được bản xem trang.".into());
        };
        let encoded = answer["result"]["pngBase64"].as_str().ok_or("DesignCraft không trả về ảnh xem trước.")?;
        let bytes = designcraft_engine::cmd::base64_decode(encoded);
        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(20_000);
        limits.max_image_height = Some(20_000);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        pages.push(reader.decode().map_err(|e| e.to_string())?.thumbnail(1200, 1200).to_rgba8());
    }
    let width = pages.iter().map(RgbaImage::width).sum();
    let height = pages.iter().map(RgbaImage::height).max().unwrap_or(1);
    let mut joined = RgbaImage::new(width, height);
    let mut left = 0;
    for page in pages {
        image::imageops::replace(&mut joined, &page, left, 0);
        left += i64::from(page.width());
    }
    save(DynamicImage::ImageRgba8(joined), directory, format!("{title} · {label}"))
}

pub fn open_external(path: &Path) {
    if fs::metadata(path).is_ok() {
        let _ = craft_platform::open::open_file(path);
    }
}

pub fn search_thumbnail(path: &Path, directory: &Path) -> Result<Preview, String> {
    let title = path.file_name().and_then(|name| name.to_str()).unwrap_or("Ảnh").to_owned();
    let image = if crate::psd::is_psd(path) {
        let out = crate::psd::preview_image(path,directory)?;
        image::load_from_memory(&out).map_err(|error| error.to_string())?
    } else { read(path)? };
    save(image.thumbnail(96,96),directory,title)
}

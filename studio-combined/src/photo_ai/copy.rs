//! The pixels of the open image as one picture: for the clipboard, and for the chat.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui;
use image::RgbaImage;
use photocraft_engine::doc::{Document, LayerId};
use photocraft_geom::Rect;
use photocraft_ui_egui::PhotocraftApp;

use super::{Completed, Editor, Result, byte, composite, decode_png, review::active_target, selection_bounds};

/// The rows composited at once. The compositor works in floats, so a whole page at once would take a lot of memory.
const ROWS: u32 = 256;
const MAX_SNAPSHOT: u64 = 120_000_000;
/// How long the panel says what was copied.
const NOTE: Duration = Duration::from_secs(4);

/// A part of the open image to hand to the chat.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Selection,
    Layers,
    Image,
}

/// What of the open image can be handed over now: why not, for the parts that cannot.
#[derive(Clone, Copy)]
pub struct Sources {
    pub selection: std::result::Result<(), &'static str>,
    pub layers: std::result::Result<(), &'static str>,
    pub image: std::result::Result<(), &'static str>,
}

/// A picture that is still to be made, with its name.
pub struct Snapshot {
    pub title: String,
    pub make: Box<dyn FnOnce() -> Result<RgbaImage> + Send>,
}

pub fn sources(photo: &PhotocraftApp) -> Sources {
    let Some(state) = photo.session.active() else {
        let closed = Err("Mở ảnh trong PhotoCraft trước.");
        return Sources { selection: closed, layers: closed, image: closed };
    };
    let open = |ready: bool, reason| if ready { Ok(()) } else { Err(reason) };
    Sources {
        selection: open(state.doc.selection.is_some(), "Khoanh vùng trên ảnh trước."),
        layers: open(!state.selected_layers().is_empty(), "Chọn một layer trước."),
        image: Ok(()),
    }
}

pub fn snapshot(photo: &PhotocraftApp, source: Source) -> Result<Snapshot> {
    let state = photo.session.active().ok_or("Mở ảnh trong PhotoCraft trước.")?;
    let (label, doc, rect, masked) = match source {
        Source::Selection => ("Vùng chọn".to_owned(), state.doc.clone(), selection_bounds(&state.doc)?, true),
        Source::Image => ("Toàn ảnh".to_owned(), state.doc.clone(), state.doc.bounds(), false),
        Source::Layers => {
            let picked = state.selected_layers();
            let (doc, rect) = isolated(&state.doc, &picked)?;
            let label = match &picked[..] {
                [one] => state.doc.layer(*one).map_or_else(|| "Layer".into(), |layer| layer.name.to_string()),
                several => format!("{} layer", several.len()),
            };
            (label, Arc::new(doc), rect, false)
        }
    };
    Ok(Snapshot {
        title: format!("{label} · {}", state.doc.name),
        make: Box::new(move || picture(&doc, rect, masked)),
    })
}

/// The document with only `layers` in it, shown, and the part of the canvas they cover.
pub(super) fn isolated(doc: &Document, layers: &[LayerId]) -> Result<(Document, Rect)> {
    let mut covered: Option<Rect> = None;
    let mut kept = Vec::new();
    for &id in layers {
        let mut layer = doc.layer(id).cloned().ok_or("Layer không còn trong tài liệu.")?;
        layer.visible = true;
        let bounds = layer
            .surface()
            .map_or(doc.bounds(), |surface| surface.covered_bounds().intersect(&doc.bounds()));
        if !bounds.is_empty() {
            covered = Some(covered.map_or(bounds, |rect| rect.union(&bounds)));
            kept.push(layer);
        }
    }
    let rect = covered.ok_or("Layer được chọn đang trống.")?;
    let mut only = doc.clone();
    only.layers = kept.into();
    Ok((only, rect))
}

/// The visible pixels in `rect`; `masked` leaves out what the selection does, soft edges included.
fn picture(doc: &Document, rect: Rect, masked: bool) -> Result<RgbaImage> {
    let (width, height) = (rect.width(), rect.height());
    if u64::from(width) * u64::from(height) > MAX_SNAPSHOT {
        return Err("Ảnh quá lớn để chép. Hãy khoanh một vùng nhỏ hơn.".into());
    }
    let selection = doc.selection.as_ref().filter(|_| masked);
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    let mut top = rect.y0;
    while top < rect.y1 {
        let strip = Rect { y0: top, y1: rect.y1.min(top + ROWS as i32), ..rect };
        let mut part = composite(doc, strip)?;
        if let Some(selection) = selection {
            let coverage = selection.try_read_region(strip).map_err(|error| error.to_string())?;
            for (pixel, amount) in part.pixels_mut().zip(coverage) {
                pixel[3] = byte(f32::from(pixel[3]) / 255.0 * amount);
            }
        }
        pixels.extend_from_slice(part.as_raw());
        top = strip.y1;
    }
    RgbaImage::from_raw(width, height, pixels).ok_or_else(|| "Không đọc được pixel của ảnh.".into())
}

/// What the last copy did, shown in place of the selection's size for a moment.
pub(super) struct Note {
    pub text: String,
    until: Instant,
}

impl Completed {
    /// The layer in the open document that shows this run's result.
    fn result_layer(&self, photo: &PhotocraftApp) -> Option<LayerId> {
        let review = self.review.as_ref()?;
        let doc = &active_target(photo, &self.request)?.doc;
        let id = *review.variants.get(review.shown(doc))?;
        doc.layer(id).is_some().then_some(id)
    }

    pub(super) fn can_copy(&self, photo: &PhotocraftApp) -> bool {
        !self.recovered.is_empty() || self.result_layer(photo).is_some()
    }
}

impl Editor {
    /// Copies the visible pixels of the selection, or of the whole canvas without one.
    pub(super) fn copy_canvas(&mut self, photo: &PhotocraftApp, ctx: &egui::Context) {
        let selected = photo.session.active().is_some_and(|state| state.doc.selection.is_some());
        let (source, name) = if selected { (Source::Selection, "vùng chọn") } else { (Source::Image, "toàn ảnh") };
        match snapshot(photo, source) {
            Ok(snapshot) => self.copy(ctx, name, snapshot.make),
            Err(error) => self.fail(error),
        }
    }

    pub(super) fn copy_result(&mut self, photo: &PhotocraftApp, ctx: &egui::Context, index: usize) -> Result<()> {
        let item = &self.completed[index];
        if let Some(layer) = item.result_layer(photo) {
            let doc = &active_target(photo, &item.request).ok_or("Mở tài liệu gốc trước.")?.doc;
            let (doc, rect) = isolated(doc, &[layer])?;
            self.copy(ctx, "kết quả", move || picture(&doc, rect, false));
            return Ok(());
        }
        let bytes = item.recovered.first().cloned().ok_or("Kết quả không còn trong tài liệu.")?;
        self.copy(ctx, "kết quả", move || decode_png(&bytes));
        Ok(())
    }

    fn copy(&mut self, ctx: &egui::Context, name: &'static str, make: impl FnOnce() -> Result<RgbaImage> + Send + 'static) {
        self.copied = name;
        self.note = Some(Note { text: format!("Đang chép {name}…"), until: Instant::now() + Duration::from_secs(600) });
        self.copier.start(ctx, make);
    }

    pub(super) fn poll_copy(&mut self, ctx: &egui::Context) {
        if let Some(result) = self.copier.poll() {
            self.note = None;
            match result {
                Ok(copied) => {
                    let text = format!("Đã chép {} ({})", self.copied, copied.label());
                    self.note = Some(Note { text, until: Instant::now() + NOTE });
                    ctx.request_repaint_after(NOTE);
                }
                Err(error) => self.fail(error),
            }
        }
        if self.note.as_ref().is_some_and(|note| note.until <= Instant::now()) {
            self.note = None;
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_color::{ColorMode, PixelFormat, SampleType};
    use photocraft_engine::doc::Layer;
    use photocraft_raster::Surface;

    fn document() -> (Document, LayerId) {
        let image = RgbaImage::from_pixel(8, 600, image::Rgba([200, 100, 50, 255]));
        let mask = image::GrayImage::from_pixel(8, 600, image::Luma([255]));
        let rect = Rect { x0: 0, y0: 0, x1: 8, y1: 600 };
        let layer: Layer = super::super::make_layer(rect, image, mask, "nền").unwrap();
        let id = layer.id;
        let size = photocraft_geom::Size::new(8, 700);
        let mut doc = Document::new("thử", size, ColorMode::Rgb, SampleType::U8);
        doc.layers = vec![layer].into();
        (doc, id)
    }

    #[test]
    fn a_picture_in_strips_keeps_every_row_and_its_transparency() {
        let (doc, id) = document();
        let whole = picture(&doc, doc.bounds(), false).unwrap();
        assert_eq!(whole.dimensions(), (8, 700));
        for y in [0, 255, 256, 511, 512, 599] {
            assert_eq!(whole.get_pixel(3, y).0, [200, 100, 50, 255], "row {y}");
        }
        assert_eq!(whole.get_pixel(3, 600)[3], 0);
        let (only, rect) = isolated(&doc, &[id]).unwrap();
        assert!(rect.height() >= 600 && rect.height() <= 700);
        assert_eq!(only.layers.len(), 1);
        assert!(isolated(&doc, &[]).is_err());
    }

    #[test]
    fn a_copied_selection_fades_out_at_its_soft_edge() {
        let (mut doc, _) = document();
        let rect = Rect { x0: 1, y0: 250, x1: 4, y1: 262 };
        let mut selection = Surface::new(PixelFormat::GRAY8);
        let row = [255, 128, 0];
        selection.try_write_interleaved(rect, &row.repeat(12)).unwrap();
        doc.selection = Some(selection);
        let cut = picture(&doc, rect, true).unwrap();
        assert_eq!(cut.dimensions(), (3, 12));
        for y in [0, 11] {
            let alpha: Vec<_> = (0..3).map(|x| cut.get_pixel(x, y)[3]).collect();
            assert_eq!(alpha, [255, 128, 0], "row {y}");
        }
        assert_eq!(picture(&doc, rect, false).unwrap().get_pixel(2, 0)[3], 255);
    }
}

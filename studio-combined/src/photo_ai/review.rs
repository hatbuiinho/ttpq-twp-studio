//! The finished result under review: its variants on the canvas, and Keep / Run again / Discard.

use std::time::Duration;

use eframe::egui;
use image::imageops;
use photocraft_engine::{
    DocState,
    doc::{Document, Layer, LayerId},
};
use photocraft_ui_egui::PhotocraftApp;

use super::{Editor, Job, Request, Result, decode_png};

const THUMB_SIDE: u32 = 128;

/// A small picture of a returned image, or `None` when it cannot be read.
pub(super) fn preview(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = decode_png(bytes).ok()?;
    let side = image.width().max(image.height()).max(1);
    let scaled = |length: u32| (length * THUMB_SIDE).div_ceil(side).clamp(1, THUMB_SIDE);
    let tiny = imageops::thumbnail(&image, scaled(image.width()), scaled(image.height()));
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [tiny.width() as usize, tiny.height() as usize],
        tiny.as_raw(),
    ))
}

#[derive(Default)]
pub(super) struct Thumb {
    image: Option<egui::ColorImage>,
    texture: Option<egui::TextureHandle>,
    /// How long the image took to make.
    pub took: Duration,
}

impl Thumb {
    pub fn new(image: Option<egui::ColorImage>, took: Duration) -> Self {
        Self {
            image,
            texture: None,
            took,
        }
    }

    pub fn texture(&mut self, ctx: &egui::Context) -> Option<&egui::TextureHandle> {
        if let Some(image) = self.image.take() {
            self.texture = Some(ctx.load_texture("photo-ai-result", image, Default::default()));
        }
        self.texture.as_ref()
    }
}

pub(super) struct Review {
    /// The inserted layer, or the group that holds the variants.
    pub layer: LayerId,
    /// The variants in the group; the inserted layer itself when there is one.
    pub variants: Vec<LayerId>,
    pub thumbs: Vec<Thumb>,
    pub open: bool,
}

impl Review {
    pub fn shown(&self, doc: &Document) -> usize {
        self.variants
            .iter()
            .rposition(|&id| doc.layer(id).is_some_and(|layer| layer.visible))
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Show(usize),
    Keep,
    Repeat,
    Discard,
}

/// The active document, when it is the one `request` was made for.
pub(super) fn active_target<'a>(
    photo: &'a PhotocraftApp,
    request: &Request,
) -> Option<&'a DocState> {
    photo.session.active().filter(|state| {
        state.doc.id == request.target.id()
            && photo.session.document_serial(state.doc.id) == Some(request.target.serial)
    })
}

impl Editor {
    /// The newest result in the active document that is still waiting for a decision.
    pub(super) fn open_review(&self, photo: &PhotocraftApp) -> Option<usize> {
        self.completed.iter().position(|item| {
            item.review.as_ref().is_some_and(|review| {
                review.open
                    && active_target(photo, &item.request)
                        .is_some_and(|state| state.doc.layer(review.layer).is_some())
            })
        })
    }

    pub(super) fn review_step(
        &mut self,
        photo: &mut PhotocraftApp,
        ctx: &egui::Context,
        index: usize,
        step: Step,
    ) {
        let result = match step {
            Step::Repeat => self.repeat(photo, ctx, index, None),
            Step::Show(variant) => self.show_variant(photo, index, variant),
            Step::Keep => self.keep(photo, index),
            Step::Discard => self.discard(photo, index),
        };
        if let Err(error) = result {
            self.fail(error);
        }
        ctx.request_repaint();
    }

    fn show_variant(
        &mut self,
        photo: &mut PhotocraftApp,
        index: usize,
        variant: usize,
    ) -> Result<()> {
        let review = self.completed[index]
            .review
            .as_ref()
            .ok_or("Không có kết quả.")?;
        if review.variants.len() < 2 {
            return Ok(());
        }
        let variants = review.variants.clone();
        edit(photo, "Xem biến thể AI", move |doc, _| {
            for (at, id) in variants.into_iter().enumerate() {
                if let Some(layer) = doc.layer_mut(id) {
                    layer.visible = at == variant;
                }
            }
        })
    }

    /// Replaces the group of variants with the one that shows.
    fn keep(&mut self, photo: &mut PhotocraftApp, index: usize) -> Result<()> {
        let item = &mut self.completed[index];
        let state = active_target(photo, &item.request).ok_or("Mở tài liệu gốc trước.")?;
        let review = item.review.as_mut().ok_or("Không có kết quả.")?;
        if review.variants.len() > 1 {
            let picked = review.variants[review.shown(&state.doc)];
            let mut layer: Layer = state
                .doc
                .layer(picked)
                .cloned()
                .ok_or("Biến thể này không còn trong tài liệu.")?;
            layer.visible = true;
            layer.name = format!("AI · {}", item.request.title());
            let group = review.layer;
            edit(photo, "Giữ biến thể AI", move |doc, active| {
                // The variant leaves its group before the group goes, so its id stays unique in the document.
                doc.remove(picked);
                doc.insert_above(Some(group), layer);
                doc.remove(group);
                *active = Some(picked);
            })?;
            review.layer = picked;
            review.variants = vec![picked];
        }
        review.open = false;
        self.say("Đã giữ kết quả.");
        Ok(())
    }

    fn discard(&mut self, photo: &mut PhotocraftApp, index: usize) -> Result<()> {
        let item = &mut self.completed[index];
        active_target(photo, &item.request).ok_or("Mở tài liệu gốc trước.")?;
        let review = item.review.as_mut().ok_or("Không có kết quả.")?;
        let layer = review.layer;
        edit(photo, "Bỏ kết quả AI", move |doc, active| {
            doc.remove(layer);
            if active.is_none_or(|id| doc.layer(id).is_none()) {
                *active = doc.layers.last().map(|layer| layer.id);
            }
        })?;
        review.open = false;
        self.say("Đã bỏ kết quả. Hoàn tác để lấy lại.");
        Ok(())
    }

    /// Queues a finished request once more, whole or (`retry`) only one tile of it.
    pub(super) fn repeat(
        &mut self,
        photo: &PhotocraftApp,
        ctx: &egui::Context,
        index: usize,
        retry: Option<(super::upscale::Tiles, usize)>,
    ) -> Result<()> {
        if self.jobs.len() >= super::MAX_JOBS {
            return Err("Danh sách tác vụ đã đầy.".into());
        }
        let mut request = self.completed[index].request.clone();
        let state = active_target(photo, &request).ok_or("Mở tài liệu gốc trước.")?;
        // What changed before this run is known; only later edits need the warning.
        request.target.baseline = state.doc.clone();
        if retry.is_none() {
            self.next_task += 1;
            request.id = self.next_task;
        }
        self.jobs.push(Job {
            request,
            work: None,
            made: 0,
            times: Vec::new(),
            retry,
        });
        self.say("Đã thêm tác vụ.");
        self.pump(ctx);
        Ok(())
    }
}

fn edit(
    photo: &mut PhotocraftApp,
    label: &str,
    change: impl FnOnce(&mut Document, &mut Option<LayerId>),
) -> Result<()> {
    photo
        .session
        .edit(label, |doc, active| {
            change(doc, active);
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    photo.sync_views();
    Ok(())
}

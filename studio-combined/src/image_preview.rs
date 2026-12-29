use std::path::PathBuf;

use eframe::egui;

use crate::{icons::Icon, chat_files::RevealFile, media, studio_style};

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;
const STEP: f32 = 1.25;

pub(crate) fn normalize_control_wheel(events: &mut [egui::Event]) {
    for event in events {
        if let egui::Event::MouseWheel { modifiers, delta, unit, .. } = event
            && modifiers.ctrl && !modifiers.mac_cmd
        {
            let factor = match unit {
                egui::MouseWheelUnit::Point => 0.003,
                egui::MouseWheelUnit::Line => 0.09,
                egui::MouseWheelUnit::Page => 0.5,
            };
            *event = egui::Event::Zoom((delta.y * factor).clamp(-1.0, 1.0).exp());
        }
    }
}

pub struct ImagePreview {
    image: media::Preview,
    original: Option<PathBuf>,
    reveal_file: Option<RevealFile>,
    zoom: f32,
    view: Option<(egui::Vec2, egui::Rect)>,
    /// What came of the last copy.
    note: String,
    /// It took the keyboard when it opened.
    holds_keys: bool,
}

/// What the viewer asks its owner to do.
#[derive(Default)]
pub struct Reply {
    pub close: bool,
    pub reveal: Option<RevealFile>,
    /// Copy the image in this file.
    pub copy: Option<PathBuf>,
}

impl ImagePreview {
    pub fn new(image: media::Preview) -> Self {
        Self { image, original: None, reveal_file: None, zoom: 1.0, view: None, note: String::new(), holds_keys: false }
    }

    pub fn with_original(mut self, path: PathBuf) -> Self {
        self.original = Some(path);
        self
    }

    pub fn with_reveal_file(mut self, file: Option<RevealFile>) -> Self {
        self.reveal_file = file;
        self
    }

    pub fn note(&mut self, text: String) { self.note = text; }

    pub fn show(&mut self, ctx: &egui::Context, library: Option<&mut media::Library>) -> Reply {
        let mut reply = Reply::default();
        let screen = ctx.content_rect();
        let size = (screen.size() - egui::vec2(44.0, 84.0))
            .min(egui::vec2(860.0, 680.0))
            .max(egui::vec2(1.0, 1.0));
        let response = egui::Modal::new(egui::Id::unique("chat_photo_viewer")).show(ctx, |ui| {
            studio_style::apply(ui, &designcraft_ui_egui::theme::Tokens::get(ctx));
            ui.set_width(size.x);
            // The editors give ⌘C and their single-key tools to a focused text field. This unseen one keeps both here.
            let keys = egui::Id::unique("chat_photo_keys");
            let corner = egui::Rect::from_min_size(ui.max_rect().min, egui::Vec2::splat(1.0));
            let mut unseen = ui.new_child(egui::UiBuilder::new().max_rect(corner));
            unseen.set_opacity(0.0);
            unseen.add(egui::TextEdit::singleline(&mut String::new()).id(keys).frame(egui::Frame::NONE).desired_width(1.0));
            if !std::mem::replace(&mut self.holds_keys, true) || ui.memory(|memory| memory.focused().is_none()) { ui.memory_mut(|memory| memory.request_focus(keys)); }
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(&self.image.title).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Icon::Close.button(ui, "Đóng · Esc", designcraft_ui_egui::theme::Tokens::get(ctx).icon).clicked() { ui.close(); }
                });
            });
            let mut fit = false;
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(self.zoom > MIN_ZOOM, egui::Button::new("−")).on_hover_text("Thu nhỏ").clicked() {
                    self.zoom = (self.zoom / STEP).max(MIN_ZOOM);
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0)).on_hover_text("Tỷ lệ so với vừa khung");
                if ui.add_enabled(self.zoom < MAX_ZOOM, egui::Button::new("+")).on_hover_text("Phóng to").clicked() {
                    self.zoom = (self.zoom * STEP).min(MAX_ZOOM);
                }
                fit = ui.button("Vừa khung").clicked();
                if fit { self.zoom = 1.0; }
                ui.separator();
                let file = self.original.as_ref().unwrap_or(&self.image.path);
                let theme = designcraft_ui_egui::theme::Tokens::get(ctx);
                let copy = Icon::Copy.button(ui, "Sao chép ảnh · ⌘C", theme.icon).clicked();
                if copy || ui.input(|input| crate::clipboard::wants_copy(&input.events)) { reply.copy = Some(file.clone()); }
                if Icon::Open.button(ui, "Mở ảnh", theme.icon).clicked() { media::open_external(file); }
                if Icon::Folder.button(ui, RevealFile::LABEL, theme.icon).clicked() {
                    reply.reveal = Some(self.reveal_file.clone().unwrap_or_else(|| RevealFile::local(file.clone())));
                }
                if !self.note.is_empty() { ui.weak(&self.note); }
            });
            ui.separator();
            ui.allocate_ui(egui::vec2(size.x, (size.y - 62.0).max(1.0)), |ui| {
                let Some(library) = library else { return };
                match library.full(ctx, &self.image) {
                    Ok(texture) => self.show_image(ui, texture, fit),
                    Err(error) => { ui.label(format!("Không mở được ảnh: {error}")); }
                }
            });
        });
        reply.close = response.should_close();
        reply
    }

    fn show_image(&mut self, ui: &mut egui::Ui, texture: &egui::TextureHandle, reset: bool) {
        let available = ui.available_size().max(egui::Vec2::splat(1.0));
        let pixels = texture.size_vec2();
        let fit = (available.x / pixels.x).min(available.y / pixels.y).min(1.0);
        let bounds = egui::Rect::from_min_size(ui.cursor().min, available);
        let pointer = ui.input(|input| input.pointer.hover_pos()).filter(|point| bounds.contains(*point));
        let delta = ui.input(egui::InputState::zoom_delta);
        let gesture = !reset && pointer.is_some() && delta.is_finite() && delta > 0.0 && delta != 1.0;
        if gesture { self.zoom = (self.zoom * delta).clamp(MIN_ZOOM, MAX_ZOOM); }
        let display = pixels * fit * self.zoom;
        let extent = display.max(available);
        let mut scroll = egui::ScrollArea::both()
            .id_salt("chat_photo_zoom")
            .max_width(available.x)
            .max_height(available.y)
            .auto_shrink([false, false])
            .content_margin(0);
        if reset || self.view.is_none() {
            scroll = scroll.scroll_offset(egui::Vec2::ZERO);
        } else if let Some((old_extent, old_view)) = self.view
            && old_extent != extent
        {
            let anchor = if gesture { pointer.unwrap_or(bounds.center()) - bounds.min } else { available / 2.0 };
            let relative = (old_view.min.to_vec2() + anchor) / old_extent;
            let offset = relative * extent - anchor;
            scroll = scroll.scroll_offset(offset.clamp(egui::Vec2::ZERO, extent - available));
        }

        let result = scroll.show_viewport(ui, |ui, viewport| {
            let (_, bounds) = ui.allocate_space(extent);
            let image_rect = egui::Rect::from_center_size(bounds.center(), display);
            egui::Image::new((texture.id(), display)).corner_radius(6.0).paint_at(ui, image_rect);
            viewport
        });
        self.view = Some((extent, result.inner));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_expands_image_beyond_viewport_and_fit_resets_pan() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "zoom sample",
            egui::ColorImage::filled([900, 600], egui::Color32::BLUE),
            egui::TextureOptions::LINEAR,
        );
        let mut preview = ImagePreview::new(media::Preview {
            title: "Zoom sample".into(),
            path: "sample.png".into(),
            size: texture.size_vec2(),
        });
        let draw = |preview: &mut ImagePreview, reset, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 320.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| preview.show_image(ui, &texture, reset)).textures_delta.clear();
            preview.view.unwrap()
        };
        let (fit_extent, _) = draw(&mut preview, false, Vec::new());
        preview.zoom = 2.0;
        let (zoom_extent, viewport) = draw(&mut preview, false, Vec::new());
        assert!(zoom_extent.x > fit_extent.x && zoom_extent.y > fit_extent.y);
        assert!(viewport.min.x > 0.0 && viewport.min.y > 0.0);

        preview.zoom = 0.75;
        let (reduced_extent, viewport) = draw(&mut preview, false, Vec::new());
        assert!((reduced_extent - fit_extent).length() < 0.01);
        assert_eq!(viewport.min, egui::Pos2::ZERO);

        preview.zoom = 1.0;
        let (reset_extent, viewport) = draw(&mut preview, true, Vec::new());
        assert!((reset_extent - fit_extent).length() < 0.01);
        assert_eq!(viewport.min, egui::Pos2::ZERO);

        let (gesture_extent, _) = draw(&mut preview, false, vec![
            egui::Event::PointerMoved(egui::pos2(260.0, 180.0)),
            egui::Event::Zoom(1.2),
        ]);
        assert!((preview.zoom - 1.2).abs() < 0.01);
        assert!(gesture_extent.x > fit_extent.x);
    }
}

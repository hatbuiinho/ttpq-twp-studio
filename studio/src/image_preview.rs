use std::path::PathBuf;

use eframe::egui;

use crate::{media, studio_style};

const LEVELS: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
const FIT: usize = 3;

pub struct ImagePreview {
    image: media::Preview,
    original: Option<PathBuf>,
    level: usize,
    view: Option<(egui::Vec2, egui::Rect)>,
}

impl ImagePreview {
    pub fn new(image: media::Preview) -> Self {
        Self { image, original: None, level: FIT, view: None }
    }

    pub fn with_original(mut self, path: PathBuf) -> Self {
        self.original = Some(path);
        self
    }

    pub fn show(&mut self, ctx: &egui::Context, library: Option<&mut media::Library>) -> bool {
        let screen = ctx.content_rect();
        let size = (screen.size() - egui::vec2(44.0, 84.0))
            .min(egui::vec2(860.0, 680.0))
            .max(egui::vec2(1.0, 1.0));
        let mut open = true;
        let title = self.image.title.clone();
        egui::Window::new(title)
            .id(egui::Id::unique("chat_photo_viewer"))
            .open(&mut open)
            .collapsible(false)
            .default_pos(screen.center() - (size + egui::vec2(0.0, 30.0)) / 2.0)
            .fixed_size(size)
            .show(ctx, |ui| {
                studio_style::apply(ui, &designcraft_ui_egui::theme::Tokens::get(ctx));
                let mut fit = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(self.level > 0, egui::Button::new("−")).on_hover_text("Thu nhỏ").clicked() {
                        self.level -= 1;
                    }
                    ui.label(format!("{:.0}%", LEVELS[self.level] * 100.0)).on_hover_text("Tỷ lệ so với vừa khung");
                    if ui.add_enabled(self.level + 1 < LEVELS.len(), egui::Button::new("+")).on_hover_text("Phóng to").clicked() {
                        self.level += 1;
                    }
                    fit = ui.button("Vừa khung").clicked();
                    if fit { self.level = FIT; }
                    ui.separator();
                    if ui.button("Mở ảnh").clicked() { media::open_external(self.original.as_deref().unwrap_or(&self.image.path)); }
                });
                ui.separator();
                let Some(library) = library else { return };
                match library.full(ctx, &self.image) {
                    Ok(texture) => self.show_image(ui, texture, fit),
                    Err(error) => { ui.label(format!("Không mở được ảnh: {error}")); }
                }
            });
        open
    }

    fn show_image(&mut self, ui: &mut egui::Ui, texture: &egui::TextureHandle, reset: bool) {
        let available = ui.available_size().max(egui::Vec2::splat(1.0));
        let pixels = texture.size_vec2();
        let fit = (available.x / pixels.x).min(available.y / pixels.y).min(1.0);
        let mut display = pixels * fit * LEVELS[self.level];
        if self.level <= FIT {
            display = display.min(available);
        }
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
            let relative = old_view.center().to_vec2() / old_extent;
            let offset = relative * extent - available / 2.0;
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
        let draw = |preview: &mut ImagePreview, reset| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 320.0))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| preview.show_image(ui, &texture, reset)).textures_delta.clear();
            preview.view.unwrap()
        };
        let (fit_extent, _) = draw(&mut preview, false);
        preview.level = FIT + 3;
        let (zoom_extent, viewport) = draw(&mut preview, false);
        assert!(zoom_extent.x > fit_extent.x && zoom_extent.y > fit_extent.y);
        assert!(viewport.min.x > 0.0 && viewport.min.y > 0.0);

        preview.level = FIT - 1;
        let (reduced_extent, viewport) = draw(&mut preview, false);
        assert_eq!(reduced_extent, fit_extent);
        assert_eq!(viewport.min, egui::Pos2::ZERO);

        preview.level = FIT;
        let (reset_extent, viewport) = draw(&mut preview, true);
        assert_eq!(reset_extent, fit_extent);
        assert_eq!(viewport.min, egui::Pos2::ZERO);
    }
}

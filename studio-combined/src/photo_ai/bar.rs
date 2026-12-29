//! The one-row controls on PhotoCraft's contextual task bar: prompt, progress, or the result under review.

use std::sync::atomic::Ordering;

use craft_photo::{
    behavior::IconId,
    theme::Variant,
    ui::{
        buttons::{Button, IconButton},
        contract::{Props as _, Show as _},
    },
};
use eframe::egui;
use photocraft_ui_egui::{PhotocraftApp, image_task_panel};
use serde_json::json;

use super::{
    Editor, MAX_JOBS, Mode, Preferences,
    review::{Step, active_target},
};

/// From this canvas width the AI row and PhotoCraft's own controls fit side by side.
const WIDE: f32 = 860.0;

/// Whether this run only measures the interface, so nothing in it may act.
pub(super) fn measuring(ui: &egui::Ui) -> bool {
    ui.is_sizing_pass() || craft_photo::ui::runtime::measure::active(ui.ctx())
}

/// Shows plain egui widgets in a box of a fixed size: the bar measures its members before it shows them, and only a
/// fixed box measures the same both times. While measuring it only takes its room: `None`.
fn cell<R>(ui: &mut egui::Ui, width: f32, content: impl FnOnce(&mut egui::Ui) -> R) -> Option<R> {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::hover());
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let child = egui::UiBuilder::new().max_rect(rect).layout(layout);
    (!measuring(ui)).then(|| content(&mut ui.new_child(child)))
}

impl Editor {
    /// Draws the row. Returns whether it takes the place of PhotoCraft's own controls.
    pub fn controls(
        &mut self,
        photo: &mut PhotocraftApp,
        ui: &mut egui::Ui,
        selected: bool,
    ) -> bool {
        let canvas =
            photocraft_ui_egui::canvas::active_view(photo).map_or(480.0, |view| view.rect.width());
        let wide = canvas >= WIDE;
        if let Some(index) = self.open_review(photo) {
            self.review_row(photo, ui, index);
            return !wide;
        }
        if let Some(index) = self.active_job(photo) {
            self.progress_row(photo, ui, index);
            return !wide;
        }
        if !selected {
            if Button::new("AI Studio")
                .icon(IconId::new("sparkles"))
                .show(ui)
                .clicked()
                && !measuring(ui)
            {
                self.open_panel(photo, ui.ctx());
            }
            return false;
        }
        // The panel in front holds the prompt; a second field here would echo every letter typed there.
        if image_task_panel::shown(photo) {
            return false;
        }
        if !wide && self.native_tools {
            if IconButton::new(IconId::new("sparkles"))
                .label("Sửa ảnh AI")
                .show(ui)
                .clicked()
                && !measuring(ui)
            {
                self.native_tools = false;
            }
            return false;
        }
        self.prompt_row(photo, ui, canvas, wide);
        !wide
    }

    pub(super) fn open_panel(&mut self, photo: &mut PhotocraftApp, ctx: &egui::Context) {
        if let Err(error) = photocraft_ui_egui::menus::invoke(
            photo,
            ctx,
            image_task_panel::COMMAND,
            json!({"show": true}),
        ) {
            self.fail(error);
        }
    }

    fn panel_button(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui) {
        if !image_task_panel::shown(photo)
            && IconButton::new(IconId::new("adjustments"))
                .label("Mở panel AI Studio")
                .show(ui)
                .clicked()
            && !measuring(ui)
        {
            self.open_panel(photo, ui.ctx());
        }
    }

    /// The job of the active document that runs, or the first that waits.
    fn active_job(&self, photo: &PhotocraftApp) -> Option<usize> {
        let here = |job: &&super::Job| active_target(photo, &job.request).is_some();
        let running = self
            .jobs
            .iter()
            .position(|job| job.work.is_some() && here(&job));
        running.or_else(|| self.jobs.iter().position(|job| here(&job)))
    }

    fn prompt_row(
        &mut self,
        photo: &mut PhotocraftApp,
        ui: &mut egui::Ui,
        canvas: f32,
        wide: bool,
    ) {
        // The bar always edits the selection; the other modes belong to the panel.
        let mode = if self.mode == Mode::Fill {
            Mode::Fill
        } else {
            Mode::Edit
        };
        let editing = self.optimize.is_none();
        let width = if wide {
            260.0
        } else {
            (canvas - 260.0).clamp(130.0, 320.0)
        };
        let field = cell(ui, width, |ui| {
            ui.add_enabled(
                editing,
                egui::TextEdit::singleline(&mut self.prompt)
                    .hint_text(if mode == Mode::Fill {
                        "Mô tả vùng cần điền (tùy chọn)"
                    } else {
                        "Mô tả chỉnh sửa, @ để chọn nhân vật"
                    })
                    .char_limit(super::PROMPT_LIMIT)
                    .margin(egui::Margin::symmetric(8, 5))
                    .desired_width(width),
            )
        });
        let picking = super::references::mention_open(&self.prompt);
        let ready = editing
            && self.jobs.len() < MAX_JOBS
            && (mode == Mode::Fill || !self.prompt.trim().is_empty());
        let clicked = Button::new(if mode == Mode::Fill {
            "Điền"
        } else {
            "Tạo"
        })
        .variant(Variant::PRIMARY)
        .enabled(ready)
        .show(ui)
        .clicked();
        let entered = ready
            && !picking
            && field.as_ref().is_some_and(|field| field.lost_focus())
            && ui.input(|input| input.key_pressed(egui::Key::Enter));
        self.panel_button(photo, ui);
        if !wide
            && IconButton::new(IconId::new("chevron_right"))
                .label("Công cụ vùng chọn")
                .show(ui)
                .clicked()
            && !measuring(ui)
        {
            self.native_tools = true;
        }
        if self.failed && !self.status.is_empty() {
            cell(ui, 140.0, |ui| {
                let color = ui.visuals().error_fg_color;
                let text = egui::RichText::new(&self.status).small().color(color);
                ui.add(egui::Label::new(text).truncate())
                    .on_hover_text(&self.status);
            });
        }
        let Some(field) = field else {
            return;
        };
        if picking && field.has_focus() || self.bar_mention && picking {
            self.bar_mention = true;
            let mut settings = self.settings.take().unwrap_or_else(Preferences::load);
            egui::Popup::from_response(&field)
                .id(egui::Id::unique("photo-ai-bar-mentions"))
                .open(true)
                .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
                .align(egui::RectAlign::TOP_START)
                .gap(8.0)
                .width(240.0)
                .show(|ui| self.mentions(ui, field.id, &mut settings));
            self.settings = Some(settings);
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.bar_mention = false;
            }
        } else {
            self.bar_mention = false;
        }
        if clicked || entered {
            self.mode = mode;
            self.rerun = None;
            self.submit(photo, ui.ctx());
        }
    }

    fn progress_row(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui, index: usize) {
        let job = &self.jobs[index];
        let units = job.request.units().max(1);
        let cancelling = job.cancelling();
        cell(ui, 225.0, |ui| {
            ui.add_space(4.0);
            ui.label(job.progress_label());
            ui.add(
                egui::ProgressBar::new(job.made as f32 / units as f32)
                    .desired_width(ui.available_width())
                    .desired_height(5.0),
            );
        });
        let stop = Button::new("Hủy")
            .variant(Variant::GHOST)
            .enabled(!cancelling)
            .show(ui)
            .clicked();
        self.panel_button(photo, ui);
        if stop && !measuring(ui) {
            self.cancel_job(index);
        }
    }

    fn review_row(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui, index: usize) {
        let Some(review) = &self.completed[index].review else {
            return;
        };
        let count = review.variants.len();
        let shown = photo
            .session
            .active()
            .map_or(0, |state| review.shown(&state.doc));
        let full = self.jobs.len() >= MAX_JOBS;
        let mut step = None;
        if count > 1 {
            if IconButton::new(IconId::new("chevron_left"))
                .label("Biến thể trước")
                .show(ui)
                .clicked()
            {
                step = Some(Step::Show((shown + count - 1) % count));
            }
            cell(ui, 26.0, |ui| ui.label(format!("{}/{count}", shown + 1)));
            if IconButton::new(IconId::new("chevron_right"))
                .label("Biến thể sau")
                .show(ui)
                .clicked()
            {
                step = Some(Step::Show((shown + 1) % count));
            }
        }
        if Button::new("Giữ")
            .variant(Variant::PRIMARY)
            .show(ui)
            .clicked()
        {
            step = Some(Step::Keep);
        }
        if Button::new("Tạo lại")
            .enabled(!full)
            .tooltip("Chạy lại yêu cầu này; kết quả hiện tại vẫn còn")
            .show(ui)
            .clicked()
        {
            step = Some(Step::Repeat);
        }
        if Button::new("Bỏ").variant(Variant::GHOST).show(ui).clicked() {
            step = Some(Step::Discard);
        }
        self.panel_button(photo, ui);
        if let Some(step) = step.filter(|_| !measuring(ui)) {
            self.review_step(photo, ui.ctx(), index, step);
        }
    }
}

impl super::Job {
    pub(super) fn cancelling(&self) -> bool {
        self.work
            .as_ref()
            .is_some_and(|work| work.cancel.load(Ordering::Relaxed))
    }

    pub(super) fn progress_label(&self) -> String {
        if self.cancelling() {
            "Đang hủy…".into()
        } else if self.work.is_some() {
            format!("Đang tạo · xong {}/{}", self.made, self.request.units())
        } else {
            "Đang chờ".into()
        }
    }
}

//! The AI Studio dock panel: the whole request, its running jobs and its results.

use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
};

use craft_photo::{
    theme::Variant,
    ui::{
        buttons::Button,
        contract::{Props as _, Show as _, Sizing},
    },
};
use eframe::egui;
use photocraft_ui_egui::PhotocraftApp;

use super::{
    Aspect, Editor, MAX_JOBS, Mode, Preferences, Result, recall_selection,
    review::{Step, active_target},
    selection_bounds, upscale,
};

const PROMPT: &str = "photo-ai-panel-prompt";

/// A single choice shown as a row of equal buttons.
fn choices<T: Copy + PartialEq>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    let gap = 4.0;
    let width = (ui.available_width() - gap * (options.len() as f32 - 1.0)) / options.len() as f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.spacing_mut().button_padding.x = 2.0;
        for (option, label) in options {
            if ui
                .add_sized(
                    [width, 26.0],
                    egui::Button::selectable(value == option, *label).corner_radius(4),
                )
                .clicked()
            {
                *value = *option;
            }
        }
    });
}

fn caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.strong(text);
}

impl Editor {
    /// Changes whenever the panel would show something new. While the pointer or the keyboard is in the panel every
    /// pass counts, so its fields and menus stay live.
    pub fn panel_version(&self, ctx: &egui::Context) -> u64 {
        let pointer = ctx.input(|input| input.pointer.latest_pos());
        let live = self.optimize.is_some()
            || self.references.scanning()
            || pointer
                .zip(self.panel_rect)
                .is_some_and(|(at, rect)| rect.expand(8.0).contains(at))
            || ctx.memory(|memory| memory.focused().is_some())
            || egui::Popup::is_any_open(ctx);
        let mut hasher = DefaultHasher::new();
        if live {
            ctx.cumulative_pass_nr().hash(&mut hasher);
        }
        (&self.prompt, &self.status, self.failed, self.mode as u8).hash(&mut hasher);
        (self.next_task, self.rerun.is_some()).hash(&mut hasher);
        for job in &self.jobs {
            (
                job.request.id,
                job.made,
                job.work.is_some(),
                job.cancelling(),
            )
                .hash(&mut hasher);
        }
        self.footer_height.to_bits().hash(&mut hasher);
        for item in &self.completed {
            let open = item.review.as_ref().map(|review| review.open);
            (item.request.id, &item.status, open, item.recovered.len()).hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn panel(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui) {
        if super::bar::measuring(ui) {
            // The dock runs the body once more to measure it. The panel fills its group at any size.
            let room = ui.available_size();
            let height = if room.y.is_finite() { room.y } else { 240.0 };
            ui.allocate_exact_size(egui::vec2(room.x, height), egui::Sense::hover());
            return;
        }
        self.panel_rect = Some(ui.max_rect());
        let mut settings = self.settings.take().unwrap_or_else(Preferences::load);
        // Before the field sees the key, so it does not add a line.
        let send = ui.memory(|memory| memory.has_focus(egui::Id::unique(PROMPT)))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let blocker = self.blocker(photo);
        let footer = egui::Panel::bottom("photo-ai-submit")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ui, |ui| self.footer(photo, ui, blocker.as_deref()));
        let submit = footer.inner;
        // The footer gets the room it took the last time, and the dock replays the panel until its version changes: a
        // new height has to draw it once more.
        let height = footer.response.rect.height().round();
        if self.footer_height != height {
            self.footer_height = height;
            ui.ctx().request_repaint();
        }
        egui::ScrollArea::vertical()
            .id_salt("photo-ai-form")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                        self.form(photo, ui, &mut settings);
                        self.history(photo, ui);
                    });
            });
        let typing = ui.memory(|memory| memory.focused().is_some());
        if self.preferences_dirty && !typing {
            self.preferences_dirty = false;
            if let Err(error) = settings.save() {
                self.fail(error);
            }
        }
        self.settings = Some(settings);
        if submit || send && blocker.is_none() {
            self.submit(photo, ui.ctx());
        }
    }

    /// Why the request cannot be sent now.
    fn blocker(&mut self, photo: &PhotocraftApp) -> Option<String> {
        if photo.session.active().is_none() {
            return Some("Mở ảnh để bắt đầu.".into());
        }
        if self.optimize.is_some() {
            return Some("Đang tối ưu prompt…".into());
        }
        if self.jobs.len() >= MAX_JOBS {
            return Some("Danh sách tác vụ đã đầy.".into());
        }
        if self.rerun.is_none()
            && matches!(self.mode, Mode::Edit | Mode::Fill)
            && self.selection_size(photo).is_none()
        {
            return Some("Khoanh vùng cần chỉnh trên ảnh.".into());
        }
        if matches!(self.mode, Mode::Edit | Mode::New) && self.prompt.trim().is_empty() {
            return Some("Nhập mô tả để tiếp tục.".into());
        }
        self.current_plan(photo).and_then(Result::err)
    }

    /// The selection's size on the canvas, kept until the document changes.
    fn selection_size(&mut self, photo: &PhotocraftApp) -> Option<(u32, u32)> {
        let doc = &photo.session.active()?.doc;
        let key = Arc::downgrade(doc);
        if let Some((cached, size)) = &self.selection
            && cached.ptr_eq(&key)
        {
            return *size;
        }
        let size = selection_bounds(doc)
            .ok()
            .map(|rect| (rect.width(), rect.height()));
        self.selection = Some((key, size));
        size
    }

    fn footer(
        &mut self,
        photo: &mut PhotocraftApp,
        ui: &mut egui::Ui,
        blocker: Option<&str>,
    ) -> bool {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        self.running(ui);
        if let Some(index) = self.open_review(photo) {
            self.result_card(photo, ui, index);
        }
        let label = if self.rerun.is_some() {
            "Chạy lại"
        } else {
            self.mode.action()
        };
        let clicked = Button::new(label)
            .variant(Variant::PRIMARY)
            .sizing(Sizing::FillWidth)
            .enabled(blocker.is_none())
            .tooltip("⌘/Ctrl + Enter")
            .id_salt("photo-ai-send")
            .show(ui)
            .clicked();
        let (text, color) = if self.failed && !self.status.is_empty() {
            (self.status.as_str(), ui.visuals().error_fg_color)
        } else {
            (
                blocker.unwrap_or(&self.status),
                ui.visuals().weak_text_color(),
            )
        };
        if !text.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(text).small().color(color)).wrap());
        }
        clicked
    }

    fn running(&mut self, ui: &mut egui::Ui) {
        let mut cancel = None;
        for (index, job) in self.jobs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!job.cancelling(), egui::Button::new("Hủy").small())
                        .clicked()
                    {
                        cancel = Some(index);
                    }
                    ui.weak(job.progress_label());
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(job.request.title()).truncate())
                            .on_hover_text(&job.request.source.name);
                    });
                });
            });
            ui.add(
                egui::ProgressBar::new(job.made as f32 / job.request.units().max(1) as f32)
                    .desired_height(4.0),
            );
        }
        if let Some(index) = cancel {
            self.cancel_job(index);
        }
    }

    fn result_card(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui, index: usize) {
        let mut step = None;
        let full = self.jobs.len() >= MAX_JOBS;
        let item = &mut self.completed[index];
        let title = item.request.title();
        let warning = item.changed;
        let Some(review) = &mut item.review else {
            return;
        };
        let shown = photo
            .session
            .active()
            .map_or(0, |state| review.shown(&state.doc));
        egui::Frame::group(ui.style())
            .inner_margin(8)
            .corner_radius(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong("Kết quả");
                    ui.add(egui::Label::new(egui::RichText::new(&title).weak()).truncate())
                        .on_hover_text(&title);
                });
                ui.horizontal(|ui| {
                    let side = ((ui.available_width() - 18.0) / 4.0).clamp(36.0, 64.0);
                    for (at, thumb) in review.thumbs.iter_mut().enumerate() {
                        let label = format!("Biến thể {}", at + 1);
                        let reply = match thumb.texture(ui.ctx()) {
                            Some(texture) => ui.add_sized(
                                [side, side],
                                egui::Button::image(
                                    egui::Image::new(texture)
                                        .fit_to_exact_size(egui::Vec2::splat(side - 6.0)),
                                )
                                .selected(at == shown)
                                .corner_radius(4),
                            ),
                            None => ui.add_sized(
                                [side, side],
                                egui::Button::selectable(at == shown, (at + 1).to_string()),
                            ),
                        };
                        if at == shown {
                            ui.painter().rect_stroke(
                                reply.rect,
                                4.0,
                                egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if reply.on_hover_text(label).clicked() && at != shown {
                            step = Some(Step::Show(at));
                        }
                    }
                });
                if warning {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(super::CHANGED)
                                .small()
                                .color(ui.visuals().warn_fg_color),
                        )
                        .wrap(),
                    );
                }
                ui.horizontal(|ui| {
                    let keep = Button::new("Giữ")
                        .variant(Variant::PRIMARY)
                        .id_salt("photo-ai-keep");
                    if keep.show(ui).clicked() {
                        step = Some(Step::Keep);
                    }
                    let repeat = Button::new("Tạo lại")
                        .enabled(!full)
                        .tooltip("Chạy lại yêu cầu này; kết quả hiện tại vẫn còn")
                        .id_salt("photo-ai-repeat");
                    if repeat.show(ui).clicked() {
                        step = Some(Step::Repeat);
                    }
                    let discard = Button::new("Bỏ")
                        .variant(Variant::GHOST)
                        .id_salt("photo-ai-discard");
                    if discard.show(ui).clicked() {
                        step = Some(Step::Discard);
                    }
                });
            });
        if let Some(step) = step {
            self.review_step(photo, ui.ctx(), index, step);
        }
    }

    fn form(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui, settings: &mut Preferences) {
        let editing = self.optimize.is_none();
        ui.add_enabled_ui(editing && self.rerun.is_none(), |ui| {
            choices(
                ui,
                &mut self.mode,
                &[
                    (Mode::Edit, "Sửa"),
                    (Mode::Fill, "Điền"),
                    (Mode::New, "Tạo mới"),
                    (Mode::Upscale, "Upscale"),
                ],
            );
        });
        if self.rerun.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.weak("Dùng ảnh, vùng chọn và tham chiếu của lượt trước.");
                if ui.small_button("Quay về ảnh hiện tại").clicked() {
                    self.rerun = None;
                }
            });
        } else {
            self.context_line(photo, ui);
        }

        caption(
            ui,
            if matches!(self.mode, Mode::Fill | Mode::Upscale) {
                "Mô tả (không bắt buộc)"
            } else {
                "Mô tả"
            },
        );
        let field = ui.add_enabled(
            editing,
            egui::TextEdit::multiline(&mut self.prompt)
                .id(egui::Id::unique(PROMPT))
                .hint_text("Ví dụ: đổi áo sang màu đỏ. Gõ @ để chọn nhân vật.")
                .char_limit(super::PROMPT_LIMIT)
                .desired_rows(4)
                .margin(egui::Margin::same(7))
                .desired_width(f32::INFINITY),
        );
        if super::references::mention_open(&self.prompt) {
            egui::Frame::group(ui.style())
                .inner_margin(6)
                .show(ui, |ui| self.mentions(ui, field.id, settings));
        }
        self.prompt_tools(photo, ui, settings);

        if self.rerun.is_none() {
            caption(ui, "Ảnh tham chiếu");
            match self.references.ui(ui, photo) {
                Ok(true) => self.choose_profiles(ui.ctx(), settings),
                Ok(false) => {}
                Err(error) => self.fail(error),
            }
        }

        match self.mode {
            Mode::Upscale => {
                caption(ui, "Chất lượng");
                choices(
                    ui,
                    &mut self.quality,
                    &[
                        (upscale::Quality::Saving, upscale::Quality::Saving.label()),
                        (upscale::Quality::Sharp, upscale::Quality::Sharp.label()),
                    ],
                );
                if let Some(Ok(plan)) = self.current_plan(photo) {
                    ui.weak(format!(
                        "{} ô, mỗi ô một lượt ảnh. Phóng khoảng {:.1}×.",
                        plan.tiles.len(),
                        plan.enlargement.max(1.0)
                    ));
                }
            }
            mode => {
                caption(ui, "Biến thể");
                self.variants = self.variants.clamp(1, 4);
                choices(
                    ui,
                    &mut self.variants,
                    &[(1, "1"), (2, "2"), (3, "3"), (4, "4")],
                );
                if mode == Mode::New {
                    caption(ui, "Tỉ lệ ảnh");
                    ui.horizontal_wrapped(|ui| {
                        for ratio in Aspect::ALL {
                            ui.selectable_value(&mut self.aspect, ratio, ratio.label());
                        }
                    });
                }
            }
        }

        ui.add_space(4.0);
        egui::CollapsingHeader::new("Phong cách")
            .id_salt("photo-ai-style")
            .show(ui, |ui| {
                self.preferences_dirty |= ui
                    .checkbox(&mut settings.use_style, "Dùng preset phong cách")
                    .changed();
                if settings.use_style {
                    self.preferences_dirty |= ui
                        .add(
                            egui::TextEdit::multiline(&mut settings.style)
                                .hint_text("TTPQ Comic Blend")
                                .char_limit(8000)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        )
                        .changed();
                }
            });
        if matches!(self.mode, Mode::Edit | Mode::Fill) {
            egui::CollapsingHeader::new("Hòa vào ảnh gốc")
                .id_salt("photo-ai-blend")
                .show(ui, |ui| {
                    ui.checkbox(&mut self.finish.feather, "Hòa mép");
                    ui.checkbox(&mut self.finish.match_color, "Khớp màu");
                    ui.checkbox(&mut self.finish.align, "Căn lệch");
                    ui.checkbox(&mut self.finish.sharpness, "Khớp độ nét");
                    ui.checkbox(&mut self.finish.grain, "Khớp grain");
                });
        }
    }

    fn context_line(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui) {
        let Some(state) = photo.session.active() else {
            ui.weak("Chưa mở ảnh");
            return;
        };
        let canvas = state.doc.bounds();
        let text = match (self.mode, self.selection_size(photo)) {
            (Mode::New, _) => "Tạo ảnh mới, không gửi ảnh đang mở".into(),
            (_, Some((width, height))) => format!("Vùng chọn: {width} × {height} px"),
            (Mode::Upscale, None) => {
                format!("Toàn ảnh: {} × {} px", canvas.width(), canvas.height())
            }
            (_, None) => "Chưa có vùng chọn".into(),
        };
        let recall = self
            .completed
            .iter()
            .position(|item| {
                item.request.source.selection.is_some()
                    && active_target(photo, &item.request).is_some()
            })
            .filter(|_| state.doc.selection.is_none() && self.mode != Mode::New);
        let clicked = ui
            .horizontal_wrapped(|ui| {
                ui.weak(text);
                recall.filter(|_| ui.small_button("Nạp vùng chọn cũ").clicked())
            })
            .inner;
        if let Some(index) = clicked
            && let Err(error) = recall_selection(photo, &self.completed[index].request)
        {
            self.fail(error);
        }
    }

    fn prompt_tools(
        &mut self,
        photo: &PhotocraftApp,
        ui: &mut egui::Ui,
        settings: &mut Preferences,
    ) {
        ui.horizontal_wrapped(|ui| {
            if self.optimize.is_some() {
                if ui.button("Dừng tối ưu").clicked() {
                    self.optimize = None;
                    self.say("Đã dừng tối ưu prompt.");
                }
            } else {
                let ready = self.rerun.is_none() && !self.prompt.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new("Tối ưu prompt"))
                    .on_hover_text("Codex xem ảnh và viết lại ý của bạn cho rõ. Không tạo ảnh.")
                    .clicked()
                {
                    let selected = self.selection_size(photo).is_some();
                    self.optimize_prompt(photo, ui.ctx(), selected);
                }
            }
            if !settings.recent.is_empty() {
                ui.menu_button("Gần đây", |ui| {
                    ui.set_max_width(320.0);
                    for prompt in &settings.recent {
                        if ui
                            .add(egui::Button::new(prompt).truncate())
                            .on_hover_text(prompt)
                            .clicked()
                        {
                            self.prompt.clone_from(prompt);
                            ui.close();
                        }
                    }
                });
            }
        });
    }

    /// The characters that match the `@name` at the end of the prompt.
    pub(super) fn mentions(
        &mut self,
        ui: &mut egui::Ui,
        field: egui::Id,
        settings: &mut Preferences,
    ) {
        match self
            .references
            .mentions(ui, &mut self.prompt, settings.profile_folder.as_deref())
        {
            Ok(true) => {
                // Typing goes on after the name.
                let end = egui::text::CCursor::new(self.prompt.chars().count());
                let mut state = egui::TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), field);
                ui.memory_mut(|memory| memory.request_focus(field));
            }
            Ok(false) => {}
            Err(error) => self.fail(error),
        }
        if ui.small_button("Thư mục profile…").clicked() {
            self.choose_profiles(ui.ctx(), settings);
        }
    }

    fn choose_profiles(&mut self, ctx: &egui::Context, settings: &mut Preferences) {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        self.references.reload(Some(&folder), ctx);
        settings.profile_folder = Some(folder);
        if let Err(error) = settings.save() {
            self.fail(error);
        }
    }

    fn history(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui) {
        enum Action {
            Edit,
            Recall,
            Recover,
            Tile(usize),
        }
        if self.completed.is_empty() {
            return;
        }
        let mut action = None;
        egui::CollapsingHeader::new(format!("Lượt gần đây ({})", self.completed.len()))
            .id_salt("photo-ai-history")
            .default_open(true)
            .show(ui, |ui| {
                for (index, item) in self.completed.iter().enumerate() {
                    if index != 0 {
                        ui.separator();
                    }
                    let title = item.request.title();
                    ui.add(egui::Label::new(egui::RichText::new(&title).strong()).truncate())
                        .on_hover_text(format!("{}\n{}", item.request.source.name, title));
                    let color = if item.failed {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().weak_text_color()
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(&item.status).small().color(color))
                            .wrap(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if let Some(tiles) = &item.retry {
                            let free = self.jobs.len() < MAX_JOBS
                                && !self
                                    .jobs
                                    .iter()
                                    .any(|job| job.request.id == item.request.id);
                            for (tile, error) in tiles.errors.iter().enumerate() {
                                let Some(error) = error else { continue };
                                if ui
                                    .add_enabled(
                                        free,
                                        egui::Button::new(format!("Chạy lại ô {}", tile + 1))
                                            .small(),
                                    )
                                    .on_hover_text(error)
                                    .clicked()
                                {
                                    action = Some((index, Action::Tile(tile)));
                                }
                            }
                        }
                        if !item.recovered.is_empty() && ui.small_button("Mở ảnh kết quả").clicked()
                        {
                            action = Some((index, Action::Recover));
                        }
                        if ui
                            .small_button("Sửa và chạy lại")
                            .on_hover_text("Đưa mô tả của lượt này trở lại ô nhập")
                            .clicked()
                        {
                            action = Some((index, Action::Edit));
                        }
                        if item.request.source.selection.is_some()
                            && ui.small_button("Nạp vùng chọn").clicked()
                        {
                            action = Some((index, Action::Recall));
                        }
                    });
                }
            });
        let Some((index, action)) = action else {
            return;
        };
        let result = match action {
            Action::Edit => {
                let request = self.completed[index].request.clone();
                self.prompt.clone_from(&request.prompt);
                self.mode = request.mode;
                self.aspect = request.aspect;
                self.variants = request.count;
                self.rerun = Some(request);
                Ok(())
            }
            Action::Recall => recall_selection(photo, &self.completed[index].request),
            Action::Recover => {
                let item = &mut self.completed[index];
                photo
                    .open_bytes("Kết quả AI.png", &item.recovered[0])
                    .map(|_| {
                        item.recovered.remove(0);
                    })
            }
            Action::Tile(tile) => {
                let tiles = self.completed[index].retry.clone();
                self.repeat(photo, ui.ctx(), index, tiles.map(|tiles| (tiles, tile)))
            }
        };
        if let Err(error) = result {
            self.fail(error);
        }
    }
}

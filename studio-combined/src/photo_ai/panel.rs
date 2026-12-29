//! The AI Studio dock panel: the whole request, its running jobs and its results.

use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::Arc,
};

use craft_photo::{
    behavior::IconId,
    theme::Variant,
    ui::{
        buttons::{Button, IconButton},
        choice::{Checkbox, Segmented, SegmentedLayout},
        contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing, Trigger},
        menu::Menu,
        runtime::{access::PopupKind, overlay},
        sections::Section,
    },
};
use eframe::egui;
use photocraft_ui_egui::PhotocraftApp;

use super::{
    Aspect, Completed, Editor, Job, MAX_JOBS, Mode, PROMPT_LIMIT, Preferences, Result, clock,
    recall_selection,
    references::{Pick, Request as ReferenceRequest},
    review::{Step, active_target},
    selection_bounds, upscale,
};

pub(super) const PROMPT: &str = "photo-ai-panel-prompt";
/// The width of the names in front of the options, so the options line up.
const NAME_WIDTH: f32 = 76.0;
const THUMB: f32 = 34.0;

/// One choice out of a few, over the whole width.
fn choices<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut egui::Ui,
    name: &'static str,
    value: &mut T,
    options: &[(T, &'static str)],
) {
    let entries: Vec<_> = options
        .iter()
        .map(|(option, label)| Entry::new(option.clone(), *label))
        .collect();
    Segmented::new(name, Bind::bound(value), &entries)
        .layout(SegmentedLayout::Row)
        .sizing(Sizing::FillWidth)
        .show(ui);
}

/// An option with its name in front.
fn option_row(ui: &mut egui::Ui, name: &str, content: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(NAME_WIDTH, 24.0), egui::Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            name,
            egui::TextStyle::Body.resolve(ui.style()),
            ui.visuals().weak_text_color(),
        );
        ui.vertical(|ui| content(ui));
    });
}

pub(super) fn small(text: impl Into<String>, color: egui::Color32) -> egui::RichText {
    egui::RichText::new(text).small().color(color)
}

/// A button that shows an icon only and opens a menu of `entries`. Returns the picked one.
pub(super) fn icon_menu<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut egui::Ui,
    icon: &'static str,
    name: &'static str,
    entries: &[Entry<T>],
) -> Option<T> {
    let button = IconButton::new(IconId::new(icon))
        .label(name)
        .tooltip(name)
        .popup(PopupKind::Menu)
        .show(ui);
    Menu::new(name)
        .opened_by(&button, Trigger::Press)
        .pick(ui, entries)
        .picked
}

/// The square picture of a list row, cropped to fill it. With a `name` it is a button.
pub(super) fn thumbnail(
    ui: &mut egui::Ui,
    texture: &egui::TextureHandle,
    side: f32,
    name: Option<&str>,
) -> egui::Response {
    let sense = if name.is_some() { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, reply) = ui.allocate_exact_size(egui::Vec2::splat(side), sense);
    paint_cover(ui, texture, rect, 4.0);
    let Some(name) = name else {
        return reply;
    };
    reply.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if reply.hovered() || reply.has_focus() {
        let edge = egui::Stroke::new(1.0, ui.visuals().selection.bg_fill);
        ui.painter().rect_stroke(rect, 4.0, edge, egui::StrokeKind::Inside);
    }
    reply.on_hover_text(name).on_hover_cursor(egui::CursorIcon::ZoomIn)
}

fn paint_cover(ui: &egui::Ui, texture: &egui::TextureHandle, rect: egui::Rect, radius: f32) {
    let size = texture.size_vec2();
    let part = egui::Vec2::splat(size.min_elem()) / size;
    let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), part);
    egui::Image::new((texture.id(), rect.size()))
        .uv(uv)
        .corner_radius(radius)
        .paint_at(ui, rect);
}

/// Shows `content` on the surface of an input box. The edge is lit while `lit` says so for what `content` returned.
fn card<R>(
    ui: &mut egui::Ui,
    lit: impl FnOnce(&R) -> bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let visuals = ui.visuals();
    let edge = visuals.widgets.noninteractive.bg_stroke;
    let accent = visuals.selection.bg_fill;
    let mut frame = egui::Frame::new()
        .fill(visuals.extreme_bg_color)
        .stroke(egui::Stroke::new(1.0, edge.color))
        .corner_radius(6)
        .inner_margin(6)
        .begin(ui);
    frame
        .content_ui
        .set_width(frame.content_ui.available_width());
    let result = content(&mut frame.content_ui);
    if lit(&result) {
        frame.frame.stroke.color = accent;
    }
    frame.end(ui);
    result
}

impl Completed {
    /// How long the run took, and each of its images when there are several.
    fn time_label(&self) -> String {
        let total = clock(self.took);
        if let Some(plan) = &self.request.plan {
            let count = plan.tiles.len();
            return match self.times.first() {
                Some(time) => format!(
                    "{count} ô trong {}, khoảng {} mỗi ô",
                    clock(*time),
                    clock(*time / count.max(1) as u32)
                ),
                None => format!("Chạy {total}"),
            };
        }
        match self.times.as_slice() {
            [] => format!("Chạy {total}"),
            [time] => format!("Chạy {}", clock(*time)),
            times => {
                let each: Vec<_> = times.iter().map(|time| clock(*time)).collect();
                format!("{} · tổng {total}", each.join(", "))
            }
        }
    }
}

impl Editor {
    /// Changes whenever the panel would show something new. While the pointer or the keyboard is in the panel every
    /// pass counts, so its fields and menus stay live.
    pub fn panel_version(&self, ctx: &egui::Context) -> u64 {
        let pointer = ctx.input(|input| input.pointer.latest_pos());
        let live = self.optimize.is_some()
            || self.copier.busy()
            || self.references.scanning()
            || pointer
                .zip(self.panel_rect)
                .is_some_and(|(at, rect)| rect.expand(8.0).contains(at))
            || ctx.memory(|memory| memory.focused().is_some())
            || egui::Popup::is_any_open(ctx)
            || !overlay::open_popups(ctx).is_empty();
        let mut hasher = DefaultHasher::new();
        if live {
            ctx.cumulative_pass_nr().hash(&mut hasher);
        }
        (&self.prompt, &self.status, self.failed, self.mode as u8).hash(&mut hasher);
        (self.next_task, self.rerun.is_some()).hash(&mut hasher);
        for job in &self.jobs {
            (
                job.request.id,
                job.elapsed().as_secs(),
                job.made,
                job.work.is_some(),
                job.cancelling(),
            )
                .hash(&mut hasher);
        }
        self.footer_height.to_bits().hash(&mut hasher);
        self.note.as_ref().map(|note| &note.text).hash(&mut hasher);
        (self.style_draft.is_some(), self.style_delete).hash(&mut hasher);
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
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)))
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
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 8.0);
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
        let review = self.open_review(photo);
        if let Some(index) = review {
            self.result_card(photo, ui, index);
        }
        let label = if self.rerun.is_some() {
            "Chạy lại"
        } else {
            self.mode.action()
        };
        let clicked = Button::new(label)
            .variant(Variant::PRIMARY)
            .icon(IconId::new("sparkles"))
            .sizing(Sizing::FillWidth)
            .enabled(blocker.is_none())
            .tooltip("⌘/Ctrl + Enter")
            .id_salt("photo-ai-send")
            .show(ui)
            .clicked();
        let (text, color) = if self.failed && !self.status.is_empty() {
            (self.status.as_str(), ui.visuals().error_fg_color)
        } else {
            // The result card already says what was made.
            let status = if review.is_some() { "" } else { &self.status };
            (blocker.unwrap_or(status), ui.visuals().weak_text_color())
        };
        if !text.is_empty() {
            ui.vertical_centered(|ui| ui.add(egui::Label::new(small(text, color)).wrap()));
        }
        clicked
    }

    fn running(&mut self, ui: &mut egui::Ui) {
        let mut cancel = None;
        for (index, job) in self.jobs.iter().enumerate() {
            let weak = ui.visuals().weak_text_color();
            card(
                ui,
                |_: &()| false,
                |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if IconButton::new(IconId::new("close"))
                                .label("Hủy")
                                .tooltip("Hủy")
                                .enabled(!job.cancelling())
                                .id_salt(("photo-ai-cancel", job.request.id))
                                .show(ui)
                                .clicked()
                            {
                                cancel = Some(index);
                            }
                            ui.label(small(job.progress_label(), weak));
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(job.request.title()).truncate())
                                        .on_hover_text(&job.request.source.name);
                                },
                            );
                        });
                    });
                    ui.add(
                        egui::ProgressBar::new(job.made as f32 / job.request.units().max(1) as f32)
                            .desired_height(3.0),
                    );
                    let times = job.times_label();
                    if !times.is_empty() {
                        ui.add(egui::Label::new(small(times, weak)).wrap());
                    }
                },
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
        let took = clock(item.took);
        let warning = item.changed;
        let Some(review) = &mut item.review else {
            return;
        };
        let shown = photo
            .session
            .active()
            .map_or(0, |state| review.shown(&state.doc));
        let weak = ui.visuals().weak_text_color();
        let several = review.thumbs.len() > 1;
        card(
            ui,
            |_: &()| false,
            |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(small(&took, weak))
                            .on_hover_text("Thời gian chạy của cả lượt");
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&title).strong()).truncate(),
                            )
                            .on_hover_text(&title);
                        });
                    });
                });
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let side = ((ui.available_width() - gap * 3.0) / 4.0).clamp(36.0, 72.0);
                    for (at, thumb) in review.thumbs.iter_mut().enumerate() {
                        let time = clock(thumb.took);
                        ui.vertical(|ui| {
                            ui.set_width(side);
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let (rect, reply) = ui
                                .allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
                            match thumb.texture(ui.ctx()) {
                                Some(texture) => paint_cover(ui, texture, rect, 4.0),
                                None => {
                                    ui.painter().rect_filled(
                                        rect,
                                        4.0,
                                        ui.visuals().faint_bg_color,
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        (at + 1).to_string(),
                                        egui::TextStyle::Body.resolve(ui.style()),
                                        ui.visuals().text_color(),
                                    );
                                }
                            }
                            let edge = if at == shown && several {
                                Some(egui::Stroke::new(2.0, ui.visuals().selection.bg_fill))
                            } else {
                                reply
                                    .hovered()
                                    .then(|| ui.visuals().widgets.hovered.bg_stroke)
                            };
                            if let Some(edge) = edge {
                                let inside = egui::StrokeKind::Inside;
                                ui.painter().rect_stroke(rect, 4.0, edge, inside);
                            }
                            if several {
                                ui.vertical_centered(|ui| ui.label(small(&time, weak)));
                            }
                            reply.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Button,
                                    true,
                                    at == shown,
                                    format!("Biến thể {}", at + 1),
                                )
                            });
                            let reply =
                                reply.on_hover_text(format!("Biến thể {} · {time}", at + 1));
                            if reply.clicked() && at != shown {
                                step = Some(Step::Show(at));
                            }
                        });
                    }
                });
                if warning {
                    let color = ui.visuals().warn_fg_color;
                    ui.add(egui::Label::new(small(super::CHANGED, color)).wrap());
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
            },
        );
        if let Some(step) = step {
            self.review_step(photo, ui.ctx(), index, step);
        }
    }

    fn form(&mut self, photo: &mut PhotocraftApp, ui: &mut egui::Ui, settings: &mut Preferences) {
        ui.add_enabled_ui(self.optimize.is_none() && self.rerun.is_none(), |ui| {
            choices(
                ui,
                "Kiểu tác vụ",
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
                let weak = ui.visuals().weak_text_color();
                ui.label(small(
                    "Dùng ảnh, vùng chọn và tham chiếu của lượt trước.",
                    weak,
                ));
                if ui.small_button("Quay về ảnh hiện tại").clicked() {
                    self.rerun = None;
                }
            });
        } else {
            self.context_line(photo, ui);
        }
        self.composer(photo, ui, settings);
        self.options(photo, ui);
        self.style_sections(ui, settings);
    }

    /// The prompt with its reference images and tools, in one box.
    fn composer(
        &mut self,
        photo: &mut PhotocraftApp,
        ui: &mut egui::Ui,
        settings: &mut Preferences,
    ) {
        let editing = self.optimize.is_none();
        let hint = match self.mode {
            Mode::Edit => "Mô tả thay đổi, ví dụ: đổi áo sang màu đỏ. Gõ @ để chọn nhân vật.",
            Mode::Fill => "Mô tả thứ cần điền (không bắt buộc). Gõ @ để chọn nhân vật.",
            Mode::New => "Mô tả ảnh cần tạo. Gõ @ để chọn nhân vật.",
            Mode::Upscale => "Chi tiết cần giữ rõ (không bắt buộc).",
        };
        card(
            ui,
            |field: &egui::Response| field.has_focus(),
            |ui| {
                let edit = egui::TextEdit::multiline(&mut self.prompt)
                    .hint_text(hint)
                    .char_limit(PROMPT_LIMIT)
                    .desired_rows(4)
                    .frame(egui::Frame::new().inner_margin(2))
                    .desired_width(f32::INFINITY);
                let (id, align) = (egui::Id::unique(PROMPT), egui::RectAlign::BOTTOM_START);
                let folder = settings.profile_folder.as_deref();
                let references = &mut self.references;
                let (field, pick) = ui
                    .add_enabled_ui(editing, |ui| references.field(ui, id, edit, align, folder))
                    .inner;
                self.take_mention(ui.ctx(), id, pick, settings);
                if self.rerun.is_none() {
                    match self.references.list(ui) {
                        Some(Ok(view)) => self.view = Some(view),
                        Some(Err(error)) => self.fail(error),
                        None => {}
                    }
                }
                self.prompt_tools(photo, ui, settings);
                field
            },
        );
    }

    fn options(&mut self, photo: &PhotocraftApp, ui: &mut egui::Ui) {
        if self.mode == Mode::Upscale {
            option_row(ui, "Chất lượng", |ui| {
                choices(
                    ui,
                    "Chất lượng",
                    &mut self.quality,
                    &[
                        (upscale::Quality::Saving, upscale::Quality::Saving.label()),
                        (upscale::Quality::Sharp, upscale::Quality::Sharp.label()),
                    ],
                );
            });
            if let Some(Ok(plan)) = self.current_plan(photo) {
                let text = format!(
                    "{} ô, mỗi ô một lượt ảnh. Phóng khoảng {:.1}×.",
                    plan.tiles.len(),
                    plan.enlargement.max(1.0)
                );
                ui.label(small(text, ui.visuals().weak_text_color()));
            }
            return;
        }
        option_row(ui, "Biến thể", |ui| {
            self.variants = self.variants.clamp(1, 4);
            choices(
                ui,
                "Biến thể",
                &mut self.variants,
                &[(1, "1"), (2, "2"), (3, "3"), (4, "4")],
            );
        });
        if self.mode == Mode::New {
            option_row(ui, "Tỉ lệ", |ui| {
                let entries = Aspect::ALL.map(|ratio| Entry::new(ratio, ratio.label()));
                craft_photo::ui::pickers::Select::new(
                    "Tỉ lệ",
                    Bind::bound(&mut self.aspect),
                    &entries,
                )
                .sizing(Sizing::FillWidth)
                .show(ui);
            });
        }
    }

    fn style_sections(&mut self, ui: &mut egui::Ui, settings: &mut Preferences) {
        self.style_section(ui, settings);
        if matches!(self.mode, Mode::Edit | Mode::Fill) {
            Section::new("Hòa vào ảnh gốc")
                .initially_open(false)
                .id_salt("photo-ai-blend")
                .show(ui, |ui, _| {
                    ui.columns(2, |columns| {
                        for (at, (name, value)) in [
                            ("Hòa mép", &mut self.finish.feather),
                            ("Khớp màu", &mut self.finish.match_color),
                            ("Căn lệch", &mut self.finish.align),
                            ("Khớp độ nét", &mut self.finish.sharpness),
                            ("Khớp grain", &mut self.finish.grain),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            Checkbox::new(Bind::bound(value))
                                .label(name)
                                .show(&mut columns[at % 2]);
                        }
                    });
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
        let has_selection = state.doc.selection.is_some();
        let text = self.note.as_ref().map_or(text, |note| note.text.clone());
        let mut copy = false;
        let clicked = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = if has_selection { "Chép vùng chọn" } else { "Chép toàn ảnh" };
                    copy = IconButton::new(IconId::new("copy"))
                        .label(name)
                        .tooltip(name)
                        .enabled(!self.copier.busy())
                        .id_salt("photo-ai-copy")
                        .show(ui)
                        .clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let weak = ui.visuals().weak_text_color();
                        let recall = recall.filter(|_| ui.small_button("Nạp vùng chọn cũ").clicked());
                        ui.add(egui::Label::new(small(&text, weak)).truncate()).on_hover_text(&text);
                        recall
                    })
                    .inner
                })
                .inner
            })
            .inner;
        if copy {
            self.copy_canvas(photo, ui.ctx());
        }
        if let Some(index) = clicked
            && let Err(error) = recall_selection(photo, &self.completed[index].request)
        {
            self.fail(error);
        }
    }

    /// The row under the prompt: add references, rewrite the prompt, take an earlier one.
    fn prompt_tools(
        &mut self,
        photo: &PhotocraftApp,
        ui: &mut egui::Ui,
        settings: &mut Preferences,
    ) {
        ui.horizontal(|ui| {
            if self.rerun.is_none() {
                match self.references.add_menu(ui, photo) {
                    Ok(Some(ReferenceRequest::ProfileFolder)) => {
                        self.choose_profiles(ui.ctx(), settings);
                    }
                    Ok(None) => {}
                    Err(error) => self.fail(error),
                }
            }
            if !settings.recent.is_empty() {
                let entries: Vec<_> = settings
                    .recent
                    .iter()
                    .enumerate()
                    .map(|(index, prompt)| Entry::new(index, shortened(prompt)))
                    .collect();
                if let Some(index) = icon_menu(ui, "clock", "Mô tả gần đây", &entries) {
                    self.prompt.clone_from(&settings.recent[index]);
                }
            }
            if self.optimize.is_some() {
                if Button::new("Dừng tối ưu")
                    .variant(Variant::GHOST)
                    .icon(IconId::new("close"))
                    .show(ui)
                    .clicked()
                {
                    self.optimize = None;
                    self.say("Đã dừng tối ưu prompt.");
                }
            } else if Button::new("Tối ưu")
                .variant(Variant::GHOST)
                .icon(IconId::new("wand"))
                .enabled(self.rerun.is_none() && !self.prompt.trim().is_empty())
                .tooltip("Codex xem ảnh và viết lại ý của bạn cho rõ. Không tạo ảnh.")
                .show(ui)
                .clicked()
            {
                let selected = self.selection_size(photo).is_some();
                self.optimize_prompt(photo, ui.ctx(), selected);
            }
            let count = self.prompt.chars().count();
            if count * 5 > PROMPT_LIMIT * 4 {
                let weak = ui.visuals().weak_text_color();
                ui.label(small(format!("{count}/{PROMPT_LIMIT}"), weak));
            }
        });
    }

    /// Does what the user took from the `@` list of the prompt `field`.
    pub(super) fn take_mention(
        &mut self,
        ctx: &egui::Context,
        field: egui::Id,
        pick: Option<Pick>,
        settings: &mut Preferences,
    ) {
        match pick {
            Some(Pick::Character(mark, path)) => {
                if let Err(error) = self.references.take_character(ctx, &mut self.prompt, field, &mark, &path) {
                    self.fail(error);
                }
            }
            Some(Pick::Folder) => self.choose_profiles(ctx, settings),
            None => {}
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
        #[derive(Clone, Copy, PartialEq)]
        enum Action {
            Edit,
            Recall,
            Recover,
            Copy,
            Tile(usize),
        }
        if self.completed.is_empty() {
            return;
        }
        let mut action = None;
        let busy = |id| self.jobs.iter().any(|job| job.request.id == id);
        let room = self.jobs.len() < MAX_JOBS;
        let completed = &mut self.completed;
        Section::new("Lượt gần đây")
            .id_salt("photo-ai-history")
            .show(ui, |ui, _| {
                for (index, item) in completed.iter_mut().enumerate() {
                    let free = room && !busy(item.request.id);
                    ui.push_id(("photo-ai-run", item.request.id), |ui| {
                        ui.horizontal(|ui| {
                            let picture = item
                                .review
                                .as_mut()
                                .and_then(|review| review.thumbs.last_mut())
                                .and_then(|thumb| thumb.texture(ui.ctx()));
                            if let Some(picture) = picture {
                                thumbnail(ui, picture, THUMB, None);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let mut entries =
                                        vec![Entry::new(Action::Edit, "Sửa và chạy lại")];
                                    if item.request.source.selection.is_some() {
                                        entries.push(Entry::new(Action::Recall, "Nạp vùng chọn"));
                                    }
                                    if item.can_copy(photo) {
                                        entries.push(Entry::new(Action::Copy, "Chép kết quả"));
                                    }
                                    if !item.recovered.is_empty() {
                                        entries.push(Entry::new(Action::Recover, "Mở ảnh kết quả"));
                                    }
                                    let errors = item.retry.iter().flat_map(|tiles| &tiles.errors);
                                    for (tile, error) in errors.enumerate() {
                                        if error.is_some() {
                                            let label = format!("Chạy lại ô {}", tile + 1);
                                            entries.push(
                                                Entry::new(Action::Tile(tile), label).enabled(free),
                                            );
                                        }
                                    }
                                    if let Some(picked) =
                                        icon_menu(ui, "more", "Thao tác với lượt này", &entries)
                                    {
                                        action = Some((index, picked));
                                    }
                                    ui.with_layout(
                                        egui::Layout::top_down(egui::Align::Min),
                                        |ui| run_text(ui, item),
                                    );
                                },
                            );
                        });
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
            Action::Copy => self.copy_result(photo, ui.ctx(), index),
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

/// A finished run in the list: its prompt, what came of it and how long it took.
fn run_text(ui: &mut egui::Ui, item: &Completed) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let title = item.request.title();
    ui.add(egui::Label::new(&title).truncate())
        .on_hover_text(format!("{}\n{title}", item.request.source.name));
    let weak = ui.visuals().weak_text_color();
    if item.failed {
        let color = ui.visuals().error_fg_color;
        ui.add(egui::Label::new(small(&item.status, color)).wrap());
    }
    ui.add(egui::Label::new(small(item.time_label(), weak)).wrap())
        .on_hover_text("Thời gian chạy");
}

/// A prompt as one line of a menu.
fn shortened(prompt: &str) -> String {
    const LENGTH: usize = 48;
    let line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LENGTH {
        return line;
    }
    let mut line: String = line.chars().take(LENGTH).collect();
    line.push('…');
    line
}

impl Job {
    /// The time each finished image took, then the running one's.
    fn times_label(&self) -> String {
        if self.request.plan.is_some() || self.request.units() < 2 || self.work.is_none() {
            return String::new();
        }
        let mut parts: Vec<_> = self
            .times
            .iter()
            .enumerate()
            .map(|(index, time)| format!("Hình {}: {}", index + 1, clock(*time)))
            .collect();
        if self.made < self.request.units() {
            let done = self.times.iter().sum();
            let time = clock(self.elapsed().saturating_sub(done));
            parts.push(format!("Hình {}: {time}…", self.made + 1));
        }
        parts.join("  ·  ")
    }
}

use crate::{
    approval::Mode,
    settings::{Model, Preferences, effort_label, selected_model},
    studio_style,
};
use designcraft_ui_egui::theme::Tokens;
use eframe::egui::{
    self, Align, Button, Frame, Layout, Popup, PopupCloseBehavior, RectAlign, ScrollArea, Stroke,
    TextStyle, Ui, WidgetInfo, pos2, vec2,
    text::{LayoutJob, TextFormat},
};

pub fn permissions(ui: &mut Ui, mode: &mut Mode, enabled: bool, height: f32, theme: &Tokens) {
    let response = ui.add_enabled(enabled, Button::new("")
        .min_size(vec2(height, height)).corner_radius(8).frame_when_inactive(false));
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, "Quyền của Codex"));
    let center = response.rect.center();
    let color = if !enabled {
        theme.text_disabled
    } else if *mode == Mode::FullAccess {
        ui.visuals().warn_fg_color
    } else {
        theme.text
    };
    let outline = [
        (0.0, -8.0), (6.4, -5.3), (6.4, 0.0), (5.3, 4.1),
        (2.5, 6.7), (0.0, 8.0), (-2.5, 6.7), (-5.3, 4.1), (-6.4, 0.0), (-6.4, -5.3),
    ];
    ui.painter().add(egui::Shape::closed_line(
        outline.into_iter().map(|(x, y)| center + vec2(x, y)).collect(),
        Stroke::new(1.35, color),
    ));
    ui.painter().add(egui::Shape::line(
        [(-2.6, 0.1), (-0.7, 2.1), (3.2, -2.4)].into_iter()
            .map(|(x, y)| pos2(center.x + x, center.y + y)).collect(),
        Stroke::new(1.35, color),
    ));
    let response = response.on_hover_text(format!("Quyền · {}", mode.title()))
        .on_disabled_hover_text("Có thể đổi quyền sau khi lượt hiện tại hoàn tất.");
    let popup = composer_popup(&response, RectAlign::TOP_START, theme);
    if !enabled {
        Popup::close_id(&response.ctx, popup.get_id());
        return;
    }
    popup.show(|ui| {
        studio_style::apply(ui, theme);
        ui.set_width(300.0);
        ui.strong("Quyền của Codex");
        ui.add_space(4.0);
        ScrollArea::vertical().max_height(popup_content_height(ui)).show(ui, |ui| {
            for option in [Mode::Ask, Mode::AutoReview, Mode::FullAccess] {
                if ui.add(Button::selectable(*mode == option, option.title())
                    .min_size(vec2(0.0, 32.0))).clicked()
                {
                    *mode = option;
                    ui.close();
                }
                ui.add(egui::Label::new(egui::RichText::new(option.description()).weak()).wrap());
                ui.add_space(7.0);
            }
        });
    });
}

pub fn model(
    ui: &mut Ui, prefs: &mut Preferences, models: &[Model], enabled: bool, height: f32, theme: &Tokens,
) {
    let selected = selected_model(prefs, models);
    let name = selected.map_or("Model mặc định", |model| model.label.as_str());
    let effort = current_effort(prefs, selected);
    let font = TextStyle::Body.resolve(ui.style());
    let mut label = LayoutJob::default();
    label.append(name, 0.0, TextFormat {
        font_id: font.clone(), color: theme.text_strong, ..Default::default()
    });
    if !effort.is_empty() {
        label.append(effort_label(effort), 6.0, TextFormat {
            font_id: font, color: theme.text_dim, ..Default::default()
        });
    }
    let tooltip = if effort.is_empty() {
        format!("Đổi model · {name}")
    } else {
        format!("Đổi model và effort · {name} · {}", effort_label(effort))
    };
    let response = ui.add_enabled(enabled, Button::new(label).truncate()
        .min_size(vec2(0.0, height)).corner_radius(8).frame_when_inactive(false))
        .on_hover_text(tooltip)
        .on_disabled_hover_text("Có thể đổi model và effort sau khi lượt hiện tại hoàn tất.");
    let popup = composer_popup(&response, RectAlign::TOP_END, theme);
    if !enabled {
        Popup::close_id(&response.ctx, popup.get_id());
        return;
    }
    popup.show(|ui| {
        studio_style::apply(ui, theme);
        ui.set_width(300.0);
        if models.is_empty() {
            ui.strong("Model");
            ui.weak("Studio sẽ hiện danh sách model khi kết nối được Codex.");
            return;
        }

        let max_height = popup_content_height(ui);
        ui.strong("Model");
        ScrollArea::vertical().max_height((max_height - 110.0).max(100.0)).show(ui, |ui| {
            let mut choose = None;
            if ui.add(Button::selectable(prefs.model.is_empty(), "Model mặc định")
                .min_size(vec2(0.0, 30.0))).clicked()
            {
                choose = Some("");
            }
            for model in models {
                if ui.add(Button::selectable(prefs.model == model.id, &model.label)
                    .wrap().min_size(vec2(0.0, 30.0))).clicked()
                {
                    choose = Some(model.id.as_str());
                }
            }
            if let Some(id) = choose
                && prefs.model != id
            {
                prefs.model = id.to_owned();
                prefs.effort.clear();
            }
        });
        let Some(model) = selected_model(prefs, models).filter(|model| !model.effort.is_empty()) else {
            return;
        };
        ui.separator();
        ui.strong("Effort");
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut prefs.effort, String::new(), "Mặc định");
            for effort in &model.effort {
                ui.selectable_value(&mut prefs.effort, effort.clone(), effort_label(effort));
            }
        });
    });
}

fn current_effort<'a>(prefs: &'a Preferences, model: Option<&'a Model>) -> &'a str {
    model.map_or("", |model| {
        if model.effort.contains(&prefs.effort) { &prefs.effort } else { &model.default_effort }
    })
}

fn composer_popup<'a>(anchor: &egui::Response, align: RectAlign, theme: &Tokens) -> Popup<'a> {
    Popup::from_toggle_button_response(anchor)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .layout(Layout::top_down_justified(Align::Min))
        .align(align)
        .width(300.0)
        .gap(7.0)
        .frame(Frame::new().fill(theme.panel).stroke(Stroke::new(1.0, theme.border))
            .corner_radius(10).inner_margin(12))
}

fn popup_content_height(ui: &Ui) -> f32 {
    (ui.ctx().content_rect().height() * 0.65).clamp(200.0, 490.0)
}

pub fn context_status(
    ui: &mut Ui,
    context: &crate::chat_context::Context,
    usage: &serde_json::Value,
    auto: &mut bool,
    theme: &Tokens,
) {
    use crate::chat_context::{AUTO_PERCENT, Usage};
    let snapshot = Usage::read(usage);
    let fraction = snapshot.as_ref().and_then(Usage::fraction);
    let percent = fraction.map(|value| format!("{:.0}%", value * 100.0));
    let active = context.is_compacting();
    let tooltip = if active {
        "Ngữ cảnh · Đang nén".into()
    } else if let Some(percent) = &percent {
        format!("Ngữ cảnh · Đã dùng {percent}")
    } else {
        "Ngữ cảnh · Chưa có tỷ lệ sử dụng".into()
    };

    let response = ui.add(Button::new("").min_size(vec2(26.0, 26.0))
        .corner_radius(7).frame_when_inactive(false)).on_hover_text(&tooltip);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &tooltip));
    let center = response.rect.center();
    let radius = 6.7;
    if active {
        crate::icons::Icon::DharmaWheel.paint(ui.painter(), egui::Rect::from_center_size(center, vec2(18.0, 18.0)), theme.icon);
    } else {
        ui.painter().circle_stroke(center, radius, Stroke::new(1.65, theme.text_dim.gamma_multiply(0.60)));
    }
    if !active && let Some(fraction) = fraction.filter(|value| *value > 0.0) {
        let color = if fraction >= (AUTO_PERCENT as f32 / 100.0) {
            ui.visuals().warn_fg_color
        } else {
            ui.visuals().selection.stroke.color
        };
        let points: Vec<_> = (0..=32).map(|index| {
            let angle = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * fraction * index as f32 / 32.0;
            center + radius * vec2(angle.cos(), angle.sin())
        }).collect();
        ui.painter().add(egui::Shape::line(points, Stroke::new(1.75, color)));
    }

    composer_popup(&response, RectAlign::TOP_END, theme).show(|ui| {
        studio_style::apply(ui, theme);
        ui.strong("Ngữ cảnh");
        ui.add_space(4.0);
        if let Some(snapshot) = &snapshot {
            if let (Some(window), Some(percent)) = (snapshot.window, &percent) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Đã dùng {percent}"));
                    ui.weak(format!("{} / {} token", tokens(snapshot.used), tokens(window)));
                });
                if let Some(fraction) = fraction {
                    ui.add(egui::ProgressBar::new(fraction).desired_width(ui.available_width()));
                }
            } else {
                ui.label(format!("Đã dùng {} token", tokens(snapshot.used)));
                ui.weak("Codex chưa báo dung lượng của model.");
            }
        } else {
            ui.weak("Đang chờ số liệu ngữ cảnh từ Codex.");
        }
        if active {
            ui.label("Đang nén ngữ cảnh…");
        } else if let Some(note) = &context.note {
            ui.weak(note);
        }
        ui.add_space(6.0);
        ui.separator();
        ui.checkbox(auto, "Tự động nén sớm").on_hover_cursor(egui::CursorIcon::PointingHand);
        if *auto {
            let threshold = snapshot.as_ref().and_then(|snapshot| snapshot.window)
                .map(|window| format!(" · {} token", tokens(Usage::threshold(window))))
                .unwrap_or_default();
            ui.weak(format!("Sau khi lượt hoàn tất, từ {AUTO_PERCENT}% dung lượng model{threshold}."));
        } else {
            ui.weak("Codex vẫn có thể nén theo ngưỡng tự động của model.");
        }
    });
}

fn tokens(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) { formatted.push('.'); }
        formatted.push(digit);
    }
    formatted
}

use designcraft_ui_egui::theme::Tokens;
use eframe::egui::{self, Color32, Stroke};

use crate::settings::UiFontSize;

pub(crate) fn set_font_size(ctx: &egui::Context, size: UiFontSize) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("ttpq_ui_font_size"), size));
}

pub(crate) fn text_scale(ctx: &egui::Context) -> f32 {
    let size = ctx.data(|data| data.get_temp::<UiFontSize>(egui::Id::unique("ttpq_ui_font_size")));
    size.unwrap_or_default().points() / UiFontSize::Medium.points()
}

pub fn apply(ui: &mut egui::Ui, tokens: &Tokens) {
    let scale = text_scale(ui.ctx());
    let style = ui.style_mut();
    for (role, points) in [
        (egui::TextStyle::Small, 11.0),
        (egui::TextStyle::Body, 13.0),
        (egui::TextStyle::Button, 13.0),
        (egui::TextStyle::Heading, 17.0),
        (egui::TextStyle::Monospace, 13.0),
    ] {
        let mut font = role.resolve(style);
        font.size = points * scale;
        style.text_styles.insert(role, font);
    }
    let mut visual = if tokens.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    visual.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visual.override_text_color = Some(tokens.text);
    visual.weak_text_color = Some(tokens.text_dim);
    visual.extreme_bg_color = tokens.input;
    visual.faint_bg_color = tokens.panel_darker;
    visual.panel_fill = tokens.panel;
    visual.window_fill = tokens.panel;
    visual.window_stroke = Stroke::new(1.0,tokens.border);
    visual.selection.bg_fill = tokens.row_selected;
    visual.selection.stroke = Stroke::new(1.0,tokens.text_strong);
    for (widget,fill) in [
        (&mut visual.widgets.inactive,tokens.button),
        (&mut visual.widgets.hovered,tokens.hover),
        (&mut visual.widgets.active,tokens.tool_active),
        (&mut visual.widgets.open,tokens.hover),
    ] {
        widget.corner_radius = egui::CornerRadius::same(tokens.radius);
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0,tokens.field_border);
        widget.fg_stroke.color = tokens.text;
    }
    visual.widgets.noninteractive.bg_stroke = Stroke::new(1.0,tokens.divider);
    visual.widgets.noninteractive.fg_stroke.color = tokens.text;
    style.visuals = visual;
    style.spacing.item_spacing = egui::vec2(8.0,8.0);
    style.spacing.button_padding = egui::vec2(9.0,5.0);
}

fn accent_foreground(tokens: &Tokens) -> Color32 {
    if tokens.accent.r() as u16 + tokens.accent.g() as u16 + tokens.accent.b() as u16 > 520 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

pub fn primary<'a>(label: &'a str,tokens: &Tokens) -> egui::Button<'a> {
    egui::Button::new(egui::RichText::new(label).strong().color(accent_foreground(tokens)))
        .fill(tokens.accent).stroke(Stroke::NONE)
}

pub fn primary_icon(ctx: &egui::Context, icon: crate::icons::Icon, tokens: &Tokens) -> egui::Button<'static> {
    egui::Button::new(icon.glyph(ctx, accent_foreground(tokens), 18.0))
        .fill(tokens.accent).stroke(Stroke::NONE)
}

pub(crate) fn dialog_header(ui: &mut egui::Ui, title: &str, width: f32) {
    ui.set_width(width.min((ui.ctx().content_rect().width() - 40.0).max(180.0)));
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("×").on_hover_text("Đóng · Esc").clicked() { ui.close(); }
        });
    });
}

/// The square picture in front of a list row, cropped to fill it. Its room stays the same until it is loaded.
pub(crate) fn row_picture(texture: Option<&egui::TextureHandle>, side: f32) -> egui::Atom<'static> {
    use egui::AtomExt as _;
    let room = egui::Vec2::splat(side);
    let Some(texture) = texture else { return "".atom_size(room) };
    let size = texture.size_vec2();
    let part = egui::Vec2::splat(size.min_elem()) / size;
    egui::Image::new((texture.id(), room))
        .uv(egui::Rect::from_center_size(egui::pos2(0.5, 0.5), part))
        .corner_radius(4.0)
        .atom_size(room)
}

/// Lets the list of a completion field `id` take a new height for its `rows`. Otherwise it keeps the height of its
/// earlier rows, so it stays short when more of them match.
pub(crate) fn fit_completions(ctx: &egui::Context, id: egui::Id, rows: usize) {
    let seen = id.with("completion_rows");
    let last = ctx.data(|data| data.get_temp::<usize>(seen));
    if last == Some(rows) { return; }
    ctx.data_mut(|data| data.insert_temp(seen, rows));
    let popup = id.with("completion_popup");
    if let Some(mut state) = egui::AreaState::load(ctx, popup) {
        state.size = None;
        let layer = egui::LayerId::new(egui::PopupKind::Popup.order(), popup);
        ctx.memory_mut(|memory| memory.areas_mut().set_state(layer, state));
    }
}

pub(crate) fn dismiss_popup_on_escape(ctx: &egui::Context, events: &mut Vec<egui::Event>) {
    if !egui::Popup::is_any_open(ctx) { return; }
    let dismiss = events.iter().any(|event| matches!(event,
        egui::Event::Key { key: egui::Key::Escape, modifiers, pressed: true, .. }
            if *modifiers == egui::Modifiers::NONE));
    if !dismiss { return; }
    events.retain(|event| !matches!(event,
        egui::Event::Key { key: egui::Key::Escape, modifiers, .. } if *modifiers == egui::Modifiers::NONE));
    egui::Popup::close_all(ctx);
    ctx.request_repaint();
}

#[cfg(test)]
pub(crate) fn escape() -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_cursor_distinguishes_actions_from_disabled_buttons_and_text_input() {
        let ctx = egui::Context::default();
        let tokens = designcraft_ui_egui::theme::default_tokens();
        let mut draft = String::new();
        let mut positions = [egui::Pos2::ZERO; 3];
        let mut draw = |ui: &mut egui::Ui| {
            apply(ui, &tokens);
            positions = [
                ui.button("Kết nối Codex").rect.center(),
                ui.add_enabled(false, egui::Button::new("Gửi")).rect.center(),
                ui.text_edit_singleline(&mut draft).rect.center(),
            ];
        };
        ctx.run_ui(Default::default(), &mut draw).textures_delta.clear();
        drop(draw);
        for (pos, expected) in positions.into_iter().zip([
            egui::CursorIcon::PointingHand, egui::CursorIcon::Default, egui::CursorIcon::Text,
        ]) {
            let input = egui::RawInput { events: vec![egui::Event::PointerMoved(pos)], ..Default::default() };
            let mut frame = ctx.run_ui(input, |ui| {
                apply(ui, &tokens);
                let _ = ui.button("Kết nối Codex");
                let _ = ui.add_enabled(false, egui::Button::new("Gửi"));
                ui.text_edit_singleline(&mut draft);
            });
            frame.textures_delta.clear();
            assert_eq!(frame.platform_output.cursor_icon, expected);
        }
    }

    #[test]
    fn studio_font_size_is_local_and_does_not_compound_in_nested_panels() {
        let ctx = egui::Context::default();
        let tokens = designcraft_ui_egui::theme::default_tokens();
        designcraft_ui_egui::theme::apply(&ctx, &tokens);
        set_font_size(&ctx, UiFontSize::Large);

        ctx.run_ui(Default::default(), |ui| {
            assert_eq!(egui::TextStyle::Body.resolve(ui.style()).size, 11.0);
            ui.scope(|ui| {
                apply(ui, &tokens);
                apply(ui, &tokens);
                assert_eq!(egui::TextStyle::Body.resolve(ui.style()).size, 15.0);
            });
            assert_eq!(egui::TextStyle::Body.resolve(ui.style()).size, 11.0);
        }).textures_delta.clear();
    }

    #[test]
    fn escape_dismisses_open_menu_before_reaching_dialog() {
        let ctx = egui::Context::default();
        let popup = egui::Id::unique("escape_test_popup");
        ctx.run_ui(Default::default(), |ui| egui::Popup::open_id(ui.ctx(), popup)).textures_delta.clear();
        assert!(egui::Popup::is_any_open(&ctx));
        let mut events = vec![escape()];
        dismiss_popup_on_escape(&ctx, &mut events);
        assert!(events.is_empty());
        assert!(!egui::Popup::is_any_open(&ctx));
        events.push(escape());
        dismiss_popup_on_escape(&ctx, &mut events);
        assert_eq!(events, vec![escape()]);
    }
}

pub(crate) fn file_label(painter: &egui::Painter, pos: egui::Pos2, width: f32, text: &str, size: f32, color: Color32) {
    let font = egui::FontId::proportional(size * text_scale(painter.ctx()));
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    painter.galley(pos, painter.layout_job(job), color);
}


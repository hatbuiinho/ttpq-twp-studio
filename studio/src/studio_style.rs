use designcraft_ui_egui::theme::Tokens;
use eframe::egui::{self, Color32, Stroke};

pub fn apply(ui: &mut egui::Ui, tokens: &Tokens) {
    let style = ui.style_mut();
    let mut visual = if tokens.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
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

pub fn primary<'a>(label: &'a str,tokens: &Tokens) -> egui::Button<'a> {
    let foreground = if tokens.accent.r() as u16 + tokens.accent.g() as u16 + tokens.accent.b() as u16 > 520 {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    egui::Button::new(egui::RichText::new(label).strong().color(foreground))
        .fill(tokens.accent).stroke(Stroke::NONE)
}

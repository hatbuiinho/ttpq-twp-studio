use std::{path::PathBuf, time::Duration};

use designcraft_ui_egui::theme::Tokens;
use eframe::egui;

#[cfg(target_os = "macos")]
pub fn screen_position() -> Option<egui::Pos2> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSScreen};

    // AppKit and winit use opposite vertical axes, both referenced to the main display.
    let height = NSScreen::screens(MainThreadMarker::new()?).firstObject()?.frame().size.height;
    let pointer = NSEvent::mouseLocation();
    Some(egui::pos2(pointer.x as f32, (height - pointer.y) as f32))
}

fn pointer_in_window(ctx: &egui::Context, raw: &egui::RawInput) -> Option<egui::Pos2> {
    for event in raw.events.iter().rev() {
        match event {
            egui::Event::PointerMoved(pos) | egui::Event::PointerButton { pos, .. } => return Some(*pos),
            egui::Event::PointerGone => break,
            _ => {}
        }
    }

    // Finder drags don't deliver egui pointer events while the files are in flight.
    #[cfg(target_os = "macos")]
    {
        let window = raw.viewports.get(&raw.viewport_id).and_then(|viewport| viewport.inner_rect)
            .or_else(|| ctx.input(|input| input.viewport().inner_rect))?;
        Some(screen_position()? / ctx.zoom_factor() - window.min.to_vec2())
    }
    #[cfg(not(target_os = "macos"))]
    ctx.input(|input| input.pointer.hover_pos())
}

pub fn take_for_panel(
    ctx: &egui::Context, raw: &mut egui::RawInput, bounds: egui::Rect,
) -> Option<Vec<PathBuf>> {
    if raw.viewport_id != egui::ViewportId::ROOT
        || raw.dropped_files.is_empty()
        || !pointer_in_window(ctx, raw).is_some_and(|pointer| bounds.contains(pointer))
    {
        return None;
    }
    Some(std::mem::take(&mut raw.dropped_files).into_iter()
        .map(|file| file.path().to_owned()).collect())
}

pub fn paint_hover(ui: &egui::Ui, bounds: egui::Rect, theme: &Tokens) {
    let ctx = ui.ctx();
    let raw = ctx.input(|input| {
        (!input.raw.hovered_files.is_empty()).then(|| input.raw.clone())
    });
    let Some(raw) = raw else { return };
    ctx.request_repaint_after(Duration::from_millis(50));
    if pointer_in_window(ctx, &raw).is_some_and(|pointer| bounds.contains(pointer)) {
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("chat_file_drop")));
        let rect = bounds.shrink(2.0);
        painter.rect_stroke(rect, theme.radius, egui::Stroke::new(2.0, theme.accent), egui::StrokeKind::Inside);
        let label = "Thả tệp để đính kèm";
        let text = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(14.0), theme.text_strong);
        let badge = egui::Rect::from_center_size(rect.center(), text.size() + egui::vec2(24.0, 14.0));
        painter.rect_filled(badge, theme.radius, theme.panel_darker);
        painter.galley(badge.center() - text.size() / 2.0, text, theme.text_strong);
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, sync::Arc};

    #[derive(Debug)]
    struct TestFile(PathBuf);

    impl egui::DroppedFile for TestFile {
        fn path(&self) -> &Path { &self.0 }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            panic!("routing a drop should not read the file");
        }
    }

    #[test]
    fn only_root_window_drops_inside_chat_are_claimed() {
        let ctx = egui::Context::default();
        let bounds = egui::Rect::from_min_max(egui::pos2(500.0, 0.0), egui::pos2(800.0, 700.0));
        let first = PathBuf::from("/tmp/first.png");
        let second = PathBuf::from("/tmp/second.psd");
        let mut input = egui::RawInput {
            dropped_files: vec![Arc::new(TestFile(first.clone())), Arc::new(TestFile(second.clone()))],
            events: vec![egui::Event::PointerMoved(egui::pos2(300.0, 200.0))],
            ..Default::default()
        };
        assert!(take_for_panel(&ctx, &mut input, bounds).is_none());
        assert_eq!(input.dropped_files.len(), 2);

        input.events = vec![egui::Event::PointerMoved(egui::pos2(670.0, 200.0))];
        input.viewport_id = egui::ViewportId::from_hash_of("other window");
        assert!(take_for_panel(&ctx, &mut input, bounds).is_none());
        assert_eq!(input.dropped_files.len(), 2);

        input.viewport_id = egui::ViewportId::ROOT;
        assert_eq!(take_for_panel(&ctx, &mut input, bounds), Some(vec![first, second]));
        assert!(input.dropped_files.is_empty());
    }
}

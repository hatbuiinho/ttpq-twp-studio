use std::{cell::RefCell, path::Path, rc::Rc, sync::Arc, time::Duration};

use craft_platform::clipboard::{Clipboard, ClipboardImage, SystemClipboard};
use designcraft_ui_egui::{DesignApp, theme};
use eframe::{CreationContext, egui};
use photocraft_io::{export, import_with_options};
use photocraft_ui_egui::{PhotocraftApp, Services};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Workspace {
    #[default]
    Layout,
    Photo,
}

pub fn new_photo(cc: &CreationContext<'_>, ai: Rc<RefCell<crate::photo_ai::Editor>>) -> Box<PhotocraftApp> {
    let ctx = cc.egui_ctx.clone();
    // Install the shared native runtime before DesignCraft registers its editor hooks.
    use craft_photo::window::policy::{Backend, Decision, Desktop, Frame};
    let decision = Decision { frame: Frame::Native, overridden: None, desktop: Desktop::detect(Backend::from_env()) };
    let windows = Arc::new(craft_photo::window::system::SystemWindows);
    let session = photocraft_engine::Session::new();
    PhotocraftApp::setup_window_with_preferences(
        &ctx, Default::default(), decision, None, &session.prefs().interface, windows,
    );
    let wake_ctx = ctx.clone();
    let (files, file_panels) = craft_photo::dialogs::service::FileService::new(
        craft_photo::host::Wake::new(move || wake_ctx.request_repaint()),
    );
    let mut bitmap_writer = Clipboard::new(SystemClipboard::new());
    let bitmap_reader = crate::designcraft_clipboard::SystemClip::new();
    let text_reader = bitmap_reader.clone();
    let svg_reader = bitmap_reader.clone();
    let overlay = ai.clone();
    let (panel, version) = (ai.clone(), ai.clone());
    let services = Services {
        image_task_overlay: Some(Box::new(move |photo, painter, view| overlay.borrow_mut().draw_tiles(photo, painter, view))),
        image_task_panel: Some(photocraft_ui_egui::image_task_panel::ImageTaskPanel {
            body: Box::new(move |photo, ui| panel.borrow_mut().panel(photo, ui)),
            // The bar can ask while it holds the editor; the next pass reads the settled state.
            version: Box::new(move |ctx| version.try_borrow().map_or_else(|_| ctx.cumulative_pass_nr(), |ai| ai.panel_version(ctx))),
        }),
        image_task_controls: Some(Box::new(move |photo, ui, selected| ai.borrow_mut().controls(photo, ui, selected))),
        files: Some(std::sync::Arc::new(files)),
        file_panels: Some(file_panels),
        import: Some(Box::new(|name, bytes, options| {
            import_with_options(name, bytes, options).map(|result| (result.document, result.warnings))
                .map_err(|error| error.to_string())
        })),
        export: Some(Box::new(|document, path, settings| {
            export(document, path, &settings.io_options()).map(|result| (result.bytes, result.warnings))
                .map_err(|error| error.to_string())
        })),
        save_file: Some(Arc::new(|document, path, settings, control| {
            control.check()?;
            control.progress(0.0, "Encoding");
            let cancelled = || control.check().is_err();
            let encoding_progress = |fraction| control.progress(fraction * 0.8, "");
            let interrupt = photocraft_raster::Interrupt::new(&cancelled, &encoding_progress);
            let encoded = photocraft_io::encode_with(document, path, &settings.io_options(), &interrupt)
                .map_err(|error| error.to_string())?;
            control.commit()?;
            control.progress(0.8, "Writing");
            let progress = |fraction| control.progress(0.8 + 0.19 * fraction, "");
            let output = Path::new(path);
            match &encoded.encoded {
                photocraft_io::Encoded::Bytes(bytes) =>
                    photocraft_format::atomic_write_progress(output, bytes, &progress),
                model @ photocraft_io::Encoded::Psd(_) => {
                    let size = model.encoded_len().map_err(|error| error.to_string())?;
                    photocraft_format::atomic_write_stream_progress(output, size, &progress, &mut |file| model.write_to(file))
                }
            }.map_err(|error| error.to_string())?;
            control.progress(1.0, "");
            Ok(encoded.warnings)
        })),
        write_new: Some(Box::new(|path, bytes| {
            photocraft_format::write_export_noreplace(Path::new(path), bytes).map_err(|error| error.to_string())
        })),
        write: Some(Box::new(|path, bytes| {
            designcraft_engine::atomic::write_atomic(std::path::Path::new(path), bytes)
                .map_err(|error| error.to_string())
        })),
        file_stamp: Some(Box::new(|path| {
            let metadata = std::fs::metadata(path).ok()?;
            Some(photocraft_ui_egui::FileStamp { len: metadata.len(), modified: metadata.modified().ok() })
        })),
        clipboard_set_image: Some(Box::new(move |width, height, bytes| {
            bitmap_writer.write_image(&ClipboardImage { width, height, rgba: bytes.to_vec() })
                .map(drop).map_err(|error| error.to_string())
        })),
        clipboard_get_image: Some(Box::new(move || {
            Ok(match bitmap_reader.image(Duration::from_millis(100)) {
                Some(designcraft_ui_egui::ClipboardImage::Pixels { width, height, rgba }) => Some((width, height, rgba)),
                Some(designcraft_ui_egui::ClipboardImage::File { bytes, .. }) =>
                    image::load_from_memory(&bytes).ok().map(|image| {
                        let image = image.into_rgba8();
                        (image.width(), image.height(), image.into_raw())
                    }),
                _ => None,
            })
        })),
        clipboard_get_svg: Some(Box::new(move || {
            Ok(svg_reader.svg(Duration::from_millis(100)).map(String::into_bytes))
        })),
        clipboard_get_text: Some(Box::new(move || Ok(text_reader.text()))),
        open_url: Some(Box::new(craft_platform::open::open_external)),
        ..Default::default()
    };
    let mut photo = PhotocraftApp::with_context(ctx.clone(), session, services);
    if let Some(render) = cc.wgpu_render_state.clone() {
        let adapter = render.adapter.get_info();
        photocraft_ui_egui::texel_guard::install(&ctx, &adapter);
        if adapter.device_type == eframe::wgpu::DeviceType::Cpu || std::env::var_os("PHOTOCRAFT_CPU_CANVAS").is_some() {
            photo.watch_window_device(&render.device);
        } else {
            photo.set_wgpu(render);
            photo.start_compositor(&ctx);
        }
    }
    photo.background_jobs = true;
    photo
}

pub fn prepare_studio_input(ctx: &egui::Context) {
    // Home, gallery and PDF use egui directly. Keep window state current without
    // routing this input to an editor's commands.
    use craft_photo::ui::runtime::{env::{RootEnv, Scale}, frame::{FrameInput, set_input}};
    let mut root = RootEnv::default();
    root.scale = Scale::new(ctx.zoom_factor());
    set_input(ctx, FrameInput::new(root));
}

pub fn reset_editor_input(ctx: &egui::Context) {
    // The shared command cache compares revisions within one editor. Pass through an
    // empty catalog before another editor supplies its unrelated generation and state.
    let _ = craft_photo::ui::runtime::frame::take_output(ctx);
    ctx.memory_mut(|memory| {
        if let Some(focused) = memory.focused() {
            memory.surrender_focus(focused);
        }
    });
    prepare_studio_input(ctx);
}

pub fn configure_context(workspace: Workspace, ctx: &egui::Context, editor: &DesignApp) {
    configure_pointer_moves(workspace, ctx);
    match workspace {
        Workspace::Layout => { theme::install_fonts(ctx, &editor.ui.language); }
        Workspace::Photo => photocraft_ui_egui::theme::install_fonts(ctx),
    }
}

fn configure_pointer_moves(workspace: Workspace, ctx: &egui::Context) {
    match workspace {
        // DesignCraft calculates canvas hover and tool cursors inside its UI pass.
        Workspace::Layout => ctx.set_pointer_move_gate(None),
        Workspace::Photo => craft_photo::ui::runtime::pointer::gate_pointer_moves(ctx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_photo_canvas_keeps_selection_edges_and_brush_cursor() {
        use photocraft_ui_egui::{Tool, canvas::{CanvasHost, active_view, canvas_view}};
        use serde_json::json;

        let ctx = egui::Context::default();
        PhotocraftApp::setup_context(&ctx, Default::default());
        let mut photo = PhotocraftApp::with_context(ctx.clone(), photocraft_engine::Session::new(), Services::default());
        let mut layout = DesignApp::new(designcraft_engine::Session::new(), Default::default());
        layout.install_framework(&ctx);
        configure_context(Workspace::Photo, &ctx, &layout);

        photo.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        photo.run("select.rect", json!({"x": 100, "y": 100, "width": 100, "height": 60})).unwrap();
        photo.sync_views();
        let view = &mut photo.ui.views[0];
        view.zoom = 1.0;
        view.center = [200.0, 150.0];
        view.clear_pending();

        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let draw = |photo: &mut PhotocraftApp| {
            let input = egui::RawInput {
                screen_rect: Some(rect),
                events: vec![egui::Event::PointerMoved(egui::pos2(165.0, 135.0))],
                ..Default::default()
            };
            let view = photo.ui.views[0].clone();
            let mut output = ctx.run_ui(input, |ui| { canvas_view(photo, ui, CanvasHost::main(0), rect, view.clone(), true); });
            output.textures_delta.clear();
            output
        };

        photo.ui.tool = Tool::RectMarquee;
        let output = draw(&mut photo);
        let canvas = active_view(&photo).unwrap();
        let start = canvas.to_screen(craft_photo::behavior::kurbo::Point::new(100.0, 100.0));
        let end = canvas.to_screen(craft_photo::behavior::kurbo::Point::new(100.0, 160.0));
        let edge = egui::Rect::from_two_pos(start, end);
        assert!(output.shapes.iter().any(|shape| {
            let egui::Shape::Mesh(mesh) = &shape.shape else { return false };
            let bounds = mesh.calc_bounds();
            let pixel = output.pixels_per_point.recip();
            bounds.height() >= edge.height() - pixel * 2.0
                && bounds.width() <= pixel * 2.0
                && (bounds.center().x - edge.left()).abs() <= pixel
                && (bounds.top() - edge.top()).abs() <= pixel * 2.0
        }), "the marquee must paint its selection edge");

        photo.ui.tool = Tool::Brush;
        photo.session.tools.brush.size = 40.0;
        let _ = draw(&mut photo);
        let output = draw(&mut photo);
        assert!(output.platform_output.cursor_image.is_some(), "the brush tip must reach the native cursor output");
    }

    #[test]
    fn switching_from_layout_to_photo_preserves_complete_drags() {
        use craft_photo::window::{policy::{Backend, Decision, Desktop, Frame}, system::{FakeSystem, HeldButtons}};
        use photocraft_ui_egui::{Tool, canvas::{CanvasHost, active_view, canvas_view}};
        use serde_json::json;

        let ctx = egui::Context::default();
        let mouse = Arc::new(FakeSystem::default());
        mouse.set_buttons_held(Some(HeldButtons::NONE));
        let session = photocraft_engine::Session::new();
        let decision = Decision { frame: Frame::Native, overridden: None, desktop: Desktop::detect(Backend::default()) };
        PhotocraftApp::setup_window_with_preferences(
            &ctx, Default::default(), decision, None, &session.prefs().interface, mouse.clone(),
        );
        let mut photo = PhotocraftApp::with_context(ctx.clone(), session, Services::default());
        let mut layout = DesignApp::new(designcraft_engine::Session::new(), Default::default());
        layout.install_framework(&ctx);

        photo.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        photo.sync_views();
        photo.ui.views[0].zoom = 1.0;
        photo.ui.views[0].center = [200.0, 150.0];
        photo.ui.views[0].clear_pending();
        photo.ui.tool = Tool::RectMarquee;

        configure_context(Workspace::Layout, &ctx, &layout);
        let mut input = egui::RawInput::default();
        layout.raw_input_hook(&ctx, &mut input);
        ctx.run_ui(input, |_| {}).textures_delta.clear();
        configure_context(Workspace::Photo, &ctx, &layout);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let mut time = 0.0;
        let mut draw = |photo: &mut PhotocraftApp, events| {
            time += 1.0 / 60.0;
            let mut input = egui::RawInput { screen_rect: Some(rect), time: Some(time), events, ..Default::default() };
            eframe::App::raw_input_hook(photo, &ctx, &mut input);
            let view = photo.ui.views[0].clone();
            ctx.run_ui(input, |ui| {
                canvas_view(photo, ui, CanvasHost::main(0), rect, view.clone(), true);
            }).textures_delta.clear();
        };
        draw(&mut photo, vec![]);
        draw(&mut photo, vec![]);
        let screen = active_view(&photo).unwrap();
        let to_screen = |x, y| screen.to_screen(craft_photo::behavior::kurbo::Point::new(x, y));
        let start = to_screen(100.0, 100.0);
        let middle = to_screen(150.0, 130.0);
        let end = to_screen(200.0, 160.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE
        };

        for tool in [Tool::RectMarquee, Tool::Brush] {
            photo.ui.tool = tool;
            draw(&mut photo, vec![egui::Event::PointerMoved(start)]);
            mouse.set_buttons_held(Some(HeldButtons::PRIMARY));
            draw(&mut photo, vec![button(start, true)]);
            draw(&mut photo, vec![egui::Event::PointerMoved(middle)]);
            draw(&mut photo, vec![egui::Event::PointerMoved(end)]);
            assert!(ctx.input(|i| i.pointer.primary_down()), "{tool:?} lost the held mouse button");
            mouse.set_buttons_held(Some(HeldButtons::NONE));
            draw(&mut photo, vec![button(end, false)]);
            draw(&mut photo, vec![]);

            if tool == Tool::RectMarquee {
                let state = photo.session.active().unwrap();
                let bounds = state.doc.selection.as_ref().expect("marquee drag creates a selection").content_bounds();
                assert!(bounds.width() > 50 && bounds.height() > 30, "marquee must keep the drag's area");
                photo.run("select.deselect", json!({})).unwrap();
            } else {
                let strokes: Vec<_> = photo.session.journal.iter().filter(|(id, _)| id == "paint.stroke").collect();
                assert_eq!(strokes.len(), 1, "one gesture should commit one brush stroke");
                let points = strokes[0].1["points"].as_array().expect("brush stroke points");
                assert!(points.len() > 2, "the stroke should include drag movement");
            }
        }
    }

    #[test]
    fn photo_pointer_gate_does_not_skip_layout_canvas_hover() {
        let ctx = egui::Context::default();
        let from = Some(egui::pos2(50.0, 70.0));
        let to = egui::pos2(55.0, 73.0);
        let needs_pass = || ctx.pointer_move_needs_pass(egui::ViewportId::ROOT, from, to);

        for (workspace, expected) in [
            (Workspace::Photo, false),
            (Workspace::Layout, true),
            (Workspace::Photo, false),
            (Workspace::Layout, true),
        ] {
            configure_pointer_moves(workspace, &ctx);
            assert_eq!(needs_pass(), expected);
        }
    }
}

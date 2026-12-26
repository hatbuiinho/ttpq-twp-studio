use std::{path::Path, sync::Arc, time::Duration};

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

pub fn new_photo(cc: &CreationContext<'_>) -> Box<PhotocraftApp> {
    let ctx = cc.egui_ctx.clone();
    PhotocraftApp::setup_context(&ctx, Default::default());
    let wake_ctx = ctx.clone();
    let (files, file_panels) = craft_photo::dialogs::service::FileService::new(
        craft_photo::host::Wake::new(move || wake_ctx.request_repaint()),
    );
    let mut bitmap_writer = Clipboard::new(SystemClipboard::new());
    let bitmap_reader = crate::designcraft_clipboard::SystemClip::new();
    let text_reader = bitmap_reader.clone();
    let svg_reader = bitmap_reader.clone();
    let services = Services {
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
    let mut photo = PhotocraftApp::with_context(ctx.clone(), photocraft_engine::Session::new(), services);
    if let Some(render) = cc.wgpu_render_state.clone() {
        photo.set_wgpu(render);
        photo.start_compositor(&ctx);
    }
    photo.background_jobs = true;
    photo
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

//! The desktop services used by commands in the embedded editor.

use std::path::Path;

use craft_platform::open;
use designcraft_engine::{atomic::write_atomic, file_access::{check_read, check_write}};
use designcraft_ui_egui::Services;

use crate::designcraft_clipboard::SystemClip;

pub fn install(services: &mut Services) {
    let clip = SystemClip::new();
    services.read = Some(Box::new(|path| {
        check_read(path)?;
        std::fs::read(path).map_err(|error| error.to_string())
    }));
    services.write = Some(Box::new(|path, data| {
        check_write(path)?;
        write_atomic(Path::new(path), data).map_err(|error| error.to_string())
    }));
    services.clipboard_text = Some(Box::new({
        let clip = clip.clone();
        move || clip.text()
    }));
    services.clipboard_svg = Some(Box::new({
        let clip = clip.clone();
        move |wait| clip.svg(wait)
    }));
    services.clipboard_image = Some(Box::new({
        let clip = clip.clone();
        move |wait| clip.image(wait)
    }));
    services.clipboard_write = Some(Box::new({
        let clip = clip.clone();
        move |formats, own| clip.write(formats, own)
    }));
    services.clipboard_own = Some(Box::new({
        let clip = clip.clone();
        move || clip.own()
    }));
    services.clipboard_objects = Some(Box::new(move |mimes, wait| clip.objects(mimes, wait)));
    services.open_path = Some(Box::new(|path, reveal| {
        let path = std::path::absolute(path).map_err(|error| error.to_string())?;
        if reveal {
            std::thread::Builder::new().name("studio-reveal".into()).spawn(move || {
                if let Err(error) = open::reveal(&path) {
                    eprintln!("Could not reveal {}: {error}", path.display());
                }
            }).map(drop).map_err(|error| error.to_string())
        } else {
            open::open_file(&path).map_err(|error| error.to_string())
        }
    }));
    services.open_in_background = true;
}

#[cfg(test)]
mod tests {
    use std::fs;

    use designcraft_engine::Session;
    use designcraft_ui_egui::{DesignApp, menus};
    use eframe::egui;
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn embedded_editor_menu_commands_can_save_and_export() {
        let directory = tempfile::tempdir().unwrap();
        let document = directory.path().join("Layout.designcraft");
        let pdf = directory.path().join("Layout.pdf");
        let mut services = Services::default();
        install(&mut services);
        let mut editor = DesignApp::new(Session::new(), services);
        let ctx = egui::Context::default();

        editor.run("file.new", json!({"title":"Menu commands"})).unwrap();
        menus::activate_native(&mut editor, &ctx, "app.saveDialog", &json!({"path":document}));
        assert!(document.is_file());

        menus::activate_native(&mut editor, &ctx, "app.exportPdf", &json!({"path":pdf}));
        assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
    }

    #[test]
    fn native_edit_actions_follow_the_focused_chat_text_field() {
        let ctx = egui::Context::default();
        let mut draft = String::from("Bản nháp");
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.text_edit_singleline(&mut draft).request_focus();
        }).textures_delta.clear();
        assert!(ctx.text_edit_focused());

        let mut editor = DesignApp::new(Session::new(), Services::default());
        menus::activate_native(&mut editor, &ctx, "edit.undo", &Value::Null);
        assert!(editor.synthetic.iter().any(|event| matches!(event, egui::Event::Key {
            key: egui::Key::Z, pressed: true, modifiers, ..
        } if modifiers.command)));
    }
}

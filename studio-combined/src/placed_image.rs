use std::{cell::RefCell, path::{Path, PathBuf}, sync::mpsc, time::{Duration, Instant}};

use designcraft_engine::{asset_io, doc::Storage, io};
use designcraft_ui_egui::{DesignApp, ObjectAction, ObjectActionsFn};
use eframe::egui;
use serde_json::json;

use crate::{adobe, command};

#[derive(Clone, Copy)]
pub enum Action {
    PhotoCraft,
    Photoshop,
    Update,
}

#[derive(Clone)]
pub struct Selected {
    asset: u64,
    source: Result<PathBuf, &'static str>,
    modified: bool,
    shared: bool,
    photoshop_available: bool,
}

pub fn actions(sender: mpsc::Sender<(Selected, Action)>) -> ObjectActionsFn {
    let cache = RefCell::new(None);
    Box::new(move |editor| {
        let Some(state) = editor.session.active() else { return Vec::new() };
        let [frame] = state.selection.items.as_slice() else { return Vec::new() };
        let key = (state.uid, state.identity_epoch, state.revision, *frame);
        let mut cache = cache.borrow_mut();
        // Refresh links changed by an external editor without stat-ing them on every hover pass.
        let (cached_key, checked, image): &mut (_, Instant, Option<Selected>) =
            cache.get_or_insert_with(|| (key, Instant::now(), Selected::get(editor)));
        if *cached_key != key || checked.elapsed() >= Duration::from_millis(500) {
            (*cached_key, *checked, *image) = (key, Instant::now(), Selected::get(editor));
        }
        image.as_ref().map_or_else(Vec::new, |image| image.menu_actions(&sender))
    })
}

impl Selected {
    fn get(editor: &DesignApp) -> Option<Self> {
        let state = editor.session.active()?;
        let [frame] = state.selection.items.as_slice() else {
            return None;
        };
        let graphic = state.doc.item(*frame)?.graphic()?;
        let asset = state.doc.assets.get(&graphic.asset)?;
        let linked_psd = asset.link.as_deref().is_some_and(|path| crate::psd::is_psd(Path::new(path)));
        if asset.pixels.is_none() && !linked_psd && !asset.mime.starts_with("image/") {
            return None;
        }

        let document = state.path.as_deref().map(Path::new);
        let source = match (asset.link.as_deref(), asset.link_relative.as_deref()) {
            (None, None) => Err("Ảnh được nhúng trong tài liệu. Cần liên kết tới tệp nguồn để chỉnh sửa."),
            (stored, relative) => {
                let relative = relative.filter(|_| asset.storage == Storage::Linked || asset.auto_embedded);
                stored.into_iter().chain(relative)
                    .filter_map(|path| io::document_path(path, document).ok())
                    .find(|path| io::is_file(path))
                    .ok_or("Không tìm thấy tệp nguồn. Dùng bảng Liên kết để tìm lại tệp.")
            }
        };
        let modified = source.as_ref().ok()
            .and_then(|path| io::file_metadata(path))
            .zip(asset.link_fingerprint)
            .is_some_and(|(metadata, saved)| asset_io::fingerprint_from(&metadata) != saved);
        Some(Self {
            asset: graphic.asset.0,
            source,
            modified,
            shared: state.doc.asset_ref_count(graphic.asset).is_some_and(|count| count > 1),
            photoshop_available: adobe::App::photoshop_available(),
        })
    }

    fn menu_actions(&self, sender: &mpsc::Sender<(Selected, Action)>) -> Vec<ObjectAction> {
        let source_error = self.source.as_ref().err().copied();
        let photo_error = source_error.or_else(|| {
            self.source.as_ref().ok().filter(|path| path.to_str().is_none())
                .map(|_| "PhotoCraft cần đường dẫn tệp hợp lệ.")
        });
        let photoshop_error = source_error.or_else(|| {
            if !adobe::SUPPORTED {
                Some("Hệ điều hành này chưa hỗ trợ mở Photoshop từ Studio.")
            } else if !self.photoshop_available {
                Some("Studio chưa tìm thấy Adobe Photoshop trên máy.")
            } else {
                None
            }
        });
        let mut details = self.source.as_ref().map_or_else(
            |error| (*error).to_owned(), |path| path.display().to_string(),
        );
        if self.source.is_ok() {
            details.push_str("\nMở tệp nguồn. Nếu lưu thành tệp mới, dùng bảng Liên kết để đổi tệp của khung.");
            if self.shared {
                details.push_str("\nNhiều khung dùng chung tệp này. Cập nhật liên kết sẽ áp dụng cho các khung đó.");
            }
        }

        let entry = |id, label, disabled_reason, tooltip, action| {
            let sender = sender.clone();
            let selection = self.clone();
            ObjectAction {
                id, label, disabled_reason, tooltip,
                activate: Box::new(move || { let _ = sender.send((selection.clone(), action)); }),
            }
        };
        let mut actions = vec![
            entry("studio.edit.photo", "Mở bằng PhotoCraft", photo_error, details.clone(), Action::PhotoCraft),
            entry("studio.edit.photoshop", "Mở bằng Photoshop", photoshop_error, details, Action::Photoshop),
        ];
        if self.modified {
            let tip = if self.shared {
                "Nạp bản mới vào các khung dùng chung liên kết này."
            } else {
                "Nạp bản mới từ tệp nguồn vào khung ảnh."
            };
            actions.push(entry("studio.edit.update", "Cập nhật ảnh", None, tip.into(), Action::Update));
        }
        actions
    }

    pub fn open_in_photo(&self, photo: &mut photocraft_ui_egui::PhotocraftApp) -> Result<(), String> {
        let path = self.source.as_deref().map_err(|error| *error)?;
        if !path.is_file() {
            return Err("Không tìm thấy tệp nguồn.".into());
        }
        photo.open_path(path.to_str().ok_or("Không đọc được đường dẫn tệp.")?)?;
        Ok(())
    }

    pub fn open_in_photoshop(&self) -> Result<(), String> {
        adobe::App::Photoshop.open(self.source.as_deref().map_err(|error| *error)?)
    }

    pub fn update(&self, editor: &mut DesignApp, ctx: &egui::Context) -> Result<(), String> {
        let result = command(editor, ctx, "links.update", json!({"asset": self.asset}))?;
        if result["updated"].as_u64() == Some(1) {
            Ok(())
        } else {
            Err("DesignCraft chưa cập nhật được ảnh. Kiểm tra tệp nguồn trong bảng Liên kết.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_graphic_offers_host_actions_and_dispatches_the_selected_file() {
        let scratch = tempfile::tempdir().unwrap();
        let source = scratch.path().join("source.png");
        image::RgbaImage::from_pixel(12, 12, image::Rgba([120, 130, 140, 255])).save(&source).unwrap();
        let mut editor = DesignApp::new(designcraft_engine::Session::new(), designcraft_ui_egui::Services::default());
        editor.run("file.new", json!({"title":"Selection test"})).unwrap();
        let frame = editor.run("frame.create", json!({"rect":[72,72,240,240], "content":"graphic"})).unwrap()["id"].clone();
        editor.run("file.place", json!({"frame":frame, "path":source})).unwrap();
        let (send, receive) = mpsc::channel();
        editor.services.object_actions = Some(actions(send));
        editor.run("selection.set", json!({"ids":[frame]})).unwrap();

        let items = editor.services.object_actions.as_ref().unwrap()(&editor);
        let photo = items.iter().find(|item| item.id == "studio.edit.photo").unwrap();
        assert!(photo.disabled_reason.is_none());
        assert!(items.iter().any(|item| item.id == "studio.edit.photoshop"));
        (photo.activate)();
        let (selection, action) = receive.try_recv().unwrap();
        assert!(matches!(action, Action::PhotoCraft));
        assert_eq!(selection.source.unwrap(), source);

        let ctx = egui::Context::default();
        editor.install_framework(&ctx);
        let draw = |editor: &mut DesignApp, events| {
            let mut out = ctx.run_ui(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events, ..Default::default()
            }, |ui| editor.ui(ui));
            out.textures_delta.clear();
            out.shapes
        };
        let mut shapes = Vec::new();
        for _ in 0..5 { shapes = draw(&mut editor, vec![]); }
        let labels = |shapes: &[egui::epaint::ClippedShape], name: &str| {
            shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == name)).count()
        };
        assert_eq!(labels(&shapes, "Mở bằng PhotoCraft"), 1);

        let canvas = editor.canvas_rect.unwrap();
        let state = editor.session.active().unwrap();
        let item_id = state.selection.items[0];
        let loc = state.doc.find(item_id).unwrap();
        let layout = state.canvas_layout();
        let center = (layout.slot(loc.spread).unwrap().xf * state.doc.parent_xf(&loc))
            * state.doc.item(item_id).unwrap().bounds().center();
        let center = designcraft_ui_egui::canvas::Xf::new(canvas, editor.view().unwrap()).to_screen(center);
        assert!(canvas.contains(center));
        for pressed in [true, false] {
            draw(&mut editor, vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton { pos: center, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE },
            ]);
        }
        for _ in 0..3 { shapes = draw(&mut editor, vec![]); }
        assert!(designcraft_ui_egui::canvas::context_menu_open(&ctx));
        assert!(labels(&shapes, "Mở bằng PhotoCraft") >= 2);

        editor.run("selection.set", json!({"ids":[]})).unwrap();
        assert!(editor.services.object_actions.as_ref().unwrap()(&editor).is_empty());
    }
}

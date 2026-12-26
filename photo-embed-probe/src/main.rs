#[cfg(target_os = "macos")]
#[path = "../../upstream/apps/designcraft/src/native_menu.rs"]
mod layout_menu;

use designcraft_ui_egui::DesignApp;
use eframe::{App, Frame, egui};
use photocraft_ui_egui::{PhotocraftApp, native_menu};

struct Probe {
    layout: DesignApp,
    photo: Box<PhotocraftApp>,
    frame_count: u32,
    #[cfg(target_os = "macos")]
    layout_menu: Option<layout_menu::NativeMenu>,
    #[cfg(target_os = "macos")]
    layout_bar: Option<objc2::rc::Retained<objc2_app_kit::NSMenu>>,
}

impl App for Probe {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if (2..5).contains(&self.frame_count) {
            self.photo.raw_input_hook(ctx, raw);
        } else {
            self.layout.raw_input_hook(ctx, raw);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut Frame) {
        if (2..5).contains(&self.frame_count) {
            self.photo.logic(ctx, frame);
        } else {
            self.layout.logic(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame) {
        let ctx = ui.ctx().clone();
        let pass = self.frame_count;
        #[cfg(target_os = "macos")]
        if ctx.current_pass_index() == 0 {
            let host = objc2_app_kit::NSApplication::sharedApplication(objc2::MainThreadMarker::new().unwrap());
            match pass {
                0 => {
                    self.layout_menu = Some(layout_menu::NativeMenu::install(&mut self.layout, &ctx));
                    self.layout_bar = host.mainMenu();
                }
                2 => {
                    self.photo.services.native_menu = native_menu::install(&ctx, &mut self.photo);
                    assert!(self.photo.services.native_menu.is_some());
                }
                5 => host.setMainMenu(self.layout_bar.as_deref()),
                _ => {}
            }
            if [0, 2, 5].contains(&pass) {
                let bar = host.mainMenu().unwrap();
                let app_name = bar.itemAtIndex(0).unwrap().submenu().unwrap().title().to_string();
                println!("menu pass {pass}: {app_name}");
                let expected = if pass == 2 { "PhotoCraft" } else { "DesignCraft" };
                assert_eq!(app_name, expected);
                assert!(bar.numberOfItems() >= 5);
            }
        }

        if (2..5).contains(&pass) {
            self.photo.ui(ui, frame);
            native_menu::sync(&mut self.photo, &ctx);
        } else {
            #[cfg(target_os = "macos")]
            if let Some(menu) = &mut self.layout_menu {
                menu.poll(&mut self.layout, &ctx);
            }
            self.layout.ui(ui);
        }
        if ctx.current_pass_index() == 0 {
            match pass {
                1 => photocraft_ui_egui::theme::install_fonts(&ctx),
                4 => { designcraft_ui_egui::theme::install_fonts(&ctx, "en"); }
                _ => {}
            }
            self.frame_count += 1;
        }
        if pass >= 6 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }
}

fn main() -> eframe::Result<()> {
    let fixture = std::env::args().nth(1).expect("synthetic image fixture");
    eframe::run_native("Studio editor integration probe", eframe::NativeOptions::default(), Box::new(move |cc| {
        let ctx = cc.egui_ctx.clone();
        PhotocraftApp::setup_context(&ctx, Default::default());
        let services = photocraft_ui_egui::Services {
            import: Some(Box::new(|name, bytes, options| {
                photocraft_io::import_with_options(name, bytes, options)
                    .map(|result| (result.document, result.warnings))
                    .map_err(|error| error.to_string())
            })),
            ..Default::default()
        };
        let mut photo = PhotocraftApp::with_context(ctx.clone(), photocraft_engine::Session::new(), services);
        if let Some(render) = cc.wgpu_render_state.clone() {
            photo.set_wgpu(render);
            photo.start_compositor(&ctx);
        }
        photo.open_path(&fixture).map_err(std::io::Error::other)?;
        assert!(photo.session.active().is_some());
        let mut layout = DesignApp::new(designcraft_engine::Session::new(), Default::default());
        layout.install_native_framework(&ctx, cc);
        designcraft_ui_egui::theme::install_fonts(&ctx, "en");
        layout.run("file.new", serde_json::json!({"title":"Studio Menu Test"})).map_err(std::io::Error::other)?;
        Ok(Box::new(Probe {
            layout, photo, frame_count: 0,
            #[cfg(target_os = "macos")]
            layout_menu: None,
            #[cfg(target_os = "macos")]
            layout_bar: None,
        }))
    }))
}

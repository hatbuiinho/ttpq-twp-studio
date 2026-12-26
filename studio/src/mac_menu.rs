//! Connect the desktop menu to the embedded DesignCraft session.

use designcraft_ui_egui::DesignApp;
use eframe::egui;
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::NSString;

use crate::designcraft_native_menu::NativeMenu;

#[derive(Default)]
pub struct StudioMenu {
    layout: Option<NativeMenu>,
}

impl StudioMenu {
    pub fn poll(&mut self, editor: &mut DesignApp, ctx: &egui::Context) {
        let menu = self.layout.get_or_insert_with(|| NativeMenu::install(editor, ctx));
        menu.poll(editor, ctx);
        // DesignCraft can rebuild its menu when preferences change. Rename the app menu
        // after that rebuild; leave the editor's command labels and bindings with upstream.
        if let Some(thread) = MainThreadMarker::new()
            && let Some(main_menu) = NSApplication::sharedApplication(thread).mainMenu()
            && let Some(item) = main_menu.itemAtIndex(0)
            && let Some(submenu) = item.submenu()
            && submenu.title().to_string() == "DesignCraft"
        {
            let title = NSString::from_str("TTPQ Studio");
            submenu.setTitle(&title);
            item.setTitle(&title);
        }
    }
}

#[cfg(debug_assertions)]
pub fn verify_layout_menu() -> Result<(), String> {
    use objc2_app_kit::NSMenu;

    fn titles(menu: &NSMenu, output: &mut Vec<String>) {
        for index in 0..menu.numberOfItems() {
            if let Some(item) = menu.itemAtIndex(index) {
                output.push(item.title().to_string());
                if let Some(submenu) = item.submenu() {
                    titles(&submenu, output);
                }
            }
        }
    }

    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let menu = NSApplication::sharedApplication(thread).mainMenu().ok_or("Studio has no system menu")?;
    let mut items = Vec::new();
    titles(&menu, &mut items);
    for expected in ["TTPQ Studio", "File", "Edit", "Layout", "Open Recent", "Save As", "Export", "Print", "Keyboard Shortcuts"] {
        if !items.iter().any(|label| label.trim_end_matches(['.', '…']) == expected) {
            return Err(format!("Missing menu item {expected}. Observed {items:?}"));
        }
    }
    println!("PASS: macOS installed Studio's DesignCraft menu, including Open Recent, Save As, Export, Print and Keyboard Shortcuts.");
    Ok(())
}

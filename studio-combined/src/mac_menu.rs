//! Connect the desktop menu to the embedded DesignCraft session.

use designcraft_ui_egui::DesignApp;
use eframe::egui;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString};

use crate::designcraft_native_menu::NativeMenu;
use crate::photo_workspace::Workspace;

const WORKSPACE_MENU: &str = "Không gian làm việc";
const CHECK_UPDATE_TAG: isize = 1000;

pub enum WorkspaceAction {
    CheckUpdate,
    Home,
    Editor(Workspace),
    OpenInDesign,
    RevealFile,
}

struct WorkspaceActions {
    pending: std::cell::RefCell<Vec<WorkspaceAction>>,
    ctx: egui::Context,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TtpqStudioWorkspaceMenuTarget"]
    #[ivars = WorkspaceActions]
    struct WorkspaceMenuTarget;

    impl WorkspaceMenuTarget {
        #[unsafe(method(chooseStudioWorkspaceCommand:))]
        fn choose(&self, item: &NSMenuItem) {
            let command = match item.tag() {
                1 => WorkspaceAction::Home,
                2 => WorkspaceAction::Editor(Workspace::Layout),
                3 => WorkspaceAction::Editor(Workspace::Photo),
                4 => WorkspaceAction::OpenInDesign,
                5 => WorkspaceAction::RevealFile,
                CHECK_UPDATE_TAG => WorkspaceAction::CheckUpdate,
                _ => return,
            };
            self.ivars().pending.borrow_mut().push(command);
            self.ivars().ctx.request_repaint();
        }
    }
);

#[derive(Default)]
pub struct WorkspaceMenu {
    target: Option<Retained<WorkspaceMenuTarget>>,
}

impl WorkspaceMenu {
    pub fn sync(&mut self, ctx: &egui::Context, active: Option<Workspace>, path: Option<&std::path::Path>) {
        let Some(thread) = MainThreadMarker::new() else { return };
        let Some(bar) = NSApplication::sharedApplication(thread).mainMenu() else { return };
        let target = self.target.get_or_insert_with(|| {
            let target = WorkspaceMenuTarget::alloc(thread).set_ivars(WorkspaceActions {
                pending: Default::default(), ctx: ctx.clone(),
            });
            // SAFETY: Initialize the allocated NSObject subclass with its Rust fields in place.
            unsafe { msg_send![super(target), init] }
        });
        if let Some(app_menu) = (bar.numberOfItems() > 0).then(|| bar.itemAtIndex(0)).flatten().and_then(|item| item.submenu())
            && app_menu.itemWithTag(CHECK_UPDATE_TAG).is_none()
        {
            // SAFETY: The retained target implements the action and outlives the menu item.
            unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(thread),
                    &NSString::from_str("Kiểm tra cập nhật…"), Some(sel!(chooseStudioWorkspaceCommand:)), &NSString::from_str(""));
                item.setTag(CHECK_UPDATE_TAG);
                item.setTarget(Some(&**target));
                app_menu.insertItem_atIndex(&item, app_menu.numberOfItems().min(1));
            }
        }
        let title = NSString::from_str(WORKSPACE_MENU);
        let existing = bar.indexOfItemWithTitle(&title);
        let submenu = (existing >= 0).then(|| bar.itemAtIndex(existing)).flatten().and_then(|item| item.submenu())
            .unwrap_or_else(|| {
                let submenu = NSMenu::initWithTitle(NSMenu::alloc(thread), &title);
                submenu.setAutoenablesItems(false);
                for (tag, label) in [
                    (1, "Trang chủ"), (2, "DesignCraft · Dàn trang"), (3, "PhotoCraft · Chỉnh ảnh"),
                    (4, "Mở tài liệu đang mở bằng Adobe InDesign"), (5, crate::chat_files::RevealFile::LABEL),
                ] {
                    if tag == 4 { submenu.addItem(&NSMenuItem::separatorItem(thread)); }
                    let label = NSString::from_str(label);
                    // SAFETY: The selector takes an NSMenuItem and the retained target implements it.
                    let item = unsafe {
                        NSMenuItem::initWithTitle_action_keyEquivalent(
                            NSMenuItem::alloc(thread), &label, Some(sel!(chooseStudioWorkspaceCommand:)), &NSString::from_str(""),
                        )
                    };
                    item.setTag(tag);
                    // SAFETY: WorkspaceMenu retains the target while its menu items can be used.
                    unsafe { item.setTarget(Some(&**target)); }
                    submenu.addItem(&item);
                }
                let item = NSMenuItem::new(thread);
                item.setTitle(&title);
                item.setSubmenu(Some(&submenu));
                bar.insertItem_atIndex(&item, bar.numberOfItems().min(2));
                submenu
            });
        let selected_tag = match active { None => 1, Some(Workspace::Layout) => 2, Some(Workspace::Photo) => 3 };
        for tag in 1..=3 {
            if let Some(item) = submenu.itemWithTag(tag) {
                let state = isize::from(tag == selected_tag);
                if item.state() != state { item.setState(state); }
            }
        }
        for (tag, enabled) in [(4, path.is_some_and(crate::adobe::App::can_open_idml)), (5, path.is_some())] {
            if let Some(item) = submenu.itemWithTag(tag)
                && item.isEnabled() != enabled
            {
                item.setEnabled(enabled);
            }
        }
    }

    pub fn take_actions(&self) -> Vec<WorkspaceAction> {
        self.target.as_ref().map_or_else(Vec::new, |target| {
            std::mem::take(&mut *target.ivars().pending.borrow_mut())
        })
    }
}

fn activate_menu(host: &NSApplication, bar: &NSMenu) {
    if host.mainMenu().as_deref().is_none_or(|current| !std::ptr::eq(current, bar)) {
        host.setMainMenu(Some(bar));
    }
}

#[derive(Default)]
pub struct StudioMenu {
    layout: Option<NativeMenu>,
    bar: Option<Retained<NSMenu>>,
}

impl StudioMenu {
    pub fn poll(&mut self, editor: &mut DesignApp, ctx: &egui::Context) {
        let Some(thread) = MainThreadMarker::new() else { return };
        let host = NSApplication::sharedApplication(thread);
        if let Some(saved) = &self.bar {
            activate_menu(&host, saved);
        }
        let menu = self.layout.get_or_insert_with(|| NativeMenu::install(editor, ctx));
        menu.poll(editor, ctx);
        self.bar = host.mainMenu();
    }
}

#[derive(Default)]
pub struct PhotoMenu {
    bar: Option<Retained<NSMenu>>,
}

impl PhotoMenu {
    pub fn activate(&mut self, editor: &mut photocraft_ui_egui::PhotocraftApp, ctx: &egui::Context) {
        let Some(thread) = MainThreadMarker::new() else { return };
        let host = NSApplication::sharedApplication(thread);
        if editor.services.native_menu.is_none() {
            editor.services.native_menu = photocraft_ui_egui::native_menu::install(ctx, editor);
            if editor.services.native_menu.is_none() { return; }
            self.bar = host.mainMenu();
        } else if let Some(saved) = &self.bar {
            activate_menu(&host, saved);
        }
    }

    /// PhotoCraft's own UI can rebuild the native bar after drawing.
    pub fn remember(&mut self, editor: &photocraft_ui_egui::PhotocraftApp) {
        if editor.services.native_menu.is_some() && let Some(thread) = MainThreadMarker::new() {
            self.bar = NSApplication::sharedApplication(thread).mainMenu();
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
    for expected in ["DesignCraft", "File", "Edit", "Layout", "Open Recent", "Save As", "Export", "Print", "Keyboard Shortcuts"] {
        if !items.iter().any(|label| label.trim_end_matches(['.', '…']) == expected) {
            return Err(format!("Missing menu item {expected}. Observed {items:?}"));
        }
    }
    println!("PASS: macOS installed Studio's DesignCraft menu, including Open Recent, Save As, Export, Print and Keyboard Shortcuts.");
    Ok(())
}

#[cfg(debug_assertions)]
pub fn verify_photo_menu() -> Result<(), String> {
    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let bar = NSApplication::sharedApplication(thread).mainMenu().ok_or("Studio has no system menu")?;
    let labels: Vec<String> = (0..bar.numberOfItems()).filter_map(|i| {
        bar.itemAtIndex(i).and_then(|item| item.submenu()).map(|menu| menu.title().to_string())
    }).collect();
    for expected in ["PhotoCraft", "Image", "Layer", "Filter"] {
        if !labels.iter().any(|label| label == expected) {
            return Err(format!("The PhotoCraft menu is missing {expected}. Observed {labels:?}"));
        }
    }
    Ok(())
}

// Home owns an AppKit target independently of the editors' menu event handlers.
struct HomeActions {
    pending: std::cell::RefCell<Vec<crate::home::MenuAction>>,
    ctx: egui::Context,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TtpqStudioHomeMenuTarget"]
    #[ivars = HomeActions]
    struct HomeMenuTarget;

    impl HomeMenuTarget {
        #[unsafe(method(chooseStudioHomeCommand:))]
        fn choose(&self, item: &NSMenuItem) {
            use crate::home::{FileKind, MenuAction};
            let command = match item.tag() {
                1 => MenuAction::Settings,
                2 => MenuAction::Open(FileKind::Layout),
                3 => MenuAction::Open(FileKind::Photo),
                4 => MenuAction::Open(FileKind::Pdf),
                5 => MenuAction::Quit,
                _ => return,
            };
            self.ivars().pending.borrow_mut().push(command);
            self.ivars().ctx.request_repaint();
        }
    }
);

struct HomeBar {
    bar: Retained<NSMenu>,
    target: Retained<HomeMenuTarget>,
}

impl HomeBar {
    fn new(thread: MainThreadMarker, ctx: &egui::Context) -> Self {
        let target = HomeMenuTarget::alloc(thread).set_ivars(HomeActions {
            pending: Default::default(), ctx: ctx.clone(),
        });
        // NSObject's initializer is called once on the allocated menu target.
        let target: Retained<HomeMenuTarget> = unsafe { msg_send![super(target), init] };
        let bar = NSMenu::new(thread);
        let add_submenu = |title: &str| {
            let title = NSString::from_str(title);
            let submenu = NSMenu::initWithTitle(NSMenu::alloc(thread), &title);
            let item = NSMenuItem::new(thread);
            item.setTitle(&title);
            item.setSubmenu(Some(&submenu));
            bar.addItem(&item);
            submenu
        };
        let add = |menu: &NSMenu, title: &str, key: &str, tag: isize| {
            let title = NSString::from_str(title);
            let key = NSString::from_str(key);
            // The selector accepts an NSMenuItem sender, and HomeBar retains the target.
            unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(thread), &title, Some(sel!(chooseStudioHomeCommand:)), &key,
                );
                item.setTag(tag);
                item.setTarget(Some(&target));
                menu.addItem(&item);
            }
        };

        let app = add_submenu("TTPQ Studio");
        add(&app, "Cài đặt…", ",", 1);
        app.addItem(&NSMenuItem::separatorItem(thread));
        add(&app, "Thoát TTPQ Studio", "q", 5);
        let file = add_submenu("Tệp");
        add(&file, "Mở tài liệu dàn trang…", "o", 2);
        add(&file, "Mở ảnh hoặc PSD…", "", 3);
        add(&file, "Mở PDF…", "", 4);
        Self { bar, target }
    }
}

#[derive(Default)]
pub struct HomeMenu {
    home: Option<HomeBar>,
}

impl HomeMenu {
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<crate::home::MenuAction> {
        let Some(thread) = MainThreadMarker::new() else { return Vec::new() };
        let home = self.home.get_or_insert_with(|| HomeBar::new(thread, ctx));
        activate_menu(&NSApplication::sharedApplication(thread), &home.bar);
        std::mem::take(&mut *home.target.ivars().pending.borrow_mut())
    }
}

#[cfg(debug_assertions)]
pub fn choose_home_settings() -> Result<(), String> {
    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let app = NSApplication::sharedApplication(thread);
    let menu = app.mainMenu().ok_or("No Studio menu")?;
    let submenu = menu.itemAtIndex(0).and_then(|item| item.submenu()).ok_or("No Home application menu")?;
    if submenu.title().to_string() != "TTPQ Studio"
        || !submenu.itemAtIndex(0).is_some_and(|item| item.title().to_string() == "Cài đặt…")
    {
        return Err("Home does not expose Studio Settings in the macOS application menu".into());
    }
    submenu.performActionForItemAtIndex(0);
    Ok(())
}

#[cfg(debug_assertions)]
pub fn verify_workspace_selection(selected: isize) -> Result<Retained<NSMenu>, String> {
    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let bar = NSApplication::sharedApplication(thread).mainMenu().ok_or("No Studio menu")?;
    let menu = bar.itemAtIndex(2).and_then(|item| item.submenu()).ok_or("No workspace menu after File")?;
    if menu.title().to_string() != WORKSPACE_MENU
        || (1..=3).any(|tag| !menu.itemWithTag(tag).is_some_and(|item| item.state() == isize::from(tag == selected)))
    {
        return Err(format!("Expected workspace menu with choice {selected} checked"));
    }
    Ok(menu)
}

#[cfg(debug_assertions)]
pub fn choose_workspace(selected: isize, destination: isize) -> Result<(), String> {
    let menu = verify_workspace_selection(selected)?;
    let index = menu.indexOfItemWithTag(destination);
    if index < 0 { return Err("Workspace destination is missing".into()); }
    menu.performActionForItemAtIndex(index);
    Ok(())
}

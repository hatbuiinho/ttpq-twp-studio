//! Route AppKit menus to Studio and the active embedded editor.

use designcraft_ui_egui::DesignApp;
use eframe::egui;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString, ns_string};

use crate::designcraft_native_menu::NativeMenu;
use crate::photo_workspace::Workspace;

const WORKSPACE_MENU: &str = "Không gian làm việc";
const CHECK_UPDATE_TAG: isize = 1000;
const QUIT_TAG: isize = 1001;

pub enum WorkspaceAction {
    CheckUpdate,
    Quit,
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
                QUIT_TAG => WorkspaceAction::Quit,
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
        if let Some(app_menu) = (bar.numberOfItems() > 0).then(|| bar.itemAtIndex(0)).flatten().and_then(|item| item.submenu()) {
            let action = sel!(chooseStudioWorkspaceCommand:);
            if app_menu.itemWithTag(CHECK_UPDATE_TAG).is_none() {
                // SAFETY: The retained target implements the action and outlives the menu item.
                unsafe {
                    let item = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(thread),
                        &NSString::from_str("Kiểm tra cập nhật…"), Some(action), &NSString::from_str(""));
                    item.setTag(CHECK_UPDATE_TAG);
                    item.setTarget(Some(&**target));
                    app_menu.insertItem_atIndex(&item, app_menu.numberOfItems().min(1));
                }
            }
            // Home, DesignCraft and PhotoCraft all build Quit as the last application-menu item.
            // Bind it again after a menu rebuild so AppKit always routes Quit to Studio.
            if let Some(quit) = app_menu.itemWithTag(QUIT_TAG)
                .or_else(|| app_menu.itemAtIndex(app_menu.numberOfItems() - 1))
            {
                let title = ns_string!("Thoát TTPQ Studio");
                let key = ns_string!("q");
                if quit.tag() != QUIT_TAG {
                    quit.setTag(QUIT_TAG);
                    // SAFETY: WorkspaceMenu retains the target, whose selector accepts an NSMenuItem.
                    unsafe {
                        quit.setAction(Some(action));
                        quit.setTarget(Some(&**target));
                    }
                }
                if &*quit.title() != title {
                    quit.setTitle(title);
                }
                if &*quit.keyEquivalent() != key {
                    quit.setKeyEquivalent(key);
                }
                if quit.keyEquivalentModifierMask() != NSEventModifierFlags::Command {
                    quit.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
                }
                if !quit.isEnabled() {
                    quit.setEnabled(true);
                }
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

struct DesignActions {
    ids: std::cell::RefCell<Vec<muda::MenuId>>,
    pending: std::sync::mpsc::Sender<muda::MenuId>,
    wake: Box<dyn Fn() + Send + Sync>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TtpqStudioDesignMenuTarget"]
    #[ivars = DesignActions]
    struct DesignMenuTarget;

    impl DesignMenuTarget {
        #[unsafe(method(chooseStudioDesignCommand:))]
        fn choose(&self, item: &NSMenuItem) {
            let Some(index) = item.tag().checked_neg().and_then(|tag| usize::try_from(tag - 1).ok()) else {
                return;
            };
            let actions = self.ivars();
            if let Some(id) = actions.ids.borrow().get(index)
                && actions.pending.send(id.clone()).is_ok()
            {
                (actions.wake)();
            }
        }
    }
);

/// Match the DesignCraft menu model to its attached AppKit items. AppKit and Studio can
/// insert their own rows, so only match editor actions and submenus in model order.
fn bind_design_items(
    menu: &NSMenu,
    items: Vec<muda::MenuItemKind>,
    target: &DesignMenuTarget,
    ids: &mut Vec<muda::MenuId>,
) {
    let mut rows = (0..menu.numberOfItems()).filter_map(|index| menu.itemAtIndex(index));
    let action = sel!(chooseStudioDesignCommand:);
    for item in items {
        let (title, command, children) = match item {
            muda::MenuItemKind::MenuItem(item) => (item.text(), Some(item.id().clone()), None),
            muda::MenuItemKind::Check(item) => (item.text(), Some(item.id().clone()), None),
            muda::MenuItemKind::Submenu(menu) => (menu.text(), None, Some(menu.items())),
            _ => continue,
        };
        let title = NSString::from_str(&title);
        let matches = |row: &NSMenuItem| {
            row.title() == title && if command.is_some() {
                row.action().is_some_and(|selector| selector == sel!(customAction:) || selector == action)
            } else {
                row.submenu().is_some()
            }
        };
        // Keep the remaining rows available if AppKit omitted this model item.
        let Some(offset) = rows.clone().position(|row| matches(&row)) else { continue };
        let Some(row) = rows.nth(offset) else { continue };
        if let Some(id) = command {
            ids.push(id);
            row.setTag(-(ids.len() as isize));
            // SAFETY: the target is retained with the DesignCraft menu and accepts an NSMenuItem.
            unsafe {
                row.setAction(Some(action));
                row.setTarget(Some(target));
            }
        } else if let (Some(submenu), Some(children)) = (row.submenu(), children) {
            bind_design_items(&submenu, children, target, ids);
        }
    }
}

struct LayoutMenu {
    native: NativeMenu,
    target: Retained<DesignMenuTarget>,
}

#[derive(Default)]
pub struct StudioMenu {
    layout: Option<LayoutMenu>,
}

impl StudioMenu {
    pub fn poll(&mut self, editor: &mut DesignApp, ctx: &egui::Context) {
        use muda::ContextMenu;
        let Some(thread) = MainThreadMarker::new() else { return };
        let host = NSApplication::sharedApplication(thread);
        let installed = self.layout.is_none();
        let layout = self.layout.get_or_insert_with(|| {
            let (pending, events) = std::sync::mpsc::channel();
            let target = DesignMenuTarget::alloc(thread).set_ivars(DesignActions {
                ids: Default::default(),
                pending,
                wake: editor.native_action_notifier(ctx.clone()),
            });
            // SAFETY: initialize the allocated object with its Rust fields in place.
            let target = unsafe { msg_send![super(target), init] };
            let native = NativeMenu::install_embedded(editor, events);
            LayoutMenu { native, target }
        });
        // SAFETY: muda owns this NSMenu on the main thread and the borrow ends before poll.
        if let Some(bar) = unsafe { layout.native.menu().ns_menu().cast::<NSMenu>().as_ref() } {
            activate_menu(&host, bar);
        }
        let changed = layout.native.poll(editor, ctx);
        if installed || changed {
            // SAFETY: this is the bar of the current muda menu, including any rebuild by poll.
            if let Some(bar) = unsafe { layout.native.menu().ns_menu().cast::<NSMenu>().as_ref() } {
                let mut ids = layout.target.ivars().ids.borrow_mut();
                ids.clear();
                bind_design_items(bar, layout.native.menu().items(), &layout.target, &mut ids);
            }
        }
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

    pub fn is_active(&self) -> bool {
        self.bar.as_ref().zip(MainThreadMarker::new()).is_some_and(|(bar, thread)| {
            NSApplication::sharedApplication(thread).mainMenu().as_deref().is_some_and(|current| std::ptr::eq(current, &**bar))
        })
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
        // The system's own commands go to the application or the window in front.
        let system = |menu: &NSMenu, title: &str, key: &str, action, modifiers| {
            // SAFETY: AppKit implements these selectors, which take the sending menu item.
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(thread), &NSString::from_str(title), Some(action), &NSString::from_str(key),
                )
            };
            item.setKeyEquivalentModifierMask(modifiers);
            menu.addItem(&item);
        };
        let command = NSEventModifierFlags::Command;
        system(&app, "Ẩn TTPQ Studio", "h", sel!(hide:), command);
        system(&app, "Ẩn ứng dụng khác", "h", sel!(hideOtherApplications:), command | NSEventModifierFlags::Option);
        system(&app, "Hiện tất cả", "", sel!(unhideAllApplications:), command);
        app.addItem(&NSMenuItem::separatorItem(thread));
        // WorkspaceMenu attaches the shared Quit action when this bar becomes active.
        let quit = NSMenuItem::new(thread);
        app.addItem(&quit);
        let file = add_submenu("Tệp");
        add(&file, "Mở tài liệu dàn trang…", "o", 2);
        add(&file, "Mở ảnh hoặc PSD…", "", 3);
        add(&file, "Mở PDF…", "", 4);
        let window = add_submenu("Cửa sổ");
        system(&window, "Thu nhỏ", "m", sel!(performMiniaturize:), command);
        system(&window, "Phóng to", "", sel!(performZoom:), command);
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
pub fn choose_editor_command(menu_title: &str, item_title: &str) -> Result<(), String> {
    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let bar = NSApplication::sharedApplication(thread).mainMenu().ok_or("No Studio menu")?;
    let submenu = (0..bar.numberOfItems()).filter_map(|index| bar.itemAtIndex(index)?.submenu())
        .find(|menu| menu.title().to_string() == menu_title)
        .ok_or_else(|| format!("Missing {menu_title} menu"))?;
    let index = (0..submenu.numberOfItems())
        .find(|&index| submenu.itemAtIndex(index).is_some_and(|item| item.title().to_string() == item_title))
        .ok_or_else(|| format!("Missing {item_title} in {menu_title}"))?;
    submenu.performActionForItemAtIndex(index);
    Ok(())
}

#[cfg(debug_assertions)]
pub fn verify_studio_quit() -> Result<(), String> {
    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let menu = NSApplication::sharedApplication(thread).mainMenu()
        .and_then(|bar| bar.itemAtIndex(0)?.submenu())
        .ok_or("No Studio application menu")?;
    let quit = menu.itemWithTag(QUIT_TAG).ok_or("Studio Quit is missing")?;
    if !quit.isEnabled() || &*quit.keyEquivalent() != ns_string!("q")
        || quit.keyEquivalentModifierMask() != NSEventModifierFlags::Command
        || quit.action() != Some(sel!(chooseStudioWorkspaceCommand:))
    {
        return Err("Studio Quit is not bound to Cmd+Q".into());
    }
    Ok(())
}

#[cfg(debug_assertions)]
pub fn press_studio_quit() -> Result<(), String> {
    use objc2_app_kit::{NSEvent, NSEventType};
    use objc2_foundation::NSPoint;

    let thread = MainThreadMarker::new().ok_or("Menu test must run on the main thread")?;
    let menu = NSApplication::sharedApplication(thread).mainMenu().ok_or("No Studio menu")?;
    let key = ns_string!("q");
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::new(0.0, 0.0), NSEventModifierFlags::Command,
        0.0, 0, None, key, key, false, 12,
    ).ok_or("Could not create Cmd+Q event")?;
    if !menu.performKeyEquivalent(&event) {
        return Err("AppKit did not handle Cmd+Q".into());
    }
    Ok(())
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

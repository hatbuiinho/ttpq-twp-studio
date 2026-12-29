mod agent;
mod approval;
mod upload;
mod folder_access;
mod document_open;
mod codex_cli;
mod bridge;
mod chat;
mod chat_files;
mod chat_markdown;
mod chat_options;
mod chat_context;
mod psd;
mod adobe;
mod media;
mod image_library;
mod history;
mod turn_activity;
mod image_preview;
mod pdf_viewer;
mod file_drop;
mod settings;
mod skill_catalog;
mod skill_guidance;
mod studio_style;
mod editor_services;
mod photo_ai;
mod photo_workspace;
mod placed_image;
mod home;
mod projects;
mod file_previews;
mod icons;
mod clipboard;
#[cfg(target_os = "macos")]
mod mac_update;
#[cfg(target_os = "windows")]
mod windows_update;
#[cfg(all(debug_assertions, target_os = "macos"))]
mod dev_reload;

#[path = "../../upstream/apps/designcraft/src/clipboard.rs"]
mod designcraft_clipboard;

#[cfg(target_os = "macos")]
#[allow(dead_code, reason = "Studio uses the embedded menu installer")]
#[path = "../../upstream/apps/designcraft/src/native_menu.rs"]
mod designcraft_native_menu;
#[cfg(target_os = "macos")]
mod mac_menu;

use std::{sync::mpsc, time::{Duration, Instant}};

use designcraft_engine::Session;
use designcraft_ui_egui::{control, ControlRequest, DesignApp, Services};
use eframe::egui;
use photo_workspace::Workspace;
use serde_json::{json, Value};

struct Studio {
    #[cfg(target_os = "macos")]
    open_events: fmv_macos_events::Inbox,
    editor: DesignApp,
    photo: Box<photocraft_ui_egui::PhotocraftApp>,
    workspace: Workspace,
    input_workspace: Option<Workspace>,
    show_home: bool,
    recent_files: home::RecentFiles,
    projects: projects::Manager,
    seen_file: Option<(home::FileKind, std::path::PathBuf)>,
    pending_chat: Option<(std::path::PathBuf, String)>,
    photo_title: Option<String>,
    workspace_error: Option<String>,
    #[cfg(target_os = "macos")]
    updater: mac_update::Updater,
    #[cfg(target_os = "windows")]
    updater: windows_update::Updater,
    #[cfg(target_os = "macos")]
    menu: Option<mac_menu::StudioMenu>,
    #[cfg(target_os = "macos")]
    home_menu: mac_menu::HomeMenu,
    #[cfg(target_os = "macos")]
    photo_menu: mac_menu::PhotoMenu,
    #[cfg(target_os = "macos")]
    workspace_menu: mac_menu::WorkspaceMenu,
    #[cfg(all(debug_assertions, target_os = "macos"))]
    menu_smoke: bool,
    #[cfg(all(debug_assertions, target_os = "macos"))]
    combined_smoke: Option<u8>,
    chat: chat::Chat,
    #[cfg(all(debug_assertions, target_os = "macos"))]
    dev_reload: Option<dev_reload::DevReload>,
    pdf: Option<pdf_viewer::Viewer>,
    chat_visible: bool,
    assistant_rect: Option<egui::Rect>,
    capture: Option<(String, Instant)>,
    screenshot_tx: mpsc::Sender<(String, std::sync::Arc<egui::ColorImage>)>,
    screenshot_rx: mpsc::Receiver<(String, std::sync::Arc<egui::ColorImage>)>,
    image_actions: mpsc::Receiver<(placed_image::Selected, placed_image::Action)>,
    photo_ai: std::rc::Rc<std::cell::RefCell<photo_ai::Editor>>,
}

fn command(editor: &mut DesignApp, ctx: &egui::Context, name: &str, params: Value) -> Result<Value, String> {
    let (request, _) = ControlRequest::new("engine.execute", json!({"command": name, "params": params}));
    match control::handle(editor, ctx, &request) {
        control::Outcome::Done(reply) if reply["ok"] == true => Ok(reply["result"].clone()),
        control::Outcome::Done(reply) => Err(reply["error"].as_str().unwrap_or("Command failed").to_owned()),
        control::Outcome::Screenshot { .. } => Err("Unexpected screenshot response".to_owned()),
    }
}

fn add_demo_frame(editor: &mut DesignApp, ctx: &egui::Context) -> Result<Value, String> {
    command(editor, ctx, "frame.create", json!({
        "rect": [28, 35, 230, 66],
        "content": "text",
        "text": "TTPQ Studio: thử lệnh dàn trang",
        "caret": false
    }))
}

fn frame_exists(editor: &mut DesignApp, id: &Value) -> Result<bool, String> {
    let inspection = editor.run("document.inspect", json!({}))?;
    Ok(inspection["spreads"].as_array().into_iter().flatten()
        .flat_map(|spread| spread["items"].as_array().into_iter().flatten())
        .any(|item| &item["id"] == id))
}

impl eframe::App for Studio {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        for event in self.open_events.drain() {
            match event {
                fmv_macos_events::Event::Open(paths) => self.open_external_files(paths, ctx),
                fmv_macos_events::Event::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            #[cfg(all(debug_assertions, target_os = "macos"))]
            if self.dev_reload.as_ref().is_some_and(|dev| dev.requested) {
                if let Err(error) = self.submit_dev_reload() {
                    self.dev_reload.as_mut().unwrap().reject(error);
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    ctx.request_repaint();
                }
                return;
            }
            let layout_dirty = self.editor.session.documents().iter().any(|document| document.is_dirty())
                || self.editor.session.book.as_ref().is_some_and(|book| book.modified);
            let photo_dirty = self.photo.session.documents().iter().any(|document| document.is_dirty());
            let pending = match self.workspace {
                Workspace::Layout if photo_dirty => Some(Workspace::Photo),
                Workspace::Photo if layout_dirty => Some(Workspace::Layout),
                _ => None,
            };
            if let Some(workspace) = pending {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                photo_workspace::configure_context(workspace, ctx, &self.editor);
                self.workspace = workspace;
                self.navigate(Some(workspace), ctx);
                self.workspace_error = Some("Lưu hoặc đóng các tài liệu đang sửa trước khi thoát Studio.".into());
                ctx.request_repaint();
                return;
            }
            if layout_dirty || photo_dirty {
                self.navigate(Some(self.workspace), ctx);
            } else {
                // PhotoCraft would answer with the system's Quit, which this window turns into another close
                // request, without end. Ask for its decision and let Studio's own window close.
                use craft_photo::ui::shell::embed::CloseDecision;
                match photocraft_ui_egui::discard_ui::close_decision(&mut self.photo) {
                    CloseDecision::Close => {
                        if self.workspace == Workspace::Photo { return; }
                    }
                    _ => {
                        // It is still saving, printing or transforming, and closes the window when that ends.
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        if self.workspace != Workspace::Photo {
                            photo_workspace::configure_context(Workspace::Photo, ctx, &self.editor);
                            self.workspace = Workspace::Photo;
                        }
                        self.navigate(Some(Workspace::Photo), ctx);
                        return;
                    }
                }
            }
        }
        match self.workspace {
            Workspace::Layout => self.editor.logic(ctx),
            Workspace::Photo => self.photo.logic(ctx, frame),
        }
        self.photo_ai.borrow_mut().tick(&mut self.photo, ctx);
        self.track_open_file();
        if let Some((path, _)) = &self.pending_chat
            && self.editor.session.active().and_then(|doc| doc.path.as_deref())
                .is_some_and(|active| std::path::Path::new(active) == path)
            && let Some((_, id)) = self.pending_chat.take()
        {
            self.chat.open_recent_chat(&self.editor, &id);
        }
        self.chat.tick(&mut self.editor, ctx);
        if let Ok((path, screenshot)) = self.screenshot_rx.try_recv() {
            let result = control::save_screenshot(&mut self.editor, &screenshot, Some(&path), false);
            println!("Screenshot: {result}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.chat_visible
            && let Some(bounds) = self.assistant_rect
            && let Some(paths) = file_drop::take_for_panel(ctx, raw, bounds)
        {
            self.chat.drop_files(&self.editor, ctx, paths);
        }
        if raw.viewport_id == egui::ViewportId::ROOT {
            studio_style::dismiss_popup_on_escape(ctx, &mut raw.events);
            self.take_paste(ctx, &mut raw.events);
            self.chat.preview_input(&mut raw.events);
            if !self.chat.gallery_is_open() && let Some(viewer) = &self.pdf {
                viewer.handle_wheel(ctx, &mut raw.events);
            }
        }
        let input_workspace = (!self.show_home && self.pdf.is_none() && !self.chat.gallery_is_open())
            .then_some(self.workspace);
        if self.input_workspace != input_workspace {
            photo_workspace::reset_editor_input(ctx);
            self.input_workspace = input_workspace;
        }
        match input_workspace {
            Some(Workspace::Layout) => self.editor.raw_input_hook(ctx, raw),
            Some(Workspace::Photo) => self.photo.raw_input_hook(ctx, raw),
            None => photo_workspace::prepare_studio_input(ctx),
        }
        // A ⌘V from an editor's native menu enters the input there.
        if raw.viewport_id == egui::ViewportId::ROOT { self.take_paste(ctx, &mut raw.events); }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut next_workspace = self.workspace;
        #[cfg(target_os = "macos")]
        let native_menu = self.menu.is_some();
        #[cfg(not(target_os = "macos"))]
        let native_menu = false;
        studio_style::set_font_size(&ctx, self.chat.ui_font_size());
        // Popup layers start from the context style, separately from their Studio anchor.
        if ctx.global_style().visuals.interact_cursor != Some(egui::CursorIcon::PointingHand) {
            ctx.global_style_mut(|style| style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand));
        }
        #[cfg(target_os = "macos")]
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && ctx.current_pass_index() == 0
            && let Some(menu) = &mut self.menu
        {
            if self.show_home {
                for command in self.home_menu.poll(&ctx) {
                    self.handle_home_menu(command, &ctx);
                }
            } else {
                match self.workspace {
                    Workspace::Layout => menu.poll(&mut self.editor, &ctx),
                    Workspace::Photo => self.photo_menu.activate(&mut self.photo, &ctx),
                }
            }
            self.sync_workspace_menu(&ctx);
            for action in self.workspace_menu.take_actions() {
                use mac_menu::WorkspaceAction;
                match action {
                    WorkspaceAction::CheckUpdate => self.check_update(&ctx),
                    WorkspaceAction::Quit => ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close),
                    WorkspaceAction::Home => self.navigate(None, &ctx),
                    WorkspaceAction::Editor(workspace) => {
                        next_workspace = workspace;
                        self.navigate(Some(workspace), &ctx);
                    }
                    WorkspaceAction::OpenInDesign => {
                        if let Some(path) = self.current_document_path() {
                            self.workspace_error = adobe::App::InDesign.open(&path).err();
                        }
                    }
                    WorkspaceAction::RevealFile => {
                        if let Some(path) = self.current_document_path() {
                            self.chat.reveal_file(&ctx, chat_files::RevealFile::local(path));
                        }
                    }
                }
            }
            #[cfg(debug_assertions)]
            if std::mem::take(&mut self.menu_smoke) {
                mac_menu::verify_layout_menu().expect("Studio's native DesignCraft menu");
                mac_menu::verify_workspace_selection(2).expect("Studio workspace menu");
                mac_menu::verify_studio_quit().expect("Studio's native Quit shortcut");
                mac_menu::press_studio_quit().expect("Cmd+Q in Studio's DesignCraft workspace");
            }
        }
        let destinations = self.projects.destinations();
        let theme = designcraft_ui_egui::theme::Tokens::get(&ctx);
        if !self.chat.approval_pending()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,egui::Key::K))
        {
            self.chat_visible = !self.chat_visible;
        }
        let mut switched = None;
        if self.chat_visible {
            let max_width = (ui.available_width() * 0.6).clamp(295.0, 500.0);
            let panel = egui::Panel::right("ttpq_assistant_panel")
                .size_range(295.0..=max_width)
                .default_size(366.0_f32.min(max_width))
                .frame(egui::Frame::new().fill(theme.panel).inner_margin(16))
                .show(ui, |ui| {
                    studio_style::apply(ui, &theme);
                    #[cfg(all(debug_assertions, target_os = "macos"))]
                    if self.dev_reload.is_some() {
                        let blocker = self.dev_reload_blocker();
                        if let Some(dev) = &mut self.dev_reload {
                            ui.horizontal_wrapped(|ui| dev.toolbar(ui, blocker.as_deref()));
                        }
                    }
                    ui.spacing_mut().item_spacing.y = 6.0;
                    // Without native menus the bar across the top has these.
                    self.chat.outer_hide = native_menu;
                    if native_menu { switched = self.switcher(ui, &theme, true); }
                    self.chat.photo_sources = (!self.show_home && self.workspace == Workspace::Photo)
                        .then(|| photo_ai::sources(&self.photo));
                    self.chat.panel(ui, &mut self.editor, &ctx, self.workspace, &destinations)
                });
            self.assistant_rect = Some(panel.response.rect);
            file_drop::paint_hover(ui, panel.response.rect, &theme);
            self.handle_chat_action(panel.inner, &ctx);
        } else {
            self.assistant_rect = None;
            egui::Panel::right("ttpq_assistant_rail")
                .resizable(false)
                .exact_size(45.0)
                .frame(egui::Frame::new().fill(theme.panel).inner_margin(6))
                .show(ui, |ui| {
                    studio_style::apply(ui, &theme);
                    if icons::Icon::Panel.button(ui, "Hiện trợ lý · ⌘⇧K", theme.icon).clicked() {
                        self.chat_visible = true;
                    }
                    if native_menu {
                        ui.separator();
                        switched = self.switcher(ui, &theme, false);
                    }
                });
        }
        if let Some(target) = switched {
            if let Some(workspace) = target { next_workspace = workspace; }
            self.navigate(target, &ctx);
        }
        #[cfg(all(debug_assertions, target_os = "macos"))]
        if ctx.current_pass_index() == 0 && let Some(stage) = self.combined_smoke {
            ctx.request_repaint();
            match stage {
                0 => {
                    mac_menu::verify_layout_menu().unwrap();
                    mac_menu::verify_studio_quit().unwrap();
                    mac_menu::choose_editor_command("DesignCraft", "About DesignCraft").unwrap();
                    self.combined_smoke = Some(1);
                }
                1 => {
                    assert!(self.editor.ui.about, "DesignCraft did not receive its native menu action");
                    self.editor.ui.about = false;
                    mac_menu::choose_workspace(2, 3).unwrap();
                    self.combined_smoke = Some(2);
                }
                2 if self.workspace == Workspace::Photo && next_workspace == self.workspace => {
                    mac_menu::verify_photo_menu().unwrap();
                    mac_menu::verify_studio_quit().unwrap();
                    if self.photo.session.active().unwrap().doc.selection.is_some() {
                        self.photo.run("select.deselect", json!({})).unwrap();
                    }
                    mac_menu::choose_editor_command("Select", "All").unwrap();
                    self.combined_smoke = Some(3);
                }
                3 | 5 => self.combined_smoke = Some(stage + 1),
                4 => {
                    assert!(self.photo.session.active().unwrap().doc.selection.is_some(),
                        "PhotoCraft did not receive its native menu action");
                    use craft_photo::{keymap::{Key, Mods}, ui::runtime::windows::WindowHost};
                    WindowHost::of(&ctx).inject_key(egui::ViewportId::ROOT, Key::D, Mods::CMD, false);
                    self.combined_smoke = Some(5);
                }
                6 => {
                    assert!(self.photo.session.active().unwrap().doc.selection.is_none(),
                        "PhotoCraft did not receive Cmd+D");
                    mac_menu::choose_workspace(3, 2).unwrap();
                    self.combined_smoke = Some(7);
                }
                7 if self.workspace == Workspace::Layout && next_workspace == self.workspace => {
                    mac_menu::verify_layout_menu().unwrap();
                    mac_menu::choose_editor_command("DesignCraft", "About DesignCraft").unwrap();
                    self.combined_smoke = Some(8);
                }
                8 => {
                    assert!(self.editor.ui.about, "DesignCraft did not regain its native menu actions");
                    self.editor.ui.about = false;
                    mac_menu::choose_workspace(2, 3).unwrap();
                    self.combined_smoke = Some(9);
                }
                // Quit from Home has to work with PhotoCraft as the last editor too.
                9 if self.workspace == Workspace::Photo && mac_menu::verify_workspace_selection(3).is_ok() => {
                    mac_menu::choose_workspace(3, 1).unwrap();
                    self.combined_smoke = Some(10);
                }
                10 if self.show_home && mac_menu::verify_workspace_selection(1).is_ok() => {
                    mac_menu::verify_studio_quit().unwrap();
                    mac_menu::choose_home_settings().unwrap();
                    self.combined_smoke = Some(11);
                }
                11 => {
                    assert!(self.chat.settings_are_open(), "AppKit Studio Settings did not reach the chat settings window");
                    println!("PASS: Native menu actions reached both editors across workspace switches, Cmd+D reached PhotoCraft, and the Home menu opened Studio Settings.");
                    self.combined_smoke = None;
                    mac_menu::press_studio_quit().unwrap();
                }
                _ => {}
            }
        }
        if !native_menu {
            egui::Panel::top("studio_editor_picker")
            .frame(egui::Frame::new().fill(theme.panel).inner_margin(egui::Margin::symmetric(12, 8)))
            .show(ui, |ui| {
                studio_style::apply(ui, &theme);
                ui.horizontal_wrapped(|ui| {
                    if self.show_home || cfg!(any(target_os = "macos", target_os = "windows")) {
                        ui.menu_button("TTPQ Studio", |ui| {
                            if ui.button("Cài đặt…").clicked() {
                                self.handle_home_menu(home::MenuAction::Settings, &ctx);
                                ui.close();
                            }
                            #[cfg(any(target_os = "macos", target_os = "windows"))]
                            if ui.button("Kiểm tra cập nhật…").clicked() {
                                self.check_update(&ctx);
                                ui.close();
                            }
                        });
                    }
                    if ui.add(egui::Button::selectable(
                        self.show_home, icons::Icon::Home.label(&ctx, "Trang chủ", theme.icon),
                    )
                        .min_size(egui::vec2(0.0, 32.0))).clicked()
                    {
                        self.navigate(None, &ctx);
                    }
                    for (workspace, label, icon) in [
                        (Workspace::Layout, "DesignCraft · Dàn trang", icons::Icon::Layout),
                        (Workspace::Photo, "PhotoCraft · Chỉnh ảnh", icons::Icon::Photo),
                    ] {
                        let selected = !self.show_home && self.workspace == workspace;
                        let button = egui::Button::selectable(selected, icon.label(&ctx, egui::RichText::new(label).strong(), theme.icon))
                            .min_size(egui::vec2(0.0, 32.0));
                        if ui.add(button).clicked() {
                            next_workspace = workspace;
                            self.navigate(Some(workspace), &ctx);
                        }
                    }
                    if !self.show_home {
                        let path = match next_workspace {
                            Workspace::Layout => self.editor.session.active().and_then(|state| state.path.as_deref()),
                            Workspace::Photo => self.photo.session.active().and_then(|state| state.path.as_deref()),
                        }.map(std::path::PathBuf::from);
                        if let Some(path) = path {
                            ui.menu_button("…", |ui| {
                                if adobe::App::can_open_idml(&path)
                                    && ui.button("Mở bằng Adobe InDesign").clicked()
                                {
                                    self.workspace_error = adobe::App::InDesign.open(&path).err();
                                    ui.close();
                                }
                                if ui.button(chat_files::RevealFile::LABEL).clicked() {
                                    self.chat.reveal_file(&ctx, chat_files::RevealFile::local(path));
                                    ui.close();
                                }
                            }).response.on_hover_text("Tùy chọn tài liệu đang mở");
                        }
                    }
                });
            });
        }
        if let Some(error) = &self.workspace_error {
            egui::Panel::top("studio_workspace_error")
                .frame(egui::Frame::new().fill(theme.panel).inner_margin(egui::Margin::symmetric(12, 4)))
                .show(ui, |ui| {
                    studio_style::apply(ui, &theme);
                    ui.weak(error);
                });
        }
        if self.chat.gallery_is_open() && next_workspace == self.workspace {
            let room = ui.available_rect_before_wrap();
            let action = ui.scope_builder(egui::UiBuilder::new().id_salt("studio_gallery_host").max_rect(room), |child| {
                child.set_clip_rect(child.clip_rect().intersect(room));
                self.chat.gallery(child, &self.editor, &ctx)
            }).inner;
            self.handle_chat_action(action, &ctx);
            next_workspace = self.workspace;
        } else if let Some(viewer) = &mut self.pdf {
            if viewer.show(ui) { self.pdf = None; }
        } else if self.show_home && next_workspace == self.workspace {
            let chats = self.chat.saved_chats();
            let can_switch = self.chat.can_switch_project();
            let active = self.projects.active().map(|project| project.id.clone());
            let browser = home::ProjectBrowser {
                destinations: &destinations, active: active.as_deref(), can_switch,
                can_start_chat: self.chat.can_start_project_chat(),
            };
            let room = ui.available_rect_before_wrap();
            let action = ui.scope_builder(egui::UiBuilder::new().id_salt("studio_home_host").max_rect(room), |child| {
                child.set_clip_rect(child.clip_rect().intersect(room));
                home::show(child, &self.recent_files, &chats, &mut self.chat.file_previews, browser,
                    |ui| self.projects.toolbar(ui, can_switch))
            }).inner;
            if let Some(action) = action {
                self.handle_home_action(action, &ctx);
                next_workspace = self.workspace;
            }
            if let Some(change) = self.projects.dialog(&ctx, can_switch)
                && let Err(error) = self.apply_project_change(change, &ctx)
            {
                self.projects.error = error;
            }
        } else {
            match self.workspace {
                Workspace::Layout => {
                    self.editor.ui(ui);
                    while let Ok((image, action)) = self.image_actions.try_recv() {
                        use placed_image::Action;
                        self.workspace_error = match action {
                            Action::PhotoCraft => match image.open_in_photo(&mut self.photo) {
                                Ok(()) => { next_workspace = Workspace::Photo; None }
                                Err(error) => Some(error),
                            },
                            Action::Photoshop => image.open_in_photoshop().err(),
                            Action::Update => image.update(&mut self.editor, &ctx).err(),
                        };
                        ctx.request_repaint();
                    }
                }
                Workspace::Photo => {
                    #[cfg(target_os = "macos")]
                    let photo_menu_active = self.photo_menu.is_active();
                    let room = ui.available_rect_before_wrap();
                    ui.scope_builder(egui::UiBuilder::new().id_salt("studio_photo_host").max_rect(room), |child| {
                        child.set_clip_rect(child.clip_rect().intersect(room));
                        self.photo.ui(child, frame);
                    });
                    let title = photocraft_ui_egui::panels::window_title(&self.photo);
                    if self.photo_title.as_ref() != Some(&title) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title("TTPQ Studio · PhotoCraft".into()));
                        self.photo_title = Some(title);
                    }
                    #[cfg(target_os = "macos")]
                    if photo_menu_active {
                        self.photo_menu.remember(&self.photo);
                        self.sync_workspace_menu(&ctx);
                    }
                }
            }
        }
        if next_workspace != self.workspace {
            photo_workspace::configure_context(next_workspace, &ctx, &self.editor);
            self.workspace = next_workspace;
            self.set_home(false);
            if self.workspace == Workspace::Layout {
                self.photo_title = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("TTPQ Studio".into()));
            }
            self.chat.close_gallery();
            self.pdf = None;
            ctx.request_repaint();
        }
        self.chat.tick(&mut self.editor, &ctx);
        self.editor.show_file_dialogs(Some(&*frame));
        let view = self.photo_ai.borrow_mut().take_view();
        if let Some(photo_ai::View { title, path }) = view { self.chat.open_picture(title, path); }
        self.chat.preview_window(&ctx);
        self.chat.show_account_dialogs(&ctx, &self.editor);
        self.chat.chat_edit_window(&ctx);
        self.chat.approval_window(&ctx);
        #[cfg(target_os = "macos")]
        if self.updater.is_waiting() {
            if let Some(reason) = self.updater.finish_if_ready(self.update_blocker()) {
                egui::Window::new("Cập nhật TTPQ Studio").collapsible(false).show(&ctx, |ui| {
                    ui.label("Bản mới sẽ cài sau khi bạn hoàn tất công việc đang mở.");
                    ui.label(reason);
                });
            }
        }
        #[cfg(target_os = "windows")]
        if self.updater.is_open() {
            let blocker = self.update_blocker();
            self.updater.show(&ctx, blocker);
        }

        if let Some((_, deadline)) = self.capture.as_ref() {
            let delay = deadline.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                let (path, _) = self.capture.take().expect("capture was scheduled");
                let tx = self.screenshot_tx.clone();
                let repaint = ctx.clone();
                ctx.request_screenshot(move |image| {
                    let _ = tx.send((path, image));
                    repaint.request_repaint();
                });
            } else {
                ctx.request_repaint_after(delay);
            }
        }
    }
}

impl Studio {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn check_update(&mut self, ctx: &egui::Context) {
        self.workspace_error = self.updater.check(ctx).err();
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn update_blocker(&self) -> Option<String> {
        if self.editor.session.documents().iter().any(|doc| doc.is_dirty() || doc.path.is_none()) {
            return Some("Hãy lưu hoặc đóng tài liệu DesignCraft trước khi cập nhật.".into());
        }
        if self.photo.session.documents().iter().any(|doc| doc.is_dirty() || doc.path.is_none())
            || self.photo.session.has_jobs()
        {
            return Some("Hãy lưu tài liệu và đợi PhotoCraft hoàn tất trước khi cập nhật.".into());
        }
        self.chat.dev_reload_blocker()
    }
    /// Files and images pasted into a prompt become its attachments, not a layer or a frame.
    fn take_paste(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        let chat = self.chat_visible && self.chat.composer_focused(ctx);
        let photo = !chat && self.photo_ai.borrow().prompt_focused(ctx);
        if !chat && !photo { return; }
        let Some(pasted) = clipboard::take_paste(events) else { return };
        if chat {
            self.chat.paste(&self.editor, ctx, pasted);
        } else {
            self.photo_ai.borrow_mut().paste(&mut self.photo, ctx, pasted);
        }
    }

    /// The way to Home, the editors and Studio's settings, across the top of the assistant or down its rail. Returns
    /// the place to go to, with `None` for Home.
    #[allow(clippy::option_option)]
    fn switcher(
        &mut self, ui: &mut egui::Ui, theme: &designcraft_ui_egui::theme::Tokens, wide: bool,
    ) -> Option<Option<Workspace>> {
        let here = (!self.show_home).then_some(self.workspace);
        let mut target = None;
        let mut places = |ui: &mut egui::Ui| {
            for (place, name, hint, icon) in [
                (None, "Trang chủ", "Trang chủ", icons::Icon::Home),
                (Some(Workspace::Layout), "DesignCraft", "DesignCraft · Dàn trang", icons::Icon::Layout),
                (Some(Workspace::Photo), "PhotoCraft", "PhotoCraft · Chỉnh ảnh", icons::Icon::Photo),
            ] {
                let current = here == place;
                // Only the open place shows its name.
                let named = wide && current;
                let tint = if current { theme.accent } else { theme.icon };
                let content = if named { icon.label(ui.ctx(), name, tint) } else { icon.glyph(ui.ctx(), tint, 16.0) };
                let button = ui.add(egui::Button::selectable(current, content).min_size(egui::vec2(28.0, 28.0)));
                button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, name));
                if button.on_hover_text(hint).clicked() { target = Some(place); }
            }
        };
        let mut hide = false;
        if wide {
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let can_hide = !self.chat.approval_pending();
                hide = ui.add_enabled_ui(can_hide, |ui| icons::Icon::Panel.button(ui, "Ẩn trợ lý · ⌘⇧K", theme.icon)).inner.clicked();
                if icons::Icon::Settings.button(ui, "Cài đặt TTPQ Studio", theme.icon).clicked() { self.chat.open_settings(); }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), places);
            });
        } else {
            places(ui);
            ui.separator();
            if icons::Icon::Settings.button(ui, "Cài đặt TTPQ Studio", theme.icon).clicked() { self.chat.open_settings(); }
        }
        if hide { self.chat_visible = false; }
        target
    }

    fn navigate(&mut self, workspace: Option<Workspace>, ctx: &egui::Context) {
        self.set_home(workspace.is_none());
        self.chat.close_gallery();
        self.pdf = None;
        self.workspace_error = None;
        if workspace.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title("TTPQ Studio".into()));
        }
        ctx.request_repaint();
    }

    #[cfg(target_os = "macos")]
    fn current_document_path(&self) -> Option<std::path::PathBuf> {
        if self.show_home { return None; }
        let path = match self.workspace {
            Workspace::Layout => self.editor.session.active().and_then(|doc| doc.path.as_deref()),
            Workspace::Photo => self.photo.session.active().and_then(|doc| doc.path.as_deref()),
        };
        path.map(std::path::PathBuf::from)
    }

    #[cfg(target_os = "macos")]
    fn sync_workspace_menu(&mut self, ctx: &egui::Context) {
        let path = self.current_document_path();
        self.workspace_menu.sync(ctx, (!self.show_home).then_some(self.workspace), path.as_deref());
    }

    fn set_home(&mut self, show: bool) {
        self.show_home = show;
        self.chat.general_context = show;
        if show {
            self.photo_title = None;
            self.pdf = None;
            self.chat.close_gallery();
            self.workspace_error = None;
        }
    }

    fn remember_file(&mut self, kind: home::FileKind, path: &std::path::Path) {
        if let Err(error) = self.recent_files.remember(kind, path) {
            eprintln!("TTPQ Studio: {error}");
        }
    }

    fn track_open_file(&mut self) {
        let current = match self.workspace {
            Workspace::Layout => self.editor.session.active().and_then(|doc| doc.path.as_deref())
                .map(|path| (home::FileKind::Layout, std::path::PathBuf::from(path))),
            Workspace::Photo => self.photo.session.active().and_then(|doc| doc.path.as_deref())
                .map(|path| (home::FileKind::Photo, std::path::PathBuf::from(path))),
        };
        if current != self.seen_file {
            if let Some((kind, path)) = &current {
                self.remember_file(*kind, path);
                if self.show_home { self.set_home(false); }
            }
            self.seen_file = current;
        }
    }

    fn open_external_files(&mut self, paths: Vec<std::path::PathBuf>, ctx: &egui::Context) {
        let errors: Vec<_> = paths.into_iter()
            .filter_map(|path| document_open::classify(path).and_then(|file| self.open_studio_file(file, ctx)).err())
            .collect();
        if !errors.is_empty() {
            self.workspace_error = Some(errors.join(" · "));
        }
    }

    fn open_studio_file(&mut self, file: home::RecentFile, ctx: &egui::Context) -> Result<(), String> {
        use home::FileKind;
        let path = std::path::absolute(file.path).map_err(|error| error.to_string())?;
        if !path.is_file() { return Err(format!("Không tìm thấy tệp {}.", path.display())); }
        if file.kind == FileKind::Pdf {
            self.chat.close_gallery();
            self.remember_file(file.kind, &path);
            self.pdf = Some(pdf_viewer::Viewer::open(path, ctx));
            return Ok(());
        }
        let name = path.to_str().ok_or("Không đọc được đường dẫn tệp.")?;
        let workspace = match file.kind {
            FileKind::Layout => {
                if let Some(index) = self.editor.session.documents().iter()
                    .position(|doc| doc.path.as_deref() == Some(name))
                {
                    self.editor.session.set_active(index);
                } else {
                    self.editor.open_file("file.open", json!({"path":name}))?;
                }
                Workspace::Layout
            }
            FileKind::Photo => {
                self.photo.open_path(name)?;
                Workspace::Photo
            }
            FileKind::Pdf => unreachable!(),
        };
        self.set_home(false);
        self.chat.close_gallery();
        self.pdf = None;
        if workspace != self.workspace {
            photo_workspace::configure_context(workspace, ctx, &self.editor);
            self.workspace = workspace;
            self.photo_title = None;
        }
        self.remember_file(file.kind, &path);
        ctx.request_repaint();
        Ok(())
    }

    fn apply_project_change(&mut self, change: projects::Change, ctx: &egui::Context) -> Result<(), String> {
        if !self.chat.can_switch_project() {
            return Err("Đợi lượt chat hoặc thao tác trên tệp hoàn tất trước khi đổi project.".into());
        }
        self.projects.apply(change)?;
        self.chat.set_project(self.projects.active().cloned(), Some(ctx));
        self.pending_chat = None;
        Ok(())
    }

    fn handle_home_action(&mut self, action: home::Action, ctx: &egui::Context) {
        self.workspace_error = None;
        self.pending_chat = None;
        let result = match action {
            home::Action::Pick(kind) => {
                let directory = self.projects.active().map(|project| project.working_folder.as_path());
                kind.pick(directory).map_or(Ok(()), |path| {
                    self.open_studio_file(home::RecentFile { kind, path }, ctx)
                })
            }
            home::Action::Open(file) => self.open_studio_file(file, ctx),
            home::Action::OpenInDesign(path) => adobe::App::InDesign.open(&path),
            home::Action::ActivateProject(id) => self.apply_project_change(projects::Change::Activate(id), ctx),
            home::Action::NewChat => self.chat.start_project_chat().map(|()| {
                self.chat_visible = true;
                ctx.request_repaint();
            }),
            home::Action::ManageChat(id, command) => self.chat.manage_saved_chat(id, command, &self.projects.destinations())
                .map(|message| self.workspace_error = message),
            home::Action::Chat(recent) => {
                if recent.project.as_deref() != self.projects.active().map(|project| project.id.as_str())
                    && let Err(error) = self.apply_project_change(projects::Change::Activate(recent.project.clone()), ctx)
                {
                    self.workspace_error = Some(error);
                    return;
                }
                self.chat_visible = true;
                if let history::Scope::Document { path: Some(path), .. } = recent.scope {
                    match self.open_studio_file(home::RecentFile { kind: home::FileKind::Layout, path: path.clone() }, ctx) {
                        Ok(()) => {
                            self.pending_chat = Some((path, recent.id));
                            Ok(())
                        }
                        Err(error) => {
                            self.chat.open_recent_chat(&self.editor, &recent.id);
                            Err(error)
                        }
                    }
                } else if matches!(recent.scope, history::Scope::Document { path: None, .. }) {
                    self.chat.continue_unsaved_chat(&recent.id)
                } else {
                    self.chat.open_recent_chat(&self.editor, &recent.id);
                    Ok(())
                }
            }
        };
        if let Err(error) = result { self.workspace_error = Some(error); }
    }

    #[cfg(all(debug_assertions, target_os = "macos"))]
    fn dev_reload_blocker(&self) -> Option<String> {
        if let Some(doc) = self.editor.session.documents().iter()
            .find(|doc| doc.is_dirty() || doc.path.is_none())
        {
            return Some(format!("DesignCraft · Lưu hoặc đóng «{}» để tải lại.", doc.title()));
        }
        if let Some(doc) = self.photo.session.documents().iter()
            .find(|doc| doc.is_dirty() || doc.path.is_none())
        {
            return Some(format!("PhotoCraft · Lưu hoặc đóng «{}» để tải lại.", doc.doc.name));
        }
        if self.photo.session.has_jobs() {
            return Some("Đợi PhotoCraft xử lý hoặc lưu tệp xong.".into());
        }
        self.chat.dev_reload_blocker()
    }

    #[cfg(all(debug_assertions, target_os = "macos"))]
    fn submit_dev_reload(&mut self) -> Result<(), String> {
        if let Some(blocker) = self.dev_reload_blocker() { return Err(blocker); }
        let session = dev_reload::Session {
            layout: dev_reload::OpenDocuments {
                paths: self.editor.session.documents().iter().filter_map(|doc| doc.path.clone()).collect(),
                active: self.editor.session.active().and_then(|doc| doc.path.clone()),
            },
            photo: dev_reload::OpenDocuments {
                paths: self.photo.session.documents().iter().filter_map(|doc| doc.path.clone()).collect(),
                active: self.photo.session.active().and_then(|doc| doc.path.clone()),
            },
            editing_photo: self.workspace == Workspace::Photo,
            show_home: self.show_home,
            show_chat: self.chat_visible,
            conversation: self.chat.dev_conversation_id(&self.editor),
        };
        self.dev_reload.as_mut().ok_or("Phiên dev đã kết thúc.")?
            .complete_request(session).map_err(|error| error.to_string())
    }

    fn handle_home_menu(&mut self, command: home::MenuAction, ctx: &egui::Context) {
        match command {
            home::MenuAction::Settings => self.chat.open_settings(),
            home::MenuAction::Open(kind) => self.handle_home_action(home::Action::Pick(kind), ctx),
        }
    }

    fn handle_chat_action(&mut self, action: Option<chat::PanelAction>, ctx: &egui::Context) {
        match action {
            Some(chat::PanelAction::ViewPdf(path)) => {
                self.chat.close_gallery();
                self.pdf = Some(pdf_viewer::Viewer::open(path, ctx));
            },
            Some(chat::PanelAction::OpenLayout(path)) => {
                self.chat.close_gallery();
                let file = home::RecentFile { kind: home::FileKind::Layout, path };
                self.workspace_error = self.open_studio_file(file, ctx).err();
            }
            Some(chat::PanelAction::ShowChat) => {
                self.chat_visible = true;
                ctx.request_repaint();
            }
            Some(chat::PanelAction::OpenSavedChat(recent)) => {
                if matches!(recent.scope, history::Scope::General) {
                    self.set_home(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title("TTPQ Studio".into()));
                }
                self.handle_home_action(home::Action::Chat(recent), ctx);
                ctx.request_repaint();
            }
            Some(chat::PanelAction::ContinueUnsavedChat(id)) => {
                match self.chat.continue_unsaved_chat(&id) {
                    Ok(()) => {
                        self.set_home(true);
                        self.chat_visible = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title("TTPQ Studio".into()));
                        ctx.request_repaint();
                    }
                    Err(error) => self.workspace_error = Some(error),
                }
            }
            Some(chat::PanelAction::Hide) => self.chat_visible = false,
            Some(chat::PanelAction::AttachPhoto(source)) => match photo_ai::snapshot(&self.photo, source) {
                Ok(photo_ai::Snapshot { title, make }) => self.chat.attach_picture(&self.editor, ctx, title, make),
                Err(error) => self.chat.report(error),
            },
            None => {}
        }
    }
}

#[cfg(all(debug_assertions, target_os = "macos"))]
fn restore_dev_documents(
    saved: &dev_reload::Session, editor: &mut DesignApp, photo: &mut photocraft_ui_egui::PhotocraftApp,
) -> Option<String> {
    let mut errors = Vec::new();
    for path in &saved.layout.paths {
        if let Err(error) = editor.run("file.open", json!({"path": path})) {
            errors.push(error);
        }
    }
    if let Some(active) = &saved.layout.active
        && let Some(index) = editor.session.documents().iter().position(|doc| doc.path.as_ref() == Some(active))
    {
        editor.session.set_active(index);
    }

    let background_jobs = photo.background_jobs;
    photo.background_jobs = false;
    for path in &saved.photo.paths {
        if let Err(error) = photo.open_path(path) {
            errors.push(error);
        }
    }
    photo.background_jobs = background_jobs;
    if let Some(active) = &saved.photo.active
        && let Some(index) = photo.session.documents().iter().position(|doc| doc.path.as_ref() == Some(active))
    {
        photo.session.set_active(index);
    }

    (!errors.is_empty()).then(|| format!("Không mở lại được một số tài liệu. {}", errors.join(" · ")))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "windows")]
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .on_after_install_fast_callback(|_| document_open::windows::update(false))
        .on_after_update_fast_callback(|_| document_open::windows::update(false))
        .on_before_uninstall_fast_callback(|_| document_open::windows::update(true))
        .run();
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if_eq("--pdf-smoke").is_some() {
        let path = std::path::PathBuf::from(args.next().ok_or("Expected a PDF")?);
        pdf_viewer::smoke(&path)?;
        return Ok(());
    }
    if args.next_if_eq("--mcp").is_some() {
        let socket = args.next().ok_or("Expected the DesignCraft bridge socket")?;
        bridge::serve_mcp(std::path::Path::new(&socket))?;
        return Ok(());
    }
    if args.next_if_eq("--history-smoke").is_some() {
        let root = std::path::PathBuf::from(args.next().ok_or("Expected a scratch history directory")?);
        chat::history_smoke(root)?;
        return Ok(());
    }
    if args.next_if_eq("--upload-smoke").is_some() {
        chat::upload_smoke()?;
        return Ok(());
    }
    if args.next_if_eq("--general-chat-smoke").is_some() {
        chat::general_chat_smoke()?;
        return Ok(());
    }
    if args.next_if_eq("--login-smoke").is_some() {
        chat::login_smoke()?;
        return Ok(());
    }
    if args.next_if_eq("--library-smoke").is_some() {
        let first = std::path::PathBuf::from(args.next().ok_or("Expected a profile fixture")?).canonicalize()?;
        let second = std::path::PathBuf::from(args.next().ok_or("Expected a background fixture")?).canonicalize()?;
        chat::library_smoke(first,second)?;
        return Ok(());
    }
    if args.next_if_eq("--settings-smoke").is_some() {
        let image = std::path::PathBuf::from(args.next().ok_or("Expected an image test fixture")?).canonicalize()?;
        let skill = args.next().map(std::path::PathBuf::from);
        chat::settings_smoke(image, skill)?;
        return Ok(());
    }
    if args.next_if_eq("--agent-smoke").is_some() {
        let first = std::path::PathBuf::from(args.next().ok_or("Expected a starting image")?).canonicalize()?;
        let second = std::path::PathBuf::from(args.next().ok_or("Expected a replacement image")?).canonicalize()?;
        chat::live_smoke(first, second)?;
        return Ok(());
    }
    if args.next_if_eq("--psd-smoke").is_some() {
        let document = std::path::PathBuf::from(args.next().ok_or("Expected a copied DesignCraft document")?).canonicalize()?;
        let frame = args.next().ok_or("Expected a frame id")?.parse()?;
        let rough = std::path::PathBuf::from(args.next().ok_or("Expected the copied rough image")?).canonicalize()?;
        let replacement = std::path::PathBuf::from(args.next().ok_or("Expected a replacement image")?).canonicalize()?;
        psd::smoke(document, frame, rough, replacement)?;
        return Ok(());
    }
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let menu_smoke = args.next_if_eq("--menu-smoke").is_some();
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let combined_smoke = if args.next_if_eq("--combined-smoke").is_some() {
        Some(args.next().ok_or("Expected a layered PSD fixture")?)
    } else {
        None
    };
    let smoke = args.next_if_eq("--smoke").is_some();
    let bench = args.next_if_eq("--bench").is_some();
    let capture_example = args.next_if_eq("--capture-chat").is_some();
    let capture_gallery = cfg!(debug_assertions) && args.next_if_eq("--capture-gallery").is_some();
    let capture_login = cfg!(debug_assertions) && args.next_if_eq("--capture-login").is_some();
    let capture = if capture_example || capture_gallery || capture_login || args.next_if_eq("--capture").is_some() {
        Some(args.next().ok_or("Expected a screenshot path")?)
    } else {
        None
    };
    let (image_action_tx, image_actions) = mpsc::channel();
    let services = Services {
        object_actions: Some(placed_image::actions(image_action_tx)),
        write: Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
        #[cfg(target_os = "macos")]
        pointer: Some(Box::new(file_drop::screen_position)),
        ..Services::default()
    };
    let start = Instant::now();
    let mut editor = DesignApp::new(Session::new(), services);
    let initialized = start.elapsed();
    let open_start = Instant::now();
    let mut external_files = Vec::new();
    let mut pdf_path = None;
    if bench || smoke || capture.is_some() {
        if let Some(path) = args.next() {
            let path = std::path::PathBuf::from(path);
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
                pdf_path = Some(path);
            } else {
                editor.run("file.open", json!({"path": path}))?;
            }
        }
        if capture_example && pdf_path.is_none() {
            pdf_path = args.next().map(std::path::PathBuf::from);
        }
    } else {
        external_files.extend(args.map(std::path::PathBuf::from));
    }
    if bench {
        let opened = open_start.elapsed();
        let ctx = egui::Context::default();
        let start_render = Instant::now();
        for page in 0..3 {
            let (request, _) = ControlRequest::new("ui.render", json!({"page": page, "scale": 1.5}));
            match control::handle(&mut editor, &ctx, &request) {
                control::Outcome::Done(reply) if reply["ok"] == true => {}
                control::Outcome::Done(reply) => return Err(format!("Render failed: {reply}").into()),
                control::Outcome::Screenshot { .. } => return Err("Unexpected screenshot".into()),
            }
        }
        println!("init_ms={:.1} open_ms={:.1} render_3_pages_ms={:.1}",
            initialized.as_secs_f64() * 1000.0,
            opened.as_secs_f64() * 1000.0,
            start_render.elapsed().as_secs_f64() * 1000.0);
        return Ok(());
    }
    if smoke {
        let ctx = egui::Context::default();
        let pages: usize = editor.session.active().ok_or("No active document")?
            .doc.spreads.iter().map(|spread| spread.pages.len()).sum();
        assert!(pages > 0, "No pages imported");
        let result = add_demo_frame(&mut editor, &ctx)?;
        assert!(frame_exists(&mut editor, &result["id"])?, "Created frame missing from editor session");
        command(&mut editor, &ctx, "edit.undo", json!({}))?;
        assert!(!frame_exists(&mut editor, &result["id"])?, "Undo did not remove the frame");
        println!("PASS: {pages} IDML pages opened; frame {} created and undone in the editor session", result["id"]);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let icon_png = include_bytes!("../assets/ttpq-studio-dock-icon.png");
    #[cfg(not(target_os = "macos"))]
    let icon_png = include_bytes!("../assets/ttpq-studio-logo.png");
    let icon = eframe::icon_data::from_png_bytes(icon_png)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 860.0])
            .with_min_inner_size([730.0, 500.0])
            .with_title("TTPQ Studio")
            .with_icon(icon),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS as _;
            builder.with_close_requested_on_terminate(true);
        })),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let (_open_registration, open_events) = fmv_macos_events::Registration::install();
    eframe::run_native(
        "TTPQ Studio",
        options,
        Box::new(move |ctx| {
            let photo_ai = std::rc::Rc::new(std::cell::RefCell::new(photo_ai::Editor::default()));
            let mut photo = photo_workspace::new_photo(ctx, photo_ai.clone());
            #[cfg(all(debug_assertions, target_os = "macos"))]
            if let Some(path) = &combined_smoke {
                photo.background_jobs = false;
                photo.open_path(path).map_err(std::io::Error::other)?;
                let original_layers = photo.session.active().ok_or("PhotoCraft PSD was not opened")?.doc.layers.len();
                assert!(original_layers >= 2, "The PSD smoke fixture needs at least two layers");
                let temp = tempfile::tempdir()?;
                let copy = temp.path().join("studio-roundtrip.psd");
                photo.save_as(Some(copy.to_string_lossy().into_owned())).map_err(std::io::Error::other)?;
                let bytes = std::fs::read(&copy)?;
                let reopened = photocraft_io::import_with_options("studio-roundtrip.psd", &bytes, &Default::default())?;
                assert_eq!(reopened.document.layers.len(), original_layers);
                println!("PASS: PhotoCraft opened and saved a PSD with {original_layers} layers.");
                photo.background_jobs = true;
            }
            let _ = &mut photo;
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let dev_reload = dev_reload::DevReload::from_env();
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let saved = dev_reload.as_ref().and_then(dev_reload::DevReload::restore);
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let workspace_error = saved.as_ref().and_then(|saved| restore_dev_documents(saved, &mut editor, &mut photo));
            #[cfg(not(all(debug_assertions, target_os = "macos")))]
            let workspace_error = None;
            editor_services::install(&mut editor.services);
            editor.set_updates_managed(Some("TTPQ Studio"));
            editor.install_native_framework(&ctx.egui_ctx, ctx);
            let workspace = Workspace::Layout;
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let workspace = if saved.as_ref().is_some_and(|session| session.editing_photo) {
                Workspace::Photo
            } else {
                workspace
            };
            photo_workspace::configure_context(workspace, &ctx.egui_ctx, &editor);
            let chat_visible = true;
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let chat_visible = saved.as_ref().map_or(chat_visible, |session| session.show_chat);
            let (screenshot_tx, screenshot_rx) = mpsc::channel();
            let show_home = editor.session.active().is_none() && pdf_path.is_none() && !capture_example;
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let show_home = saved.as_ref().map_or(show_home && combined_smoke.is_none() && !menu_smoke, |saved| saved.show_home);
            let projects = projects::Manager::load();
            let mut chat = chat::Chat::default();
            chat.set_project(projects.active().cloned(), None);
            chat.general_context = show_home;
            if capture_gallery { chat.open_gallery(); }
            let auto_connect = capture.is_none() || capture_login;
            #[cfg(all(debug_assertions, target_os = "macos"))]
            let auto_connect = auto_connect && combined_smoke.is_none() && !menu_smoke;
            if auto_connect { chat.connect_at_startup(&ctx.egui_ctx); }
            #[cfg(all(debug_assertions, target_os = "macos"))]
            if let Some(id) = saved.as_ref().and_then(|session| session.conversation.as_deref()) {
                chat.dev_restore_conversation(&editor, id);
            }
            if capture_example {
                chat.capture_example(&mut editor, &ctx.egui_ctx).map_err(std::io::Error::other)?;
            }
            #[cfg(target_os = "macos")]
            let menu = std::env::var_os("DESIGNCRAFT_NO_NATIVE_MENU").is_none()
                .then(mac_menu::StudioMenu::default);
            let seen_file = match workspace {
                Workspace::Layout => editor.session.active().and_then(|doc| doc.path.as_deref())
                    .map(|path| (home::FileKind::Layout, std::path::PathBuf::from(path))),
                Workspace::Photo => photo.session.active().and_then(|doc| doc.path.as_deref())
                    .map(|path| (home::FileKind::Photo, std::path::PathBuf::from(path))),
            };
            let mut recent_files = home::RecentFiles::load();
            if let Some((kind, path)) = &seen_file {
                if let Err(error) = recent_files.remember(*kind, path) { eprintln!("TTPQ Studio: {error}"); }
            }
            #[cfg(target_os = "macos")]
            open_events.set_wake({
                let ctx = ctx.egui_ctx.clone();
                move || ctx.request_repaint()
            });
            let mut studio = Studio {
                #[cfg(target_os = "macos")]
                open_events,
                editor,
                photo,
                workspace,
                input_workspace: None,
                show_home,
                recent_files,
                projects,
                seen_file,
                pending_chat: None,
                photo_title: None,
                workspace_error,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                updater: Default::default(),
                #[cfg(target_os = "macos")]
                menu,
                #[cfg(target_os = "macos")]
                home_menu: mac_menu::HomeMenu::default(),
                #[cfg(target_os = "macos")]
                photo_menu: mac_menu::PhotoMenu::default(),
                #[cfg(target_os = "macos")]
                workspace_menu: mac_menu::WorkspaceMenu::default(),
                #[cfg(all(debug_assertions, target_os = "macos"))]
                menu_smoke,
                #[cfg(all(debug_assertions, target_os = "macos"))]
                combined_smoke: combined_smoke.as_ref().map(|_| 0),
                chat,
                #[cfg(all(debug_assertions, target_os = "macos"))]
                dev_reload,
                chat_visible,
                assistant_rect: None,
                pdf: pdf_path.map(|path| pdf_viewer::Viewer::open(path, &ctx.egui_ctx)),
                capture: capture.map(|path| (path, Instant::now() + Duration::from_secs(4))),
                screenshot_tx,
                screenshot_rx,
                image_actions,
                photo_ai,
            };
            studio.open_external_files(external_files, &ctx.egui_ctx);
            Ok(Box::new(studio))
        }),
    )?;
    Ok(())
}

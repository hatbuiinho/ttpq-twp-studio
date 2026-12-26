mod agent;
mod approval;
mod upload;
mod bridge;
mod chat;
mod chat_files;
mod chat_markdown;
mod chat_options;
mod psd;
mod media;
mod image_library;
mod history;
mod turn_activity;
mod image_preview;
mod pdf_viewer;
mod file_drop;
mod settings;
mod skill_catalog;
mod studio_style;
mod editor_services;

#[path = "../../upstream/apps/designcraft/src/clipboard.rs"]
mod designcraft_clipboard;

#[cfg(target_os = "macos")]
#[path = "../../upstream/apps/designcraft/src/native_menu.rs"]
mod designcraft_native_menu;
#[cfg(target_os = "macos")]
mod mac_menu;

use std::{sync::mpsc, time::{Duration, Instant}};

use designcraft_engine::Session;
use designcraft_ui_egui::{control, ControlRequest, DesignApp, Services};
use eframe::egui;
use serde_json::{json, Value};

struct Studio {
    editor: DesignApp,
    #[cfg(target_os = "macos")]
    menu: Option<mac_menu::StudioMenu>,
    #[cfg(all(debug_assertions, target_os = "macos"))]
    menu_smoke: bool,
    chat: chat::Chat,
    pdf: Option<pdf_viewer::Viewer>,
    chat_visible: bool,
    assistant_rect: Option<egui::Rect>,
    capture: Option<(String, Instant)>,
    screenshot_tx: mpsc::Sender<(String, std::sync::Arc<egui::ColorImage>)>,
    screenshot_rx: mpsc::Receiver<(String, std::sync::Arc<egui::ColorImage>)>,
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
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.editor.logic(ctx);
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
            self.chat.preview_input(&mut raw.events);
        }
        self.editor.raw_input_hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(target_os = "macos")]
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && ctx.current_pass_index() == 0
            && let Some(menu) = &mut self.menu
        {
            menu.poll(&mut self.editor, &ctx);
            #[cfg(debug_assertions)]
            if std::mem::take(&mut self.menu_smoke) {
                mac_menu::verify_layout_menu().expect("Studio's native DesignCraft menu");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        let theme = designcraft_ui_egui::theme::Tokens::get(&ctx);
        if !self.chat.approval_pending()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,egui::Key::K))
        {
            self.chat_visible = !self.chat_visible;
        }
        if self.chat_visible {
            let max_width = (ui.available_width() * 0.6).clamp(295.0, 500.0);
            let panel = egui::Panel::right("ttpq_assistant_panel")
                .size_range(295.0..=max_width)
                .default_size(366.0_f32.min(max_width))
                .frame(egui::Frame::new().fill(theme.panel).inner_margin(16))
                .show(ui, |ui| {
                    studio_style::apply(ui, &theme);
                    self.chat.panel(ui, &mut self.editor, &ctx)
                });
            self.assistant_rect = Some(panel.response.rect);
            file_drop::paint_hover(ui, panel.response.rect, &theme);
            match panel.inner {
                Some(chat::PanelAction::OpenPdf) => {
                    if let Some(path) = rfd::FileDialog::new().add_filter("PDF", &["pdf"]).pick_file() {
                        self.pdf = Some(pdf_viewer::Viewer::open(path, &ctx));
                    }
                }
                Some(chat::PanelAction::ViewPdf(path)) => self.pdf = Some(pdf_viewer::Viewer::open(path, &ctx)),
                Some(chat::PanelAction::Hide) => self.chat_visible = false,
                None => {}
            }
        } else {
            self.assistant_rect = None;
            egui::Panel::right("ttpq_assistant_rail")
                .resizable(false)
                .exact_size(68.0)
                .frame(egui::Frame::new().fill(theme.panel).inner_margin(6))
                .show(ui, |ui| {
                    studio_style::apply(ui, &theme);
                    if ui.add(egui::Button::new("Trợ lý").frame(false))
                        .on_hover_text("Mở trợ lý · ⌘⇧K").clicked()
                    {
                        self.chat_visible = true;
                    }
                });
        }
        if let Some(viewer) = &mut self.pdf {
            if viewer.show(ui) { self.pdf = None; }
        } else {
            self.editor.ui(ui);
        }
        self.chat.tick(&mut self.editor, &ctx);
        self.editor.show_file_dialogs(Some(&*frame));
        self.chat.approval_window(&ctx);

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

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let smoke = args.next_if_eq("--smoke").is_some();
    let bench = args.next_if_eq("--bench").is_some();
    let capture_example = args.next_if_eq("--capture-chat").is_some();
    let capture = if capture_example || args.next_if_eq("--capture").is_some() {
        Some(args.next().ok_or("Expected a screenshot path")?)
    } else {
        None
    };
    let services = Services {
        write: Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string()))),
        #[cfg(target_os = "macos")]
        pointer: Some(Box::new(file_drop::screen_position)),
        ..Services::default()
    };
    let start = Instant::now();
    let mut editor = DesignApp::new(Session::new(), services);
    let initialized = start.elapsed();
    let open_start = Instant::now();
    let mut pdf_path = None;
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1320.0, 860.0]).with_min_inner_size([730.0, 500.0]).with_title("TTPQ Studio"),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS as _;
            builder.with_close_requested_on_terminate(true);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "TTPQ Studio",
        options,
        Box::new(move |ctx| {
            editor_services::install(&mut editor.services);
            editor.set_updates_managed(Some("TTPQ Studio"));
            editor.install_native_framework(&ctx.egui_ctx, ctx);
            designcraft_ui_egui::theme::install_fonts(&ctx.egui_ctx, "en");
            let (screenshot_tx, screenshot_rx) = mpsc::channel();
            let mut chat = chat::Chat::default();
            if capture_example {
                chat.capture_example(&mut editor, &ctx.egui_ctx).map_err(std::io::Error::other)?;
            }
            #[cfg(target_os = "macos")]
            let menu = std::env::var_os("DESIGNCRAFT_NO_NATIVE_MENU").is_none()
                .then(mac_menu::StudioMenu::default);
            Ok(Box::new(Studio {
                editor,
                #[cfg(target_os = "macos")]
                menu,
                #[cfg(all(debug_assertions, target_os = "macos"))]
                menu_smoke,
                chat,
                chat_visible: true,
                assistant_rect: None,
                pdf: pdf_path.map(|path| pdf_viewer::Viewer::open(path, &ctx.egui_ctx)),
                capture: capture.map(|path| (path, Instant::now() + Duration::from_secs(4))),
                screenshot_tx,
                screenshot_rx,
            }))
        }),
    )?;
    Ok(())
}

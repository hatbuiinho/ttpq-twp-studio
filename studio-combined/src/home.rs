use std::{fs, path::{Path, PathBuf}};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::{chat::RecentChat, icons::Icon as SvgIcon, settings};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub enum FileKind {
    Layout,
    Photo,
    Pdf,
}

impl FileKind {
    fn label(self) -> &'static str {
        match self {
            Self::Layout => "DesignCraft",
            Self::Photo => "PhotoCraft",
            Self::Pdf => "PDF",
        }
    }

    pub fn pick(self, directory: Option<&Path>) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new();
        if let Some(directory) = directory.filter(|path| path.is_dir()) { dialog = dialog.set_directory(directory); }
        match self {
            Self::Layout => dialog.add_filter("DesignCraft / IDML", &["dcraft", "designcraft", "idml"]),
            Self::Photo => dialog.add_filter("Ảnh và PSD", &["psd", "psb", "pcraft", "png", "jpg", "jpeg", "tif", "tiff", "webp", "gif", "bmp", "svg", "ora"]),
            Self::Pdf => dialog.add_filter("PDF", &["pdf"]),
        }.pick_file()
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct RecentFile {
    pub kind: FileKind,
    pub path: PathBuf,
}

#[derive(Default)]
pub struct RecentFiles(Vec<RecentFile>, Option<PathBuf>);

impl RecentFiles {
    pub fn load() -> Self {
        let file = match std::env::var_os("TTPQ_SETTINGS_PATH") {
            Some(path) => std::path::absolute(path).ok().map(|path| path.with_file_name("recent-files-all.json")),
            None => settings::studio_data_dir().map(|folder| folder.join("recent-files-all.json")),
        };
        file.map_or_else(Self::default, Self::load_from)
    }

    fn load_from(file: PathBuf) -> Self {
        if let Some(files) = Self::read(&file) {
            return Self(files, Some(file));
        }

        let mut histories: Vec<_> = file.parent().into_iter()
            .flat_map(|folder| fs::read_dir(folder).into_iter().flatten())
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let name = name.to_str()?;
                let is_project_history = name.strip_prefix("recent-files-project-")
                    .and_then(|id| id.strip_suffix(".json"))
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
                if name != "recent-files.json" && !is_project_history { return None; }
                if !entry.file_type().ok()?.is_file() { return None; }
                let modified = entry.metadata().and_then(|metadata| metadata.modified()).ok();
                Some((modified, entry.path()))
            })
            .collect();
        // Legacy entries have no timestamps. Use each history file's last update for ordering.
        histories.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut seen = std::collections::HashSet::new();
        let files = histories.iter().filter_map(|(_, path)| Self::read(path)).flatten()
            .filter(|file| seen.insert((file.kind, file.path.clone())))
            .take(24).collect();
        let recent = Self(files, Some(file));
        if !recent.0.is_empty() && let Err(error) = recent.persist() {
            eprintln!("TTPQ Studio: {error}");
        }
        recent
    }

    fn read(path: &Path) -> Option<Vec<RecentFile>> {
        fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok())
    }

    pub fn remember(&mut self, kind: FileKind, path: &Path) -> std::io::Result<()> {
        let path = std::path::absolute(path)?;
        if self.0.first().is_some_and(|file| file.kind == kind && file.path == path) { return Ok(()); }
        self.0.retain(|file| file.path != path || file.kind != kind);
        self.0.insert(0, RecentFile { kind, path });
        self.0.truncate(24);
        self.persist()
    }

    fn persist(&self) -> std::io::Result<()> {
        let Some(file) = &self.1 else { return Ok(()) };
        let folder = file.parent().ok_or_else(|| std::io::Error::other("Không có thư mục Studio."))?;
        fs::create_dir_all(folder)?;
        let mut staged = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(staged.as_file_mut(), &self.0)?;
        staged.persist(file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_chat_is_on_the_selected_project_row_only() {
        let ctx = egui::Context::default();
        let theme = designcraft_ui_egui::theme::default_tokens();
        let destinations = [("a".into(), "Project đang chọn".into()), ("b".into(), "Project khác".into())];
        let browser = ProjectBrowser {
            destinations: &destinations, active: Some("a"), can_switch: true, can_start_chat: true,
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 400.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            project_tree(ui, &theme, &[], &browser, &mut None, |_| {});
        });
        output.textures_delta.clear();
        let text_rects = |label: &str| -> Vec<Rect> {
            output.shapes.iter().filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.visual_bounding_rect()),
                _ => None,
            }).collect()
        };
        let create = text_rects("Chat mới");
        let project = text_rects("Project đang chọn");
        assert_eq!(create.len(), 1);
        assert_eq!(project.len(), 1);
        assert!(create[0].left() > project[0].right());
        assert!((create[0].center().y - project[0].center().y).abs() <= 1.0);
    }

    #[test]
    fn migrates_general_and_project_histories_into_one_list() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("recent-files-all.json");
        let general = directory.path().join("general.idml");
        let photo = directory.path().join("photo.psd");
        let pdf = directory.path().join("project.pdf");
        for (name, entries) in [
            ("recent-files.json", vec![(FileKind::Layout, &general)]),
            ("recent-files-project-1.json", vec![(FileKind::Photo, &photo), (FileKind::Layout, &general)]),
            ("recent-files-project-2.json", vec![(FileKind::Pdf, &pdf)]),
        ] {
            let entries: Vec<_> = entries.into_iter()
                .map(|(kind, path)| RecentFile { kind, path: path.clone() }).collect();
            fs::write(directory.path().join(name), serde_json::to_vec(&entries).unwrap()).unwrap();
        }

        let mut recent = RecentFiles::load_from(file.clone());
        assert_eq!(recent.0.len(), 3);
        for path in [&general, &photo, &pdf] {
            assert!(recent.0.iter().any(|entry| &entry.path == path));
        }
        assert!(file.is_file());
        recent.remember(FileKind::Layout, &general).unwrap();
        let reopened = RecentFiles::load_from(file);
        assert_eq!(reopened.0.len(), 3);
        assert_eq!(reopened.0[0].path, general);
    }
}

pub enum MenuAction {
    Settings,
    Open(FileKind),
    Quit,
}

pub enum Action {
    Pick(FileKind),
    Open(RecentFile),
    OpenInDesign(PathBuf),
    Chat(RecentChat),
    NewChat,
    ManageChat(String, crate::projects::ChatMenuAction),
    ActivateProject(Option<String>),
}

use designcraft_ui_egui::theme::Tokens;
use egui::{Align, Color32, Pos2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};

const OPEN_OPTIONS: [(FileKind, &str, &str); 3] = [
    (FileKind::Layout, "Mở tài liệu dàn trang", "DesignCraft · IDML"),
    (FileKind::Photo, "Mở ảnh hoặc PSD", "PhotoCraft · PSD, PNG, JPEG"),
    (FileKind::Pdf, "Mở PDF", "Trình đọc PDF trong Studio"),
];

#[derive(Clone, Copy)]
enum Icon {
    File(FileKind),
    Chat,
}

pub struct ProjectBrowser<'a> {
    pub destinations: &'a [crate::projects::Destination],
    pub active: Option<&'a str>,
    pub can_switch: bool,
    pub can_start_chat: bool,
}

pub fn show(ui: &mut Ui, recent: &RecentFiles, chats: &[RecentChat], previews: &mut crate::file_previews::Cache,
    browser: ProjectBrowser<'_>, project_toolbar: impl FnOnce(&mut Ui),
) -> Option<Action> {
    let theme = Tokens::get(ui.ctx());
    let pad = if ui.available_width() >= 710.0 { 32 } else { 20 };
    let mut files = recent.0.clone();
    let document_paths = chats.iter().filter_map(|chat| match &chat.scope {
        crate::history::Scope::Document { path: Some(path), .. } => Some(path),
        _ => None,
    });
    for path in document_paths.take(8) {
        if !files.iter().any(|file| &file.path == path) {
            files.push(RecentFile { kind: FileKind::Layout, path: path.clone() });
        }
    }
    let mut action = None;
    egui::Frame::new()
        .fill(theme.panel_darker)
        .inner_margin(egui::Margin::same(pad))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            crate::studio_style::apply(ui, &theme);
            egui::ScrollArea::vertical().id_salt("studio_home_scroll")
                .auto_shrink([false, false]).show(ui, |ui| {
                    let width = ui.available_width().min(940.0);
                    ui.with_layout(egui::Layout::top_down(Align::Center), |ui| {
                        ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                            ui.set_width(width);
                            let title_size = 29.0 * crate::studio_style::text_scale(ui.ctx());
                            ui.label(egui::RichText::new("Không gian làm việc").size(title_size).strong().color(theme.text_strong));
                            ui.add_space(12.0);
                            if width >= 610.0 {
                                ui.columns(3, |cells| {
                                    for (cell, (kind, title, subtitle)) in cells.iter_mut().zip(OPEN_OPTIONS) {
                                        if open_card(cell, &theme, kind, title, subtitle, false).clicked() {
                                            action = Some(Action::Pick(kind));
                                        }
                                    }
                                });
                            } else {
                                for (kind, title, subtitle) in OPEN_OPTIONS {
                                    if open_card(ui, &theme, kind, title, subtitle, true).clicked() {
                                        action = Some(Action::Pick(kind));
                                    }
                                }
                            }
                            ui.add_space(24.0);
                            if width >= 700.0 {
                                ui.columns(2, |cells| {
                                    recent_files(&mut cells[0], &theme, &files, previews, &mut action);
                                    project_tree(&mut cells[1], &theme, chats, &browser, &mut action, project_toolbar);
                                });
                            } else {
                                project_tree(ui, &theme, chats, &browser, &mut action, project_toolbar);
                                ui.add_space(12.0);
                                recent_files(ui, &theme, &files, previews, &mut action);
                            }
                        });
                    });
                });
        });
    action
}

fn open_card(ui: &mut Ui, theme: &Tokens, kind: FileKind, title: &str, subtitle: &str, compact: bool) -> egui::Response {
    let scale = crate::studio_style::text_scale(ui.ctx());
    let height = if compact { 66.0 } else { 112.0 };
    let (rect, response) = surface_button(ui, theme, title, height + 36.0 * (scale - 1.0).max(0.0), true);
    let icon_center = if compact { pos2(rect.left() + 28.0, rect.center().y) } else { rect.min + vec2(29.0, 29.0) };
    let painter = ui.painter();
    draw_icon(painter, icon_center, Icon::File(kind), theme, 30.0);
    let arrow_y = if compact { rect.center().y } else { rect.top() + 26.0 };
    draw_arrow(painter, pos2(rect.right() - 19.0, arrow_y), theme.text_dim);
    let point = rect.min + if compact { vec2(53.0, 15.0) } else { vec2(14.0, 58.0) };
    let width = (rect.right() - point.x - if compact { 34.0 } else { 12.0 }).max(12.0);
    crate::studio_style::file_label(painter, point, width, title, 15.0, theme.text_strong);
    crate::studio_style::file_label(painter, point + vec2(0.0, 22.0 * scale), width, subtitle, 11.5, theme.text_dim);
    response
}

fn recent_files(
    ui: &mut Ui, theme: &Tokens, files: &[RecentFile], previews: &mut crate::file_previews::Cache,
    action: &mut Option<Action>,
) {
    recent_group(ui, theme, "Tệp gần đây", |ui| {
        if files.is_empty() {
            ui.weak("Chưa có tệp mở gần đây.");
        }
        for file in files.iter().take(10) {
            let name = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy();
            let folder = file.path.parent().and_then(Path::file_name).map(|name| name.to_string_lossy());
            let detail = folder.map_or_else(|| file.kind.label().to_owned(), |folder| format!("{} · {folder}", file.kind.label()));
            let slot = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 62.0));
            let texture = if ui.is_rect_visible(slot) { previews.texture(ui.ctx(), &file.path) } else { None };
            let row = recent_row(ui, theme, &name, &detail, Icon::File(file.kind), texture)
                .on_hover_text(file.path.display().to_string());
            if row.clicked() {
                *action = Some(Action::Open(file.clone()));
            }
            if crate::adobe::App::can_open_idml(&file.path) {
                row.context_menu(|ui| {
                    if ui.button("Mở bằng Adobe InDesign").clicked() {
                        *action = Some(Action::OpenInDesign(file.path.clone()));
                        ui.close();
                    }
                });
            }
        }
    });
}

fn project_tree(ui: &mut Ui, theme: &Tokens, chats: &[RecentChat],
    browser: &ProjectBrowser<'_>, action: &mut Option<Action>, project_toolbar: impl FnOnce(&mut Ui),
) {
    let search_id = ui.make_persistent_id("project_tree_search");
    let mut search = ui.data_mut(|data| data.get_temp::<String>(search_id)).unwrap_or_default();
    let mut grouped: std::collections::HashMap<Option<&str>, Vec<&RecentChat>> = std::collections::HashMap::new();
    for chat in chats { grouped.entry(chat.project.as_deref()).or_default().push(chat); }

    recent_group(ui, theme, "Project & chat", |ui| {
        project_toolbar(ui);
        ui.add(egui::TextEdit::singleline(&mut search).desired_width(ui.available_width())
            .hint_text("Lọc project hoặc chat…"));
        let query = crate::history::search_text(&search);
        let mut any_match = false;
        let groups = std::iter::once((None, "Chat chung")).chain(
            browser.destinations.iter().map(|(id, name)| (Some(id.as_str()), name.as_str())));
        for (id, name) in groups {
            let group_matches = crate::history::search_text(name).contains(&query);
            let chats: Vec<_> = grouped.get(&id).into_iter().flatten().copied()
                .filter(|chat| group_matches || crate::history::search_text(&chat.title).contains(&query))
                .collect();
            if !group_matches && chats.is_empty() { continue; }
            any_match = true;
            ui.push_id(id, |ui| {
                let outline = ui.make_persistent_id("expanded");
                let active = browser.active == id;
                let mut expanded = ui.data_mut(|data| data.get_temp::<bool>(outline)).unwrap_or(active);
                let filtering = !query.is_empty();
                let size = vec2(ui.available_width(), 30.0);
                ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(Align::Center), |ui| {
                    if active {
                        let new_chat = egui::Button::new(SvgIcon::NewChat.label(ui.ctx(), "Chat mới", theme.icon))
                            .min_size(vec2(0.0, 30.0));
                        if ui.add_enabled(browser.can_start_chat, new_chat)
                            .on_hover_text(format!("Tạo cuộc trò chuyện trong {name}"))
                            .on_disabled_hover_text("Đợi thao tác hiện tại hoàn tất.").clicked()
                        {
                            *action = Some(Action::NewChat);
                        }
                    }
                    let remaining = vec2(ui.available_width(), 30.0);
                    ui.allocate_ui_with_layout(remaining, egui::Layout::left_to_right(Align::Center), |ui| {
                        let arrow = if expanded || filtering { "▾" } else { "▸" };
                        if ui.add_enabled(!filtering, egui::Button::new(arrow).frame_when_inactive(false))
                            .on_hover_text(if expanded { "Thu gọn" } else { "Mở rộng" }).clicked()
                        {
                            expanded = !expanded;
                        }
                        let icon = if id.is_none() { SvgIcon::Chat } else { SvgIcon::Folder };
                        let row = egui::Button::selectable(active, icon.label(ui.ctx(), name, theme.icon))
                            .truncate().min_size(vec2(0.0, 30.0));
                        if ui.add_enabled((!active && browser.can_switch) || (active && !filtering), row)
                            .on_hover_text(name).clicked()
                        {
                            if active { expanded = !expanded; }
                            else {
                                expanded = true;
                                *action = Some(Action::ActivateProject(id.map(str::to_owned)));
                            }
                        }
                    });
                });
                ui.data_mut(|data| data.insert_temp(outline, expanded));
                if expanded || filtering {
                    ui.indent("project_chats", |ui| {
                        if chats.is_empty() { ui.weak("Chưa có cuộc trò chuyện."); }
                        for chat in chats { project_chat_row(ui, theme, chat, browser, action); }
                    });
                }
            });
        }
        if !any_match { ui.weak("Không tìm thấy project hoặc chat."); }
    });
    ui.data_mut(|data| data.insert_temp(search_id, search));
}

fn project_chat_row(ui: &mut Ui, theme: &Tokens, chat: &RecentChat,
    browser: &ProjectBrowser<'_>, action: &mut Option<Action>,
) {
    ui.push_id(&chat.id, |ui| {
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 36.0).max(50.0);
            let detail = match &chat.scope {
                crate::history::Scope::General => "",
                scope => scope.label(),
            };
            let can_open = browser.can_switch || chat.project.as_deref() == browser.active;
            let row = ui.allocate_ui_with_layout(vec2(width, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.add_enabled_ui(can_open, |ui| recent_row(ui, theme, &chat.title, detail, Icon::Chat, None))
                    .inner.on_hover_text(&chat.title)
            }).inner;
            if row.clicked() { *action = Some(Action::Chat(chat.clone())); }
            let more = SvgIcon::More.button(ui, "Tùy chọn cuộc trò chuyện", theme.icon);
            let mut menu = |ui: &mut Ui| {
                if let Some(command) = crate::projects::chat_menu(ui, chat.project.as_deref(), browser.destinations) {
                    *action = Some(Action::ManageChat(chat.id.clone(), command));
                }
            };
            row.context_menu(&mut menu);
            egui::Popup::menu(&more).show(menu);
        });
    });
}

fn recent_group(ui: &mut Ui, theme: &Tokens, heading: &str, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(theme.panel_darker.lerp_to_gamma(theme.panel, 0.70))
        .stroke(Stroke::new(1.0, theme.divider))
        .corner_radius(10).inner_margin(12).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(heading).heading().color(theme.text_strong));
            ui.add_space(3.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            content(ui);
        });
}

fn recent_row(
    ui: &mut Ui, theme: &Tokens, title: &str, detail: &str, icon: Icon,
    thumbnail: Option<&egui::TextureHandle>,
) -> egui::Response {
    let file = matches!(icon, Icon::File(_));
    let height = if file { 62.0 } else if detail.is_empty() { 35.0 } else { 48.0 };
    let (rect, response) = surface_button(ui, theme, title, height, false);
    let painter = ui.painter();
    let center = pos2(rect.left() + if file { 27.0 } else { 19.0 }, rect.center().y);
    if let Some(texture) = thumbnail {
        let frame = Rect::from_center_size(center, vec2(46.0, 49.0));
        crate::file_previews::paint_slot(ui, frame, theme.input, Some(texture));
    } else {
        draw_icon(painter, center, icon, theme, 26.0);
    }
    draw_arrow(painter, pos2(rect.right() - 14.0, rect.center().y), theme.text_dim);
    let scale = crate::studio_style::text_scale(ui.ctx());
    let top = rect.center().y - scale * if detail.is_empty() { 8.0 } else { 17.0 };
    let point = pos2(rect.left() + if file { 59.0 } else { 41.0 }, top);
    let width = (rect.right() - point.x - 24.0).max(12.0);
    crate::studio_style::file_label(painter, point, width, title, 13.0, theme.text_strong);
    if !detail.is_empty() {
        crate::studio_style::file_label(painter, point + vec2(0.0, 18.0 * scale), width, detail, 11.0, theme.text_dim);
    }
    response
}

fn surface_button(ui: &mut Ui, theme: &Tokens, label: &str, height: f32, outlined: bool) -> (Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let fill = if response.is_pointer_button_down_on() {
        theme.row_selected
    } else if response.hovered() || response.has_focus() {
        theme.hover
    } else if outlined {
        theme.panel
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if response.has_focus() {
        Stroke::new(1.0, theme.accent_strong)
    } else if outlined {
        Stroke::new(1.0, theme.divider)
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, if outlined { 10 } else { 7 }, fill, stroke, StrokeKind::Inside);
    (rect, response.on_hover_cursor(egui::CursorIcon::PointingHand))
}

fn draw_arrow(painter: &egui::Painter, center: Pos2, color: Color32) {
    SvgIcon::Forward.paint(painter, Rect::from_center_size(center, vec2(14.0, 14.0)), color);
}

fn draw_icon(painter: &egui::Painter, center: Pos2, icon: Icon, theme: &Tokens, size: f32) {
    let color = theme.text_strong.lerp_to_gamma(theme.accent_strong, 0.72);
    let fill = theme.panel.lerp_to_gamma(theme.accent, if theme.dark { 0.20 } else { 0.12 });
    painter.rect_filled(Rect::from_center_size(center, vec2(size, size)), 7, fill);
    let svg = match icon {
        Icon::File(FileKind::Layout) => SvgIcon::Layout,
        Icon::File(FileKind::Photo) => SvgIcon::Photo,
        Icon::File(FileKind::Pdf) => SvgIcon::Pdf,
        Icon::Chat => SvgIcon::Chat,
    };
    svg.paint(painter, Rect::from_center_size(center, vec2(18.0, 18.0)), color);
}

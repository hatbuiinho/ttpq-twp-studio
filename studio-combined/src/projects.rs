use std::{fs, io, path::{Path, PathBuf}};

use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub working_folder: PathBuf,
    #[serde(default)]
    pub reference_folders: Vec<PathBuf>,
    #[serde(default)]
    pub skill: Option<PathBuf>,
    #[serde(default)]
    pub personal_memory: bool,
    #[serde(default)]
    pub personal_notes: String,
}

impl Project {
    pub fn roots(&self) -> impl Iterator<Item = &PathBuf> {
        std::iter::once(&self.working_folder).chain(&self.reference_folders)
    }

    pub fn skill(&self) -> Result<Option<crate::settings::Skill>, String> {
        self.skill.clone().map(crate::settings::Skill::read).transpose()
    }

    fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() { return Err("Nhập tên project.".into()); }
        if !self.working_folder.is_dir() { return Err("Chọn thư mục làm việc của project.".into()); }
        let mut seen = std::collections::HashSet::from([self.working_folder.clone()]);
        self.reference_folders.retain(|path| seen.insert(path.clone()));
        self.skill()?;
        Ok(())
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Catalog {
    active: Option<String>,
    projects: Vec<Project>,
    #[serde(default)]
    next_id: u64,
}

pub(crate) type Destination = (String, String);

pub enum ChatMenuAction {
    Rename,
    Delete,
    Move(Option<String>),
}

pub(crate) fn chat_menu(
    ui: &mut egui::Ui, current: Option<&str>, destinations: &[Destination],
) -> Option<ChatMenuAction> {
    if ui.button("Đổi tên").clicked() {
        ui.close();
        return Some(ChatMenuAction::Rename);
    }
    let mut selected = None;
    if destinations.iter().any(|(id, _)| Some(id.as_str()) != current) {
        let tint = ui.visuals().text_color();
        ui.menu_button(crate::icons::Icon::Folder.label(ui.ctx(), "Chuyển sang project", tint), |ui| {
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (id, name) in destinations.iter().filter(|(id, _)| Some(id.as_str()) != current) {
                    if ui.button(name).clicked() {
                        selected = Some(ChatMenuAction::Move(Some(id.clone())));
                        ui.close();
                    }
                }
            });
        });
    }
    if current.is_some() && ui.button("Bỏ khỏi project").on_hover_text("Chuyển về Chat chung").clicked() {
        selected = Some(ChatMenuAction::Move(None));
        ui.close();
    }
    ui.separator();
    if ui.button(egui::RichText::new("Xóa chat…").color(ui.visuals().error_fg_color)).clicked() {
        ui.close();
        return Some(ChatMenuAction::Delete);
    }
    selected
}

pub enum Change {
    Activate(Option<String>),
    Save(Project),
}

#[derive(Default)]
pub struct Manager {
    pub catalog: Catalog,
    draft: Option<Project>,
    pub error: String,
}

impl Manager {
    pub fn load() -> Self {
        let mut manager = Self::default();
        let Some(file) = catalog_path() else { return manager };
        match fs::read(file).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)) {
            Ok(catalog) => manager.catalog = catalog,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => manager.error = format!("Không đọc được danh sách project. {error}"),
        }
        manager
    }

    pub fn active(&self) -> Option<&Project> {
        self.catalog.active.as_ref().and_then(|id| self.catalog.projects.iter().find(|project| &project.id == id))
    }

    pub(crate) fn destinations(&self) -> Vec<Destination> {
        self.catalog.projects.iter().map(|project| (project.id.clone(), project.name.clone())).collect()
    }

    pub fn apply(&mut self, change: Change) -> Result<(), String> {
        let mut catalog = self.catalog.clone();
        match change {
            Change::Activate(id) => catalog.active = id,
            Change::Save(mut project) => {
                project.validate()?;
                if project.id.is_empty() {
                    catalog.next_id += 1;
                    project.id = format!("project-{}", catalog.next_id);
                    catalog.projects.push(project.clone());
                } else {
                    let record = catalog.projects.iter_mut().find(|item| item.id == project.id)
                        .ok_or("Không tìm thấy project.")?;
                    *record = project.clone();
                }
                catalog.active = Some(project.id);
            }
        }
        let file = catalog_path().ok_or("Không tìm thấy thư mục dữ liệu Studio.")?;
        persist(&file, &catalog).map_err(|error| format!("Không lưu được project. {error}"))?;
        self.catalog = catalog;
        self.draft = None;
        self.error.clear();
        Ok(())
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, can_switch: bool) {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(can_switch, egui::Button::new("Tạo project…")).clicked() {
                self.draft = Some(Project::default());
            }
            if self.active().is_some() && ui.add_enabled(can_switch, egui::Button::new("Chỉnh project…")).clicked() {
                self.draft = self.active().cloned();
            }
        });
        if !self.error.is_empty() && self.draft.is_none() { ui.weak(&self.error); }
    }

    pub fn dialog(&mut self, ctx: &egui::Context, can_switch: bool) -> Option<Change> {
        let draft = self.draft.as_mut()?;
        let mut change = None;
        let dialog = egui::Modal::new(egui::Id::unique("ttpq_project_editor")).show(ctx, |ui| {
                crate::studio_style::apply(ui, &designcraft_ui_egui::theme::Tokens::get(ctx));
                let title = if draft.id.is_empty() { "Tạo project" } else { "Chỉnh project" };
                crate::studio_style::dialog_header(ui, title, 470.0);
                egui::ScrollArea::vertical().max_height(450.0).show(ui, |ui| {
                    ui.label("Tên project");
                    ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(f32::INFINITY));
                    ui.add_space(8.0);
                    ui.strong("Thư mục làm việc");
                    if !draft.working_folder.as_os_str().is_empty() {
                        ui.add(egui::Label::new(draft.working_folder.display().to_string()).truncate())
                            .on_hover_text(draft.working_folder.display().to_string());
                    }
                    if ui.button("Chọn thư mục…").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder().and_then(|path| path.canonicalize().ok())
                    {
                        draft.working_folder = path;
                    }
                    ui.add_space(8.0);
                    ui.strong("Thư mục tham chiếu · Chỉ đọc qua chat");
                    let mut remove = None;
                    for (index, path) in draft.reference_folders.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.button("×").on_hover_text("Gỡ thư mục tham chiếu").clicked() { remove = Some(index); }
                            let path = path.display().to_string();
                            ui.add(egui::Label::new(&path).truncate()).on_hover_text(path);
                        });
                    }
                    if let Some(index) = remove { draft.reference_folders.remove(index); }
                    if ui.button("Thêm thư mục…").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder().and_then(|path| path.canonicalize().ok())
                        && !draft.roots().any(|root| root == &path)
                    {
                        draft.reference_folders.push(path);
                    }
                    ui.weak("Khi gửi chat, Codex có thể đọc nội dung cần thiết qua kết nối đang dùng.");
                    ui.add_space(8.0);
                    ui.strong("Skill của project");
                    if let Some(path) = &draft.skill {
                        let label = path.display().to_string();
                        ui.horizontal(|ui| {
                            if ui.button("×").on_hover_text("Gỡ skill project").clicked() { draft.skill = None; }
                            ui.add(egui::Label::new(&label).truncate()).on_hover_text(label);
                        });
                    }
                    if ui.button("Chọn SKILL.md…").clicked()
                        && let Some(path) = rfd::FileDialog::new().add_filter("Markdown", &["md"]).pick_file()
                    {
                        draft.skill = Some(path);
                    }
                    ui.add_space(8.0);
                    ui.checkbox(&mut draft.personal_memory, "Dùng bộ nhớ cá nhân trong project này")
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if draft.personal_memory {
                        ui.add(egui::TextEdit::multiline(&mut draft.personal_notes).desired_width(f32::INFINITY)
                            .desired_rows(4).char_limit(4_000).hint_text("Ghi chú cá nhân dùng trong các chat của project…"));
                        ui.weak("Ghi chú lưu trên máy và được dùng làm ngữ cảnh khi gửi chat trong project.");
                    }
                    if !self.error.is_empty() { ui.label(&self.error); }
                    ui.add_space(6.0);
                    if ui.add_enabled(can_switch, egui::Button::new("Lưu project")).clicked() {
                        change = Some(Change::Save(draft.clone()));
                    }
                });
            });
        if dialog.should_close() { self.draft = None; }
        change
    }
}

fn catalog_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TTPQ_SETTINGS_PATH") {
        return Some(PathBuf::from(path).with_file_name("projects.json"));
    }
    crate::settings::studio_data_dir().map(|folder| folder.join("projects.json"))
}

fn persist(path: &Path, catalog: &Catalog) -> io::Result<()> {
    let folder = path.parent().ok_or_else(|| io::Error::other("Không có thư mục dữ liệu."))?;
    fs::create_dir_all(folder)?;
    let file = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer(file.as_file(), catalog)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_opt_in_and_project_data_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("projects.json");
        let mut project = Project { id: "project-1".into(), name: "Tập 1".into(),
            working_folder: directory.path().to_path_buf(), ..Project::default() };
        assert!(!project.personal_memory);
        project.personal_notes = "Chỉ dùng trong tập 1".into();
        let catalog = Catalog { active: Some(project.id.clone()), projects: vec![project], next_id: 1 };
        persist(&path, &catalog).unwrap();
        let saved: Catalog = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(!saved.projects[0].personal_memory);
        assert_eq!(saved.projects[0].personal_notes, "Chỉ dùng trong tập 1");
    }
}

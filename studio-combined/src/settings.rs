use std::{fs, io::Write, path::{Path, PathBuf}};

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub memory: MemoryPreferences,
    pub(crate) ui_font_size: UiFontSize,
    pub auto_compact_context: bool,
    pub enter_when_busy: BusyEnter,
    pub volume: String,
    pub use_skill: bool,
    pub skill_path: Option<PathBuf>,
    pub extra_skill_paths: Vec<PathBuf>,
    pub model: String,
    pub effort: String,
    pub profile_folders: Vec<PathBuf>,
    pub background_folders: Vec<PathBuf>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { memory: MemoryPreferences::default(), ui_font_size: UiFontSize::default(), auto_compact_context: true, enter_when_busy: BusyEnter::default(), volume: "TTPQ".into(), use_skill: true, skill_path: None, extra_skill_paths: Vec::new(), model: String::new(), effort: String::new(), profile_folders: Vec::new(), background_folders: Vec::new() }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) enum UiFontSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl UiFontSize {
    pub(crate) fn points(self) -> f32 {
        match self {
            Self::Small => 11.0,
            Self::Medium => 13.0,
            Self::Large => 15.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum BusyEnter {
    #[default]
    Queue,
    Steer,
}

impl BusyEnter {
    pub fn action(self, modified: bool) -> Self {
        if !modified { return self; }
        match self { Self::Queue => Self::Steer, Self::Steer => Self::Queue }
    }

    pub fn label(self) -> &'static str {
        match self { Self::Queue => "Đưa vào hàng đợi", Self::Steer => "Steer lượt đang chạy" }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct MemoryPreferences {
    pub use_memories: bool,
    pub generate_memories: bool,
}

pub(crate) fn studio_data_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| dir.join("TTPQ Studio"))
}

impl Preferences {
    fn file() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("TTPQ_SETTINGS_PATH") {
            return Some(path.into());
        }
        studio_data_dir().map(|dir| dir.join("settings.json"))
    }

    pub fn load() -> Result<Self, String> {
        let Some(path) = Self::file() else { return Ok(Self::default()); };
        match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::file().ok_or("Không tìm được thư mục cài đặt.")?;
        self.save_at(&path)
    }

    fn save_at(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("Đường dẫn cài đặt không hợp lệ.")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        staged.write_all(&serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        staged.as_file().sync_all().map_err(|e| e.to_string())?;
        staged.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn import_skill(&mut self, folder: &Path) -> Result<Skill, String> {
        let settings = Self::file().ok_or("Không tìm được thư mục cài đặt.")?;
        self.import_skill_at(folder, &settings)
    }

    fn import_skill_at(&mut self, folder: &Path, settings: &Path) -> Result<Skill, String> {
        let folder = folder.canonicalize().map_err(|e| e.to_string())?;
        let skill = Skill::read(folder.join("SKILL.md"))?;
        if skill.root() != folder {
            return Err("SKILL.md phải nằm trong thư mục đã chọn.".into());
        }
        let library = settings.parent().ok_or("Đường dẫn cài đặt không hợp lệ.")?.join("Imported Skills");
        if library.starts_with(skill.root()) {
            return Err("Hãy chọn thư mục riêng của skill.".into());
        }
        fs::create_dir_all(&library).map_err(|e| e.to_string())?;
        let staging = tempfile::Builder::new().prefix("skill-").tempdir_in(library).map_err(|e| e.to_string())?;
        let copied = skill.export_to(staging.path())?;
        let imported = Skill::read(copied.join("SKILL.md"))?;
        self.extra_skill_paths.push(imported.path.clone());
        if let Err(error) = self.save_at(settings) {
            self.extra_skill_paths.pop();
            return Err(error);
        }
        let _ = staging.keep();
        Ok(imported)
    }

    pub fn save_skill_edit(&mut self, path: PathBuf, original: &str, text: &str) -> Result<(), String> {
        let skill = Skill::read(path)?;
        let current = fs::read_to_string(&skill.path).map_err(|e| e.to_string())?;
        if current != original {
            return Err("Skill đã thay đổi trên đĩa. Hãy mở lại trước khi chỉnh sửa.".into());
        }
        Skill::parse_name(text)?;
        if bundled_skill().and_then(|path| path.canonicalize().ok()).as_ref() == Some(&skill.path) {
            let settings = Self::file().ok_or("Không tìm được thư mục cài đặt.")?;
            let library = settings.parent().ok_or("Đường dẫn cài đặt không hợp lệ.")?.join("Imported Skills");
            fs::create_dir_all(&library).map_err(|e| e.to_string())?;
            let staging = tempfile::Builder::new().prefix("skill-").tempdir_in(library).map_err(|e| e.to_string())?;
            let copy = skill.export_to(staging.path())?.join("SKILL.md");
            Skill::write_text(&copy, text)?;
            let mut updated = self.clone();
            updated.skill_path = Some(copy);
            updated.save()?;
            let _ = staging.keep();
            *self = updated;
        } else {
            Skill::write_text(&skill.path, text)?;
        }
        Ok(())
    }

    pub fn skill(&self) -> Result<Option<Skill>, String> {
        let source = self.skill_path.clone()
            .or_else(|| std::env::var_os("TTPQ_DEV_SKILL").map(PathBuf::from))
            .or_else(bundled_skill);
        source.map(Skill::read).transpose()
    }
}

fn bundled_skill() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let directory = exe.parent()?;
    #[cfg(target_os = "windows")]
    let packaged = directory.join("Resources/skills/dan-trang-minh-hoa-ttpq-v11/SKILL.md");
    #[cfg(target_os = "windows")]
    if packaged.is_file() {
        return Some(packaged);
    }
    let file = directory.parent()?.join("Resources/skills/dan-trang-minh-hoa-ttpq-v11/SKILL.md");
    file.is_file().then_some(file)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Skill {
    pub name: String,
    pub path: PathBuf,
}

impl Skill {
    pub fn read(path: PathBuf) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|e| format!("Không đọc được skill: {e}"))?;
        if path.file_name().and_then(|name| name.to_str()) != Some("SKILL.md") {
            return Err("Chọn tệp SKILL.md của tập.".into());
        }
        let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > 1024 * 1024 {
            return Err("SKILL.md phải là tệp văn bản dưới 1 MiB.".into());
        }
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        Ok(Self { name: Self::parse_name(&text)?, path })
    }

    fn parse_name(text: &str) -> Result<String, String> {
        if text.len() > 1024 * 1024 {
            return Err("SKILL.md phải là tệp văn bản dưới 1 MiB.".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some("---") { return Err("SKILL.md thiếu phần metadata đầu tệp.".into()); }
        let name = lines.take_while(|line| *line != "---")
            .find_map(|line| line.strip_prefix("name:"))
            .map(|name| name.trim().trim_matches(['"', '\'']))
            .filter(|name| !name.is_empty())
            .ok_or("SKILL.md thiếu trường name.")?;
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return Err("Tên skill chứa ký tự không hợp lệ.".into());
        }
        Ok(name.to_owned())
    }

    fn write_text(path: &Path, text: &str) -> Result<(), String> {
        let parent = path.parent().ok_or("Đường dẫn skill không hợp lệ.")?;
        let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        let permissions = fs::metadata(path).map_err(|e| e.to_string())?.permissions();
        staged.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        staged.as_file().set_permissions(permissions).map_err(|e| e.to_string())?;
        staged.as_file().sync_all().map_err(|e| e.to_string())?;
        staged.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn export_to(&self, destination: &Path) -> Result<PathBuf, String> {
        let skill = Self::read(self.path.clone())?;
        let destination = destination.canonicalize().map_err(|e| e.to_string())?;
        if destination.starts_with(skill.root()) {
            return Err("Chọn nơi lưu bên ngoài thư mục skill.".into());
        }
        let target = destination.join(&skill.name);
        fs::create_dir(&target).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                format!("Đã có thư mục {} tại nơi lưu.", skill.name)
            } else { e.to_string() }
        })?;
        if let Err(error) = copy_skill_files(skill.root(), &target) {
            let _ = fs::remove_dir_all(&target);
            return Err(error.to_string());
        }
        Ok(target)
    }

    pub fn root(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }
}

fn copy_skill_files(source: &Path, target: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let destination = target.join(&name);
        if kind.is_dir() {
            fs::create_dir(&destination)?;
            copy_skill_files(&entry.path(), &destination)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), destination)?;
        } else {
            return Err(std::io::Error::other(format!("Không thể sao chép {}.", name.to_string_lossy())));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn studio_font_size_loads_from_settings_and_defaults_for_older_files() {
    let mut preferences: Preferences = serde_json::from_str("{}").unwrap();
    assert_eq!(preferences.ui_font_size, UiFontSize::Medium);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    preferences.ui_font_size = UiFontSize::Large;
    preferences.save_at(&path).unwrap();

    let saved: Preferences = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(saved.ui_font_size, UiFontSize::Large);
}

#[cfg(test)]
#[test]
fn skill_export_preserves_package_and_never_overwrites() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::write(source.path().join("SKILL.md"), "---\nname: example\n---\n").unwrap();
    fs::create_dir(source.path().join("references")).unwrap();
    fs::write(source.path().join("references/notes.md"), "notes").unwrap();
    let skill = Skill::read(source.path().join("SKILL.md")).unwrap();
    let exported = skill.export_to(destination.path()).unwrap();
    assert_eq!(fs::read_to_string(exported.join("references/notes.md")).unwrap(), "notes");
    assert_eq!(Skill::read(exported.join("SKILL.md")).unwrap().name, skill.name);
    assert!(skill.export_to(destination.path()).is_err());
    assert!(skill.export_to(source.path()).is_err());
}

#[cfg(test)]
#[test]
fn skill_import_persists_a_local_copy_and_rolls_back_on_save_error() {
    let source = tempfile::tempdir().unwrap();
    let app = tempfile::tempdir().unwrap();
    let settings = app.path().join("settings.json");
    fs::write(source.path().join("SKILL.md"), "---\nname: example\n---\n").unwrap();
    fs::write(source.path().join("notes.md"), "notes").unwrap();
    let mut preferences = Preferences::default();
    let imported = preferences.import_skill_at(source.path(), &settings).unwrap();
    let saved: Preferences = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(saved.extra_skill_paths, vec![imported.path.clone()]);
    assert!(imported.path.starts_with(app.path().canonicalize().unwrap().join("Imported Skills")));
    assert_eq!(fs::read_to_string(imported.root().join("notes.md")).unwrap(), "notes");
    let blocked = app.path().join("blocked-settings");
    fs::create_dir(&blocked).unwrap();
    assert!(preferences.import_skill_at(source.path(), &blocked).is_err());
    assert_eq!(preferences.extra_skill_paths, saved.extra_skill_paths);
    assert_eq!(fs::read_dir(app.path().join("Imported Skills")).unwrap().count(), 1);
}

#[derive(Clone, Debug)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub effort: Vec<String>,
    pub default_effort: String,
    pub default: bool,
    pub image: bool,
}

impl Model {
    pub fn from_wire(model: &Value) -> Option<Self> {
        if model["hidden"] == true { return None; }
        let id = model["model"].as_str()?;
        let effort = model["supportedReasoningEfforts"].as_array().into_iter().flatten()
            .filter_map(|item| item["reasoningEffort"].as_str().map(str::to_owned)).collect();
        Some(Self {
            id:id.to_owned(),
            label:model["displayName"].as_str().unwrap_or(id).to_owned(),
            effort,
            default_effort:model["defaultReasoningEffort"].as_str().unwrap_or("").to_owned(),
            default:model["isDefault"] == true,
            image:model["inputModalities"].as_array().is_none_or(|modalities| modalities.iter().any(|entry| entry == "image")),
        })
    }
}

pub fn selected_model<'a>(prefs: &Preferences, models: &'a [Model]) -> Option<&'a Model> {
    models.iter().find(|model| model.id == prefs.model)
        .or_else(|| models.iter().find(|model| model.default))
        .or_else(|| models.first())
}

pub(crate) fn effort_label(effort: &str) -> &str {
    match effort {
        "none" => "Tắt", "minimal" => "Tối thiểu", "low" => "Thấp", "medium" => "Vừa",
        "high" => "Cao", "xhigh" => "Rất cao", "max" => "Tối đa", "ultra" => "Ultra",
        _ => effort,
    }
}

pub fn model_picker(ui: &mut egui::Ui, prefs: &mut Preferences, models: &[Model], id: &str) {
    if models.is_empty() {
        ui.weak("Model mặc định của Codex");
        return;
    }
    let label = selected_model(prefs, models).map(|m| m.label.as_str()).unwrap_or("Mặc định");
    let original = prefs.model.clone();
    egui::ComboBox::from_id_salt((id,"model")).selected_text(label).width(145.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut prefs.model, String::new(), "Model mặc định");
        for model in models {
            ui.selectable_value(&mut prefs.model, model.id.clone(), &model.label);
        }
    }).response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if original != prefs.model { prefs.effort.clear(); }
    let Some(model) = selected_model(prefs, models) else { return };
    let label = if prefs.effort.is_empty() { effort_label(&model.default_effort) } else { effort_label(&prefs.effort) };
    egui::ComboBox::from_id_salt((id,"effort")).selected_text(if label.is_empty() { "Effort" } else { label })
        .width(84.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut prefs.effort, String::new(), "Effort mặc định");
            for effort in &model.effort {
                ui.selectable_value(&mut prefs.effort, effort.clone(), effort_label(effort));
            }
        }).response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

pub fn usage(ui: &mut egui::Ui, quotas: &Value, totals: &Value, thread: &Value) {
    let windows: Vec<_> = quotas["rateLimitsByLimitId"].as_object()
        .filter(|map| !map.is_empty())
        .map(|map| map.values().collect()).unwrap_or_else(|| vec![&quotas["rateLimits"]]);
    for snapshot in windows.into_iter().filter(|window| !window.is_null()) {
        ui.strong(snapshot["limitName"].as_str().or_else(|| snapshot["limitId"].as_str()).unwrap_or("Codex"));
        for key in ["primary", "secondary"] {
            let window = &snapshot[key];
            if let Some(used) = window["usedPercent"].as_f64() {
                let time = window["windowDurationMins"].as_u64().map(|mins| {
                    match mins {
                        mins if mins % 1440 == 0 => format!("{} ngày", mins / 1440),
                        mins if mins % 60 == 0 => format!("{} giờ", mins / 60),
                        mins => format!("{mins} phút"),
                    }
                }).unwrap_or_else(|| "Hạn mức".into());
                let reset = window["resetsAt"].as_u64().and_then(|reset| {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
                    let seconds = reset.saturating_sub(now);
                    Some(if seconds >= 3600 { format!("Làm mới sau {} giờ {} phút",seconds / 3600,(seconds % 3600)/60) }
                        else { format!("Làm mới sau {} phút", seconds.div_ceil(60)) })
                });
                ui.add(egui::ProgressBar::new((used / 100.0).clamp(0.0, 1.0) as f32).text(format!("{time} · đã dùng {used:.0}%")));
                if let Some(reset) = reset { ui.weak(reset); }
            }
        }
    }
    if let Some(value) = totals["summary"]["lifetimeTokens"].as_u64() {
        ui.label(format!("Tổng token tài khoản · {}", compact(value)));
    }
    if let Some(value) = thread["total"]["totalTokens"].as_u64() {
        ui.label(format!("Token của chat này · {}", compact(value)));
    }
    if let Some(days) = totals["dailyUsageBuckets"].as_array().filter(|days| !days.is_empty()) {
        ui.strong("Token gần đây");
        for day in days.iter().rev().take(7) {
            if let (Some(date), Some(tokens)) = (day["startDate"].as_str(), day["tokens"].as_u64()) {
                ui.label(format!("{date} · {}", compact(tokens)));
            }
        }
    }
}

fn compact(value: u64) -> String {
    if value >= 1_000_000_000 { format!("{:.1}B",value as f64 / 1_000_000_000.0) }
    else if value >= 1_000_000 { format!("{:.1}M",value as f64 / 1_000_000.0) }
    else if value >= 1_000 { format!("{:.1}K",value as f64 / 1_000.0) }
    else { value.to_string() }
}

pub fn read_reference(skill: &Skill, file: &str) -> Result<String, String> {
    let path = Path::new(file);
    if path.file_name().and_then(|name| name.to_str()) != Some(file)
        || path.extension().and_then(|ext| ext.to_str()) != Some("md")
    {
        return Err("Chỉ đọc tên tệp Markdown trong references của skill đang dùng.".into());
    }
    let root = skill.path.parent().ok_or("Thiếu thư mục skill.")?.join("references");
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    if !canonical_root.starts_with(skill.path.parent().ok_or("Thiếu thư mục skill.")?) {
        return Err("Thư mục references nằm ngoài gói skill.".into());
    }
    let file = root.join(path).canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(&canonical_root) {
        return Err("Tệp nằm ngoài thư mục references.".into());
    }
    let metadata = fs::metadata(&file).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 32 * 1024 {
        return Err("Tài liệu tham chiếu phải là tệp Markdown dưới 32 KiB.".into());
    }
    fs::read_to_string(file).map_err(|e| e.to_string())
}

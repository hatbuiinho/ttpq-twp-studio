use std::{fs, io::Write, path::{Path, PathBuf}};

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub memory: MemoryPreferences,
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
        Self { memory: MemoryPreferences::default(), volume: "TTPQ".into(), use_skill: true, skill_path: None, extra_skill_paths: Vec::new(), model: String::new(), effort: String::new(), profile_folders: Vec::new(), background_folders: Vec::new() }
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
        let dir = path.parent().ok_or("Đường dẫn cài đặt không hợp lệ.")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        staged.write_all(&serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        staged.as_file().sync_all().map_err(|e| e.to_string())?;
        staged.persist(&path).map_err(|e| e.to_string())?;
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
    let file = exe.parent()?.parent()?.join("Resources/skills/dan-trang-minh-hoa-ttpq-v11/SKILL.md");
    file.is_file().then_some(file)
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
        Ok(Self { name:name.to_owned(), path })
    }

    pub fn root(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }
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
    });
    if original != prefs.model { prefs.effort.clear(); }
    let Some(model) = selected_model(prefs, models) else { return };
    let label = if prefs.effort.is_empty() { effort_label(&model.default_effort) } else { effort_label(&prefs.effort) };
    egui::ComboBox::from_id_salt((id,"effort")).selected_text(if label.is_empty() { "Effort" } else { label })
        .width(84.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut prefs.effort, String::new(), "Effort mặc định");
            for effort in &model.effort {
                ui.selectable_value(&mut prefs.effort, effort.clone(), effort_label(effort));
            }
        });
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

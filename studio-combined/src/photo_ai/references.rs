use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use eframe::egui;
use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use photocraft_engine::doc::{Document, LayerId};
use photocraft_ui_egui::PhotocraftApp;

use super::{MAX_PIXELS, Result, composite};

const LIMIT: usize = 4;
const FILE_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Role {
    #[default]
    General,
    Subject,
    Layout,
    Lighting,
    Style,
}

impl Role {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Subject,
        Self::Layout,
        Self::Lighting,
        Self::Style,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "Tham chiếu chung",
            Self::Subject => "Sản phẩm / Nhân vật",
            Self::Layout => "Bố cục",
            Self::Lighting => "Màu & ánh sáng",
            Self::Style => "Phong cách",
        }
    }

    fn purpose(self) -> &'static str {
        match self {
            Self::General => "general visual reference",
            Self::Subject => "subject identity and distinctive features",
            Self::Layout => "composition only",
            Self::Lighting => "colour and lighting only",
            Self::Style => "style only",
        }
    }
}

pub struct Item {
    name: String,
    profile: bool,
    role: Role,
    bytes: Arc<Vec<u8>>,
    thumb: egui::TextureHandle,
}

#[derive(Clone)]
pub struct Input {
    name: String,
    profile: bool,
    role: Role,
    bytes: Arc<Vec<u8>>,
}

impl Input {
    pub fn stage_all(
        items: &[Self],
        dir: &Path,
        files: &mut Vec<PathBuf>,
        prompt: &mut String,
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        prompt.push_str("\nAdditional reference images in the following order (separate from the source and mask, if present):");
        for (index, item) in items.iter().enumerate() {
            let path = dir.join(format!("reference-{}.png", index + 1));
            std::fs::write(&path, item.bytes.as_slice()).map_err(|error| error.to_string())?;
            files.push(path);
            prompt.push_str(&format!(
                "\n{}. {} — use for {}.",
                index + 1,
                item.name,
                item.role.purpose()
            ));
            if item.profile {
                prompt.push_str(" Match this character's identity when their name is requested. Preserve the original pose, framing and clothing unless instructed otherwise.");
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Panel {
    items: Vec<Item>,
    profiles: crate::image_library::Index,
}

impl Panel {
    pub fn snapshots(&self, prompt: &str) -> Vec<Input> {
        self.items
            .iter()
            .filter(|item| !item.profile || contains_mention(prompt, &item.name))
            .map(|item| Input {
                name: item.name.clone(),
                profile: item.profile,
                role: item.role,
                bytes: item.bytes.clone(),
            })
            .collect()
    }

    pub fn scanning(&self) -> bool {
        self.profiles.scanning()
    }

    /// Lists the characters that match the `@name` being typed. Returns whether one was picked.
    pub fn mentions(
        &mut self,
        ui: &mut egui::Ui,
        prompt: &mut String,
        folder: Option<&Path>,
    ) -> Result<bool> {
        let Some((range, query)) = crate::image_library::mention(prompt, prompt.chars().count())
        else {
            return Ok(false);
        };
        if !self.profiles.started {
            self.reload(folder, ui.ctx());
        }
        self.profiles.poll();
        let entries: Vec<_> = self
            .profiles
            .search(query)
            .into_iter()
            .filter(|entry| entry.kind == "Profile")
            .collect();
        if self.profiles.scanning() {
            ui.weak("Đang quét thư mục profile…");
        } else if entries.is_empty() {
            ui.weak("Không tìm thấy nhân vật.");
        }
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt("photo-ai-mentions")
            .max_height(150.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for entry in entries {
                    if ui
                        .selectable_label(false, format!("@{}", profile_name(&entry.path)))
                        .clicked()
                    {
                        picked = Some(entry.path);
                    }
                }
            });
        let Some(path) = picked else {
            return Ok(false);
        };
        self.drop_unmentioned(prompt);
        self.add_path(ui.ctx(), &path, true)?;
        prompt.replace_range(range, &format!("@{} ", profile_name(&path)));
        Ok(true)
    }

    /// A character stays only while the prompt names it.
    fn drop_unmentioned(&mut self, prompt: &str) {
        self.items
            .retain(|item| !item.profile || contains_mention(prompt, &item.name));
    }

    pub fn reload(&mut self, folder: Option<&Path>, ctx: &egui::Context) {
        let mut prefs = crate::settings::Preferences::load().unwrap_or_default();
        prefs.background_folders.clear();
        if let Some(folder) =
            folder.filter(|folder| !prefs.profile_folders.iter().any(|path| path == *folder))
        {
            prefs.profile_folders.insert(0, folder.to_owned());
        }
        self.profiles.refresh(&prefs, ctx);
    }

    /// The reference list and its sources. Returns whether the profile folder should be chosen.
    pub fn ui(&mut self, ui: &mut egui::Ui, photo: &PhotocraftApp) -> Result<bool> {
        enum Action {
            File,
            Layers,
            Document(Box<Document>),
            Remove(usize),
            Move(usize, usize),
        }
        let count = self.items.len();
        let mut action = None;
        for (index, item) in self.items.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Image::new((item.thumb.id(), egui::vec2(34.0, 34.0)))
                            .corner_radius(4),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Gỡ ảnh").clicked() {
                            action = Some(Action::Remove(index));
                        }
                        if ui
                            .add_enabled(index + 1 < count, egui::Button::new("↓").small())
                            .on_hover_text("Dời xuống")
                            .clicked()
                        {
                            action = Some(Action::Move(index, index + 1));
                        }
                        if ui
                            .add_enabled(index > 0, egui::Button::new("↑").small())
                            .on_hover_text("Dời lên")
                            .clicked()
                        {
                            action = Some(Action::Move(index, index - 1));
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(&item.name).truncate())
                                .on_hover_text(&item.name);
                            egui::ComboBox::from_id_salt("role")
                                .width(ui.available_width())
                                .selected_text(item.role.label())
                                .show_ui(ui, |ui| {
                                    for role in Role::ALL {
                                        ui.selectable_value(&mut item.role, role, role.label());
                                    }
                                });
                        });
                    });
                });
            });
        }
        let mut choose_folder = false;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(count < LIMIT, |ui| {
                if ui
                    .button("+ Tệp…")
                    .on_hover_text("Chọn ảnh PNG hoặc JPEG")
                    .clicked()
                {
                    action = Some(Action::File);
                }
                let has_layers = photo
                    .session
                    .active()
                    .is_some_and(|doc| !doc.selected_layers().is_empty());
                if ui
                    .add_enabled(has_layers, egui::Button::new("+ Layer"))
                    .on_hover_text("Dùng các layer đang chọn")
                    .clicked()
                {
                    action = Some(Action::Layers);
                }
                ui.menu_button("+ Tài liệu", |ui| {
                    for state in photo.session.documents() {
                        if ui.button(&state.doc.name).clicked() {
                            action = Some(Action::Document(Box::new((*state.doc).clone())));
                            ui.close();
                        }
                    }
                });
            });
            choose_folder = ui
                .button("Nhân vật…")
                .on_hover_text("Chọn thư mục profile nhân vật. Gõ @ trong mô tả để dùng.")
                .clicked();
            ui.weak(format!("{count}/{LIMIT}"));
        });
        match action {
            Some(Action::Remove(index)) => {
                self.items.remove(index);
            }
            Some(Action::Move(from, to)) => self.items.swap(from, to),
            Some(Action::File) => {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter("PNG / JPEG", &["png", "jpg", "jpeg"])
                    .pick_files()
                {
                    for path in paths.iter().take(LIMIT - self.items.len()) {
                        self.add_path(ui.ctx(), path, false)?;
                    }
                }
            }
            Some(Action::Layers) => {
                let state = photo.session.active().ok_or("Chưa có ảnh đang mở.")?;
                let selected = state.selected_layers();
                if selected.is_empty() {
                    return Err("Chọn ít nhất một layer ảnh.".into());
                }
                for &layer in selected.iter().take(LIMIT - self.items.len()) {
                    self.add_document(ui.ctx(), &state.doc, Some(layer))?;
                }
            }
            Some(Action::Document(doc)) => self.add_document(ui.ctx(), &doc, None)?,
            None => {}
        }
        Ok(choose_folder)
    }

    fn add_path(&mut self, ctx: &egui::Context, path: &Path, profile: bool) -> Result<()> {
        let name = profile_name(path);
        if profile
            && self
                .items
                .iter()
                .any(|item| item.profile && item.name == name)
        {
            return Ok(());
        }
        let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        file.take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err("Mỗi ảnh tham chiếu tối đa 8 MB.".into());
        }
        let format = image::guess_format(&bytes).map_err(|error| error.to_string())?;
        if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
            return Err("Chọn ảnh PNG hoặc JPEG.".into());
        }
        let image = super::decode_image(&bytes, format)?;
        self.add(ctx, name, profile, &image)
    }

    fn add_document(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        selection: Option<LayerId>,
    ) -> Result<()> {
        let mut isolated;
        let (name, doc, bounds) = if let Some(id) = selection {
            let mut layer = doc
                .layer(id)
                .cloned()
                .ok_or("Layer không còn trong tài liệu.")?;
            let bounds = layer.surface().map_or(doc.bounds(), |surface| {
                surface.covered_bounds().intersect(&doc.bounds())
            });
            layer.visible = true;
            let name = layer.name.clone();
            isolated = doc.clone();
            isolated.layers = vec![layer].into();
            (name, &isolated, bounds)
        } else {
            (doc.name.clone(), doc, doc.bounds())
        };
        if bounds.is_empty() {
            return Err("Layer được chọn đang trống.".into());
        }
        if u64::from(bounds.width()) * u64::from(bounds.height()) > MAX_PIXELS {
            return Err("Ảnh tham chiếu quá lớn. Hãy dùng một bản đã thu nhỏ.".into());
        }
        self.add(ctx, name, false, &composite(doc, bounds)?)
    }

    fn add(
        &mut self,
        ctx: &egui::Context,
        name: String,
        profile: bool,
        image: &RgbaImage,
    ) -> Result<()> {
        if self.items.len() >= LIMIT {
            return Err("Mỗi tác vụ dùng tối đa 4 ảnh tham chiếu.".into());
        }
        let (width, height) = super::limit_size(image.width(), image.height(), 1536);
        let resized = imageops::resize(image, width, height, imageops::FilterType::Triangle);
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(resized)
            .write_to(&mut bytes, ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        let tiny = imageops::thumbnail(image, 32, 32);
        let thumb = ctx.load_texture(
            &name,
            egui::ColorImage::from_rgba_unmultiplied(
                [tiny.width() as usize, tiny.height() as usize],
                tiny.as_raw(),
            ),
            Default::default(),
        );
        self.items.push(Item {
            name,
            profile,
            thumb,
            bytes: Arc::new(bytes.into_inner()),
            role: if profile {
                Role::Subject
            } else {
                Role::General
            },
        });
        Ok(())
    }
}

/// Whether the prompt ends in an `@name` still being typed.
pub(super) fn mention_open(prompt: &str) -> bool {
    crate::image_library::mention(prompt, prompt.chars().count()).is_some()
}

fn profile_name(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "Ảnh".into(), |name| name.to_string_lossy().into_owned())
}

fn contains_mention(prompt: &str, name: &str) -> bool {
    prompt.match_indices('@').any(|(start, _)| {
        prompt[..start]
            .chars()
            .next_back()
            .is_none_or(|ch| ch.is_whitespace() || "([{“.,".contains(ch))
            && prompt[start + 1..].strip_prefix(name).is_some_and(|tail| {
                tail.chars()
                    .next()
                    .is_none_or(|ch| ch.is_whitespace() || ",.!?:;)]}”".contains(ch))
            })
    })
}

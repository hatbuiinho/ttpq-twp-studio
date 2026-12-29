use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use craft_photo::{
    behavior::IconId,
    ui::{
        buttons::IconButton,
        contract::{Bind, Entry, Props as _, Show as _},
        pickers::{Select, SelectLook},
    },
};
use eframe::egui;
use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use photocraft_engine::doc::{Document, LayerId};
use photocraft_ui_egui::PhotocraftApp;

use super::{
    MAX_PIXELS, Result, composite,
    panel::{icon_menu, thumbnail},
};

const LIMIT: usize = 4;
/// The padding a select puts before its text.
const ROLE_INSET: f32 = 6.0;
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
    /// The file it was read from.
    path: Option<PathBuf>,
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

/// What the user took from the `@` list.
pub enum Pick {
    /// The mark the list left in the prompt, and the character's file.
    Character(String, PathBuf),
    /// Choose the folder with the characters.
    Folder,
}

/// A picture to open in Studio's viewer.
pub struct View {
    pub title: String,
    pub path: PathBuf,
}

/// Stands in the prompt for the row that was taken until its name is written there. The names themselves can repeat.
fn marker(index: usize) -> String {
    char::from_u32(0xE000 + index as u32).unwrap_or('@').to_string()
}

/// What only the owner of the settings can do.
pub enum Request {
    ProfileFolder,
}

#[derive(Default)]
pub struct Panel {
    items: Vec<Item>,
    profiles: crate::image_library::Index,
    /// The small pictures of the `@` list.
    pictures: crate::image_library::Thumbnails,
    files: Option<crate::media::Library>,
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

    /// The prompt field. Typing `@` lists the characters beside it, with their pictures: the arrows move, Enter or Tab
    /// takes one, Escape closes the list.
    pub fn field(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        edit: egui::TextEdit<'_>,
        align: egui::RectAlign,
        folder: Option<&Path>,
    ) -> (egui::Response, Option<Pick>) {
        let ctx = ui.ctx().clone();
        let mut found = Vec::new();
        let shown = egui::CompletionPopup::new(id)
            .word_boundary(crate::skill_catalog::mention_boundary)
            .align(align)
            .max_height(220.0)
            .show(ui, edit, |query| {
                let Some(name) = query.word.strip_prefix('@') else {
                    return Vec::new();
                };
                if !self.profiles.started {
                    self.reload(folder, &ctx);
                }
                self.profiles.poll();
                found = self.profiles.search(name);
                found.retain(|entry| entry.kind == "Profile");
                if found.is_empty() {
                    // Taking this row leaves the word as it was typed.
                    let text = if self.profiles.scanning() {
                        "Đang tìm ảnh nhân vật…"
                    } else if self.profiles.has("Profile") {
                        return Vec::new();
                    } else {
                        "Chọn thư mục ảnh nhân vật…"
                    };
                    crate::studio_style::fit_completions(&ctx, id, 1);
                    return vec![egui::Suggestion::new(query.word).content(text)];
                }
                crate::studio_style::fit_completions(&ctx, id, found.len());
                self.request_pictures(&ctx, &found);
                found
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let mut row = egui::Atoms::new(profile_name(&entry.path));
                        let picture = self.picture(&ctx, &entry.path);
                        row.push_left(crate::studio_style::row_picture(picture, 28.0));
                        egui::Suggestion::new(marker(index))
                            .content(row)
                            .description(entry.folder())
                    })
                    .collect()
            });
        let pick = shown.accepted.and_then(|taken| {
            let at = (0..found.len()).find(|&index| marker(index) == taken.insert);
            match at {
                Some(index) => Some(Pick::Character(marker(index), found.swap_remove(index).path)),
                None => (!self.profiles.scanning()).then_some(Pick::Folder),
            }
        });
        (shown.text_edit.response.response, pick)
    }

    /// Adds the character the user took from the list, and writes its name where the list left its mark.
    pub fn take_character(
        &mut self,
        ctx: &egui::Context,
        prompt: &mut String,
        field: egui::Id,
        mark: &str,
        path: &Path,
    ) -> Result<()> {
        let name = profile_name(path);
        if let Some(start) = prompt.find(mark) {
            let written = format!("@{name} ");
            prompt.replace_range(start..start + mark.len(), &written);
            let end = prompt[..start + written.len()].chars().count();
            let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(end))));
            state.store(ctx, field);
        }
        self.drop_unmentioned(prompt);
        self.add_path(ctx, path, true)
    }

    fn request_pictures(&mut self, ctx: &egui::Context, entries: &[crate::image_library::Entry]) {
        self.pictures.poll();
        if let Some(files) = self.files() {
            let folder = files.directory();
            self.pictures.request(entries, folder, ctx);
        }
    }

    fn picture(&mut self, ctx: &egui::Context, path: &Path) -> Option<&egui::TextureHandle> {
        let preview = self.pictures.get(path)?;
        self.files.as_mut()?.thumbnail(ctx, preview).ok()
    }

    /// The pictures this panel keeps on disk while Studio runs.
    fn files(&mut self) -> Option<&mut crate::media::Library> {
        if self.files.is_none() {
            self.files = crate::media::Library::new().ok();
        }
        self.files.as_mut()
    }

    /// Adds what was pasted into a prompt.
    pub fn paste(&mut self, ctx: &egui::Context, pasted: crate::clipboard::Pasted) -> Result<()> {
        match pasted {
            crate::clipboard::Pasted::Image(image) => self.add(ctx, "Ảnh đã dán".into(), false, None, &image),
            crate::clipboard::Pasted::Files(paths) => {
                // Each file on its own: one that cannot be used does not keep the others out.
                let mut failed = None;
                for path in &paths {
                    if let Err(error) = self.add_path(ctx, path, false) {
                        failed.get_or_insert(error);
                    }
                }
                failed.map_or(Ok(()), Err)
            }
        }
    }

    /// The picture of a reference to look at in full size.
    fn viewer(&mut self, index: usize) -> Result<View> {
        let item = &self.items[index];
        let (title, bytes, original) = (item.name.clone(), item.bytes.clone(), item.path.clone());
        if let Some(path) = original.filter(|path| path.is_file()) {
            return Ok(View { title, path });
        }
        let files = self.files().ok_or("Không tạo được thư mục xem ảnh.")?;
        // One name for the same picture, so looking twice writes one file.
        let path = files.directory().join(format!("reference-{:x}.png", Arc::as_ptr(&bytes) as usize));
        std::fs::write(&path, bytes.as_slice()).map_err(|error| error.to_string())?;
        Ok(View { title, path })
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

    /// The reference images, one row each: what it is, what it is for, and its place.
    /// Returns the picture the user clicked, to look at in full size.
    pub fn list(&mut self, ui: &mut egui::Ui) -> Option<Result<View>> {
        #[derive(Clone, Copy, PartialEq)]
        enum Action {
            Up,
            Down,
            Remove,
            View,
        }
        let count = self.items.len();
        let roles = Role::ALL.map(|role| Entry::new(role, role.label()));
        let mut action = None;
        for (index, item) in self.items.iter_mut().enumerate() {
            ui.push_id(("photo-ai-reference", index), |ui| {
                ui.horizontal(|ui| {
                    if thumbnail(ui, &item.thumb, 38.0, Some("Xem ảnh lớn")).clicked() {
                        action = Some((index, Action::View));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if IconButton::new(IconId::new("close"))
                            .label("Gỡ ảnh")
                            .tooltip("Gỡ ảnh")
                            .show(ui)
                            .clicked()
                        {
                            action = Some((index, Action::Remove));
                        }
                        if count > 1 {
                            let entries = [
                                Entry::new(Action::Up, "Dời lên").enabled(index > 0),
                                Entry::new(Action::Down, "Dời xuống").enabled(index + 1 < count),
                            ];
                            if let Some(picked) = icon_menu(ui, "sort", "Đổi thứ tự", &entries)
                            {
                                action = Some((index, picked));
                            }
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(egui::Label::new(&item.name).truncate())
                                .on_hover_text(&item.name);
                            ui.horizontal(|ui| {
                                // The box has no edge: its text lines up with the name.
                                ui.add_space(-ROLE_INSET);
                                Select::new("Vai trò", Bind::bound(&mut item.role), &roles)
                                    .look(SelectLook::Mark)
                                    .show(ui);
                            });
                        });
                    });
                });
            });
        }
        match action {
            Some((index, Action::Remove)) => {
                self.items.remove(index);
            }
            Some((index, Action::Up)) => self.items.swap(index, index - 1),
            Some((index, Action::Down)) => self.items.swap(index, index + 1),
            Some((index, Action::View)) => return Some(self.viewer(index)),
            None => {}
        }
        None
    }

    /// The button that adds a reference image. Returns what the caller has to do for it.
    pub fn add_menu(
        &mut self,
        ui: &mut egui::Ui,
        photo: &PhotocraftApp,
    ) -> Result<Option<Request>> {
        #[derive(Clone, Copy, PartialEq)]
        enum Source {
            File,
            Layers,
            Document(usize),
            Paste,
            Profiles,
        }
        let free = self.items.len() < LIMIT;
        let has_layers = photo
            .session
            .active()
            .is_some_and(|doc| !doc.selected_layers().is_empty());
        let mut entries = vec![
            Entry::new(Source::File, "Ảnh từ máy…").enabled(free),
            Entry::new(Source::Paste, "Dán từ clipboard").enabled(free),
            Entry::new(Source::Layers, "Layer đang chọn").enabled(free && has_layers),
        ];
        let documents = photo.session.documents();
        if !documents.is_empty() {
            entries.push(Entry::heading("Ảnh đang mở"));
            entries.extend(documents.iter().enumerate().map(|(index, state)| {
                Entry::new(Source::Document(index), state.doc.name.to_string()).enabled(free)
            }));
        }
        entries.push(Entry::separator());
        entries.push(Entry::new(Source::Profiles, "Thư mục nhân vật…"));
        let picked = icon_menu(ui, "plus", "Thêm ảnh tham chiếu", &entries);
        match picked {
            Some(Source::Profiles) => return Ok(Some(Request::ProfileFolder)),
            Some(Source::File) => {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter("PNG / JPEG", &["png", "jpg", "jpeg"])
                    .pick_files()
                {
                    for path in paths.iter().take(LIMIT - self.items.len()) {
                        self.add_path(ui.ctx(), path, false)?;
                    }
                }
            }
            Some(Source::Paste) => {
                let pasted = crate::clipboard::read().ok_or("Clipboard chưa có ảnh.")?;
                self.paste(ui.ctx(), pasted)?;
            }
            Some(Source::Layers) => {
                let state = photo.session.active().ok_or("Chưa có ảnh đang mở.")?;
                for &layer in state
                    .selected_layers()
                    .iter()
                    .take(LIMIT - self.items.len())
                {
                    self.add_document(ui.ctx(), &state.doc, Some(layer))?;
                }
            }
            Some(Source::Document(index)) => {
                let state = documents.get(index).ok_or("Tài liệu đã đóng.")?;
                self.add_document(ui.ctx(), &state.doc, None)?;
            }
            None => {}
        }
        Ok(None)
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
        let format = image::guess_format(&bytes).map_err(|_| "AI Studio chỉ nhận ảnh PNG hoặc JPEG.")?;
        if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
            return Err("AI Studio chỉ nhận ảnh PNG hoặc JPEG.".into());
        }
        let image = super::decode_image(&bytes, format)?;
        self.add(ctx, name, profile, Some(path), &image)
    }

    fn add_document(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        selection: Option<LayerId>,
    ) -> Result<()> {
        let only;
        let (name, doc, bounds) = if let Some(id) = selection {
            let name = doc
                .layer(id)
                .map(|layer| layer.name.clone())
                .ok_or("Layer không còn trong tài liệu.")?;
            let (picked, bounds) = super::copy::isolated(doc, &[id])?;
            only = picked;
            (name, &only, bounds)
        } else {
            (doc.name.clone(), doc, doc.bounds())
        };
        if u64::from(bounds.width()) * u64::from(bounds.height()) > MAX_PIXELS {
            return Err("Ảnh tham chiếu quá lớn. Hãy dùng một bản đã thu nhỏ.".into());
        }
        self.add(ctx, name, false, None, &composite(doc, bounds)?)
    }

    fn add(
        &mut self,
        ctx: &egui::Context,
        name: String,
        profile: bool,
        path: Option<&Path>,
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
        let side = image.width().min(image.height()).max(1);
        let scaled = |length: u32| (length * 96 / side).clamp(1, 384);
        let tiny = imageops::thumbnail(image, scaled(image.width()), scaled(image.height()));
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
            path: path.map(Path::to_owned),
            role: if profile {
                Role::Subject
            } else {
                Role::General
            },
        });
        Ok(())
    }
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

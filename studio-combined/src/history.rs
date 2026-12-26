use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::mpsc,
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui;
use serde::{Deserialize, Serialize};
use url::Url;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub fn search_text(text: &str) -> String {
    text.nfd()
        .filter(|character| !is_combining_mark(*character))
        .flat_map(char::to_lowercase)
        .map(|character| if character == 'đ' { 'd' } else { character })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

use crate::{chat_files::{ChatFile, FileAction}, media::Preview};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum Scope {
    #[default]
    General,
    Document { path: Option<PathBuf>, title: String },
}

impl Scope {
    pub fn label(&self) -> &str {
        match self { Self::General => "Chat chung", Self::Document { title, .. } => title }
    }

    pub fn matches(&self, active: &Self) -> bool {
        match (self, active) {
            (Self::General, Self::General) => true,
            (Self::Document { path: Some(saved), .. }, Self::Document { path: Some(open), .. }) => saved == open,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum AttachmentKind { Output, Preview, Sent }

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct AttachmentKey {
    pub kind: AttachmentKind,
    pub position: usize,
    pub index: usize,
}

impl AttachmentKey {
    pub fn new(kind: AttachmentKind, position: usize, index: usize) -> Self {
        Self { kind, position, index }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Record {
    pub id: String,
    pub scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub folders: HashMap<usize, Vec<String>>,
    #[serde(default)]
    pub removed: HashSet<AttachmentKey>,
    #[serde(default)]
    pub preview_sources: HashMap<usize, Vec<Option<PathBuf>>>,
    pub updated: u64,
    pub backend: Option<String>,
    pub messages: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "crate::skill_guidance::Session::is_empty")]
    pub skill_session: crate::skill_guidance::Session,
    #[serde(default)]
    pub timing: HashMap<usize, crate::turn_activity::Summary>,
    #[serde(default)]
    pub image_timing: HashMap<usize, crate::turn_activity::ImageTiming>,
    pub sent: HashMap<usize, Vec<String>>,
    #[serde(default)]
    pub sent_sources: HashMap<usize, Vec<PathBuf>>,
    pub previews: HashMap<usize, Vec<SavedPreview>>,
    pub files: HashMap<usize, Vec<SavedFile>>,
}

impl Record {
    pub fn references_source(&self, path: &Path) -> bool {
        self.sent_sources.iter().any(|(&position, paths)| paths.iter().enumerate().any(|(index, source)|
            source == path && !self.removed.contains(&AttachmentKey::new(AttachmentKind::Sent, position, index))))
            || self.preview_sources.iter().any(|(&position, paths)| paths.iter().enumerate().any(|(index, source)|
                source.as_deref() == Some(path) && !self.removed.contains(&AttachmentKey::new(AttachmentKind::Preview, position, index))))
            || self.files.iter().any(|(&position, files)| files.iter().enumerate().any(|(index, file)|
                file.source.as_deref() == Some(path) && !self.removed.contains(&AttachmentKey::new(AttachmentKind::Output, position, index))))
    }

    pub fn matches_search(&self, query: &str) -> bool {
        query.is_empty()
            || self.custom_title.as_ref().is_some_and(|title| search_text(title).contains(query))
            || search_text(self.scope.label()).contains(query)
            || self.messages.iter().any(|(_, message)| search_text(message).contains(query))
    }

    pub fn title(&self) -> String {
        if let Some(title) = &self.custom_title { return title.clone(); }
        let first = self.messages.iter().find(|(role, text)| role == "Bạn" && !text.trim().is_empty());
        let Some((_, text)) = first else { return "Cuộc trò chuyện".into() };
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut title: String = line.chars().take(64).collect();
        if line.chars().count() > 64 { title.push('…'); }
        title
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SavedPreview {
    asset: String,
    title: String,
    width: f32,
    height: f32,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SavedFile {
    title: String,
    file: SavedAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
enum SavedAction {
    Image { preview: SavedPreview, asset: String },
    Pdf(String),
    Local(String),
    Web(String),
    Unavailable,
}

pub struct Store {
    root: PathBuf,
    pub records: HashMap<String, Record>,
}

pub struct SaveRequest {
    pub record: Record,
    pub previews: HashMap<usize, Vec<Preview>>,
    pub files: HashMap<usize, Vec<ChatFile>>,
}

pub struct SavedRecord {
    pub record: Record,
    pub asset_error: Option<io::Error>,
}

pub struct Writer {
    worker: Option<(mpsc::Sender<SaveRequest>, thread::JoinHandle<()>)>,
    results: mpsc::Receiver<io::Result<SavedRecord>>,
    pending: usize,
}

impl Writer {
    pub fn start(store: &Store) -> io::Result<Self> {
        let mut disk = Store { root: store.root.clone(), records: store.records.clone() };
        let (send, requests) = mpsc::channel();
        let (reply, results) = mpsc::channel();
        let worker = thread::Builder::new().name("studio-history".into()).spawn(move || {
            for request in requests {
                let _ = reply.send(disk.save_snapshot(request));
            }
        })?;
        Ok(Self { worker: Some((send, worker)), results, pending: 0 })
    }

    pub fn save(&mut self, request: SaveRequest) -> io::Result<()> {
        let (sender, _) = self.worker.as_ref().ok_or_else(|| io::Error::other("History writer closed"))?;
        sender.send(request).map_err(|_| io::Error::other("History writer stopped"))?;
        self.pending += 1;
        Ok(())
    }

    pub fn poll(&mut self) -> Option<io::Result<SavedRecord>> {
        if self.pending == 0 {
            return None;
        }
        match self.results.try_recv() {
            Ok(result) => {
                self.pending -= 1;
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = 0;
                Some(Err(io::Error::other("History writer stopped")))
            }
        }
    }

    pub fn pending(&self) -> bool { self.pending != 0 }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some((sender, worker)) = self.worker.take() {
            drop(sender);
            let _ = worker.join();
        }
    }
}

impl Store {
    pub fn open() -> io::Result<Option<Self>> {
        #[cfg(test)]
        return Ok(None);
        #[cfg(not(test))]
        {
            let root = std::env::var_os("TTPQ_HISTORY_PATH").map(PathBuf::from).or_else(|| {
                crate::settings::studio_data_dir().map(|dir| dir.join("History"))
            });
            root.map(Self::at).transpose()
        }
    }

    pub fn at(root: PathBuf) -> io::Result<Self> {
        private_dir(&root)?;
        let mut records = HashMap::new();
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() || path.extension().is_none_or(|ext| ext != "json") { continue; }
            let Ok(data) = fs::read(&path) else { continue };
            let Ok(record) = serde_json::from_slice::<Record>(&data) else { continue };
            if valid_id(&record.id) && path.file_stem().is_some_and(|stem| stem == record.id.as_str()) {
                records.insert(record.id.clone(), record);
            }
        }
        Ok(Self { root, records })
    }

    pub fn new_id(&self) -> io::Result<String> {
        let file = tempfile::Builder::new().prefix("chat-").tempfile_in(&self.root)?;
        Ok(file.path().file_name().expect("temporary filename").to_string_lossy().into_owned())
    }

    pub fn save(&mut self, record: Record) -> io::Result<()> {
        if !valid_id(&record.id) { return Err(io::Error::other("Invalid chat ID")); }
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(file.as_file_mut(), &record)?;
        file.as_file_mut().flush()?;
        file.as_file().sync_all()?;
        file.persist(self.root.join(format!("{}.json", record.id)))?;
        self.records.insert(record.id.clone(), record);
        Ok(())
    }

    pub fn delete(&mut self, id: &str) -> io::Result<()> {
        if !valid_id(id) || !self.records.contains_key(id) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Chat not found"));
        }
        fs::remove_file(self.root.join(format!("{id}.json")))?;
        self.records.remove(id);
        if let Err(error) = fs::remove_dir_all(self.root.join(id))
            && error.kind() != io::ErrorKind::NotFound
        {
            log::warn!("Could not remove chat attachments: {error}");
        }
        Ok(())
    }

    fn save_snapshot(&mut self, request: SaveRequest) -> io::Result<SavedRecord> {
        let SaveRequest { mut record, previews, files } = request;
        let id = &record.id;
        if let Some(previous) = self.records.get(id) {
            record.custom_title.clone_from(&previous.custom_title);
            record.previews.clone_from(&previous.previews);
            record.files.clone_from(&previous.files);
        }
        let mut asset_error = None;
        for (position, items) in previews {
            if record.previews.contains_key(&position) { continue; }
            let mut retained = Vec::new();
            for (index, preview) in items.iter().enumerate() {
                match self.save_preview(id, &format!("m{position}-preview{index}"), preview) {
                    Ok(value) => retained.push(value),
                    Err(error) => { asset_error = Some(error); break; }
                }
            }
            if retained.len() == items.len() { record.previews.insert(position, retained); }
        }
        for (position, group) in files {
            let retained = record.files.entry(position).or_default();
            for (index, file) in group.iter().enumerate().skip(retained.len()) {
                match self.save_file(id, &format!("m{position}-file{index}"), file) {
                    Ok(value) => retained.push(value),
                    Err(error) => { asset_error = Some(error); break; }
                }
            }
        }
        self.save(record.clone())?;
        Ok(SavedRecord { record, asset_error })
    }

    fn keep(&self, id: &str, slot: &str, source: &Path) -> io::Result<String> {
        if !valid_id(id) { return Err(io::Error::other("Invalid chat ID")); }
        let name = source.file_name().and_then(|name| name.to_str())
            .filter(|name| !name.is_empty() && name.len() < 200).unwrap_or("attachment");
        let name = format!("{slot}-{name}");
        let folder = self.root.join(id);
        private_dir(&folder)?;
        let destination = folder.join(&name);
        if destination != source && !destination.is_file() {
            let file = tempfile::NamedTempFile::new_in(&folder)?;
            fs::copy(source, file.path())?;
            file.persist(destination)?;
        }
        Ok(name)
    }

    fn asset(&self, id: &str, name: &str) -> Option<PathBuf> {
        let mut parts = Path::new(name).components();
        if !valid_id(id) || !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
            return None;
        }
        let root = self.root.join(id).canonicalize().ok()?;
        let path = root.join(name).canonicalize().ok()?;
        (root.starts_with(self.root.canonicalize().ok()?) && path.starts_with(&root) && path.is_file()).then_some(path)
    }

    pub fn save_preview(&self, id: &str, slot: &str, preview: &Preview) -> io::Result<SavedPreview> {
        let asset = self.keep(id, slot, &preview.path)?;
        Ok(SavedPreview { asset, title: preview.title.clone(), width: preview.size.x, height: preview.size.y })
    }

    pub fn restore_preview(&self, id: &str, preview: &SavedPreview) -> Option<Preview> {
        Some(Preview { title: preview.title.clone(), path: self.asset(id, &preview.asset)?, size: egui::vec2(preview.width, preview.height) })
    }

    pub fn save_file(&self, id: &str, slot: &str, file: &ChatFile) -> io::Result<SavedFile> {
        let action = match &file.action {
            FileAction::Image { preview, original } => SavedAction::Image {
                preview: self.save_preview(id, &format!("{slot}-thumb"), preview)?,
                asset: self.keep(id, slot, original)?,
            },
            FileAction::Pdf(path) => SavedAction::Pdf(self.keep(id, slot, path)?),
            FileAction::Local(path) => SavedAction::Local(self.keep(id, slot, path)?),
            FileAction::Web(url) => SavedAction::Web(url.to_string()),
            FileAction::Unavailable => SavedAction::Unavailable,
        };
        Ok(SavedFile { title: file.title.clone(), file: action, source: file.source_path().map(Path::to_owned) })
    }

    pub fn restore_file(&self, id: &str, file: &SavedFile) -> ChatFile {
        let action = match &file.file {
            SavedAction::Image { preview, asset } => self.restore_preview(id, preview).zip(self.asset(id, asset))
                .map(|(preview, original)| FileAction::Image { preview, original }),
            SavedAction::Pdf(asset) => self.asset(id, asset).map(FileAction::Pdf),
            SavedAction::Local(asset) => self.asset(id, asset).map(FileAction::Local),
            SavedAction::Web(url) => Url::parse(url).ok().filter(|url| matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some() && url.username().is_empty() && url.password().is_none()).map(FileAction::Web),
            SavedAction::Unavailable => None,
        }.unwrap_or(FileAction::Unavailable);
        ChatFile {
            title: file.title.clone(),
            action,
            key: file.source.as_ref().map(|path| path.to_string_lossy().into_owned()),
        }
    }
}

fn valid_id(id: &str) -> bool {
    id.starts_with("chat-") && id.len() <= 80 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut directory = fs::DirBuilder::new();
    directory.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        directory.mode(0o700);
    }
    directory.create(path)
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_chat_and_owned_media_survive_a_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("History");
        let store = Store::at(root.clone()).unwrap();
        let id = store.new_id().unwrap();
        let source = temp.path().join("page.pdf");
        fs::write(&source, "fixture").unwrap();
        let stamp = std::time::Instant::now();
        let mut record = Record {
            project: None, folders: HashMap::new(), removed: HashSet::new(), preview_sources: HashMap::new(),
            id: id.clone(), scope: Scope::General, custom_title: None, updated: now(), backend: Some("thread-test".into()),
            messages: vec![("Bạn".into(), "Xin chào, mở tập Đàn Lai".into())],
            skill_session: Default::default(),
            timing: HashMap::new(), image_timing: HashMap::new(), sent: HashMap::new(),
            sent_sources: HashMap::new(),
            previews: HashMap::new(), files: HashMap::new(),
        };
        assert!(record.matches_search(&search_text(" XIN CHAO ")));
        assert!(record.matches_search(&search_text("dan lai")));
        assert!(!record.matches_search(&search_text("mục khác")));
        let mut writer = Writer::start(&store).unwrap();
        writer.save(SaveRequest {
            record: record.clone(),
            previews: HashMap::new(),
            files: HashMap::new(),
        }).unwrap();
        record.image_timing.insert(0, crate::turn_activity::ImageTiming::new(stamp, stamp));
        let removed = AttachmentKey::new(AttachmentKind::Output, 0, 0);
        record.removed.insert(removed);
        writer.save(SaveRequest {
            record,
            previews: HashMap::new(),
            files: HashMap::from([(0, vec![ChatFile {
                title: "Page".into(), action: FileAction::Pdf(source.clone()), key: Some(source.to_string_lossy().into_owned()),
            }])]),
        }).unwrap();
        drop(writer);
        drop(store);
        fs::remove_file(&source).unwrap();
        let reopened = Store::at(root).unwrap();
        let record = &reopened.records[&id];
        assert_eq!(record.title(), "Xin chào, mở tập Đàn Lai");
        assert!(record.image_timing.contains_key(&0));
        assert!(record.removed.contains(&removed));
        assert!(!record.references_source(&source));
        let file = reopened.restore_file(&id, &record.files[&0][0]);
        assert!(matches!(&file.action, FileAction::Pdf(path) if fs::read(path).unwrap() == b"fixture"));
        assert_eq!(file.source_path(), Some(source.as_path()));
        assert!(reopened.asset(&id, "../another-chat.json").is_none());
    }
}

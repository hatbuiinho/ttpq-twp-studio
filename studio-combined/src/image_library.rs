use std::{collections::HashSet, fs, ops::Range, path::{Path, PathBuf}, sync::mpsc, thread};

use eframe::egui;

use crate::settings::Preferences;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    root: PathBuf,
    pub kind: &'static str,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.path.file_name().and_then(|name| name.to_str()).unwrap_or("Ảnh")
    }

    pub fn location(&self) -> String { format!("{} · {}", self.kind, self.folder()) }

    /// The folder it lies in, from the one the user chose.
    pub fn folder(&self) -> String {
        let root = self.root.file_name().unwrap_or(self.root.as_os_str()).to_string_lossy();
        let sub = self.path.parent().and_then(|p| p.strip_prefix(&self.root).ok());
        match sub {
            Some(sub) if !sub.as_os_str().is_empty() => format!("{root}/{}", sub.display()),
            _ => root.into_owned(),
        }
    }
}

#[derive(Default)]
pub struct Index {
    entries: Vec<Entry>,
    scan: Option<mpsc::Receiver<(Vec<Entry>, Vec<PathBuf>)>>,
    pub unavailable: Vec<PathBuf>,
    pub started: bool,
}

impl Index {
    pub fn refresh(&mut self, prefs: &Preferences, ctx: &egui::Context) {
        self.started = true;
        let roots = prefs.profile_folders.iter().cloned().map(|p| (p,"Profile"))
            .chain(prefs.background_folders.iter().cloned().map(|p| (p,"Background"))).collect();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        self.entries.clear();
        self.unavailable.clear();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(scan(roots));
            repaint.request_repaint();
        });
    }

    pub fn poll(&mut self) {
        let Some(scan) = &self.scan else { return };
        match scan.try_recv() {
            Ok((entries, unavailable)) => {
                self.entries = entries;
                self.unavailable = unavailable;
                self.scan = None;
            }
            Err(mpsc::TryRecvError::Disconnected) => self.scan = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn has(&self, kind: &str) -> bool { self.entries.iter().any(|entry| entry.kind == kind) }

    pub fn scanning(&self) -> bool { self.scan.is_some() }

    pub fn search(&self, query: &str) -> Vec<Entry> {
        let query = query.to_lowercase();
        let mut starts = Vec::new();
        let mut others = Vec::new();
        for entry in &self.entries {
            let name = entry.name().to_lowercase();
            if name.starts_with(&query) {
                starts.push(entry.clone());
                if starts.len() == 5 { break; }
            } else if others.len() < 5 && name.contains(&query) {
                others.push(entry.clone());
            }
        }
        starts.extend(others);
        starts.truncate(5);
        starts
    }
}

fn scan(roots: Vec<(PathBuf, &'static str)>) -> (Vec<Entry>, Vec<PathBuf>) {
    let mut entries = Vec::new();
    let mut unavailable = Vec::new();
    let mut visited_paths = HashSet::new();
    for (configured, kind) in roots {
        let Ok(root) = configured.canonicalize() else {
            unavailable.push(configured);
            continue;
        };
        if fs::read_dir(&root).is_err() { unavailable.push(configured); continue; }
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            let Ok(children) = fs::read_dir(dir) else { continue };
            for item in children.flatten() {
                let Ok(typ) = item.file_type() else { continue };
                let path = item.path();
                if typ.is_dir() && !item.file_name().to_string_lossy().starts_with('.') {
                    dirs.push(path);
                } else if typ.is_file() && supported(&path) && visited_paths.insert((path.clone(),kind)) {
                    entries.push(Entry { path, root:root.clone(), kind });
                }
            }
        }
    }
    entries.sort_by(|a,b| a.name().to_lowercase().cmp(&b.name().to_lowercase())
        .then(a.kind.cmp(b.kind)).then(a.path.cmp(&b.path)));
    (entries,unavailable)
}

pub fn supported(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        matches!(ext.to_ascii_lowercase().as_str(), "psd" | "png" | "jpg" | "jpeg" | "tiff" | "tif" | "webp")
    })
}

pub fn mention(text: &str, cursor: usize) -> Option<(Range<usize>, &str)> {
    let end = text.char_indices().nth(cursor).map_or(text.len(), |(i,_)| i);
    let left = &text[..end];
    let start = left.rfind('@')?;
    if left[..start].chars().next_back().is_some_and(|c| !c.is_whitespace() && !matches!(c,'('| '[' | '{')) {
        return None;
    }
    let query = &left[start+1..];
    if query.chars().any(char::is_whitespace) { return None; }
    let suffix = text[end..].find(|c: char| c.is_whitespace() || c == '@').unwrap_or(text.len()-end);
    Some((start..end+suffix, query))
}

pub fn folders(ui: &mut egui::Ui, kind: &str, paths: &mut Vec<PathBuf>, enabled: bool) {
    ui.strong(kind);
    let mut remove = None;
    for (i,path) in paths.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(enabled,egui::Button::new("Gỡ")).on_hover_text("Gỡ khỏi thư viện").clicked() { remove = Some(i); }
            ui.label(path.display().to_string());
        });
    }
    if let Some(i) = remove { paths.remove(i); }
    if ui.add_enabled(enabled,egui::Button::new(format!("Thêm thư mục {kind}…"))).clicked()
        && let Some(path) = rfd::FileDialog::new().pick_folder().and_then(|p| p.canonicalize().ok())
        && !paths.contains(&path)
    {
        paths.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_accepts_unicode_and_replaces_the_whole_token() {
        let text = "Vẽ @chùa-x xem";
        let cursor = "Vẽ @chùa".chars().count();
        let (range,query) = mention(text,cursor).unwrap();
        assert_eq!(query,"chùa");
        assert_eq!(&text[range],"@chùa-x");
        assert!(mention("editor@example.com",18).is_none());
    }

    #[test]
    fn indexes_nested_images_and_distinguishes_duplicate_names() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("Profile");
        let background = root.path().join("Background");
        fs::create_dir_all(profile.join("Chapter")).unwrap();
        fs::create_dir_all(&background).unwrap();
        fs::write(profile.join("Chapter/Scene.png"),[]).unwrap();
        fs::write(background.join("Scene.png"),[]).unwrap();
        fs::write(background.join("Scene.txt"),[]).unwrap();
        let (entries, missing) = scan(vec![(profile,"Profile"), (background,"Background"), (root.path().join("missing"),"Profile")]);
        assert_eq!(missing.len(),1);
        let result = Index {entries,..Default::default()}.search("SCENE");
        assert_eq!(result.len(),2);
        assert_ne!(result[0].location(),result[1].location());
    }
}

type ThumbnailBatch = Vec<(PathBuf, Option<crate::media::Preview>)>;

#[derive(Default)]
pub struct Thumbnails {
    cache: std::collections::HashMap<PathBuf, Option<crate::media::Preview>>,
    batch: Option<mpsc::Receiver<ThumbnailBatch>>,
}

impl Thumbnails {
    pub fn request(&mut self, entries: &[Entry], directory: PathBuf, ctx: &egui::Context) {
        if self.batch.is_some() { return; }
        if self.cache.len() > 45 { self.cache.clear(); }
        let paths: Vec<_> = entries.iter().filter(|entry| !self.cache.contains_key(&entry.path))
            .map(|entry| entry.path.clone()).collect();
        if paths.is_empty() { return; }
        let (sender, receiver) = mpsc::channel();
        self.batch = Some(receiver);
        let repaint = ctx.clone();
        thread::spawn(move || {
            let results = paths.into_iter().map(|path| {
                let preview = crate::media::search_thumbnail(&path,&directory).ok();
                (path,preview)
            }).collect();
            let _ = sender.send(results);
            repaint.request_repaint();
        });
    }

    pub fn poll(&mut self) {
        let Some(batch) = &self.batch else { return; };
        match batch.try_recv() {
            Ok(results) => { self.cache.extend(results); self.batch = None; }
            Err(mpsc::TryRecvError::Disconnected) => self.batch = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    pub fn get(&self, path: &Path) -> Option<&crate::media::Preview> {
        self.cache.get(path)?.as_ref()
    }
}

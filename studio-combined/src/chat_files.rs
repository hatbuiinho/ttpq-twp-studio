use std::{
    fs,
    path::{Path, PathBuf},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use url::Url;

use crate::media;

const MAX_INLINE: usize = 64 * 1024 * 1024;

pub enum Source {
    Link(String),
    Inline(String),
    GeneratedImage { path: Option<String>, data: Option<String> },
}

pub struct Candidate {
    name: Option<String>,
    mime: Option<String>,
    source: Source,
}

#[derive(Clone)]
pub enum FileAction {
    Image { preview: media::Preview, original: PathBuf },
    Pdf(PathBuf),
    Local(PathBuf),
    Web(Url),
    Unavailable,
}

#[derive(Clone)]
pub struct ChatFile {
    pub title: String,
    pub action: FileAction,
    pub key: Option<String>,
}

#[derive(Clone)]
pub struct RevealFile {
    path: PathBuf,
    source: Option<PathBuf>,
}

impl RevealFile {
    pub fn local(path: PathBuf) -> Self {
        Self { path, source: None }
    }

    fn existing_path(&self) -> &Path {
        self.source.as_deref().filter(|path| path.is_file()).unwrap_or(&self.path)
    }

    pub fn reveal(&self) -> Result<(), String> {
        let path = self.existing_path();
        #[cfg(windows)]
        let path = dunce::simplified(path);
        craft_platform::open::reveal(path)
    }

    pub const LABEL: &str = if cfg!(target_os = "macos") {
        "Hiện trong Finder"
    } else if cfg!(windows) {
        "Hiện trong File Explorer"
    } else {
        "Hiện trong thư mục"
    };
}

impl ChatFile {
    pub fn attachment(title: &str, path: Option<&Path>) -> Self {
        let action = match path {
            Some(path) if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) =>
                FileAction::Pdf(path.to_owned()),
            Some(path) => FileAction::Local(path.to_owned()),
            None => FileAction::Unavailable,
        };
        Self { title: title.to_owned(), action, key: None }
    }

    pub fn local_path(&self) -> Option<&Path> {
        match &self.action {
            FileAction::Image { original, .. } | FileAction::Pdf(original) | FileAction::Local(original) => Some(original),
            FileAction::Web(_) | FileAction::Unavailable => None,
        }
    }

    pub fn reveal_file(&self) -> Option<RevealFile> {
        let path = self.local_path()?.to_owned();
        let source = self.source_path().map(Path::to_owned);
        Some(RevealFile { path, source })
    }
    pub fn source_path(&self) -> Option<&Path> {
        match self.action {
            FileAction::Image { .. } | FileAction::Pdf(_) | FileAction::Local(_) =>
                self.key.as_deref().map(Path::new).filter(|path| path.is_absolute()),
            FileAction::Web(_) | FileAction::Unavailable => None,
        }
    }

    pub fn action_label(&self) -> &'static str {
        match self.action {
            FileAction::Image { .. } => "Xem ảnh",
            FileAction::Pdf(_) => "Xem PDF",
            FileAction::Local(ref path) if crate::adobe::App::is_idml(path) => "Mở bằng DesignCraft",
            FileAction::Local(_) => "Mở tệp",
            FileAction::Web(_) => "Mở liên kết",
            FileAction::Unavailable => "Tệp chưa có trên máy",
        }
    }
}

pub fn message_candidates(text: &str) -> Vec<Candidate> {
    message_links(text).into_iter().map(|link| Candidate {
        name: None, mime: None, source: Source::Link(link.to_owned()),
    }).collect()
}

pub fn candidates(item: &Value) -> Vec<Candidate> {
    let mut files = Vec::new();
    match item["type"].as_str() {
        Some("imageGeneration") if item["failure"].is_null() && item["status"] != "failed" => {
            let path = field(item, "savedPath");
            let data = field(item, "result");
            if path.is_some() || data.is_some() || field(item, "fileId").is_some() {
                files.push(Candidate { name: path.as_deref().and_then(basename), mime: None,
                    source: Source::GeneratedImage { path, data } });
            }
        }
        Some("agentMessage") => {
            files.extend(message_candidates(item["text"].as_str().unwrap_or("")));
        }
        Some("fileChange") if item["status"] == "completed" => {
            if let Some(changes) = item["changes"].as_array() {
                for file in changes {
                    if file["kind"]["type"] != "delete" && let Some(path) = field(file, "path") {
                        files.push(Candidate { name: None, mime: None, source: Source::Link(path) });
                    }
                }
            }
        }
        Some("mcpToolCall") if item["status"] == "completed"
            && item["result"]["isError"] != true && item["error"].is_null() =>
        {
            if let Some(blocks) = item["result"]["content"].as_array() {
                for block in blocks {
                    let candidate = match block["type"].as_str() {
                        Some("image") => resource(block, "data"),
                        Some("resource") => resource(&block["resource"], "blob"),
                        Some("resource_link") => resource(block, "blob"),
                        _ => None,
                    };
                    files.extend(candidate);
                }
            }
            let result = &item["result"]["structuredContent"];
            for key in ["files", "artifacts", "outputs"] {
                if let Some(outputs) = result[key].as_array() {
                    files.extend(outputs.iter().filter_map(|file| {
                        if let Some(path) = file.as_str() {
                            return Some(Candidate { name: None, mime: None, source: Source::Link(path.to_owned()) });
                        }
                        resource(file, "data")
                    }));
                }
            }
            if let Some(path) = field(result, "savedPath").or_else(|| field(result, "outputPath")) {
                files.push(Candidate { name: None, mime: None, source: Source::Link(path) });
            }
        }
        _ => {}
    }
    files
}

fn resource(value: &Value, data_field: &str) -> Option<Candidate> {
    let location = field(value, "uri").or_else(|| field(value, "path")).or_else(|| field(value, "url"));
    let name = field(value, "name").or_else(|| location.as_deref().and_then(basename));
    let mime = field(value, "mimeType");
    let source = if let Some(data) = field(value, data_field) {
        Source::Inline(data)
    } else if let Some(location) = location {
        Source::Link(location)
    } else if let (Some(name), Some(text)) = (name.as_ref(), value["text"].as_str()) {
        if name.is_empty() || text.len() > MAX_INLINE { return None; }
        Source::Inline(STANDARD.encode(text))
    } else {
        return None;
    };
    Some(Candidate { name, mime, source })
}

fn field(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().filter(|text| !text.trim().is_empty()).map(str::to_owned)
}

fn basename(path: &str) -> Option<String> {
    Path::new(path.split(['?', '#']).next()?).file_name()
        .and_then(|name| name.to_str()).map(str::to_owned)
}

fn message_links(text: &str) -> impl Iterator<Item = &str> {
    text.split("](").skip(1).filter_map(|segment| {
        let target = if let Some(quoted) = segment.strip_prefix('<') {
            quoted.split_once('>')?.0
        } else {
            let link = segment.split_once(')')?.0;
            link.split_once(" \"").map_or(link, |(location, _)| location)
        };
        let name = basename(target)?;
        let extension = Path::new(&name).extension()?.to_str()?;
        if target.starts_with("https://") || target.starts_with("http://") {
            if matches!(extension.to_ascii_lowercase().as_str(), "html" | "htm" | "php" | "com" | "org" | "net") {
                return None;
            }
        } else if target.contains("://") && !target.starts_with("file://") {
            return None;
        }
        Some(target)
    })
}

// Model-supplied paths are only resolved inside the session output area and Codex's image directory.
pub fn output_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut roots = vec![cwd.to_owned()];
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")));
    if let Some(home) = home { roots.push(home.join("generated_images")); }
    roots
}

impl Candidate {
    pub fn prepare(self, roots: &[PathBuf], directory: &Path) -> Option<ChatFile> {
        let Self { name, mime, source } = self;
        match source {
            Source::GeneratedImage { path, data } => {
                let resolved = path.as_deref().and_then(|path| local_file(path, roots));
                let title = name.unwrap_or_else(|| "Ảnh đã tạo".into());
                let file = resolved.as_ref().and_then(|path| copy_output(path, &title, directory).ok())
                    .or_else(|| data.as_deref().and_then(|data| write_inline(data, &title, None, directory)));
                let key = resolved.map(|path| path.to_string_lossy().into_owned());
                Some(card(title, file, key, directory))
            }
            Source::Inline(data) => {
                let title = name.unwrap_or_else(|| match mime.as_deref() {
                    Some(mime) if mime.starts_with("image/") => "Ảnh từ công cụ".into(),
                    _ => "Tệp từ công cụ".into(),
                });
                let file = write_inline(&data, &title, mime.as_deref(), directory);
                Some(card(title, file, None, directory))
            }
            Source::Link(link) => {
                if let Ok(url) = Url::parse(&link)
                    && matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some() && url.username().is_empty() && url.password().is_none()
                {
                    let title = name.or_else(|| basename(url.path())).unwrap_or_else(|| "Tệp từ công cụ".into());
                    return Some(ChatFile { title, key: Some(link), action: FileAction::Web(url) });
                }
                let Some(original) = local_file(&link, roots) else {
                    return (link.starts_with("sandbox:") || link.starts_with("file:") || Path::new(&link).is_absolute()).then(|| ChatFile {
                        title: name.or_else(|| basename(&link)).unwrap_or_else(|| "Tệp từ Codex".into()),
                        key: Some(link), action: FileAction::Unavailable,
                    });
                };
                let title = name.or_else(|| original.file_name().map(|name| name.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "Tệp từ Codex".into());
                let file = copy_output(&original, &title, directory).ok();
                Some(card(title, file, Some(original.to_string_lossy().into_owned()), directory))
            }
        }
    }
}

fn local_file(location: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    if location.starts_with("file:") {
        return select_local(&Url::parse(location).ok()?.to_file_path().ok()?, roots);
    }
    let location = location.strip_prefix("sandbox:").unwrap_or(location);
    // Prefer an exact match because a filename can contain a literal percent escape.
    select_local(Path::new(location), roots).or_else(|| {
        let path = percent_encoding::percent_decode_str(location).decode_utf8().ok()?;
        select_local(Path::new(path.as_ref()), roots)
    })
}

fn select_local(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = if path.is_absolute() { path.to_owned() } else { roots.first()?.join(path) };
    let canonical = path.canonicalize().ok()?;
    if !roots.iter().filter_map(|root| root.canonicalize().ok()).any(|root| canonical.starts_with(root)) {
        return None;
    }
    canonical.is_file().then_some(canonical)
}

fn output_path(title: &str, suffix: Option<&str>, directory: &Path) -> std::io::Result<PathBuf> {
    let name = Path::new(title).file_name().and_then(|name| name.to_str())
        .filter(|name| name.len() <= 220 && !name.starts_with('.')).unwrap_or("tep-tu-codex");
    let mut name = PathBuf::from(name);
    if let Some(suffix) = suffix { name.set_extension(suffix); }
    let directory = tempfile::Builder::new().prefix("output-").tempdir_in(directory)?.keep();
    Ok(directory.join(name))
}

fn copy_output(source: &Path, title: &str, directory: &Path) -> std::io::Result<PathBuf> {
    let path = output_path(title, source.extension().and_then(|extension| extension.to_str()), directory)?;
    fs::copy(source, &path)?;
    Ok(path)
}

fn write_inline(data: &str, title: &str, mime: Option<&str>, directory: &Path) -> Option<PathBuf> {
    let (data_mime, data) = if let Some(data) = data.strip_prefix("data:") {
        let (format, bytes) = data.split_once(";base64,")?;
        (Some(format), bytes)
    } else { (None, data.trim()) };
    if data.is_empty() || data.len() > MAX_INLINE { return None; }
    let bytes = STANDARD.decode(data).ok()?;
    let suffix = if bytes.starts_with(b"%PDF-") { Some("pdf") }
        else if let Ok(format) = image::guess_format(&bytes) { format.extensions_str().first().copied() }
        else {
            match mime.or(data_mime).unwrap_or("") {
                "application/pdf" => Some("pdf"),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Some("docx"),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some("xlsx"),
                "application/vnd.openxmlformats-officedocument.presentationml.presentation" => Some("pptx"),
                "application/zip" => Some("zip"),
                "text/plain" => Some("txt"),
                "text/csv" => Some("csv"),
                "application/json" => Some("json"),
                _ => Path::new(title).extension().is_none().then_some("bin"),
            }
        };
    let path = output_path(title, suffix, directory).ok()?;
    fs::write(&path, bytes).ok()?;
    Some(path)
}

fn card(title: String, path: Option<PathBuf>, key: Option<String>, directory: &Path) -> ChatFile {
    let action = path.map_or(FileAction::Unavailable, |path| {
        let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
        match extension.as_str() {
            "pdf" => FileAction::Pdf(path),
            "png" | "jpeg" | "jpg" | "psd" | "tiff" | "tif" | "webp" | "gif" | "bmp" => {
                match media::attachment(&path, directory) {
                    Ok(mut preview) => {
                        preview.title = title.clone();
                        FileAction::Image { preview, original: path }
                    }
                    Err(_) => FileAction::Local(path),
                }
            }
            _ => FileAction::Local(path),
        }
    });
    ChatFile { title, action, key }
}

pub fn open_with_system(action: &FileAction) -> std::io::Result<()> {
    use craft_platform::open;
    let result = match action {
        FileAction::Local(path) => {
            let metadata = fs::metadata(path)?;
            let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt as _;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let executable = !metadata.is_file();
            let launchable = executable || matches!(extension.as_str(),
                "app" | "command" | "sh" | "scpt" | "pkg" | "dmg" | "workflow" | "jar" | "terminal"
                | "inetloc" | "webloc" | "mobileconfig" | "applescript" | "shortcut" | "exe" | "com"
                | "bat" | "cmd" | "ps1" | "msi" | "msp" | "lnk" | "url" | "scr" | "vbs" | "js"
                | "jse" | "wsf" | "wsh" | "hta" | "reg" | "cpl");
            if launchable {
                let path = path.clone();
                std::thread::Builder::new().name("studio-reveal-output".into()).spawn(move || {
                    let _ = open::reveal(&path);
                })?;
                return Ok(());
            }
            open::open_file(path)
        }
        FileAction::Web(url) => open::open_external(url.as_str()),
        _ => return Ok(()),
    };
    result.map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reveal_prefers_the_source_and_falls_back_to_the_chat_copy() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("Tranh tập 54, trang 02.pdf");
        let snapshot = directory.path().join("Bản sao.pdf");
        fs::write(&source, b"fixture").unwrap();
        let file = ChatFile {
            title: "Tệp thử".into(),
            action: FileAction::Pdf(snapshot.clone()),
            key: Some(source.to_string_lossy().into_owned()),
        };
        let reveal = file.reveal_file().unwrap();
        assert_eq!(reveal.existing_path(), source);
        fs::remove_file(source).unwrap();
        assert_eq!(reveal.existing_path(), snapshot);
        assert!(ChatFile { action: FileAction::Unavailable, ..file }.reveal_file().is_none());
    }

    #[test]
    fn generated_images_use_saved_path_or_inline_result() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let path = source.path().join("Cảnh 1.png");
        image::RgbaImage::new(10, 8).save(&path).unwrap();
        let data = STANDARD.encode(fs::read(&path).unwrap());
        for item in [
            json!({"type":"imageGeneration","id":"1","status":"completed","savedPath":path}),
            json!({"type":"imageGeneration","id":"2","status":"completed","result":data}),
        ] {
            let output = candidates(&item).pop().unwrap().prepare(&[source.path().to_owned()], destination.path()).unwrap();
            let FileAction::Image { preview, original } = output.action else { panic!("expected an image preview") };
            assert_eq!(image::image_dimensions(&original).unwrap(), (10, 8));
            assert!((preview.size.x / preview.size.y - 1.25).abs() < 0.01);
            assert!(preview.path.is_file());
        }
    }

    #[test]
    fn output_destinations_distinguish_pdfs_word_files_and_remote_links() {
        let source = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        fs::write(source.path().join("Trang 1.pdf"), "%PDF-test").unwrap();
        fs::write(source.path().join("Kich ban.docx"), "fixture").unwrap();
        let unrelated = outside.path().join("unrelated.txt");
        fs::write(&unrelated, "outside the session").unwrap();
        #[cfg(unix)]
        {
            let link = source.path().join("link.txt");
            std::os::unix::fs::symlink(&unrelated, &link).unwrap();
            assert!(local_file(link.to_str().unwrap(), &[source.path().to_owned()]).is_none());
        }
        assert!(local_file(unrelated.to_str().unwrap(), &[source.path().to_owned()]).is_none());
        let item = json!({"type":"agentMessage","text":
            "[Bản dàn trang](Trang%201.pdf) và [Word](<Kich ban.docx>) [PDF trên web](https://example.com/story.pdf)"});
        let outputs: Vec<_> = candidates(&item).into_iter()
            .filter_map(|file| file.prepare(&[source.path().to_owned()], destination.path()))
            .collect();
        assert_eq!(outputs.len(), 3);
        assert!(matches!(&outputs[0].action, FileAction::Pdf(path) if fs::read(path).unwrap() == b"%PDF-test"));
        assert!(matches!(&outputs[1].action, FileAction::Local(path) if path.extension().unwrap() == "docx"));
        assert!(matches!(&outputs[2].action, FileAction::Web(url) if url.host_str() == Some("example.com")));
    }

    #[test]
    fn tool_resources_can_carry_documents_as_bytes() {
        let destination = tempfile::tempdir().unwrap();
        let item = json!({
            "type":"mcpToolCall", "status":"completed", "result": {"content":[
                {"type":"resource", "resource":{"uri":"artifact://script", "blob": STANDARD.encode("test bytes"),
                    "mimeType":"application/vnd.openxmlformats-officedocument.wordprocessingml.document"}}
            ]}
        });
        let output = candidates(&item).pop().unwrap().prepare(&[], destination.path()).unwrap();
        assert!(matches!(output.action, FileAction::Local(path)
            if path.extension().unwrap() == "docx" && fs::read(&path).unwrap() == b"test bytes"));
    }
}

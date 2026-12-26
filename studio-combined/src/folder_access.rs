use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
};

use serde_json::{Value, json};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const PAGE_SIZE: usize = 32;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct Grant {
    pub id: String,
    pub root: PathBuf,
    directory: Arc<File>,
    #[cfg(windows)]
    _root_ancestors: Arc<Vec<File>>,
}

impl Grant {
    pub fn new(path: &Path) -> io::Result<Self> {
        Self::open_canonical(path.canonicalize()?)
    }

    pub fn from_saved(path: &Path) -> io::Result<Self> {
        let root = path.canonicalize()?;
        if root != path {
            return Err(io::Error::other("Đường dẫn thư mục đã thay đổi. Hãy chọn lại thư mục."));
        }
        Self::open_canonical(root)
    }

    fn open_canonical(root: PathBuf) -> io::Result<Self> {
        #[cfg(windows)]
        let root_ancestors = root.ancestors().skip(1).collect::<Vec<_>>().into_iter().rev()
            .map(|ancestor| open_component(ancestor, true)).collect::<io::Result<Vec<_>>>()?;
        let directory = open_root(&root)?;
        Ok(Self {
            id: format!("folder-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            root,
            directory: Arc::new(directory),
            #[cfg(windows)]
            _root_ancestors: Arc::new(root_ancestors),
        })
    }

    pub fn descriptor(&self) -> Value {
        json!({"id":self.id,"name":label(&self.root)})
    }

    pub fn read(&self, args: &Value, temporary: &Path, list: bool) -> Result<Value, String> {
        let relative = args["path"].as_str().unwrap_or("");
        let parts = relative_parts(relative)?;
        let opened = self.open(&parts, list).map_err(|error| error.to_string())?;
        if list {
            let offset = usize::try_from(args["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
            let entries = opened.entries(offset)?;
            let next = (entries.len() > PAGE_SIZE).then(|| offset + PAGE_SIZE);
            return Ok(json!({"entries": &entries[..entries.len().min(PAGE_SIZE)], "nextOffset": next}));
        }
        let name = parts.last().ok_or("A relative file path is required.")?;
        crate::upload::Upload::stage_handle(PathBuf::from(name), temporary, opened.file, Some(MAX_BYTES))
            .map_err(|error| error.to_string())?.read(args)
    }
}

pub fn label(path: &Path) -> &str {
    path.file_name().and_then(|name| name.to_str()).unwrap_or("Thư mục")
}

fn relative_parts(path: &str) -> Result<Vec<&str>, String> {
    if path.is_empty() { return Ok(Vec::new()); }
    let parts: Vec<_> = path.split('/').collect();
    if path.len() > 512 || parts.len() > 24 || parts.iter().any(|part| {
        part.is_empty() || part.starts_with('.') || part.ends_with(['.', ' '])
            || part.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '<' | '>' | '|'))
    }) {
        return Err("Use a relative path without hidden, parent or absolute components.".into());
    }
    Ok(parts)
}

#[derive(Clone, Copy)]
enum Kind { Folder, File }

fn entry(name: &str, kind: Kind) -> Option<Value> {
    (name.len() <= 240 && relative_parts(name).is_ok()).then(|| {
        json!({"name":name,"kind":match kind { Kind::Folder => "folder", Kind::File => "file" }})
    })
}

struct Opened {
    file: File,
    #[cfg(windows)]
    path: PathBuf,
    #[cfg(windows)]
    _ancestors: Vec<File>,
}

#[cfg(unix)]
fn open_root(root: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(open(root, flags, Mode::empty()).map(File::from)?)
}

#[cfg(unix)]
impl Grant {
    fn open(&self, parts: &[&str], list: bool) -> io::Result<Opened> {
        use rustix::fs::{Mode, OFlags, openat};
        let common = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let mut directory = self.directory.try_clone()?;
        for (index, part) in parts.iter().enumerate() {
            let flags = if list || index + 1 < parts.len() { common | OFlags::DIRECTORY } else { common };
            directory = File::from(openat(&directory, *part, flags, Mode::empty())?);
        }
        Ok(Opened { file: directory })
    }
}

#[cfg(unix)]
impl Opened {
    fn entries(&self, offset: usize) -> Result<Vec<Value>, String> {
        use rustix::fs::{Dir, FileType, AtFlags, statat};
        let directory = Dir::read_from(&self.file).map_err(|error| error.to_string())?;
        page_entries(directory.map(|result| {
            let item = result.map_err(|error| error.to_string())?;
            let name = item.file_name();
            let Ok(text) = name.to_str() else { return Ok(None) };
            if text.starts_with('.') { return Ok(None); }
            let file_type = match item.file_type() {
                FileType::Unknown => match statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => FileType::from_raw_mode(stat.st_mode),
                    Err(_) => return Ok(None),
                },
                kind => kind,
            };
            Ok(match file_type {
                FileType::Directory => entry(text, Kind::Folder),
                FileType::RegularFile => entry(text, Kind::File),
                _ => None,
            })
        }), offset)
    }
}

fn page_entries(
    entries: impl Iterator<Item = Result<Option<Value>, String>>, offset: usize,
) -> Result<Vec<Value>, String> {
    const MAX_ENTRIES: usize = 16_384;
    let mut visible = Vec::new();
    for (index, item) in entries.enumerate() {
        if index >= MAX_ENTRIES {
            return Err("This folder has too many entries. Open a narrower subfolder.".into());
        }
        if let Some(item) = item? { visible.push(item); }
    }
    visible.sort_unstable_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(visible.into_iter().skip(offset).take(PAGE_SIZE + 1).collect())
}

#[cfg(windows)]
fn open_component(path: &Path, directory: bool) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const SHARE_READ_WRITE: u32 = 0x0000_0003;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const REPARSE_POINT: u32 = 0x0400;
    const READ_ATTRIBUTES: u32 = 0x0080;
    const GENERIC_READ: u32 = 0x8000_0000;
    let file = std::fs::OpenOptions::new().access_mode(if directory { READ_ATTRIBUTES } else { GENERIC_READ })
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(OPEN_REPARSE_POINT | if directory { BACKUP_SEMANTICS } else { 0 })
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.file_attributes() & REPARSE_POINT != 0 || metadata.is_dir() != directory {
        return Err(io::Error::other("Junctions, symbolic links and unexpected file types are outside the folder grant."));
    }
    Ok(file)
}

#[cfg(windows)]
fn open_root(root: &Path) -> io::Result<File> {
    open_component(root, true)
}

#[cfg(windows)]
impl Grant {
    fn open(&self, parts: &[&str], list: bool) -> io::Result<Opened> {
        let mut ancestors = Vec::new();
        let mut path = self.root.clone();
        let mut file = self.directory.try_clone()?;
        if !list && parts.is_empty() { return Err(io::Error::other("A file path is required.")); }
        for (index, part) in parts.iter().enumerate() {
            ancestors.push(file);
            path.push(part);
            file = open_component(&path, list || index + 1 < parts.len())?;
        }
        Ok(Opened { file, path, _ancestors: ancestors })
    }
}

#[cfg(windows)]
impl Opened {
    fn entries(&self, offset: usize) -> Result<Vec<Value>, String> {
        use std::os::windows::fs::MetadataExt;
        let directory = self.path.read_dir().map_err(|error| error.to_string())?;
        page_entries(directory.map(|result| {
            let item = result.map_err(|error| error.to_string())?;
            let kind = item.file_type().map_err(|error| error.to_string())?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { return Ok(None) };
            if kind.is_symlink() || name.starts_with('.') { return Ok(None); }
            if item.metadata().is_ok_and(|metadata| metadata.file_attributes() & 0x0400 != 0) {
                return Ok(None);
            }
            Ok(if kind.is_dir() { entry(name, Kind::Folder) }
                else if kind.is_file() { entry(name, Kind::File) } else { None })
        }), offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_reads_are_bounded_and_relative() {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("story.txt"), "Tập truyện").unwrap();
        std::fs::write(root.path().join(".secret"), "secret").unwrap();
        let grant = Grant::new(root.path()).unwrap();
        assert_eq!(grant.read(&json!({}), scratch.path(), true).unwrap()["entries"],
            json!([{"name":"story.txt","kind":"file"}]));
        assert_eq!(grant.read(&json!({"path":"story.txt"}), scratch.path(), false).unwrap()["text"], "Tập truyện");
        for path in ["../story.txt", "/etc/passwd", "C:\\file", "story.txt:stream", ".secret"] {
            assert!(grant.read(&json!({"path":path}), scratch.path(), false).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(scratch.path(), root.path().join("outside")).unwrap();
            assert!(grant.read(&json!({"path":"outside"}), scratch.path(), true).is_err());
        }
    }
}

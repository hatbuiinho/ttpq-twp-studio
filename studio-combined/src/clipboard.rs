//! Images and files between Studio and the system clipboard.

use std::{path::{Path, PathBuf}, sync::mpsc};

use craft_platform::clipboard::{Clipboard, ClipboardImage, SystemClipboard};
use eframe::egui;
use image::RgbaImage;

/// The most pixels put on the clipboard. A larger image is scaled down to it.
pub const MAX_PIXELS: u64 = 48_000_000;

/// What a paste adds to a prompt besides text.
pub enum Pasted {
    Files(Vec<PathBuf>),
    Image(RgbaImage),
}

/// The files, else the bitmap, on the clipboard. `text_first`: nothing when it holds text too, as a copy out of a web
/// page or a document does. Files always count: Finder adds their names as text.
fn read_from(clipboard: &mut Clipboard, text_first: bool) -> Option<Pasted> {
    if let Some(files) = clipboard.read_files().ok().flatten() {
        return Some(Pasted::Files(files));
    }
    if text_first && clipboard.read_text().ok().flatten().is_some_and(|text| !text.is_empty()) {
        return None;
    }
    let image = clipboard.read_image().ok().flatten()?;
    RgbaImage::from_raw(image.width, image.height, image.rgba).map(Pasted::Image)
}

/// The image or files on the clipboard, for a menu's "Dán từ clipboard".
pub fn read() -> Option<Pasted> {
    read_from(&mut Clipboard::new(SystemClipboard::new()), false)
}

fn is_paste(event: &egui::Event) -> bool {
    match event {
        egui::Event::Paste(_) | egui::Event::PasteImage(_) => true,
        egui::Event::Key { key: egui::Key::V, pressed: true, modifiers, .. } =>
            modifiers.command && !modifiers.shift && !modifiers.alt,
        _ => false,
    }
}

/// Takes a paste of files or an image out of the input. A paste of text stays for the text field.
pub fn take_paste(events: &mut Vec<egui::Event>) -> Option<Pasted> {
    if !events.iter().any(is_paste) { return None; }
    let pasted = read_from(&mut Clipboard::new(SystemClipboard::new()), true)?;
    events.retain(|event| !is_paste(event));
    Some(pasted)
}

/// Whether the input asks for a copy, from the window or from a menu's ⌘C.
pub fn wants_copy(events: &[egui::Event]) -> bool {
    events.iter().any(|event| match event {
        egui::Event::Copy => true,
        egui::Event::Key { key: egui::Key::C, pressed: true, modifiers, .. } =>
            modifiers.command && !modifiers.shift && !modifiers.alt,
        _ => false,
    })
}

/// The size to copy an image of `width` × `height` at.
pub fn copy_size(width: u32, height: u32) -> (u32, u32) {
    let pixels = u64::from(width) * u64::from(height);
    if pixels <= MAX_PIXELS { return (width, height); }
    let scale = (MAX_PIXELS as f64 / pixels as f64).sqrt();
    let side = |length: u32| ((f64::from(length) * scale) as u32).max(1);
    (side(width), side(height))
}

/// An image that went to the clipboard.
pub struct Copied {
    pub size: (u32, u32),
    /// Its size before it was scaled down to fit.
    pub full: Option<(u32, u32)>,
}

impl Copied {
    /// "1200 × 800 px", and what it was before when it is smaller now.
    pub fn label(&self) -> String {
        let (width, height) = self.size;
        match self.full {
            Some((w, h)) => format!("{width} × {height} px, thu nhỏ từ {w} × {h}"),
            None => format!("{width} × {height} px"),
        }
    }
}

type Prepared = Result<(ClipboardImage, Copied), String>;

/// One image on its way to the clipboard: made in the background, written on the window's thread.
#[derive(Default)]
pub struct Copier {
    work: Option<mpsc::Receiver<Prepared>>,
    /// Kept, since the clipboard may ask its owner for the data later.
    clipboard: Option<Clipboard>,
}

impl Copier {
    pub fn busy(&self) -> bool { self.work.is_some() }

    /// Copies what `make` returns, in place of a copy still under way.
    pub fn start(&mut self, ctx: &egui::Context, make: impl FnOnce() -> Result<RgbaImage, String> + Send + 'static) {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.work = Some(receiver);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(make().map(prepare));
            repaint.request_repaint();
        });
    }

    /// Writes a finished image. Returns what came of the copy once it is over.
    pub fn poll(&mut self) -> Option<Result<Copied, String>> {
        let made = match self.work.as_ref()?.try_recv() {
            Ok(made) => made,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Không chuẩn bị được ảnh để sao chép.".into()),
        };
        self.work = None;
        Some(made.and_then(|(image, copied)| {
            let clipboard = self.clipboard.get_or_insert_with(|| Clipboard::new(SystemClipboard::new()));
            clipboard.write_image(&image).map(|_| copied).map_err(|error| format!("Không sao chép được ảnh: {error}"))
        }))
    }
}

fn prepare(image: RgbaImage) -> (ClipboardImage, Copied) {
    let full = image.dimensions();
    let size = copy_size(full.0, full.1);
    let image = if size == full { image } else {
        image::imageops::resize(&image, size.0, size.1, image::imageops::FilterType::Triangle)
    };
    let copied = Copied { size, full: (size != full).then_some(full) };
    (ClipboardImage { width: size.0, height: size.1, rgba: image.into_raw() }, copied)
}

/// The full image in a file, for a copy.
pub fn file(path: &Path) -> Result<RgbaImage, String> {
    crate::media::original(path).map(|image| image.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_platform::clipboard::{Flavor, MemoryClipboard};

    fn holding(flavors: &[Flavor]) -> Clipboard {
        let mut clipboard = Clipboard::new(MemoryClipboard::default());
        let _ = clipboard.write(flavors).unwrap();
        clipboard
    }

    fn bitmap() -> Flavor {
        Flavor::rgba8(&ClipboardImage { width: 2, height: 1, rgba: vec![10, 20, 30, 255, 40, 50, 60, 0] })
    }

    #[test]
    fn a_paste_prefers_files_then_text_then_the_image() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.png");
        std::fs::write(&file, b"x").unwrap();
        let files = Flavor::new("text/uri-list", format!("file://{}\r\n", file.display()).into_bytes());

        assert!(matches!(read_from(&mut holding(&[bitmap()]), true),
            Some(Pasted::Image(image)) if image.dimensions() == (2, 1) && image.get_pixel(1, 0)[3] == 0));
        assert!(read_from(&mut holding(&[bitmap(), Flavor::text("chữ")]), true).is_none());
        assert!(matches!(read_from(&mut holding(&[bitmap(), Flavor::text("chữ")]), false), Some(Pasted::Image(_))));
        assert!(matches!(read_from(&mut holding(&[files, Flavor::text("a.png")]), true),
            Some(Pasted::Files(paths)) if paths == [file.clone()]));
        assert!(read_from(&mut holding(&[Flavor::text("chữ")]), true).is_none());
    }

    #[test]
    fn a_copy_keeps_its_size_until_it_is_too_large() {
        assert_eq!(copy_size(6000, 8000), (6000, 8000));
        let (width, height) = copy_size(12_000, 8000);
        assert!(u64::from(width) * u64::from(height) <= MAX_PIXELS);
        assert!((f64::from(width) / f64::from(height) - 1.5).abs() < 0.001);
        let small = prepare(RgbaImage::new(3, 2)).1;
        assert_eq!((small.size, small.full), ((3, 2), None));
    }
}

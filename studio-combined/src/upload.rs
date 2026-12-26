use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache,
    InterpreterSettings, Paint, PathDrawMode, SoftMask, font::Glyph, interpret_page,
};
use hayro_cmap::BfString;
use kurbo::{Affine, BezPath, Point, Rect};
use serde_json::{Value, json};

const CHUNK: usize = 4000;
const MAX_ARCHIVE_SKIP: u64 = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct Upload {
    pub id: String,
    pub name: String,
    pub source: PathBuf,
    pub size: u64,
    snapshot: Arc<tempfile::NamedTempFile>,
}

impl Upload {
    pub fn stage(source: PathBuf, directory: &Path) -> io::Result<Self> {
        if !std::fs::metadata(&source)?.is_file() {
            return Err(io::Error::other("Chọn một tệp thông thường."));
        }
        let original = File::open(&source)?;
        Self::stage_handle(source, directory, original, None)
    }

    pub(crate) fn stage_handle(source: PathBuf, directory: &Path, original: File, limit: Option<u64>) -> io::Result<Self> {
        let meta = original.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("Chọn một tệp thông thường."));
        }
        if limit.is_some_and(|limit| meta.len() > limit) {
            return Err(io::Error::other("Tệp vượt quá giới hạn đọc từ thư mục."));
        }
        let mut snapshot = tempfile::Builder::new().prefix("file-").tempfile_in(directory)?;
        let size = io::copy(&mut original.take(limit.map_or(u64::MAX, |limit| limit + 1)), &mut snapshot)?;
        if limit.is_some_and(|limit| size > limit) {
            return Err(io::Error::other("Tệp vượt quá giới hạn đọc từ thư mục."));
        }
        let id = snapshot.path().file_name().expect("temporary filename").to_string_lossy().into_owned();
        let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy().into_owned();
        Ok(Self { id, name, source, size, snapshot: Arc::new(snapshot) })
    }

    pub fn label(&self) -> String {
        if self.size < 1024 {
            format!("{} · {} B", self.name, self.size)
        } else if self.size < 1024 * 1024 {
            format!("{} · {:.1} KB", self.name, self.size as f64 / 1024.0)
        } else {
            format!("{} · {:.1} MB", self.name, self.size as f64 / (1024.0 * 1024.0))
        }
    }

    pub fn descriptor(&self) -> Value {
        json!({"id":self.id,"name":self.name,"bytes":self.size})
    }

    pub fn read(&self, args: &Value) -> Result<Value, String> {
        let offset = args["offset"].as_u64().unwrap_or(0);
        let page = args["page"].as_u64();
        let member = args["member"].as_str();
        let ext = self.source.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
        let mut file = File::open(self.snapshot.path()).map_err(|error| error.to_string())?;
        let mut signature = [0; 5];
        let count = file.read(&mut signature).map_err(|error| error.to_string())?;
        if ext == "pdf" || (count == 5 && signature == *b"%PDF-") {
            let page = page.unwrap_or(1);
            let pdf = crate::pdf_viewer::load(self.snapshot.path())?;
            let position = usize::try_from(page.saturating_sub(1)).map_err(|error| error.to_string())?;
            let source = pdf.pages().get(position)
                .ok_or_else(|| format!("The PDF has {} pages.", pdf.pages().len()))?;
            let cache = InterpreterCache::new();
            let mut context = Context::new(
                Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), &cache, pdf.xref(),
                InterpreterSettings::default(),
            );
            let mut content = PdfText::default();
            interpret_page(source, &mut context, &mut content);
            let start = usize::try_from(offset).unwrap_or(usize::MAX).min(content.text.len());
            let mut data = utf8_chunk(&content.text.as_bytes()[start..(start + CHUNK).min(content.text.len())],
                start as u64, content.text.len() as u64)?;
            data["page"] = json!(page);
            data["pages"] = json!(pdf.pages().len());
            if content.text.trim().is_empty() {
                data["note"] = json!("No extractable text on this page. It may be scanned.");
            }
            return Ok(data);
        }

        if matches!(ext.as_str(), "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm"
            | "odt" | "ods" | "odp" | "epub" | "idml" | "zip")
        {
            return read_archive(file, member, offset);
        }

        let start = offset.min(self.size);
        file.seek(SeekFrom::Start(start)).map_err(|error| error.to_string())?;
        read_text(file, start, self.size)
    }
}

fn read_archive(file: File, member: Option<&str>, offset: u64) -> Result<Value, String> {
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    if let Some(name) = member {
        let mut entry = archive.by_name(name).map_err(|error| error.to_string())?;
        let size = entry.size();
        let start = offset.min(size);
        if start > MAX_ARCHIVE_SKIP {
            return Err("This compressed member is too large to seek to that offset.".into());
        }
        let skipped = io::copy(&mut entry.by_ref().take(start), &mut io::sink()).map_err(|error| error.to_string())?;
        read_text(entry, skipped, size)
    } else {
        let num = archive.len();
        let start = usize::try_from(offset).unwrap_or(usize::MAX).min(num);
        let entries: Vec<_> = archive.file_names().skip(start).take(16)
            .map(|name| name.map(|name| name.chars().take(256).collect::<String>()))
            .collect::<Result<_, _>>().map_err(|error| error.to_string())?;
        let next = start + entries.len();
        Ok(json!({"entries":entries,"nextOffset":(next < num).then_some(next),
            "hint":"Use an entry name as member to read UTF-8 text. DOCX text is usually in word/document.xml."}))
    }
}

fn read_text(reader: impl Read, offset: u64, size: u64) -> Result<Value, String> {
    let mut bytes = Vec::new();
    reader.take(CHUNK as u64).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    utf8_chunk(&bytes, offset, size)
}

fn utf8_chunk(bytes: &[u8], offset: u64, size: u64) -> Result<Value, String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => text,
        Err(error) if error.error_len().is_none() && offset + (bytes.len() as u64) < size
            && error.valid_up_to() > 0 =>
        {
            let text = std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|error| error.to_string())?;
            if text.contains('\0') { return Err("This file does not contain supported text.".into()); }
            text
        }
        _ => return Err("This file does not contain supported text. Only its metadata is available.".into()),
    };
    let next = offset + text.len() as u64;
    Ok(json!({"text":text,"offset":offset,"nextOffset":(next < size && !text.is_empty()).then_some(next)}))
}

#[derive(Default)]
struct PdfText {
    text: String,
    previous: Option<(Point, f64)>,
}

impl Device<'_> for PdfText {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'_>>) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'_>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: Affine) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}

    fn draw_glyph(&mut self, glyph: &Glyph<'_>, transform: Affine, placement: Affine, _: &Paint<'_>, _: &GlyphDrawMode) {
        let Some(value) = glyph.as_unicode() else { return };
        let transform = transform * placement;
        let start = transform * Point::ZERO;
        let [a, b, ..] = transform.as_coeffs();
        let size = (a.hypot(b) * 1000.0).max(1.0);
        if let Some((last, previous_size)) = self.previous {
            if (last.y - start.y).abs() > previous_size.max(size) * 0.45 || start.x < last.x - size {
                self.text.push('\n');
            } else if start.x > last.x + size * 0.25 && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
        }
        match value {
            BfString::Char(character) => self.text.push(character),
            BfString::String(text) => self.text.push_str(&text),
        }
        let advance = match glyph {
            Glyph::Outline(glyph) => glyph.advance_width(),
            Glyph::Type3(glyph) => glyph.advance_width(),
        };
        let advance = f64::from(advance.unwrap_or(500.0));
        self.previous = Some((transform * Point::new(advance, 0.0), size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn staged_text_is_a_snapshot_and_an_unknown_binary_stays_metadata_only() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("more.txt");
        let original = format!("{}ữ tiếp", "a".repeat(CHUNK - 1));
        fs::write(&source, &original).unwrap();
        let upload = Upload::stage(source.clone(), directory.path()).unwrap();
        fs::write(source, "this edit is not part of the staged attachment").unwrap();
        let first = upload.read(&json!({})).unwrap();
        assert_eq!(first["text"].as_str().unwrap().len(), CHUNK - 1);
        let rest = upload.read(&json!({"offset":first["nextOffset"]})).unwrap();
        assert_eq!(rest["text"], "ữ tiếp");
        assert!(!upload.descriptor().to_string().contains(directory.path().to_str().unwrap()));

        let binary = directory.path().join("data.bin");
        fs::write(&binary, [0, 255, 1]).unwrap();
        let upload = Upload::stage(binary, directory.path()).unwrap();
        assert_eq!(upload.size, 3);
        assert!(upload.read(&json!({})).is_err());
    }

    #[test]
    fn office_members_and_pdf_pages_have_readable_text() {
        let directory = tempfile::tempdir().unwrap();
        let docx = directory.path().join("story.docx");
        let mut zip = zip::ZipWriter::new(File::create(&docx).unwrap());
        zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"<w:t>test story</w:t>").unwrap();
        zip.finish().unwrap();
        let upload = Upload::stage(docx, directory.path()).unwrap();
        assert_eq!(upload.read(&json!({})).unwrap()["entries"][0], "word/document.xml");
        assert_eq!(upload.read(&json!({"member":"word/document.xml"})).unwrap()["text"], "<w:t>test story</w:t>");
        assert!(upload.read(&json!({"member":"../other.docx"})).is_err());

        let pdf = directory.path().join("story.pdf");
        let page = "BT /F1 14 Tf 24 60 Td (TTPQ fixture) Tj ET";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_string(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        ];
        let mut bytes = b"%PDF-1.4\n".to_vec();
        let mut positions = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            positions.push(bytes.len());
            writeln!(bytes, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
        }
        let xref = bytes.len();
        writeln!(bytes, "xref\n0 6\n0000000000 65535 f ").unwrap();
        for position in positions { writeln!(bytes, "{position:010} 00000 n ").unwrap(); }
        writeln!(bytes, "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF").unwrap();
        fs::write(&pdf, bytes).unwrap();
        let thumbnail = crate::pdf_viewer::first_page_thumbnail(&pdf).unwrap();
        assert!(thumbnail.size.iter().all(|size| *size <= 256));
        assert!(thumbnail.pixels.iter().any(|pixel| *pixel != eframe::egui::Color32::WHITE));
        let upload = Upload::stage(pdf, directory.path()).unwrap();
        let result = upload.read(&json!({"page":1})).unwrap();
        assert_eq!(result["pages"], 1);
        assert!(result["text"].as_str().unwrap().contains("TTPQ fixture"), "{result}");
    }
}

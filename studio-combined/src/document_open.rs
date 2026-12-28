use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::home::{FileKind, RecentFile};

#[derive(serde::Deserialize)]
struct DocumentType {
    kind: FileKind,
    extensions: Vec<String>,
}

static TYPES: LazyLock<Vec<DocumentType>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/document-types.json"))
        .expect("valid bundled document type declarations")
});

pub fn classify(path: PathBuf) -> Result<RecentFile, String> {
    let extension = Path::new(&path)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let kind = TYPES
        .iter()
        .find(|file_type| {
            file_type
                .extensions
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
        .map(|file_type| file_type.kind)
        .ok_or_else(|| format!("Studio không hỗ trợ mở tệp {}.", path.display()))?;
    Ok(RecentFile { kind, path })
}

#[cfg(windows)]
pub mod windows {
    use super::TYPES;
    use velopack::locator::{LocationContext, auto_locate_app_manifest};
    use windows_registry::CURRENT_USER;
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

    const APP: &str = r"Software\Classes\Applications\ttpq-studio-spike.exe";
    const PROG_ID: &str = "TTPQStudio.Document";

    pub fn update(remove: bool) {
        let Ok(installed) = auto_locate_app_manifest(LocationContext::FromCurrentExe) else {
            return;
        };
        if installed.get_is_portable() || installed.get_manifest_id() != "TTPQStudio" {
            return;
        }
        let exe = installed.get_main_exe_path();
        let result = if remove {
            unregister()
        } else {
            register(&exe.to_string_lossy())
        };
        // SAFETY: an association-change notification carries no item pointers.
        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED as i32,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if let Err(error) = result {
            log::warn!("Studio file associations: {error}");
        }
    }

    fn register(exe: &str) -> windows_registry::Result<()> {
        let command = format!("\"{exe}\" \"%1\"");
        let app = CURRENT_USER.create(APP)?;
        app.set_string("FriendlyAppName", "TTPQ Studio")?;
        app.create(r"shell\open\command")?
            .set_string("", &command)?;
        let supported = app.create("SupportedTypes")?;
        let class = CURRENT_USER.create(format!(r"Software\Classes\{PROG_ID}"))?;
        class.set_string("", "TTPQ Studio")?;
        class
            .create("DefaultIcon")?
            .set_string("", format!("\"{exe}\",0"))?;
        class
            .create(r"shell\open\command")?
            .set_string("", command)?;
        for extension in TYPES.iter().flat_map(|file_type| &file_type.extensions) {
            let extension = format!(".{extension}");
            supported.set_string(&extension, "")?;
            CURRENT_USER
                .create(format!(r"Software\Classes\{extension}\OpenWithProgids"))?
                .set_string(PROG_ID, "")?;
        }
        Ok(())
    }

    fn unregister() -> windows_registry::Result<()> {
        let mut result = Ok(());
        for extension in TYPES.iter().flat_map(|file_type| &file_type.extensions) {
            let path = format!(r"Software\Classes\.{extension}\OpenWithProgids");
            if let Ok(key) = CURRENT_USER.options().write().open(path) {
                ignore_missing(&mut result, key.remove_value(PROG_ID));
            }
        }
        ignore_missing(&mut result, CURRENT_USER.remove_tree(APP));
        ignore_missing(
            &mut result,
            CURRENT_USER.remove_tree(format!(r"Software\Classes\{PROG_ID}")),
        );
        result
    }

    fn ignore_missing(
        result: &mut windows_registry::Result<()>,
        action: windows_registry::Result<()>,
    ) {
        if let Err(error) = action
            && error.code().0 as u32 != 0x80070002
            && result.is_ok()
        {
            *result = Err(error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_associated_extensions_and_preserves_paths() {
        for (name, kind) in [
            ("Bản in.PDF", FileKind::Pdf),
            ("Dàn trang.idml", FileKind::Layout),
            ("Ảnh bìa.PSD", FileKind::Photo),
            ("Ảnh bìa.jpeg", FileKind::Photo),
        ] {
            let file = classify(PathBuf::from(name)).unwrap();
            assert_eq!(file.kind, kind);
            assert_eq!(file.path, Path::new(name));
        }
        assert!(classify(PathBuf::from("unknown.bin")).is_err());
    }
}

use std::path::Path;

pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

#[derive(Clone, Copy)]
pub enum App {
    InDesign,
    Photoshop,
}

impl App {
    pub fn can_open_idml(path: &Path) -> bool {
        SUPPORTED && Self::is_idml(path)
    }

    pub fn is_idml(path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("idml"))
    }

    fn name(self) -> &'static str {
        match self {
            Self::InDesign => "Adobe InDesign",
            Self::Photoshop => "Adobe Photoshop",
        }
    }

    pub fn photoshop_available() -> bool {
        #[cfg(target_os = "macos")]
        {
            use objc2_app_kit::NSWorkspace;
            use objc2_foundation::ns_string;

            NSWorkspace::sharedWorkspace()
                .URLForApplicationWithBundleIdentifier(ns_string!("com.adobe.Photoshop"))
                .is_some()
        }
        #[cfg(target_os = "windows")]
        {
            use std::sync::OnceLock;
            static AVAILABLE: OnceLock<bool> = OnceLock::new();
            *AVAILABLE.get_or_init(|| Self::Photoshop.executable().is_ok())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        false
    }

    pub fn open(self, path: &Path) -> Result<(), String> {
        let path = std::path::absolute(path).ok().filter(|path| path.is_file())
            .ok_or_else(|| format!("Không tìm thấy tệp {}", path.display()))?;
        self.launch(&path)
            .map_err(|error| format!("Không mở được tệp bằng {}: {error}", self.name()))
    }

    #[cfg(target_os = "macos")]
    fn launch(self, path: &Path) -> Result<(), String> {
        let bundle_id = match self {
            Self::InDesign => "com.adobe.InDesign",
            Self::Photoshop => "com.adobe.Photoshop",
        };
        let output = std::process::Command::new("/usr/bin/open")
            .args(["-b", bundle_id])
            .arg(path)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }

    #[cfg(target_os = "windows")]
    fn executable(self) -> Result<std::path::PathBuf, String> {
        use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};

        let filename = match self {
            Self::InDesign => "InDesign.exe",
            Self::Photoshop => "Photoshop.exe",
        };
        let system_root = std::env::var_os("SystemRoot").ok_or("Không tìm thấy thư mục Windows.")?;
        let reg = PathBuf::from(system_root).join("System32").join("reg.exe");
        let registered = ["HKCU", "HKLM"].into_iter().find_map(|hive| {
            let key = format!(r"{hive}\Software\Microsoft\Windows\CurrentVersion\App Paths\{filename}");
            let output = Command::new(&reg).args(["query", &key, "/ve"])
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .output().ok()?;
            if !output.status.success() { return None; }
            String::from_utf8_lossy(&output.stdout).lines().find_map(|line| {
                let (_, value) = line.split_once("REG_SZ")?;
                let path = PathBuf::from(value.trim().trim_matches('"'));
                (path.is_absolute() && path.is_file()).then_some(path)
            })
        });

        registered.or_else(|| {
            ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter()
                .filter_map(std::env::var_os)
                .filter_map(|root| std::fs::read_dir(PathBuf::from(root).join("Adobe")).ok())
                .flatten()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().starts_with(self.name()))
                .map(|entry| entry.path().join(filename))
                .filter(|path| path.is_absolute() && path.is_file())
                .max()
        }).ok_or_else(|| "Không tìm thấy ứng dụng đã cài đặt.".into())
    }

    #[cfg(target_os = "windows")]
    fn launch(self, path: &Path) -> Result<(), String> {
        let installed = self.executable()?;
        // Adobe's launcher accepts a regular absolute filename. Canonicalizing on
        // Windows can add a verbatim path prefix that some Adobe versions reject.
        std::process::Command::new(installed).arg(path).spawn().map(|_| ()).map_err(|error| error.to_string())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn launch(self, _path: &Path) -> Result<(), String> {
        Err("Nền tảng này chưa hỗ trợ mở ứng dụng Adobe.".into())
    }
}

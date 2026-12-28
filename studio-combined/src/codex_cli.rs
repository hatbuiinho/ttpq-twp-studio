use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::Duration,
};

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const RELEASE_API: &str = "https://api.github.com/repos/openai/codex/releases/latest";
const RELEASE_DOWNLOADS: &str = "https://github.com/openai/codex/releases/download";
const RELEASE_CDN: &str = "https://releases.openai.com/codex/releases";
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;

#[derive(Default)]
struct Progress {
    bytes: AtomicU64,
    total: AtomicU64,
}

#[derive(Default)]
pub struct Installer {
    job: Option<Receiver<Result<Version, String>>>,
    attempted_automatic: bool,
    progress: Arc<Progress>,
    pub status: String,
}

impl Installer {
    pub fn start(&mut self, ctx: &eframe::egui::Context, automatic: bool) -> bool {
        if target().is_none() || self.job.is_some() || (automatic && self.attempted_automatic) {
            return false;
        }
        self.attempted_automatic = true;
        let (tx, rx) = mpsc::channel();
        self.progress = Arc::new(Progress::default());
        let progress = Arc::clone(&self.progress);
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("codex-cli-install".into())
            .spawn(move || {
                let result = install_latest(&progress).map_err(|error| error.to_string());
                let _ = tx.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.status = "Đang kiểm tra và tải Codex CLI nếu cần…".into();
                self.job = Some(rx);
                true
            }
            Err(error) => {
                self.status = format!("Không khởi động được trình cài Codex CLI. {error}");
                false
            }
        }
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn display_status(&self) -> String {
        let total = self.progress.total.load(Ordering::Relaxed);
        if self.running() && total > 0 {
            let bytes = self.progress.bytes.load(Ordering::Relaxed);
            if bytes == total {
                return "Đang xác minh và cài Codex CLI…".into();
            }
            return format!("Đang tải Codex CLI… {}%", bytes * 100 / total);
        }
        self.status.clone()
    }

    pub fn poll(&mut self) -> Option<Result<Version, String>> {
        let result = match self.job.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err("Trình cài Codex CLI đã kết thúc bất ngờ.".into())
            }
        };
        self.job = None;
        self.status = match &result {
            Ok(version) => format!("Codex CLI {version} đã sẵn sàng."),
            Err(error) => format!("Không cài được Codex CLI. {error}"),
        };
        Some(result)
    }
}

pub fn target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        ("windows", "x86_64") => Some("x86_64-pc-windows-msvc"),
        ("windows", "aarch64") => Some("aarch64-pc-windows-msvc"),
        _ => None,
    }
}

fn root() -> Option<PathBuf> {
    Some(
        crate::settings::studio_data_dir()?
            .join("codex-cli")
            .join(target()?),
    )
}

fn binary(directory: &Path) -> PathBuf {
    directory
        .join("bin")
        .join(if cfg!(windows) { "codex.exe" } else { "codex" })
}

fn installed_in(root: &Path) -> Option<(Version, PathBuf)> {
    fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|item| {
            if !item.file_type().ok()?.is_dir() {
                return None;
            }
            let version = Version::parse(item.file_name().to_str()?).ok()?;
            let path = binary(&item.path());
            (path.is_file() && item.path().join("codex-package.json").is_file())
                .then_some((version, path))
        })
        .max_by(|(a, _), (b, _)| a.cmp(b))
}

pub fn installed() -> Option<(Version, PathBuf)> {
    installed_in(&root()?)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

impl Release {
    fn package(&self, target: &str) -> io::Result<(Version, &Asset, &str)> {
        let version = self
            .tag_name
            .strip_prefix("rust-v")
            .and_then(|value| Version::parse(value).ok())
            .filter(|value| value.pre.is_empty() && value.build.is_empty())
            .filter(|_| !self.draft && !self.prerelease)
            .ok_or_else(|| invalid("Không nhận diện được bản Codex CLI ổn định."))?;
        let file = format!("codex-package-{target}.tar.gz");
        let asset = self
            .assets
            .iter()
            .find(|asset| asset.name == file && (1..=MAX_DOWNLOAD).contains(&asset.size))
            .ok_or_else(|| invalid("Không tìm thấy gói Codex CLI cho hệ điều hành này."))?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|value| value.strip_prefix("sha256:"))
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| invalid("Gói Codex CLI thiếu checksum SHA-256."))?;
        Ok((version, asset, digest))
    }
}

fn install_latest(
    progress: &Progress,
) -> Result<Version, Box<dyn std::error::Error + Send + Sync>> {
    let target =
        target().ok_or_else(|| invalid("Hệ điều hành chưa có gói Codex CLI do Studio quản lý."))?;
    let root = root().ok_or_else(|| invalid("Không tìm thấy thư mục dữ liệu TTPQ Studio."))?;
    install_latest_in(&root, target, progress)
}

fn install_latest_in(
    root: &Path,
    target: &str,
    progress: &Progress,
) -> Result<Version, Box<dyn std::error::Error + Send + Sync>> {
    let client: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(30 * 60)))
        .build()
        .into();
    let mut response = client
        .get(RELEASE_API)
        .header("User-Agent", "TTPQ Studio")
        .call()?;
    let metadata = response
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()?;
    let release: Release = serde_json::from_str(&metadata)?;
    let (version, asset, digest) = release.package(target)?;
    if let Some((installed, _)) = installed_in(root)
        && installed >= version
    {
        return Ok(installed);
    }

    fs::create_dir_all(root)?;
    let temp = tempfile::tempdir_in(root)?;
    let archive = temp.path().join("codex.tar.gz");
    let cdn = format!("{RELEASE_CDN}/{version}/{}", asset.name);
    let github = format!("{RELEASE_DOWNLOADS}/rust-v{version}/{}", asset.name);
    let download = |url: &str| -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let mut response = client.get(url).header("User-Agent", "TTPQ Studio").call()?;
        download_verified(
            response.body_mut().as_reader(),
            &archive,
            asset.size,
            digest,
            progress,
        )?;
        Ok(())
    };
    if let Err(error) = download(&cdn) {
        log::info!("Codex download from the release CDN failed, trying GitHub: {error}");
        download(&github)?;
    }
    let staging = temp.path().join("package");
    fs::create_dir(&staging)?;
    unpack(File::open(&archive)?, &staging)?;
    check_package(&staging, &version)?;
    let destination = root.join(version.to_string());
    if let Err(error) = fs::rename(&staging, &destination) {
        let already_installed =
            installed_in(root).is_some_and(|(installed, _)| installed >= version);
        if !already_installed {
            return Err(error.into());
        }
    }
    Ok(version)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn download_verified(
    mut reader: impl Read,
    archive: &Path,
    expected_size: u64,
    expected_sha: &str,
    progress: &Progress,
) -> io::Result<()> {
    progress.bytes.store(0, Ordering::Relaxed);
    progress.total.store(expected_size, Ordering::Relaxed);
    let mut output = File::create(archive)?;
    let mut digest = Sha256::new();
    let mut bytes = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > expected_size {
            return Err(invalid("Gói Codex CLI vượt quá kích thước đã công bố."));
        }
        let chunk = &buffer[..count];
        digest.update(chunk);
        output.write_all(chunk)?;
        progress.bytes.store(bytes, Ordering::Relaxed);
    }
    if bytes != expected_size
        || !format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected_sha)
    {
        return Err(invalid(
            "Kích thước hoặc checksum của gói Codex CLI không khớp.",
        ));
    }
    output.flush()
}

fn unpack(reader: impl Read, directory: &Path) -> io::Result<()> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    let mut unpacked = 0u64;
    for (index, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = entry.path()?;
        unpacked = unpacked.saturating_add(entry.size());
        if index >= MAX_ENTRIES
            || unpacked > MAX_UNPACKED
            || !(kind.is_file() || kind.is_dir())
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
            || !entry.unpack_in(directory)?
        {
            return Err(invalid(
                "Gói Codex CLI có nội dung hoặc đường dẫn không hợp lệ.",
            ));
        }
    }
    Ok(())
}

fn check_package(directory: &Path, version: &Version) -> io::Result<()> {
    let cli = binary(directory);
    let metadata = fs::read_to_string(directory.join("codex-package.json"))?;
    let metadata: serde_json::Value = serde_json::from_str(&metadata)?;
    if metadata["layoutVersion"] != 1
        || metadata["variant"] != "codex"
        || metadata["target"].as_str() != target()
        || metadata["version"].as_str() != Some(version.to_string().as_str())
    {
        return Err(invalid(
            "Metadata của gói Codex CLI không khớp với bản yêu cầu.",
        ));
    }
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let mut required = vec![
        cli.clone(),
        directory.join(format!("bin/codex-code-mode-host{suffix}")),
        directory.join(format!("codex-path/rg{suffix}")),
    ];
    if metadata.get("execServer").is_some() {
        required.push(directory.join(format!("bin/codex-exec-server{suffix}")));
    }
    if cfg!(windows) {
        required.extend([
            directory.join("codex-resources/codex-command-runner.exe"),
            directory.join("codex-resources/codex-windows-sandbox-setup.exe"),
        ]);
    }
    if required.iter().any(|path| !path.is_file()) {
        return Err(invalid(
            "Gói Codex CLI thiếu tệp thực thi hoặc thành phần hỗ trợ.",
        ));
    }
    #[cfg(unix)]
    for file in &required {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file, fs::Permissions::from_mode(0o755))?;
    }
    let mut command = Command::new(cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let output = command.arg("--version").output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success()
        || stdout.split_whitespace().last() != Some(version.to_string().as_str())
    {
        return Err(invalid(
            "Codex CLI không khởi động được hoặc báo sai phiên bản.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads and runs the official Codex CLI in an isolated directory"]
    fn installs_official_codex_package() {
        let workspace = tempfile::tempdir().unwrap();
        let target = target().expect("supported Codex CLI platform");
        let progress = Progress::default();
        let installed = install_latest_in(workspace.path(), target, &progress).unwrap();
        assert_eq!(installed_in(workspace.path()).unwrap().0, installed);
        assert_eq!(
            install_latest_in(workspace.path(), target, &progress).unwrap(),
            installed
        );
    }

    #[test]
    fn rejects_unsigned_metadata_and_bad_downloads() {
        let release = Release {
            tag_name: "rust-v1.2.3".into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: "codex-package-test.tar.gz".into(),
                size: 3,
                digest: None,
            }],
        };
        assert!(release.package("test").is_err());
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("asset");
        let digest = format!("{:x}", Sha256::digest(b"abc"));
        let progress = Progress::default();
        assert!(download_verified(&b"abc"[..], &file, 3, &digest, &progress).is_ok());
        assert!(download_verified(&b"bad"[..], &file, 3, &digest, &progress).is_err());
        assert!(download_verified(&b"abcd"[..], &file, 3, &digest, &progress).is_err());
    }

    #[test]
    fn chooses_latest_complete_install_and_ignores_staging() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["0.9.0", "0.10.0", ".tmp", "0.11.0"] {
            let base = dir.path().join(name);
            let cli = binary(&base);
            fs::create_dir_all(cli.parent().unwrap()).unwrap();
            if name != "0.11.0" {
                fs::write(cli, "").unwrap();
                fs::write(base.join("codex-package.json"), "{}").unwrap();
            }
        }
        assert_eq!(installed_in(dir.path()).unwrap().0, Version::new(0, 10, 0));
    }
}

use std::{env, fs, io, path::PathBuf, time::{Duration, Instant}};

use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub struct OpenDocuments {
    pub paths: Vec<String>,
    pub active: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Session {
    pub layout: OpenDocuments,
    pub photo: OpenDocuments,
    pub editing_photo: bool,
    #[serde(default)]
    pub show_home: bool,
    pub show_chat: bool,
    pub conversation: Option<String>,
}

#[derive(Deserialize)]
struct Status {
    phase: String,
    generation: u64,
}

pub struct DevReload {
    folder: PathBuf,
    generation: u64,
    status: Option<Status>,
    next_check: Instant,
    pub requested: bool,
    error: Option<String>,
}

impl DevReload {
    pub fn from_env() -> Option<Self> {
        Some(Self {
            folder: env::var_os("TTPQ_DEV_SESSION")?.into(),
            generation: env::var("TTPQ_DEV_GENERATION").ok()?.parse().ok()?,
            status: None,
            next_check: Instant::now(),
            requested: false,
            error: None,
        })
    }

    pub fn restore(&self) -> Option<Session> {
        let path = self.folder.join("restore.json");
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .inspect_err(|error| eprintln!("TTPQ dev: {error}")).ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                eprintln!("TTPQ dev: {error}");
                None
            }
        }
    }

    pub fn complete_request(&mut self, session: Session) -> io::Result<()> {
        let generation = self.ready_generation().ok_or_else(|| io::Error::other("Chưa có bản dev mới."))?;
        let request = serde_json::json!({
            "generation": generation,
            "session": session,
        });
        let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer(file.as_file_mut(), &request)?;
        file.persist(self.folder.join("reload.json"))?;
        Ok(())
    }

    pub fn reject(&mut self, error: impl ToString) {
        self.requested = false;
        self.error = Some(error.to_string());
    }

    fn ready_generation(&self) -> Option<u64> {
        let status = self.status.as_ref()?;
        (status.phase == "ready" && status.generation > self.generation).then_some(status.generation)
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, blocker: Option<&str>) {
        let now = Instant::now();
        if now >= self.next_check {
            self.next_check = now + Duration::from_millis(500);
            self.status = fs::read(self.folder.join("status.json"))
                .ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        }
        ui.ctx().request_repaint_after(self.next_check.saturating_duration_since(now));
        match self.status.as_ref().map(|status| status.phase.as_str()) {
            Some("building") => { ui.spinner(); ui.weak("Dev · Đang biên dịch"); }
            Some("failed") => {
                ui.weak("Dev · Biên dịch lỗi");
                if ui.button("Mở nhật ký").clicked()
                    && let Err(error) = craft_platform::open::open_file(&self.folder.join("build.log"))
                {
                    self.reject(error);
                }
            }
            Some("ready") if self.ready_generation().is_some() => {
                if ui.button("Tải lại bản dev").clicked() {
                    self.error = None;
                    if blocker.is_none() {
                        self.requested = true;
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                if let Some(reason) = blocker {
                    ui.label(reason);
                }
            }
            Some("ready") => { ui.weak("Dev · Đang theo dõi mã"); }
            _ => { ui.weak("Dev · Đang kết nối trình biên dịch"); }
        }
        if let Some(error) = &self.error { ui.weak(error); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_a_reload_request_only_for_a_successful_new_generation() {
        let folder = tempfile::tempdir().unwrap();
        let mut dev = DevReload {
            folder: folder.path().to_owned(),
            generation: 2,
            status: Some(Status { phase: "failed".into(), generation: 3 }),
            next_check: Instant::now(),
            requested: true,
            error: None,
        };
        let session = || Session {
            layout: OpenDocuments { paths: vec!["test.idml".into()], active: Some("test.idml".into()) },
            photo: OpenDocuments::default(),
            editing_photo: false,
            show_home: true,
            show_chat: true,
            conversation: Some("chat-fixture".into()),
        };
        assert!(dev.complete_request(session()).is_err());
        assert!(!folder.path().join("reload.json").exists());

        dev.status = Some(Status { phase: "ready".into(), generation: 3 });
        dev.complete_request(session()).unwrap();
        let bytes = fs::read(folder.path().join("reload.json")).unwrap();
        let request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(request["generation"], 3);
        assert_eq!(request["session"]["layout"]["active"], "test.idml");
        assert_eq!(request["session"]["conversation"], "chat-fixture");
    }
}

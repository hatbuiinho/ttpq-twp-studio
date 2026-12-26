use std::{path::PathBuf, sync::mpsc};

use eframe::egui;
use velopack::{
    UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions,
    sources::{FileSource, GithubSource},
};

const REPO: &str = "https://github.com/hatbuiinho/ttpq-twp-studio";

type Package = (UpdateManager, Box<UpdateInfo>);

enum Event {
    Checked(Result<Option<Package>, String>),
    Downloaded(Result<(), String>),
}

#[derive(Default)]
pub struct Updater {
    open: bool,
    status: String,
    pending: Option<mpsc::Receiver<Event>>,
    package: Option<Package>,
    downloaded: bool,
}

impl Updater {
    pub fn is_open(&self) -> bool {
        self.open || self.pending.is_some()
    }

    pub fn check(&mut self, ctx: &egui::Context) -> Result<(), String> {
        self.open = true;
        if self.pending.is_some() || self.package.is_some() {
            return Ok(());
        }
        self.status = "Đang kiểm tra bản mới…".into();
        let ctx = ctx.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("studio-update-check".into())
            .spawn(move || {
                let _ = send.send(Event::Checked(check_release()));
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.pending = Some(receive);
        Ok(())
    }

    pub fn show(&mut self, ctx: &egui::Context, blocker: Option<String>) {
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(Event::Checked(result)) => {
                    self.pending = None;
                    match result {
                        Ok(Some(package)) => {
                            self.status = format!(
                                "Có bản {} · Đang dùng {}",
                                package.1.TargetFullRelease.Version,
                                package.0.get_current_version()
                            );
                            self.package = Some(package);
                        }
                        Ok(None) => self.status = "Chưa có bản Windows mới hơn.".into(),
                        Err(error) => self.status = error,
                    }
                }
                Ok(Event::Downloaded(result)) => {
                    self.pending = None;
                    self.downloaded = result.is_ok();
                    self.status = result.map_or_else(|error| error, |()| "Đã tải bản mới.".into());
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.status = "Tác vụ cập nhật kết thúc bất ngờ. Hãy thử lại.".into();
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.open {
            return;
        }
        let mut clicked = false;
        let mut close = false;
        let title = "Cập nhật TTPQ Studio";
        let dialog = egui::Modal::new(egui::Id::unique("studio_windows_update")).show(ctx, |ui| {
            crate::studio_style::apply(ui, &designcraft_ui_egui::theme::Tokens::get(ctx));
            crate::studio_style::dialog_header(ui, title, 420.0);
            ui.label(&self.status);
            if self.pending.is_some() {
                ui.spinner();
            }
            if let Some((_, info)) = &self.package {
                let notes = &info.TargetFullRelease.NotesMarkdown;
                if !notes.trim().is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            ui.label(notes);
                        });
                }
            }
            ui.horizontal(|ui| {
                if self.package.is_some() {
                    let label = if self.downloaded {
                        "Cài đặt và mở lại"
                    } else {
                        "Tải bản mới"
                    };
                    clicked = ui
                        .add_enabled(self.pending.is_none(), egui::Button::new(label))
                        .clicked();
                }
                close = ui.button("Đóng").clicked();
            });
        });
        if close || dialog.should_close() {
            self.open = false;
        }
        if !clicked {
            return;
        }
        if self.downloaded {
            if let Some(reason) = blocker {
                self.status = reason;
                return;
            }
            if let Some((manager, info)) = &self.package {
                match manager.wait_exit_then_apply_updates(
                    &info.TargetFullRelease,
                    false,
                    true,
                    [] as [&str; 0],
                ) {
                    Ok(()) => {
                        self.open = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(error) => self.status = format!("Không cài được bản mới. {error}"),
                }
            }
        } else if let Some((manager, info)) = self.package.clone() {
            let (send, receive) = mpsc::channel();
            let repaint = ctx.clone();
            match std::thread::Builder::new()
                .name("studio-update-download".into())
                .spawn(move || {
                    let result = manager
                        .download_updates(&info, None)
                        .map_err(|e| format!("Không tải được bản mới. {e}"));
                    let _ = send.send(Event::Downloaded(result));
                    repaint.request_repaint();
                }) {
                Ok(_) => {
                    self.pending = Some(receive);
                    self.status = "Đang tải bản mới…".into();
                }
                Err(error) => self.status = error.to_string(),
            }
        }
    }
}

fn check_release() -> Result<Option<Package>, String> {
    let options = Some(UpdateOptions {
        MaximumDeltasBeforeFallback: -1,
        ..Default::default()
    });
    let manager = if let Some(path) = std::env::var_os("TTPQ_VELOPACK_TEST_FEED") {
        let path = PathBuf::from(path);
        if !path.is_absolute() || !path.is_dir() {
            return Err("Nguồn kiểm thử phải là một thư mục tuyệt đối.".into());
        }
        UpdateManager::new(FileSource::new(path), options, None)
    } else {
        UpdateManager::new(GithubSource::new(REPO, None, false), options, None)
    }
    .map_err(|e| format!("Cần mở Studio từ bản cài Velopack để cập nhật. {e}"))?;
    match manager
        .check_for_updates()
        .map_err(|e| format!("Không kiểm tra được cập nhật. {e}"))?
    {
        UpdateCheck::UpdateAvailable(info) => {
            let digest = &info.TargetFullRelease.SHA256;
            if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("Bản cập nhật thiếu mã xác minh SHA-256 hợp lệ.".into());
            }
            Ok(Some((manager, info)))
        }
        UpdateCheck::RemoteIsEmpty | UpdateCheck::NoUpdateAvailable => Ok(None),
    }
}

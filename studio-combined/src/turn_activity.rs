use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::icons::Icon;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Activity {
    Sending,
    #[default]
    Working,
    Responding,
    Layout,
    Tool,
    UpdatingFiles,
    GeneratingImage,
    OpeningImage,
    ImageReady,
    Compacting,
    AwaitingApproval,
    Reviewing,
    Approved,
    Denied,
    Stopping,
}

impl Activity {
    pub fn from_item(kind: Option<&str>, server: Option<&str>) -> Self {
        match (kind, server) {
            (Some("imageGeneration"), _) => Self::GeneratingImage,
            (Some("mcpToolCall"), Some("ttpq_designcraft")) => Self::Layout,
            (Some("mcpToolCall" | "commandExecution" | "dynamicToolCall" | "webSearch"), _) => Self::Tool,
            (Some("fileChange"), _) => Self::UpdatingFiles,
            (Some("agentMessage"), _) => Self::Responding,
            (Some("contextCompaction"), _) => Self::Compacting,
            _ => Self::Working,
        }
    }

    pub fn with_images<'a>(self, images: impl Iterator<Item = &'a ImageProgress>) -> Self {
        if matches!(self, Self::AwaitingApproval | Self::Reviewing | Self::Stopping) { return self; }
        let mut opening = false;
        let mut ready = false;
        for progress in images {
            match progress {
                ImageProgress::Running(_) => return Self::GeneratingImage,
                ImageProgress::Preparing(_) => opening = true,
                ImageProgress::Ready => ready = true,
                _ => {}
            }
        }
        if opening { Self::OpeningImage }
        else if ready && self == Self::Working { Self::ImageReady }
        else { self }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Sending => "Đang gửi yêu cầu…",
            Self::Working => "Codex đang xử lý…",
            Self::Responding => "Đang viết phản hồi…",
            Self::Layout => "Đang gọi DesignCraft…",
            Self::Tool => "Đang dùng công cụ…",
            Self::UpdatingFiles => "Đang cập nhật tệp…",
            Self::GeneratingImage => "Đang tạo ảnh…",
            Self::OpeningImage => "Đang mở ảnh…",
            Self::ImageReady => "Ảnh đã sẵn sàng · Đang hoàn tất…",
            Self::Compacting => "Đang nén ngữ cảnh…",
            Self::AwaitingApproval => "Đang chờ duyệt…",
            Self::Reviewing => "Codex đang duyệt thao tác…",
            Self::Approved => "Codex đã duyệt thao tác.",
            Self::Denied => "Codex đã từ chối thao tác.",
            Self::Stopping => "Đang dừng…",
        }
    }

    pub fn show(self, ui: &mut egui::Ui, tint: egui::Color32) {
        let animated = !matches!(self, Self::AwaitingApproval | Self::Approved | Self::Denied | Self::Stopping);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
            if ui.is_rect_visible(rect) {
                let time = ui.input(|input| input.time);
                if self == Self::Working {
                    let icons = [Icon::Temple, Icon::Lotus, Icon::Book, Icon::DharmaWheel];
                    let position = (time / 3.0) % icons.len() as f64;
                    let index = position.floor() as usize;
                    let fade = ((position.fract() - 0.84) / 0.16).clamp(0.0, 1.0) as f32;
                    let glyph = rect.shrink(1.0);
                    icons[index].paint(ui.painter(), glyph, tint.gamma_multiply(1.0 - fade));
                    if fade > 0.0 {
                        icons[(index + 1) % icons.len()].paint(ui.painter(), glyph, tint.gamma_multiply(fade));
                    }
                    let delay = if fade > 0.0 { 40 } else { ((0.84 - position.fract()) * 3000.0) as u64 + 1 };
                    ui.ctx().request_repaint_after(Duration::from_millis(delay));
                } else {
                    let icon = match self {
                        Self::Sending => Icon::Send,
                        Self::Responding => Icon::Book,
                        Self::Layout => Icon::Layout,
                        Self::Tool => Icon::Open,
                        Self::UpdatingFiles => Icon::File,
                        Self::GeneratingImage | Self::OpeningImage | Self::ImageReady => Icon::Photo,
                        Self::Compacting => Icon::DharmaWheel,
                        Self::Stopping => Icon::Stop,
                        _ => Icon::Shield,
                    };
                    let inset = if animated { 1.0 + (time * 3.4).sin() as f32 * 0.8 } else { 1.0 };
                    icon.paint(ui.painter(), rect.shrink(inset), tint);
                    if animated { ui.ctx().request_repaint_after(Duration::from_millis(40)); }
                }
            }
            ui.add(egui::Label::new(self.label()).truncate()).on_hover_text(self.label());
        });
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct ImageTiming {
    received_ms: u64,
    ready_ms: u64,
}

impl ImageTiming {
    pub fn new(turn_started: Instant, received: Instant) -> Self {
        let millis = |elapsed: Duration| elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
        Self {
            received_ms: millis(received.saturating_duration_since(turn_started)),
            ready_ms: millis(turn_started.elapsed()),
        }
    }

    pub fn show(self, ui: &mut egui::Ui) {
        let ready = clock(Duration::from_millis(self.ready_ms));
        let received = clock(Duration::from_millis(self.received_ms));
        let prepare_seconds = self.ready_ms.saturating_sub(self.received_ms) as f64 / 1000.0;
        ui.small(format!("Ảnh đã sẵn sàng sau {ready}"))
            .on_hover_text(format!("Nhận kết quả từ Codex sau {received} · Studio chuẩn bị ảnh trong {prepare_seconds:.2} giây"));
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Summary {
    elapsed_ms: u64,
    end: End,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
enum End {
    Completed,
    Interrupted,
    Failed,
}

impl Summary {
    pub fn new(elapsed: Duration, status: &str) -> Self {
        let end = match status {
            "completed" => End::Completed,
            "interrupted" | "cancelled" => End::Interrupted,
            _ => End::Failed,
        };
        Self { elapsed_ms: elapsed.as_millis().min(u64::MAX as u128) as u64, end }
    }

    pub fn interrupted(&self) -> bool { matches!(self.end, End::Interrupted) }

    pub fn label(&self) -> String {
        let status = match self.end {
            End::Completed => "Hoàn tất",
            End::Interrupted => "Đã dừng",
            End::Failed => "Gặp lỗi",
        };
        format!("{} · {status}", clock(Duration::from_millis(self.elapsed_ms)))
    }
}

pub fn clock(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let minutes = seconds / 60;
    if minutes >= 60 {
        format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds % 60)
    } else {
        format!("{minutes:02}:{:02}", seconds % 60)
    }
}

pub enum ImageProgress {
    Running(Instant),
    Preparing(Instant),
    Ready,
    Stopped,
    Failed,
    Missing,
}

impl ImageProgress {
    pub fn estimated(elapsed: Duration) -> u32 {
        (elapsed.as_secs().min(45) * 100 / 45).min(99) as u32
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        let (label, percent) = match self {
            Self::Running(started) | Self::Preparing(started) => {
                let elapsed = started.elapsed();
                let label = if matches!(self, Self::Preparing(_)) {
                    "Đang mở ảnh…"
                } else if elapsed.as_secs() >= 45 {
                    "Đang chờ ảnh trả về…"
                } else {
                    "Đang tạo ảnh…"
                };
                (format!("{label} · {} · Ước tính", clock(elapsed)), Some(Self::estimated(elapsed)))
            }
            Self::Ready => ("Ảnh đã sẵn sàng".to_owned(), Some(100)),
            Self::Stopped => ("Đã dừng tạo ảnh".to_owned(), None),
            Self::Failed => ("Tạo ảnh gặp lỗi".to_owned(), None),
            Self::Missing => ("Chưa nhận được ảnh".to_owned(), None),
        };
        ui.small(label);
        if let Some(percent) = percent {
            ui.add(egui::ProgressBar::new(percent as f32 / 100.0)
                .desired_width(ui.available_width()).text(format!("{percent}%")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_caps_at_ninety_nine_until_a_file_is_present() {
        for (seconds, expected) in [(0,0), (1,2), (44,97), (45,99), (240,99)] {
            assert_eq!(ImageProgress::estimated(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn status_and_elapsed_round_trip_for_history() {
        let timing = Summary::new(Duration::from_secs(65), "interrupted");
        let saved: Summary = serde_json::from_str(&serde_json::to_string(&timing).unwrap()).unwrap();
        assert_eq!(saved.label(), "01:05 · Đã dừng");
        assert!(saved.interrupted());
    }
}

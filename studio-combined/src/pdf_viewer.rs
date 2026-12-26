use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use eframe::egui;
use hayro::{RenderCache, RenderSettings, hayro_interpret::InterpreterSettings, hayro_syntax::Pdf};

use crate::studio_style as style;

const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const PAGE_GAP: f32 = 20.0;
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 2.5;
const THUMBNAIL_ROW: f32 = 106.0;

#[derive(Clone, Copy, Debug)]
enum RenderSize {
    Full,
    Thumbnail,
}

impl RenderSize {
    fn max_side(self) -> f32 {
        match self {
            Self::Full => 2200.0,
            Self::Thumbnail => 256.0,
        }
    }
}

enum RenderEvent {
    Opened(Vec<egui::Vec2>),
    OpenFailed(String),
    Page(usize, RenderSize, Result<egui::ColorImage, String>),
}

struct PageLayout {
    pages: Vec<egui::Rect>,
    extent: egui::Vec2,
}

impl PageLayout {
    fn new(sizes: &[egui::Vec2], viewport: egui::Vec2, zoom: f32) -> Self {
        let fit = (viewport - egui::vec2(40.0, 60.0)).max(egui::Vec2::splat(1.0));
        let mut width = viewport.x;
        let mut top = PAGE_GAP;
        let mut pages = Vec::with_capacity(sizes.len());
        for &size in sizes {
            // Use one scale for both axes, including pages with a different orientation.
            let scale = (fit.x / size.x).min(fit.y / size.y);
            let size = (size * scale * zoom).max(egui::Vec2::splat(1.0));
            width = width.max(size.x + 2.0 * PAGE_GAP);
            pages.push(egui::Rect::from_min_size(egui::pos2(0.0, top), size));
            top += size.y + PAGE_GAP;
        }
        for rect in &mut pages {
            *rect = rect.translate(egui::vec2((width - rect.width()) / 2.0, 0.0));
        }
        // Leave room to align the final page at the top, even when zoomed out.
        top = top.max(pages.last().map_or(0.0, |rect| rect.top() - PAGE_GAP + viewport.y));
        Self { pages, extent: egui::vec2(width, top) }
    }

    fn page_at(&self, y: f32) -> usize {
        self.pages
            .partition_point(|rect| rect.bottom() + PAGE_GAP / 2.0 < y)
            .min(self.pages.len() - 1)
    }

    fn visible(&self, viewport: egui::Rect) -> std::ops::Range<usize> {
        let start = self.pages.partition_point(|rect| rect.bottom() < viewport.top());
        let end = self.pages.partition_point(|rect| rect.top() <= viewport.bottom());
        start..end
    }
}

pub struct Viewer {
    name: String,
    path: PathBuf,
    page: usize,
    zoom: f32,
    sizes: Vec<egui::Vec2>,
    viewport: Option<egui::Rect>,
    gesture_area: Option<egui::Rect>,
    layout: Option<PageLayout>,
    layout_size: egui::Vec2,
    render: mpsc::Sender<(usize, RenderSize)>,
    results: mpsc::Receiver<RenderEvent>,
    textures: HashMap<usize, egui::TextureHandle>,
    thumbnails: HashMap<usize, egui::TextureHandle>,
    thumbnail_errors: HashMap<usize, String>,
    show_thumbnails: bool,
    thumbnail_scroll_started: bool,
    page_errors: HashMap<usize, String>,
    pending: bool,
    error: Option<String>,
}

impl Viewer {
    pub fn open(path: PathBuf, ctx: &egui::Context) -> Self {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let (render, requests) = mpsc::channel();
        let (results, receive) = mpsc::channel();
        let repaint = ctx.clone();
        let source = path.clone();
        thread::spawn(move || {
            let send = |event| {
                let delivered = results.send(event).is_ok();
                repaint.request_repaint();
                delivered
            };
            let pdf = match load(&source) {
                Ok(pdf) => pdf,
                Err(error) => {
                    send(RenderEvent::OpenFailed(error));
                    return;
                }
            };
            if pdf.pages().is_empty() {
                send(RenderEvent::OpenFailed("Tệp PDF không có trang.".into()));
                return;
            }
            let sizes = pdf.pages().iter().map(|page| {
                let (width, height) = page.render_dimensions();
                if valid_size(width, height) {
                    egui::vec2(width, height)
                } else {
                    egui::vec2(612.0, 792.0)
                }
            }).collect();
            if !send(RenderEvent::Opened(sizes)) {
                return;
            }
            let cache = RenderCache::new();
            while let Ok((page, size)) = requests.recv() {
                if !send(RenderEvent::Page(page, size, render_page(&pdf, &cache, page, size))) {
                    break;
                }
            }
        });
        Self {
            name,
            path,
            page: 0,
            zoom: 1.0,
            sizes: Vec::new(),
            viewport: None,
            gesture_area: None,
            layout: None,
            layout_size: egui::Vec2::ZERO,
            render,
            results: receive,
            textures: HashMap::new(),
            thumbnails: HashMap::new(),
            thumbnail_errors: HashMap::new(),
            show_thumbnails: true,
            thumbnail_scroll_started: false,
            page_errors: HashMap::new(),
            pending: false,
            error: None,
        }
    }

    pub(crate) fn handle_wheel(&self, ctx: &egui::Context, events: &mut [egui::Event]) {
        let pointer = events.iter().rev().find_map(|event| match event {
            egui::Event::PointerMoved(pos) => Some(Some(*pos)),
            egui::Event::PointerGone => Some(None),
            _ => None,
        }).unwrap_or_else(|| ctx.input(|input| input.pointer.hover_pos()));
        if self.gesture_area.zip(pointer).is_some_and(|(area, pointer)| area.contains(pointer)) {
            crate::image_preview::normalize_control_wheel(events);
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        match self.results.try_recv() {
            Ok(RenderEvent::Opened(sizes)) => self.sizes = sizes,
            Ok(RenderEvent::OpenFailed(error)) => self.error = Some(error),
            Ok(RenderEvent::Page(page, size, result)) => {
                self.pending = false;
                let (textures, errors) = match size {
                    RenderSize::Full => (&mut self.textures, &mut self.page_errors),
                    RenderSize::Thumbnail => (&mut self.thumbnails, &mut self.thumbnail_errors),
                };
                match result {
                    Ok(image) => {
                        textures.insert(page, ui.ctx().load_texture(
                            format!("PDF page {} {size:?}", page + 1), image, egui::TextureOptions::LINEAR,
                        ));
                    }
                    Err(error) => { errors.insert(page, error); }
                }
            }
            Err(mpsc::TryRecvError::Disconnected) if self.error.is_none() => {
                self.error = Some("Trình đọc PDF đã dừng.".into());
            }
            Err(_) => {}
        }

        let mut close = false;
        let theme = designcraft_ui_egui::theme::Tokens::get(ui.ctx());
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme.pasteboard)).show(ui, |ui| {
            style::apply(ui, &theme);
            let old_zoom = self.zoom;
            let jump = egui::Frame::new().fill(theme.app_bar)
                .inner_margin(egui::Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let mut jump = None;
                    ui.horizontal_wrapped(|ui| {
                        close = ui.add(egui::Button::new("‹").frame(false))
                            .on_hover_text("Đóng PDF").clicked();
                        ui.label(egui::RichText::new(&self.name).strong());
                        ui.separator();
                        jump = self.toolbar(ui);
                        if ui.toggle_value(&mut self.show_thumbnails, "Hình thu nhỏ").changed() {
                            self.thumbnail_scroll_started = false;
                        }
                    });
                    jump
                }).inner;
            if self.sizes.is_empty() || self.error.is_some() {
                ui.vertical_centered(|ui| {
                    ui.add_space(14.0);
                    if let Some(error) = &self.error {
                        ui.label(error);
                            if ui.button("Mở bằng ứng dụng mặc định").clicked() {
                                crate::media::open_external(&self.path);
                            }
                    } else {
                        ui.spinner();
                        ui.weak("Đang mở PDF…");
                    }
                });
            } else {
                let (thumbnail_jump, thumbnails) = if self.show_thumbnails {
                    egui::Panel::left("pdf_thumbnails")
                        .resizable(false)
                        .exact_size(122.0)
                        .frame(egui::Frame::new().fill(theme.panel).inner_margin(6))
                        .show(ui, |ui| self.show_thumbnail_list(ui, &theme, jump.unwrap_or(self.page)))
                        .inner
                } else {
                    (None, 0..0)
                };
                let visible = self.show_pages(ui, thumbnail_jump.or(jump), self.zoom != old_zoom);
                self.request_render(visible, thumbnails);
            }
        });
        close
    }

    fn show_thumbnail_list(
        &mut self,
        ui: &mut egui::Ui,
        theme: &designcraft_ui_egui::theme::Tokens,
        selected: usize,
    ) -> (Option<usize>, std::ops::Range<usize>) {
        let mut area = egui::ScrollArea::vertical().id_salt("page_thumbnails").auto_shrink([false, false]);
        if !self.thumbnail_scroll_started {
            let stride = THUMBNAIL_ROW + ui.spacing().item_spacing.y;
            let offset = stride * selected as f32;
            let max_offset = stride * self.sizes.len() as f32 - ui.available_height();
            area = area.vertical_scroll_offset(offset.min(max_offset.max(0.0)));
            self.thumbnail_scroll_started = true;
        }
        area.show_rows(ui, THUMBNAIL_ROW, self.sizes.len(), |ui, rows| {
            let mut jump = None;
            for page in rows.clone() {
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().max(88.0), THUMBNAIL_ROW),
                    egui::Sense::click(),
                );
                let response = response.on_hover_text(format!("Đến trang {}", page + 1))
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    jump = Some(page);
                }
                if page == selected || response.hovered() {
                    let fill = if page == selected { theme.row_selected } else { theme.hover };
                    ui.painter().rect_filled(rect, theme.radius, fill);
                }
                let bounds = egui::vec2((rect.width() - 12.0).max(1.0), THUMBNAIL_ROW - 28.0);
                let size = self.sizes[page];
                let scale = (bounds.x / size.x).min(bounds.y / size.y);
                let preview = egui::Rect::from_center_size(
                    egui::pos2(rect.center().x, rect.top() + 45.0), (size * scale).max(egui::Vec2::splat(1.0)),
                );
                ui.painter().rect_filled(preview, 0, theme.input);
                if let Some(texture) = self.thumbnails.get(&page) {
                    ui.painter().image(texture.id(), preview,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                } else if self.thumbnail_errors.contains_key(&page) {
                    ui.painter().text(preview.center(), egui::Align2::CENTER_CENTER, "—",
                        egui::FontId::proportional(12.0), theme.text_dim);
                }
                ui.painter().text(egui::pos2(rect.center().x, rect.bottom() - 13.0),
                    egui::Align2::CENTER_CENTER, (page + 1).to_string(),
                    egui::FontId::proportional(12.0), theme.text);
            }
            (jump, rows)
        }).inner
    }

    fn show_pages(
        &mut self, ui: &mut egui::Ui, jump: Option<usize>, zoom_changed: bool,
    ) -> std::ops::Range<usize> {
        let room = ui.available_rect_before_wrap();
        let size = room.size();
        let gesture_area = room.intersect(ui.clip_rect());
        self.gesture_area = Some(gesture_area);
        let anchor = if ui.rect_contains_pointer(gesture_area) {
            ui.input(|input| {
                let factor = input.zoom_delta();
                let pointer = input.pointer.hover_pos()?;
                (factor.is_finite() && factor > 0.0 && factor != 1.0)
                    .then_some((pointer - room.min, factor))
            })
        } else {
            None
        };
        let next_zoom = anchor.map_or(self.zoom, |(_, factor)| (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM));
        let gesture_zoom_changed = next_zoom != self.zoom;
        if gesture_zoom_changed { ui.ctx().request_repaint(); }
        let zoom_changed = zoom_changed || gesture_zoom_changed;
        self.zoom = next_zoom;
        let mut area = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .content_margin(0)
            .id_salt("pdf-continuous");

        if self.layout.is_none() || size != self.layout_size || zoom_changed {
            let next = PageLayout::new(&self.sizes, size, self.zoom);
            if let Some((old, viewport)) = self.layout.as_ref().zip(self.viewport) {
                let offset = if let Some((pointer, _)) = anchor {
                    let before = viewport.min + pointer;
                    let page = old.page_at(before.y);
                    let previous = old.pages[page];
                    let fraction = (before - previous.min) / previous.size();
                    next.pages[page].min.to_vec2() + fraction * next.pages[page].size() - pointer
                } else {
                    let y = viewport.top() + PAGE_GAP;
                    let page = old.page_at(y);
                    let old_rect = old.pages[page];
                    let fraction = (y - old_rect.top()) / old_rect.height();
                    egui::vec2((next.extent.x - viewport.width()) / 2.0,
                        next.pages[page].top() + fraction * next.pages[page].height() - PAGE_GAP)
                };
                let limit = (next.extent - viewport.size()).max(egui::Vec2::ZERO);
                let offset = offset.max(egui::Vec2::ZERO).min(limit);
                area = area.vertical_scroll_offset(offset.y).horizontal_scroll_offset(offset.x);
            } else {
                area = area.horizontal_scroll_offset(0.0).vertical_scroll_offset(0.0);
            }
            self.layout = Some(next);
            self.layout_size = size;
        }

        let layout = self.layout.as_ref().expect("PDF page layout");
        if let Some(page) = jump {
            let height = self.viewport.map_or(size.y, |viewport| viewport.height());
            let y = layout.pages[page].top() - PAGE_GAP;
            area = area.vertical_scroll_offset(y.clamp(0.0, (layout.extent.y - height).max(0.0)));
        }

        let output = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.cursor().min.to_vec2();
            ui.allocate_space(layout.extent);
            let visible = layout.visible(viewport);
            for page in visible.clone() {
                let rect = layout.pages[page].translate(origin);
                ui.painter().rect_filled(rect, 0, egui::Color32::WHITE);
                if let Some(texture) = self.textures.get(&page) {
                    ui.painter().image(texture.id(), rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                } else if let Some(error) = self.page_errors.get(&page) {
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, error,
                        egui::FontId::proportional(14.0), egui::Color32::DARK_GRAY);
                } else {
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "Đang tải trang…",
                        egui::FontId::proportional(14.0), egui::Color32::DARK_GRAY);
                }
            }
            (viewport, visible)
        });
        let (viewport, visible) = output.inner;
        let current = layout.page_at(viewport.top() + PAGE_GAP);
        if self.page != current {
            self.page = current;
            ui.ctx().request_repaint();
        }
        self.viewport = Some(viewport);

        visible
    }

    fn request_render(&mut self, mut visible: std::ops::Range<usize>, mut thumbnails: std::ops::Range<usize>) {
        let mut preload = visible.start.saturating_sub(1)..(visible.end + 1).min(self.sizes.len());
        self.textures.retain(|page, _| preload.contains(page));
        self.thumbnails.retain(|page, _| thumbnails.contains(page));
        if self.pending {
            return;
        }

        // Keep one page in flight so a fast scroll never queues obsolete work.
        let full = |page: &usize| !self.textures.contains_key(page) && !self.page_errors.contains_key(page);
        let thumbnail = |page: &usize| !self.thumbnails.contains_key(page) && !self.thumbnail_errors.contains_key(page);
        let next = visible.find(full).map(|page| (page, RenderSize::Full))
            .or_else(|| {
                thumbnails.find(thumbnail).map(|page| (page, RenderSize::Thumbnail))
            })
            .or_else(|| preload.find(full).map(|page| (page, RenderSize::Full)));
        if let Some(request) = next {
            self.pending = self.render.send(request).is_ok();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        ui.horizontal(|ui| {
            let count = self.sizes.len();
            let mut page = self.page + 1;
            ui.add_enabled_ui(count > 0, |ui| {
                if ui.add_enabled(page > 1, egui::Button::new("‹")).on_hover_text("Trang trước").clicked() { page -= 1; }
                ui.add(egui::DragValue::new(&mut page).range(1..=count.max(1)));
                ui.weak(format!("/ {count}"));
                if ui.add_enabled(page < count, egui::Button::new("›")).on_hover_text("Trang sau").clicked() { page += 1; }
            });
            ui.separator();
            if ui.add_enabled(self.zoom > MIN_ZOOM, egui::Button::new("−")).on_hover_text("Thu nhỏ").clicked() {
                self.zoom = (self.zoom - 0.25).max(MIN_ZOOM);
            }
            ui.label(format!("{:.0}%", self.zoom * 100.0))
                .on_hover_text("Chụm hoặc tách hai ngón trên trackpad, hoặc Ctrl + cuộn chuột trên trang.");
            if ui.add_enabled(self.zoom < MAX_ZOOM, egui::Button::new("+")).on_hover_text("Phóng to").clicked() {
                self.zoom = (self.zoom + 0.25).min(MAX_ZOOM);
            }
            if ui.button("Vừa khung").clicked() { self.zoom = 1.0; }
            (page != self.page + 1).then_some(page - 1)
        }).inner
    }
}

fn valid_size(width: f32, height: f32) -> bool {
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}

pub(crate) fn load(path: &Path) -> Result<Pdf, String> {
    let file = File::open(path).map_err(|error| format!("Không mở được PDF: {error}"))?;
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data).map_err(|error| error.to_string())?;
    if data.len() as u64 > MAX_FILE_BYTES { return Err("PDF vượt quá giới hạn 256 MiB của trình xem.".into()); }
    Pdf::new(data).map_err(|error| format!("Không đọc được PDF: {error:?}"))
}

fn render_page<'a>(
    pdf: &'a Pdf, cache: &RenderCache<'a>, page: usize, size: RenderSize,
) -> Result<egui::ColorImage, String> {
    let page = pdf.pages().get(page).ok_or("PDF không có trang được yêu cầu.")?;
    let (width, height) = page.render_dimensions();
    let longest = width.max(height);
    if !valid_size(width, height) {
        return Err("Kích thước trang PDF không hợp lệ.".into());
    }
    let scale = (size.max_side() / longest).min(4.0);
    if width * scale < 1.0 || height * scale < 1.0 {
        return Err("Kích thước trang PDF quá nhỏ để hiển thị.".into());
    }
    let settings = RenderSettings { x_scale:scale, y_scale:scale, ..RenderSettings::default() };
    let pixmap = hayro::render(page, cache, &InterpreterSettings::default(), &settings);
    let rgba = pixmap.data_as_u8_slice();
    let white: Vec<_> = rgba.chunks_exact(4).flat_map(|p| {
        let white = 255 - p[3];
        [p[0].saturating_add(white),p[1].saturating_add(white),p[2].saturating_add(white),255]
    }).collect();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [usize::from(pixmap.width()),usize::from(pixmap.height())], &white,
    ))
}

pub(crate) fn first_page_thumbnail(path: &Path) -> Result<egui::ColorImage, String> {
    let pdf = load(path)?;
    let cache = RenderCache::new();
    render_page(&pdf, &cache, 0, RenderSize::Thumbnail)
}

pub fn smoke(path: &Path) -> Result<(), String> {
    let pdf = load(path)?;
    let cache = RenderCache::new();
    let count = pdf.pages().len();
    let first = render_page(&pdf, &cache, 0, RenderSize::Full)?;
    let second = render_page(&pdf, &cache, 1, RenderSize::Full)?;
    if count < 2 || first.pixels == second.pixels || first.pixels.iter().all(|p| *p == egui::Color32::WHITE) {
        return Err("Hai trang thử không hiển thị nội dung riêng.".into());
    }
    let thumbnail = render_page(&pdf, &cache, 0, RenderSize::Thumbnail)?;
    if thumbnail.size.into_iter().max().unwrap_or(0) > RenderSize::Thumbnail.max_side() as usize
        || thumbnail.pixels.iter().all(|pixel| *pixel == egui::Color32::WHITE)
    {
        return Err("Không tạo được hình thu nhỏ cho trang đầu.".into());
    }
    println!("PASS: {count} PDF pages; pages 1 and 2 and a thumbnail rendered.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinch_and_control_wheel_zoom_around_the_pointer() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::open(PathBuf::from(""), &ctx);
        viewer.sizes = vec![egui::vec2(900.0, 1100.0); 4];
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(740.0, 580.0));
        let frame = |viewer: &mut Viewer, mut events: Vec<egui::Event>| {
            viewer.handle_wheel(&ctx, &mut events);
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ui| { viewer.show_pages(ui, None, false); }).textures_delta.clear();
        };
        frame(&mut viewer, vec![]);
        let pointer = egui::pos2(365.0, 280.0);
        let position_on_page = |viewer: &Viewer| {
            let layout = viewer.layout.as_ref().unwrap();
            let point = viewer.viewport.unwrap().min + (pointer - viewer.gesture_area.unwrap().min);
            let page = layout.pages[layout.page_at(point.y)];
            (point - page.min) / page.size()
        };
        let before = position_on_page(&viewer);
        frame(&mut viewer, vec![egui::Event::PointerMoved(pointer), egui::Event::Zoom(1.7)]);
        assert!((viewer.zoom - 1.7).abs() < 0.001);
        assert!((before - position_on_page(&viewer)).length() < 0.025);

        let wheel = |modifiers| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        };
        frame(&mut viewer, vec![wheel(egui::Modifiers::CTRL)]);
        let zoomed_out = viewer.zoom;
        assert!(zoomed_out < 1.7 && zoomed_out > 1.0);
        frame(&mut viewer, vec![wheel(egui::Modifiers::NONE)]);
        assert_eq!(viewer.zoom, zoomed_out);
    }

    #[test]
    fn wheel_and_page_navigation_share_the_continuous_viewport() {
        let ctx = egui::Context::default();
        let mut viewer = Viewer::open(PathBuf::from(""), &ctx);
        viewer.sizes = vec![
            egui::vec2(1200.0, 650.0),
            egui::vec2(600.0, 900.0),
            egui::vec2(1200.0, 600.0),
            egui::vec2(1200.0, 800.0),
        ];
        let mut time = 0.0;
        let mut frame = |viewer: &mut Viewer, jump, zoom_changed, events| {
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(740.0, 580.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| { viewer.show_pages(ui, jump, zoom_changed); }).textures_delta.clear();
            viewer.page
        };

        assert_eq!(frame(&mut viewer, None, false, vec![]), 0);
        let visible = viewer.layout.as_ref().unwrap().visible(viewer.viewport.unwrap());
        assert_eq!(visible, 0..2);

        frame(&mut viewer, None, false, vec![
            egui::Event::PointerMoved(egui::pos2(100.0, 100.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -550.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        for _ in 0..5 {
            frame(&mut viewer, None, false, vec![]);
        }
        assert_eq!(viewer.page, 1);

        viewer.zoom = 0.5;
        assert_eq!(frame(&mut viewer, None, true, vec![]), 1);
        assert_eq!(frame(&mut viewer, Some(3), false, vec![]), 3);
        assert_eq!(frame(&mut viewer, Some(2), false, vec![]), 2);
        assert_eq!(frame(&mut viewer, Some(0), false, vec![]), 0);
    }
}

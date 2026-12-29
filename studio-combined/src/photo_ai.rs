use std::{
    path::PathBuf,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

mod bar;
mod codex;
mod copy;
mod panel;
mod pixels;
mod references;
mod review;
mod styles;
mod upscale;

use codex::Codex;
use pixels::{
    byte, composite, decode_image, decode_png, edit_crop, finish_patch, frame_dimensions,
    generate_edit, generate_new, limit_size, make_layer, rewrite_prompt, selection_bounds,
};

pub use copy::{Snapshot, Source, Sources, snapshot, sources};
pub use references::View;

use eframe::egui;
use photocraft_color::PixelFormat;
use photocraft_engine::doc::{DocId, Document, Layer};
use photocraft_ui_egui::PhotocraftApp;

type Result<T> = std::result::Result<T, String>;
const MAX_PIXELS: u64 = 16_000_000;
const MAX_IMAGE_BYTES: u64 = 48 * 1024 * 1024;
const PROMPT_LIMIT: usize = 1500;
const CHANGED: &str =
    "Ảnh gốc đã thay đổi trong lúc xử lý. Kết quả nằm ở layer trên cùng, hãy kiểm tra chỗ ghép.";

/// The size of a document's selection, for as long as the document stays as it is.
type SelectionSize = (Weak<Document>, Option<(u32, u32)>);

#[derive(Default)]
pub struct Editor {
    /// On a narrow canvas: PhotoCraft's own selection controls show in place of the prompt.
    native_tools: bool,
    /// Where the panel last stood on screen.
    panel_rect: Option<egui::Rect>,
    footer_height: f32,
    selection: Option<SelectionSize>,
    prompt: String,
    mode: Mode,
    finish: Finish,
    variants: usize,
    quality: upscale::Quality,
    tile_plan: Option<(Weak<Document>, upscale::Quality, Result<upscale::Plan>)>,
    next_task: u64,
    jobs: Vec<Job>,
    completed: Vec<Completed>,
    rerun: Option<Request>,
    status: String,
    /// `status` reports an error.
    failed: bool,
    references: references::Panel,
    aspect: Aspect,
    settings: Option<Preferences>,
    preferences_dirty: bool,
    /// The style being written in the panel.
    style_draft: Option<styles::Draft>,
    /// The panel asks whether to delete the picked style.
    style_delete: bool,
    optimize: Option<Optimization>,
    /// A picture to open in Studio's viewer.
    view: Option<references::View>,
    copier: crate::clipboard::Copier,
    /// What `copier` works on, as the note says it.
    copied: &'static str,
    note: Option<copy::Note>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Edit,
    Fill,
    New,
    Upscale,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Edit => "Sửa vùng chọn",
            Self::Fill => "Điền vùng trống",
            Self::New => "Tạo ảnh mới",
            Self::Upscale => "Upscale",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Self::Edit | Self::New => "Tạo ảnh",
            Self::Fill => self.label(),
            Self::Upscale => "Chạy Upscale",
        }
    }
}

#[derive(Clone, Copy)]
struct Finish {
    feather: bool,
    match_color: bool,
    align: bool,
    sharpness: bool,
    grain: bool,
}

impl Default for Finish {
    fn default() -> Self {
        Self {
            feather: true,
            match_color: true,
            align: true,
            sharpness: true,
            grain: false,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Aspect {
    #[default]
    Auto,
    Square,
    Portrait,
    Landscape,
    Document,
}

impl Aspect {
    const ALL: [Self; 5] = [
        Self::Auto,
        Self::Square,
        Self::Portrait,
        Self::Landscape,
        Self::Document,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Tự động",
            Self::Square => "Vuông",
            Self::Portrait => "Dọc",
            Self::Landscape => "Ngang",
            Self::Document => "Theo canvas",
        }
    }

    fn dimensions(self, doc: &Document) -> Option<(u32, u32)> {
        match self {
            Self::Auto => None,
            Self::Square => Some((1, 1)),
            Self::Portrait => Some((2, 3)),
            Self::Landscape => Some((3, 2)),
            Self::Document => Some((doc.bounds().width(), doc.bounds().height())),
        }
    }
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Preferences {
    profile_folder: Option<PathBuf>,
    recent: Vec<String>,
    use_style: bool,
    /// The one unnamed style of earlier versions. Reading turns it into a saved style.
    #[serde(skip_serializing_if = "String::is_empty")]
    style: String,
    styles: styles::Styles,
}

impl Preferences {
    fn path() -> Option<PathBuf> {
        crate::settings::studio_data_dir().map(|dir| dir.join("photo-ai.json"))
    }

    fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| Self::parse(&bytes).ok())
            .unwrap_or_default()
    }

    fn parse(bytes: &[u8]) -> serde_json::Result<Self> {
        let mut read: Self = serde_json::from_slice(bytes)?;
        read.styles.adopt(&std::mem::take(&mut read.style));
        Ok(read)
    }

    fn save(&self) -> Result<()> {
        let Some(path) = Self::path() else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        let bytes = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        designcraft_engine::atomic::write_atomic(&path, &bytes).map_err(|error| error.to_string())
    }

    fn remember(&mut self, prompt: &str) {
        if prompt.is_empty() {
            return;
        }
        self.recent.retain(|previous| previous != prompt);
        self.recent.insert(0, prompt.to_owned());
        self.recent.truncate(8);
    }

    fn styled(&self, prompt: &str) -> String {
        if !self.use_style {
            return prompt.to_owned();
        }
        let style = self.styles.text();
        format!("{prompt}\nStyle guidance where compatible with the request: {style}")
    }
}

struct Optimization {
    prompt: String,
    cancel: Arc<AtomicBool>,
    receive: mpsc::Receiver<Result<String>>,
}

impl Drop for Optimization {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct Target {
    baseline: Arc<Document>,
    serial: u64,
}

impl Target {
    fn id(&self) -> DocId {
        self.baseline.id
    }

    fn matches_geometry(&self, doc: &Document) -> bool {
        self.baseline.size == doc.size
            && self.baseline.mode == doc.mode
            && self.baseline.depth == doc.depth
            && self.baseline.icc_profile == doc.icc_profile
    }

    fn matches(&self, doc: &Document) -> bool {
        self.matches_geometry(doc) && self.baseline.layers == doc.layers
    }
}

#[derive(Clone)]
struct Request {
    target: Target,
    source: Arc<Document>,
    prompt: String,
    instruction: String,
    mode: Mode,
    finish: Finish,
    aspect: Aspect,
    refs: Vec<references::Input>,
    count: usize,
    plan: Option<upscale::Plan>,
    id: u64,
}

impl Request {
    fn units(&self) -> usize {
        self.plan
            .as_ref()
            .map_or(self.count, |plan| plan.tiles.len())
    }

    fn title(&self) -> String {
        if self.prompt.is_empty() {
            self.mode.label().into()
        } else {
            self.prompt.clone()
        }
    }
}

struct Job {
    request: Request,
    work: Option<Running>,
    made: usize,
    /// How long each finished image of this run took.
    times: Vec<Duration>,
    retry: Option<(upscale::Tiles, usize)>,
}

struct Running {
    started: Instant,
    cancel: Arc<AtomicBool>,
    progress: mpsc::Receiver<Made>,
    receive: mpsc::Receiver<Batch>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// One more image of a run is finished: how many are, and how long this one took.
struct Made {
    made: usize,
    took: Duration,
}

#[derive(Default)]
struct Batch {
    outputs: Vec<Output>,
    /// A small picture of each output.
    previews: Vec<Option<egui::ColorImage>>,
    errors: Vec<String>,
    retry: Option<upscale::Tiles>,
}

struct Completed {
    request: Request,
    status: String,
    failed: bool,
    /// The document was edited while the job ran.
    changed: bool,
    review: Option<review::Review>,
    recovered: Vec<Vec<u8>>,
    retry: Option<upscale::Tiles>,
    /// How long each returned image took.
    times: Vec<Duration>,
    /// How long the whole run took, failed images included.
    took: Duration,
}

const MAX_JOBS: usize = 8;
const PARALLEL_JOBS: usize = 2;
const HISTORY: usize = 5;

struct Output {
    bytes: Vec<u8>,
    layer: Result<Layer>,
    took: Duration,
}

/// A running time as a clock shows it: 0:48, 12:05 or 1:02:05.
fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

impl Editor {
    fn say(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.failed = false;
    }

    fn fail(&mut self, error: impl Into<String>) {
        self.status = error.into();
        self.failed = true;
    }

    fn submit(&mut self, photo: &PhotocraftApp, ctx: &egui::Context) {
        let mut settings = self.settings.take().unwrap_or_else(Preferences::load);
        if let Err(error) = self.start(photo, ctx, &mut settings) {
            self.fail(error);
        }
        self.settings = Some(settings);
        ctx.request_repaint();
    }

    fn cancel_job(&mut self, index: usize) {
        if let Some(work) = &self.jobs[index].work {
            work.cancel.store(true, Ordering::Relaxed);
        } else {
            self.jobs.remove(index);
        }
    }

    fn current_plan(&mut self, photo: &PhotocraftApp) -> Option<Result<upscale::Plan>> {
        if self.mode != Mode::Upscale {
            return None;
        }
        let doc = self
            .rerun
            .as_ref()
            .map(|request| &request.source)
            .or_else(|| photo.session.active().map(|state| &state.doc))?;
        let key = Arc::downgrade(doc);
        if let Some((cached, quality, plan)) = &self.tile_plan
            && cached.ptr_eq(&key)
            && *quality == self.quality
        {
            return Some(plan.clone());
        }
        let plan = upscale::Plan::build(doc, self.quality);
        self.tile_plan = Some((key, self.quality, plan.clone()));
        Some(plan)
    }

    pub fn draw_tiles(
        &mut self,
        photo: &PhotocraftApp,
        painter: &egui::Painter,
        view: &craft_photo::behavior::CanvasView,
    ) {
        if self.rerun.is_some() || !photocraft_ui_egui::image_task_panel::shown(photo) {
            return;
        }
        let Some(Ok(plan)) = self.current_plan(photo) else {
            return;
        };
        let point = |x, y| {
            view.to_screen(craft_photo::behavior::kurbo::Point::new(
                f64::from(x),
                f64::from(y),
            ))
        };
        let stroke = egui::Stroke::new(1.0, egui::Color32::from_white_alpha(180));
        for (index, rect) in plan.tiles.iter().enumerate() {
            let points = [
                point(rect.x0, rect.y0),
                point(rect.x1, rect.y0),
                point(rect.x1, rect.y1),
                point(rect.x0, rect.y1),
                point(rect.x0, rect.y0),
            ];
            painter.extend(egui::Shape::dashed_line(&points, stroke, 5.0, 4.0));
            painter.text(
                point(rect.x0 + rect.width() as i32 / 2, rect.y0 + 36),
                egui::Align2::CENTER_CENTER,
                (index + 1).to_string(),
                egui::FontId::proportional(12.0),
                egui::Color32::WHITE,
            );
        }
    }

    fn optimize_prompt(&mut self, photo: &PhotocraftApp, ctx: &egui::Context, selected: bool) {
        let prompt = self.prompt.trim().to_owned();
        let captured = photo
            .session
            .active()
            .filter(|_| selected && self.mode != Mode::New)
            .map(|state| state.doc.clone());
        let references = self.references.snapshots(&prompt);
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let running = cancel.clone();
        let repaint = ctx.clone();
        let original = prompt.clone();
        thread::spawn(move || {
            let result = rewrite_prompt(captured.as_deref(), &prompt, &references, &running);
            let _ = send.send(result);
            repaint.request_repaint();
        });
        self.optimize = Some(Optimization {
            prompt: original,
            cancel,
            receive,
        });
        self.say("Đang tối ưu prompt…");
    }

    fn start(
        &mut self,
        photo: &PhotocraftApp,
        ctx: &egui::Context,
        settings: &mut Preferences,
    ) -> Result<()> {
        let prompt = self.prompt.trim().to_owned();
        if matches!(self.mode, Mode::Edit | Mode::New) && prompt.is_empty() {
            return Err("Nhập mô tả chỉnh sửa.".into());
        }
        if self.jobs.len() >= MAX_JOBS {
            return Err("Danh sách tác vụ đã đầy.".into());
        }
        let state = photo.session.active().ok_or("Mở ảnh trước khi tạo.")?;
        let doc = state.doc.clone();
        if doc.pixel_format() != PixelFormat::RGBA8 {
            return Err("Sửa ảnh AI hiện hỗ trợ tài liệu RGB 8 bit.".into());
        }
        if doc.quick_mask.is_some() {
            return Err("Thoát Quick Mask trước khi sửa vùng chọn.".into());
        }
        let serial = photo
            .session
            .document_serial(doc.id)
            .ok_or("Ảnh đã đóng.")?;
        let (source, refs) = if let Some(previous) = &self.rerun {
            if previous.target.id() != doc.id
                || previous.target.serial != serial
                || !previous.target.matches_geometry(&doc)
            {
                return Err("Mở đúng tài liệu và kích thước của lượt trước để chạy lại.".into());
            }
            (previous.source.clone(), previous.refs.clone())
        } else {
            (doc.clone(), self.references.snapshots(&prompt))
        };
        let plan = if self.mode == Mode::Upscale {
            Some(upscale::Plan::build(&source, self.quality)?)
        } else {
            if self.mode != Mode::New {
                edit_crop(&source)?;
            }
            None
        };
        let instruction = settings.styled(&prompt);
        settings.remember(&prompt);
        match settings.save() {
            Ok(()) => self.say("Đã thêm tác vụ."),
            Err(error) => self.fail(error),
        }
        self.next_task += 1;
        let count = if plan.is_some() {
            1
        } else {
            self.variants.clamp(1, 4)
        };
        let request = Request {
            target: Target {
                baseline: doc,
                serial,
            },
            source,
            prompt,
            instruction,
            mode: self.mode,
            finish: self.finish,
            aspect: self.aspect,
            refs,
            count,
            plan,
            id: self.next_task,
        };
        self.rerun = None;
        self.jobs.push(Job {
            request,
            work: None,
            made: 0,
            times: Vec::new(),
            retry: None,
        });
        self.pump(ctx);
        Ok(())
    }

    fn pump(&mut self, ctx: &egui::Context) {
        let running = self.jobs.iter().filter(|job| job.work.is_some()).count();
        for job in self
            .jobs
            .iter_mut()
            .filter(|job| job.work.is_none())
            .take(PARALLEL_JOBS.saturating_sub(running))
        {
            let request = job.request.clone();
            let retry = job.retry.take();
            let cancel = Arc::new(AtomicBool::new(false));
            let cancelled = cancel.clone();
            let repaint = ctx.clone();
            let (progress_tx, progress) = mpsc::channel();
            let (send, receive) = mpsc::channel();
            thread::spawn(move || {
                let mut batch = run_batch(&request, retry, &cancelled, |made, took| {
                    let _ = progress_tx.send(Made { made, took });
                    repaint.request_repaint();
                });
                batch.previews = batch
                    .outputs
                    .iter()
                    .map(|output| review::preview(&output.bytes))
                    .collect();
                let _ = send.send(batch);
                repaint.request_repaint();
            });
            job.work = Some(Running {
                started: Instant::now(),
                cancel,
                progress,
                receive,
            });
        }
    }

    /// Whether the keyboard is in one of AI Studio's prompts.
    pub fn prompt_focused(&self, ctx: &egui::Context) -> bool {
        let focused = ctx.memory(|memory| memory.focused());
        focused.is_some_and(|id| [panel::PROMPT, bar::PROMPT].map(egui::Id::unique).contains(&id))
    }

    /// Adds files or an image pasted into a prompt to the references.
    pub fn paste(&mut self, photo: &mut PhotocraftApp, ctx: &egui::Context, pasted: crate::clipboard::Pasted) {
        if self.rerun.is_some() {
            self.fail("Lượt chạy lại dùng tham chiếu cũ. Quay về ảnh hiện tại để thêm ảnh.");
            return;
        }
        match self.references.paste(ctx, pasted) {
            Ok(()) => self.say("Đã thêm ảnh tham chiếu."),
            Err(error) => self.fail(error),
        }
        // The references show in the panel only.
        if !photocraft_ui_egui::image_task_panel::shown(photo) {
            self.open_panel(photo, ctx);
        }
        ctx.request_repaint();
    }

    /// The picture the user clicked, once.
    pub fn take_view(&mut self) -> Option<View> {
        self.view.take()
    }

    pub fn tick(&mut self, photo: &mut PhotocraftApp, ctx: &egui::Context) {
        self.poll_copy(ctx);
        if let Some(work) = &self.optimize {
            let result = match work.receive.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("Codex đã dừng tối ưu.".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                let applied = self.prompt.trim() == work.prompt;
                match result {
                    Ok(new_prompt) if applied => {
                        self.prompt = new_prompt;
                        self.say("Đã tối ưu prompt.");
                    }
                    Ok(_) => self.say("Prompt đã thay đổi trong lúc tối ưu."),
                    Err(error) => self.fail(error),
                }
                self.optimize = None;
            }
        }
        if photo.dialog_open()
            || photo.ui.transform.is_some()
            || photo.ui.text_edit.is_some()
            || ctx.input(|input| input.pointer.any_down())
        {
            if !self.jobs.is_empty() {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
            return;
        }
        let mut finished = Vec::new();
        for (index, job) in self.jobs.iter_mut().enumerate() {
            let Some(work) = &job.work else { continue };
            for step in work.progress.try_iter() {
                job.made = step.made;
                job.times.push(step.took);
            }
            match work.receive.try_recv() {
                Ok(batch) => finished.push((index, batch)),
                Err(mpsc::TryRecvError::Disconnected) => finished.push((
                    index,
                    Batch {
                        errors: vec!["Tác vụ đã dừng.".into()],
                        ..Default::default()
                    },
                )),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        for (index, batch) in finished.into_iter().rev() {
            let job = self.jobs.remove(index);
            if job
                .work
                .as_ref()
                .is_some_and(|work| work.cancel.load(Ordering::Relaxed))
            {
                self.say(format!("Đã hủy sau {}.", clock(job.elapsed())));
            } else {
                let took = job.elapsed();
                self.apply_batch(photo, job.request, batch, took);
            }
        }
        self.pump(ctx);
        self.keep_clocks_running(ctx);
    }

    /// Draws again when a running job's clock shows its next second.
    fn keep_clocks_running(&self, ctx: &egui::Context) {
        let next = self
            .jobs
            .iter()
            .filter_map(|job| job.work.as_ref())
            .map(|work| 1000 - work.started.elapsed().subsec_millis())
            .min();
        if let Some(next) = next {
            ctx.request_repaint_after(Duration::from_millis(u64::from(next) + 5));
        }
    }

    fn apply_batch(
        &mut self,
        photo: &mut PhotocraftApp,
        request: Request,
        batch: Batch,
        took: Duration,
    ) {
        let times = batch.outputs.iter().map(|output| output.took).collect();
        let mut layers = Vec::new();
        let mut thumbs = Vec::new();
        let mut successful = Vec::new();
        let mut recovered = Vec::new();
        let mut errors = batch.errors;
        let previews = batch.previews.into_iter().chain(std::iter::repeat(None));
        for (output, preview) in batch.outputs.into_iter().zip(previews) {
            match output.layer {
                Ok(layer) => {
                    layers.push(layer);
                    thumbs.push(review::Thumb::new(preview, output.took));
                    successful.push(output.bytes);
                }
                Err(error) => {
                    errors.push(error);
                    recovered.push(output.bytes);
                }
            }
        }
        let count = layers.len();
        let mut messages = Vec::new();
        let mut changed = false;
        let mut review = None;
        if count != 0 {
            let variants: Vec<_> = layers.iter().map(|layer| layer.id).collect();
            let layer = if count > 1 {
                for (index, layer) in layers.iter_mut().enumerate() {
                    layer.visible = index + 1 == count;
                    layer.name = format!("Biến thể {}", index + 1);
                }
                Layer::group("Biến thể AI", layers)
            } else {
                layers.remove(0)
            };
            let id = layer.id;
            match insert_layer(photo, &request.target, layer) {
                Ok(inserted) => {
                    messages.push(if count == 1 {
                        "Đã thêm layer AI.".into()
                    } else {
                        format!("Đã thêm {count} biến thể.")
                    });
                    changed = inserted.changed;
                    review = Some(review::Review {
                        layer: id,
                        variants,
                        thumbs,
                        open: true,
                    });
                    if changed {
                        messages.push(CHANGED.into());
                    } else {
                        // This layer is not an edit the other jobs' results need to warn about.
                        for job in &mut self.jobs {
                            let target = &mut job.request.target;
                            if target.id() == request.target.id()
                                && target.serial == request.target.serial
                                && target.matches(&request.target.baseline)
                            {
                                target.baseline = inserted.document.clone();
                            }
                        }
                    }
                }
                Err(error) => {
                    recovered.extend(successful);
                    errors.push(error);
                }
            }
        }
        let failed = !errors.is_empty();
        messages.extend(errors);
        let status = messages.join(" ");
        if failed {
            self.fail(status.clone());
        } else {
            // The result card says the rest.
            self.say(messages.into_iter().next().unwrap_or_default());
        }
        self.completed.retain(|item| item.request.id != request.id);
        self.completed.insert(
            0,
            Completed {
                request,
                status,
                failed,
                changed,
                review,
                recovered,
                retry: batch.retry,
                times,
                took,
            },
        );
        self.completed.truncate(HISTORY);
    }
}

fn run_batch(
    request: &Request,
    retry: Option<(upscale::Tiles, usize)>,
    cancel: &AtomicBool,
    progress: impl Fn(usize, Duration),
) -> Batch {
    if let Some(plan) = &request.plan {
        return upscale::run(request, plan, retry, cancel, progress);
    }
    let mut batch = Batch::default();
    for index in 0..request.count {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let started = Instant::now();
        let output = if request.mode == Mode::New {
            generate_new(
                &request.source,
                request.aspect,
                &request.prompt,
                &request.instruction,
                &request.refs,
                cancel,
            )
        } else {
            generate_edit(
                &request.source,
                request.mode,
                &request.prompt,
                &request.instruction,
                request.finish,
                &request.refs,
                cancel,
            )
        };
        let took = started.elapsed();
        match output {
            Ok(output) => batch.outputs.push(Output { took, ..output }),
            Err(error) => batch.errors.push(error),
        }
        progress(index + 1, took);
    }
    batch
}

fn recall_selection(photo: &mut PhotocraftApp, request: &Request) -> Result<()> {
    let state = photo
        .session
        .active()
        .ok_or("Mở tài liệu gốc để nạp vùng chọn.")?;
    if state.doc.id != request.target.id()
        || photo.session.document_serial(state.doc.id) != Some(request.target.serial)
        || !request.target.matches_geometry(&state.doc)
    {
        return Err("Mở đúng tài liệu và kích thước của vùng chọn cũ.".into());
    }
    let selection = request
        .source
        .selection
        .clone()
        .ok_or("Lượt này chưa có vùng chọn.")?;
    photo
        .session
        .edit("Nạp vùng chọn AI", |doc, _| {
            doc.selection = Some(selection);
            Ok(())
        })
        .map_err(|error| error.to_string())?;
    photo.sync_views();
    Ok(())
}

struct Inserted {
    document: Arc<Document>,
    /// The document was edited after the job took its picture of it.
    changed: bool,
}

/// Adds `layer` on top of the document the job was made for. Edits made meanwhile stay: the layer's place on the canvas
/// holds as long as the canvas keeps its size and colours.
fn insert_layer(photo: &mut PhotocraftApp, target: &Target, layer: Layer) -> Result<Inserted> {
    let session = &mut photo.session;
    let position = session
        .documents()
        .iter()
        .position(|state| state.doc.id == target.id())
        .ok_or("Tài liệu gốc đã đóng.")?;
    if session.document_serial(target.id()) != Some(target.serial) {
        return Err("Tài liệu gốc đã được mở lại.".into());
    }
    let current = &session.documents()[position].doc;
    if !target.matches_geometry(current) {
        return Err(
            "Kích thước hoặc hệ màu của ảnh gốc đã đổi trong lúc xử lý. Mở ảnh kết quả từ Lượt gần đây."
                .into(),
        );
    }
    let changed = !target.matches(current);
    let previous = session.active().and_then(|active| {
        session
            .documents()
            .iter()
            .position(|state| state.doc.id == active.doc.id)
    });
    if previous != Some(position) {
        session.set_active(position);
    }
    let result = session
        .edit("Sửa ảnh AI", move |doc, active| {
            *active = Some(doc.insert_above(None, layer));
            Ok(())
        })
        .map_err(|error| error.to_string());
    let committed = session.active().map(|state| state.doc.clone());
    if let Some(previous) = previous.filter(|&index| index != position) {
        session.set_active(previous);
    }
    photo.sync_views();
    result?;
    let document = committed.ok_or("Tài liệu gốc đã đóng.")?;
    Ok(Inserted { document, changed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, Rgba, RgbaImage};
    use photocraft_geom::Rect;
    use serde_json::json;

    const TOOK: Duration = Duration::from_secs(48);

    fn new_photo() -> Box<PhotocraftApp> {
        PhotocraftApp::new(photocraft_engine::Session::new(), Default::default())
    }

    fn target(photo: &PhotocraftApp) -> Target {
        let doc = photo.session.active().unwrap().doc.clone();
        Target {
            serial: photo.session.document_serial(doc.id).unwrap(),
            baseline: doc,
        }
    }

    fn patch() -> Layer {
        let rect = Rect::from_xywh(3, 7, 8, 4);
        let pixels = RgbaImage::from_pixel(8, 4, Rgba([9, 90, 110, 255]));
        let mask = GrayImage::from_fn(8, 4, |x, _| {
            Luma([if x < 2 {
                0
            } else if x == 2 {
                128
            } else {
                255
            }])
        });
        make_layer(rect, pixels, mask, "AI test").unwrap()
    }

    #[test]
    fn photo_ai_layer_reaches_original_tab_with_mask_and_undo() {
        let mut photo = new_photo();
        photo
            .run("file.new", json!({"width": 80, "height": 70}))
            .unwrap();
        let original = target(&photo);
        let layers = original.baseline.layers.len();
        photo
            .run("select.rect", json!({"x":3,"y":7,"width":8,"height":4}))
            .unwrap();
        photo
            .run("file.new", json!({"width": 23, "height": 29}))
            .unwrap();
        let other = target(&photo);
        let committed = insert_layer(&mut photo, &original, patch())
            .unwrap()
            .document;
        assert_eq!(photo.session.active().unwrap().doc.id, other.id());
        assert_eq!(
            photo.session.active().unwrap().doc.layers.len(),
            other.baseline.layers.len()
        );
        assert_eq!(committed.layers.len(), layers + 1);
        let layer = committed.layers.last().unwrap();
        assert_eq!(layer.mask.as_ref().unwrap().value(2, 7), 0.0);
        assert_eq!(layer.mask.as_ref().unwrap().value(4, 7), 0.0);
        assert!((layer.mask.as_ref().unwrap().value(5, 7) - 128.0 / 255.0).abs() < 0.001);
        assert_eq!(layer.mask.as_ref().unwrap().value(6, 7), 1.0);
        assert_eq!(
            layer.surface().unwrap().sample_channel(6, 7, 1),
            90.0 / 255.0
        );
        photo.session.set_active(0);
        assert_eq!(
            photo.session.active().unwrap().history.undo_label(),
            Some("Sửa ảnh AI")
        );
        photo.run("edit.undo", json!({})).unwrap();
        assert_eq!(photo.session.active().unwrap().doc.layers.len(), layers);
        assert!(photo.session.active().unwrap().doc.selection.is_some());
    }

    fn request(target: Target, count: usize) -> Request {
        Request {
            source: target.baseline.clone(),
            target,
            prompt: "test".into(),
            instruction: "test".into(),
            mode: Mode::Edit,
            finish: Finish::default(),
            aspect: Aspect::Auto,
            refs: vec![],
            count,
            plan: None,
            id: 1,
        }
    }

    fn batch(count: usize) -> Batch {
        Batch {
            outputs: (0..count)
                .map(|_| Output {
                    bytes: vec![8, 9],
                    layer: Ok(patch()),
                    took: TOOK,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn document(width: u32, height: u32) -> (Box<PhotocraftApp>, Target) {
        let mut photo = new_photo();
        photo
            .run("file.new", json!({"width": width, "height": height}))
            .unwrap();
        let target = target(&photo);
        (photo, target)
    }

    fn layers(photo: &PhotocraftApp) -> Vec<String> {
        let doc = &photo.session.active().unwrap().doc;
        doc.layers.iter().map(|layer| layer.name.clone()).collect()
    }

    #[test]
    fn photo_ai_result_lands_above_edits_made_while_it_ran() {
        let (mut photo, original) = document(70, 80);
        photo
            .run("layer.new.layer", json!({"name":"Thay đổi thủ công"}))
            .unwrap();
        let before = layers(&photo);
        let mut ui = Editor::default();
        ui.apply_batch(&mut photo, request(original, 1), batch(1), TOOK);
        let after = layers(&photo);
        assert_eq!(after[..before.len()], before);
        assert_eq!(after.len(), before.len() + 1);
        assert!(ui.completed[0].changed && !ui.failed);
        assert!(ui.completed[0].recovered.is_empty());
        assert_eq!(ui.completed[0].times, [TOOK]);
    }

    #[test]
    fn photo_ai_clock_counts_minutes_and_hours() {
        let at = |seconds| clock(Duration::from_secs(seconds));
        assert_eq!(
            [at(0), at(48), at(725), at(3725)],
            ["0:00", "0:48", "12:05", "1:02:05"]
        );
    }

    #[test]
    fn photo_ai_keeps_output_when_the_canvas_changed_size() {
        let (mut photo, original) = document(70, 80);
        photo
            .run("image.canvasSize", json!({"width": 90, "height": 80}))
            .unwrap();
        let before = layers(&photo);
        let mut ui = Editor::default();
        ui.apply_batch(&mut photo, request(original, 1), batch(1), TOOK);
        assert_eq!(layers(&photo), before);
        assert_eq!(ui.completed[0].recovered, vec![vec![8, 9]]);
        assert!(ui.failed && ui.open_review(&photo).is_none());
    }

    #[test]
    fn photo_ai_review_switches_keeps_and_discards_variants() {
        use review::Step;
        let ctx = egui::Context::default();
        let (mut photo, original) = document(70, 80);
        let before = layers(&photo);
        let mut ui = Editor::default();
        ui.apply_batch(&mut photo, request(original, 3), batch(3), TOOK);
        let shown = |ui: &Editor, photo: &PhotocraftApp| {
            let doc = &photo.session.active().unwrap().doc;
            ui.completed[0].review.as_ref().unwrap().shown(doc)
        };
        assert_eq!(ui.open_review(&photo), Some(0));
        assert_eq!(shown(&ui, &photo), 2);
        ui.review_step(&mut photo, &ctx, 0, Step::Show(1));
        assert_eq!(shown(&ui, &photo), 1);
        let picked = ui.completed[0].review.as_ref().unwrap().variants[1];

        ui.review_step(&mut photo, &ctx, 0, Step::Keep);
        assert!(!ui.failed, "{}", ui.status);
        let doc = photo.session.active().unwrap().doc.clone();
        assert_eq!(doc.layers.len(), before.len() + 1);
        assert_eq!(doc.layers.last().unwrap().id, picked);
        assert!(doc.layers.last().unwrap().visible);
        assert_eq!(ui.open_review(&photo), None);
        photo.run("edit.undo", json!({})).unwrap();
        assert_eq!(layers(&photo).last().unwrap(), "Biến thể AI");

        let target = target(&photo);
        let count = layers(&photo).len();
        ui.apply_batch(
            &mut photo,
            Request {
                id: 2,
                ..request(target, 1)
            },
            batch(1),
            TOOK,
        );
        assert_eq!(layers(&photo).len(), count + 1);
        ui.review_step(&mut photo, &ctx, 0, Step::Discard);
        assert_eq!(layers(&photo).len(), count);
        let state = photo.session.active().unwrap();
        assert!(
            state
                .active_layer
                .is_some_and(|id| state.doc.layer(id).is_some())
        );
    }

    #[test]
    fn photo_ai_batch_inserts_one_group_with_only_newest_variant_visible() {
        let mut photo = new_photo();
        photo
            .run("file.new", json!({"width": 70, "height": 80}))
            .unwrap();
        let original = target(&photo);
        let count = original.baseline.layers.len();
        let request = Request {
            source: original.baseline.clone(),
            target: original,
            prompt: "test".into(),
            instruction: "test".into(),
            mode: Mode::Edit,
            finish: Finish::default(),
            aspect: Aspect::Auto,
            refs: vec![],
            count: 3,
            plan: None,
            id: 1,
        };
        let mut ui = Editor::default();
        ui.apply_batch(
            &mut photo,
            request,
            Batch {
                outputs: (0..3)
                    .map(|_| Output {
                        bytes: vec![],
                        layer: Ok(patch()),
                        took: TOOK,
                    })
                    .collect(),
                ..Default::default()
            },
            TOOK,
        );
        let layers = &photo.session.active().unwrap().doc.layers;
        assert_eq!(layers.len(), count + 1);
        let group = layers.last().unwrap();
        assert_eq!(group.name, "Biến thể AI");
        let visible: Vec<_> = group
            .children()
            .unwrap()
            .iter()
            .map(|layer| layer.visible)
            .collect();
        assert_eq!(visible, [false, false, true]);
        photo.run("edit.undo", json!({})).unwrap();
        assert_eq!(photo.session.active().unwrap().doc.layers.len(), count);
    }

    #[test]
    fn photo_ai_fill_feathers_only_inside_mask_and_fully_reveals_transparent_zones() {
        let base = RgbaImage::from_fn(32, 16, |x, _| {
            Rgba([120, 94, 60, if x > 25 { 0 } else { 255 }])
        });
        let picked = GrayImage::from_fn(32, 16, |x, _| Luma([if x >= 12 { 255 } else { 0 }]));
        let (_, mask) = finish_patch(base.clone(), picked, &base, Finish::default());
        assert_eq!(mask.get_pixel(11, 8)[0], 0);
        assert!((1..255).contains(&mask.get_pixel(12, 8)[0]));
        assert_eq!(mask.get_pixel(31, 8)[0], 255);
    }
}

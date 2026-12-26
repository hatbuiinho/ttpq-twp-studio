use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use designcraft_ui_egui::DesignApp;
use eframe::egui;
use serde_json::{Value, json};

use crate::command;

const PREFIX: &str = "TTPQ v";
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    document: (u64, u64, u64),
    frame: u64,
    asset: u64,
    source: PathBuf,
}

impl Target {
    pub fn selected(editor: &DesignApp) -> Result<Self> {
        let state = editor.session.active().ok_or("Mở tài liệu trước.")?;
        let [frame] = state.selection.items.as_slice() else { return Err("Chọn đúng một khung ảnh.".into()); };
        let item = state.doc.item(*frame).filter(|item| !item.locked).ok_or("Khung ảnh đang bị khóa.")?;
        let graphic = item.graphic().ok_or("Khung cần có ảnh rough hoặc PSD đã đặt.")?;
        if graphic.layer_options.as_ref().is_some_and(|opts| opts.has_visibility_overrides()) {
            return Err("Đặt Object Layer Options theo layer hiển thị trong PSD trước khi tiếp tục.".into());
        }
        let asset = state.doc.assets.get(&graphic.asset).ok_or("Thiếu asset cho khung ảnh.")?;
        let source = asset_path(state.path.as_deref(), asset.link.as_deref(), asset.link_relative.as_deref())
            .ok_or("Khung cần liên kết tới một ảnh hoặc PSD trên đĩa.")?;
        if asset.pixels.is_none() {
            return Err("Chọn khung có ảnh raster hoặc PSD.".into());
        }
        if is_psd(&source) && state.doc.asset_ref_count(graphic.asset) != Some(1) {
            return Err("PSD này dùng chung cho nhiều khung. Đặt một PSD riêng cho khung đang chọn trước.".into());
        }
        Ok(Self {
            document: (state.uid, state.identity_epoch, state.revision),
            frame: frame.0,
            asset: graphic.asset.0,
            source,
        })
    }
}

fn asset_path(doc: Option<&str>, link: Option<&str>, relative: Option<&str>) -> Option<PathBuf> {
    asset_paths(doc, link, relative)
        .filter_map(|path| path.canonicalize().ok())
        .find(|path| path.is_file())
}

fn asset_paths(doc: Option<&str>, link: Option<&str>, relative: Option<&str>) -> impl Iterator<Item = PathBuf> {
    let base = doc.and_then(|path| Path::new(path).parent());
    let local = base.zip(relative).map(|(base, relative)| base.join(relative));
    let original = link.map(PathBuf::from).filter(|path| path.is_absolute());
    local.into_iter().chain(original)
}

#[derive(Clone)]
pub enum Action {
    Initialize,
    Append(PathBuf),
    Previous,
}

pub struct Prepared {
    target: Target,
    directory: tempfile::TempDir,
    destination: PathBuf,
    current: FileStamp,
    visibility: String,
}

use craft_platform::watch::FileStamp;

fn read_stamp(path: &Path) -> Result<FileStamp> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("Đường dẫn ảnh không phải tệp thông thường.".into());
    }
    FileStamp::at(path).ok_or_else(|| "Không đọc được thông tin tệp ảnh.".into())
}

pub fn is_psd(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("psd"))
}

pub fn prepare(target: Target, action: Action) -> Result<Prepared> {
    let current = read_stamp(&target.source)?;
    let parent = target.source.parent().ok_or("Ảnh chưa có thư mục.")?;
    let directory = tempfile::Builder::new().prefix(".ttpq-psd-").tempdir_in(parent).map_err(|e| e.to_string())?;
    let image = match &action {
        Action::Append(image) => {
            let image = image.canonicalize().map_err(|e| e.to_string())?;
            if image == target.source || !image.is_file() { return Err("Chọn một ảnh nguồn khác PSD đang dùng.".into()); }
            Some(image)
        }
        _ => None,
    };
    let mut photo = PhotoCraft::start(parent, image.as_deref().and_then(Path::parent), directory.path())?;
    let image_size = image.as_ref().map(|image| photo.open(image)).transpose()?.as_ref().map(dimensions).transpose()?;
    let opened = photo.open(&target.source)?;
    let expected = dimensions(&opened)?;
    let inspect = photo.inspect()?;
    let mut versions = version_layers(&inspect)?;
    let managed = is_psd(&target.source) && !versions.is_empty();
    let destination = if managed {
        target.source.clone()
    } else {
        let stem = target.source.file_stem().and_then(|s| s.to_str()).ok_or("Tên tệp ảnh không hợp lệ.")?;
        parent.join(format!("{stem}-khung-{}.psd", target.frame))
    };
    if matches!(action, Action::Initialize) && managed {
        return Err("Khung đã dùng PSD có phiên bản.".into());
    }
    if !managed {
        if matches!(action, Action::Previous) { return Err("Khung chưa dùng PSD có phiên bản.".into()); }
        if destination.symlink_metadata().is_ok() {
            return Err(format!("PSD {} đã tồn tại. Giữ nguyên tệp đó và chọn khung đã liên kết đến nó.", destination.display()));
        }
        let layers = inspect["layers"].as_array().ok_or("PhotoCraft không trả về layer.")?;
        let name = format!("{PREFIX}0001 Rough");
        match layers.as_slice() {
            [only] => { photo.props(layer_id(only)?, Some(&name), None)?; }
            many if !many.is_empty() => {
                let ids: Vec<_> = many.iter().map(layer_id).collect::<Result<_>>()?;
                photo.command("layer.select", json!({"layers":ids}))?;
                photo.command("layer.groupLayers", json!({"name":name}))?;
            }
            _ => return Err("Ảnh gốc không có layer.".into()),
        }
        versions = version_layers(&photo.inspect()?)?;
    }
    let active = versions.iter().filter(|item| item.visible).collect::<Vec<_>>();
    let [active] = active.as_slice() else {
        return Err("Trong PhotoCraft, bật đúng một phiên bản TTPQ trước khi tiếp tục.".into());
    };
    let desired = match action {
        Action::Initialize => active.name.clone(),
        Action::Append(_) => {
            let (w, h) = expected;
            let (iw, ih) = image_size.ok_or("Không tìm thấy kích thước ảnh mới.")?;
            let scale = (f64::from(w) / f64::from(iw)).max(f64::from(h) / f64::from(ih)) * 100.0;
            let placed = photo.call("doc_place", json!({
                "path":image, "fit":false, "scale":scale,
                "center":[f64::from(w) / 2.0, f64::from(h) / 2.0]
            }))?;
            let id = placed["layer"].as_u64().ok_or("PhotoCraft không trả về ID layer mới.")?;
            let number = versions.last().ok_or("Thiếu phiên bản gốc.")?.number + 1;
            let name = format!("{PREFIX}{number:04} Minh họa");
            photo.props(id, Some(&name), Some(true))?;
            photo.props(active.id, None, Some(false))?;
            name
        }
        Action::Previous => {
            let previous = versions.iter().rev().find(|version| version.number < active.number)
                .ok_or("Đang ở bản ảnh đầu tiên.")?;
            photo.props(previous.id, None, Some(true))?;
            photo.props(active.id, None, Some(false))?;
            previous.name.clone()
        }
    };
    let output = directory.path().join("staged.psd");
    photo.call("doc_save", json!({"path":output,"maximizeCompatibility":true}))?;
    let stored = photo.open(&output)?;
    let versions = version_layers(&photo.inspect()?)?;
    if dimensions(&stored)? != expected
        || versions.iter().filter(|version| version.visible).map(|version| version.name.as_str()).collect::<Vec<_>>() != [desired.as_str()]
    {
        return Err("PSD lưu ra không giữ đúng canvas hoặc phiên bản hiển thị.".into());
    }
    Ok(Prepared { target, directory, destination, current, visibility: desired })
}

impl Prepared {
    pub fn publish(self, editor: &mut DesignApp, ctx: &egui::Context) -> Result<Value> {
        if Target::selected(editor)? != self.target {
            return Err("Tài liệu hoặc khung đã thay đổi. PSD chưa được cập nhật.".into());
        }
        if read_stamp(&self.target.source)? != self.current {
            return Err("Tệp ảnh đã thay đổi trong lúc xử lý. Hãy mở lại bản mới trước khi tiếp tục.".into());
        }
        let stage = self.directory.path().join("staged.psd");
        let backup = self.directory.path().join("previous.psd");
        let same_link = self.destination == self.target.source;
        if same_link {
            fs::hard_link(&self.destination, &backup).map_err(|e| e.to_string())?;
            fs::rename(&stage, &self.destination).map_err(|e| e.to_string())?;
        } else {
            // Publish without overwriting an existing file, even if it appeared after staging.
            fs::hard_link(&stage, &self.destination).map_err(|e| e.to_string())?;
        }
        let result = if same_link {
            command(editor, ctx, "links.update", json!({"asset":self.target.asset})).and_then(|update| {
                if update["updated"] == 1 { Ok(update) }
                else { Err(format!("DesignCraft chưa cập nhật PSD: {}", update["warnings"])) }
            })
        } else {
            command(editor, ctx, "links.relink", json!({
                "item":self.target.frame, "path":self.destination, "preserveDimensions":false
            }))
        };
        if let Err(error) = result {
            let restore = if same_link { fs::rename(&backup, &self.destination) }
                else { fs::remove_file(&self.destination) };
            if let Err(restore) = restore {
                let recovery = self.directory.keep();
                return Err(format!("{error}. Không khôi phục được tệp: {restore}. Kiểm tra thư mục {}", recovery.display()));
            }
            return Err(error);
        }
        Ok(json!({
            "frame":self.target.frame, "psd":self.destination.file_name().and_then(|n| n.to_str()).unwrap_or("PSD"),
            "version":self.visibility, "sameLink":same_link
        }))
    }
}

struct Version {
    number: u64,
    id: u64,
    name: String,
    visible: bool,
}

fn version_layers(document: &Value) -> Result<Vec<Version>> {
    let layers = document["layers"].as_array().ok_or("PhotoCraft không trả về danh sách layer.")?;
    let mut versions = Vec::new();
    for layer in layers {
        let name = layer["name"].as_str().unwrap_or("");
        if let Some(number) = name.strip_prefix(PREFIX).and_then(|name| name.split_whitespace().next()).and_then(|n| n.parse().ok()) {
            versions.push(Version {number,id:layer_id(layer)?,name:name.to_owned(),visible:layer["visible"] == true});
        }
    }
    versions.sort_by_key(|version| version.number);
    if versions.windows(2).any(|pair| pair[0].number == pair[1].number) {
        return Err("PSD có hai layer trùng số phiên bản.".into());
    }
    if !versions.is_empty() && layers.len() != versions.len() {
        return Err("Đưa các layer rời vào nhóm phiên bản TTPQ tương ứng trước khi tiếp tục.".into());
    }
    Ok(versions)
}

fn layer_id(layer: &Value) -> Result<u64> {
    layer["id"].as_u64().ok_or("PhotoCraft không trả về ID layer.".into())
}

fn dimensions(document: &Value) -> Result<(u32, u32)> {
    match (document["width"].as_u64(), document["height"].as_u64()) {
        (Some(w), Some(h)) if w > 0 && h > 0 && w <= u64::from(u32::MAX) && h <= u64::from(u32::MAX) => Ok((w as u32,h as u32)),
        _ => Err("PhotoCraft không trả về kích thước canvas hợp lệ.".into()),
    }
}

struct PhotoCraft {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    index: u64,
}

impl PhotoCraft {
    fn start(source: &Path, image: Option<&Path>, output: &Path) -> Result<Self> {
        let name = if cfg!(windows) { "photocraft-cli.exe" } else { "photocraft-cli" };
        let mut candidates: Vec<PathBuf> = std::env::var_os("TTPQ_PHOTOCRAFT_BIN").into_iter().map(PathBuf::from).collect();
        if let Ok(exe) = std::env::current_exe() {
            candidates.extend(exe.parent().map(|dir| dir.join(name)));
        }
        if let Some(path) = std::env::var_os("PATH") {
            candidates.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
        }
        #[cfg(target_os = "macos")]
        candidates.push("/Applications/PhotoCraft.app/Contents/MacOS/photocraft-cli".into());
        #[cfg(windows)]
        if let Some(programs) = std::env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(programs).join("PhotoCraft").join(name));
        }
        let program = candidates.into_iter().find(|path| path.is_absolute() && path.is_file())
            .ok_or("Không tìm thấy PhotoCraft CLI. Hãy cài PhotoCraft hoặc đặt TTPQ_PHOTOCRAFT_BIN.")?;
        let mut cmd = Command::new(program);
        cmd.args(["mcp","--headless","--automation-read-root"]).arg(source);
        if let Some(image) = image.filter(|image| *image != source) {
            cmd.arg("--automation-read-root").arg(image);
        }
        cmd.arg("--automation-write-root").arg(output)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .env_remove("PHOTOCRAFT_CONTROL_PORT");
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let input = child.stdin.take().ok_or("PhotoCraft thiếu stdin.")?;
        let output = BufReader::new(child.stdout.take().ok_or("PhotoCraft thiếu stdout.")?);
        let mut session = Self { child, input, output, index: 0 };
        session.request("initialize", json!({
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"ttpq-studio","version":"0.3.0"}
        }))?;
        session.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(session)
    }

    fn send(&mut self, value: Value) -> Result<()> {
        writeln!(self.input, "{value}").and_then(|_| self.input.flush()).map_err(|e| e.to_string())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.index += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.index,"method":method,"params":params}))?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.output.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err("PhotoCraft đã đóng kết nối.".into());
            }
            let response: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            if response["id"] == self.index {
                return if let Some(error) = response["error"]["message"].as_str() {
                    Err(error.to_owned())
                } else { Ok(response["result"].clone()) };
            }
        }
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        let answer = self.request("tools/call", json!({"name":name,"arguments":args}))?;
        let text = answer["content"][0]["text"].as_str().unwrap_or("");
        let value: Value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
        if answer["isError"] == true {
            Err(value["error"].as_str().or_else(|| value.as_str()).unwrap_or("PhotoCraft từ chối thao tác.").to_owned())
        } else { Ok(value) }
    }

    fn command(&mut self, id: &str, params: Value) -> Result<Value> {
        self.call("command_run", json!({"id":id,"params":params}))
    }

    fn props(&mut self, id: u64, name: Option<&str>, visible: Option<bool>) -> Result<Value> {
        let mut params = json!({"layer":id});
        if let Some(name) = name { params["name"] = json!(name); }
        if let Some(visible) = visible { params["visible"] = json!(visible); }
        self.command("layer.setProps", params)
    }

    fn open(&mut self, path: &Path) -> Result<Value> {
        self.call("doc_open", json!({"path":path}))
    }

    fn inspect(&mut self) -> Result<Value> {
        self.call("doc_inspect", json!({}))
    }
}

impl Drop for PhotoCraft {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn smoke(document: PathBuf, frame: u64, rough: PathBuf, replacement: PathBuf) -> Result<()> {
    use designcraft_engine::Session;
    use designcraft_ui_egui::{control, ControlRequest, Services};

    if !rough.starts_with(document.parent().ok_or("Missing copied project directory")?) {
        return Err("Use a rough copy within the copied project directory.".into());
    }
    let ctx = egui::Context::default();
    let mut editor = DesignApp::new(Session::new(), Services::default());
    editor.run("file.open", json!({"path":document}))?;
    editor.run("selection.set", json!({"ids":[frame]}))?;
    if Target::selected(&editor)?.source != rough {
        command(&mut editor, &ctx, "links.relink", json!({"item":frame,"path":rough,"preserveDimensions":false}))?;
    }
    let page = editor.run("links.list", json!({}))?.as_array().into_iter().flatten()
        .flat_map(|row| row["uses"].as_array().into_iter().flatten())
        .find(|location| location["id"] == frame)
        .and_then(|location| location["pageIndex"].as_u64()).ok_or("No page for the selected frame")?;
    let render = |editor: &mut DesignApp| {
        let (request, _) = ControlRequest::new("ui.render", json!({"page":page,"scale":1.0,"bleed":true}));
        match control::handle(editor, &ctx, &request) {
            control::Outcome::Done(answer) if answer["ok"] == true => Ok(answer["result"]["pngBase64"].clone()),
            _ => Err("Could not render the test page.".to_owned()),
        }
    };
    let snapshot = |editor: &DesignApp| -> Result<Value> {
        let state = editor.session.active().ok_or("Missing test document")?;
        let id = *state.selection.items.first().ok_or("Missing selected test frame")?;
        let item = state.doc.item(id).ok_or("Missing test frame")?;
        let art = item.graphic().ok_or("Missing test graphic")?;
        Ok(json!({
            "path":item.path,"frameTransform":item.xf,"imageTransform":art.xf,"crop":art.crop,
            "stories":state.doc.stories,"settings":state.doc.settings,"styles":state.doc.styles
        }))
    };
    let before = snapshot(&editor)?;
    let created = prepare(Target::selected(&editor)?, Action::Initialize)?.publish(&mut editor, &ctx)?;
    let baseline = snapshot(&editor)?;
    for key in ["path","frameTransform","crop","stories","settings","styles"] {
        assert!(before[key] == baseline[key], "Initial PSD changed {key}");
    }
    assert_eq!(created["sameLink"], false);
    let original = render(&mut editor)?;
    let target = Target::selected(&editor)?;
    let appended = prepare(target.clone(), Action::Append(replacement))?.publish(&mut editor, &ctx)?;
    assert_eq!(appended["sameLink"], true);
    assert_eq!(Target::selected(&editor)?.source, target.source);
    assert!(snapshot(&editor)? == baseline, "Applying the new layer changed layout or text");
    assert_ne!(render(&mut editor)?, original, "DesignCraft continued showing the old PSD");
    let previous = prepare(Target::selected(&editor)?, Action::Previous)?.publish(&mut editor, &ctx)?;
    assert_eq!(previous["sameLink"], true);
    assert_eq!(previous["version"], created["version"]);
    assert_eq!(Target::selected(&editor)?.source, target.source);
    assert!(snapshot(&editor)? == baseline, "Restoring the layer changed layout or text");
    assert_eq!(render(&mut editor)?, original, "Restoring the rough did not restore the rendered page");
    println!("PASS: real page {page}, frame {frame}: created PSD, added a layer and restored Rough at the same link. Text, layout, bleed, crop and rendered appearance verified.");
    Ok(())
}

pub fn preview_image(path: &Path, destination: &Path) -> Result<Vec<u8>> {
    let parent = path.parent().ok_or("PSD chưa có thư mục.")?;
    let scratch = tempfile::tempdir_in(destination).map_err(|e| e.to_string())?;
    let mut photo = PhotoCraft::start(parent, None, scratch.path())?;
    photo.open(path)?;
    let preview = scratch.path().join("preview.png");
    photo.call("doc_export", json!({"path":preview}))?;
    fs::read(preview).map_err(|e| e.to_string())
}

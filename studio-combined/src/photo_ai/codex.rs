use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{MAX_IMAGE_BYTES, Result};

pub(super) struct Codex<'a> {
    child: Child,
    input: ChildStdin,
    events: mpsc::Receiver<Value>,
    cwd: &'a Path,
    cancel: &'a AtomicBool,
    pending: Vec<Value>,
    active: Option<(String, String)>,
}

impl<'a> Codex<'a> {
    pub(super) fn start(cwd: &'a Path, cancel: &'a AtomicBool) -> Result<Self> {
        if cancel.load(Ordering::Relaxed) {
            return Err("Đã hủy.".into());
        }
        let mut command = crate::agent::app_server_command(cwd, Default::default())
            .map_err(|error| error.to_string())?;
        command
            .args(["-c", "model_provider=\"openai\""])
            .env_remove("CODEX_API_KEY")
            .env_remove("OPENAI_API_KEY");
        Self::spawn(cwd, cancel, command)
    }

    fn spawn(cwd: &'a Path, cancel: &'a AtomicBool, mut command: Command) -> Result<Self> {
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Không mở được kết nối Codex.".into());
        };
        let (send, events) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output)
                .lines()
                .map_while(std::result::Result::ok)
            {
                if let Ok(message) = serde_json::from_str(&line)
                    && send.send(message).is_err()
                {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            events,
            cwd,
            cancel,
            pending: Vec::new(),
            active: None,
        };
        client.request(
            1,
            "initialize",
            json!({"clientInfo":{"name":"ttpq_photo_ai","title":"TTPQ Studio","version":"0.1.0"}}),
        )?;
        client.send(json!({"method":"initialized"}))?;
        Ok(client)
    }

    fn send(&mut self, message: Value) -> Result<()> {
        writeln!(self.input, "{message}")
            .and_then(|_| self.input.flush())
            .map_err(|error| error.to_string())
    }

    fn next(&self, deadline: Instant) -> Result<Value> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Đã hủy.".into());
            }
            if Instant::now() >= deadline {
                return Err("Quá thời gian chờ Codex.".into());
            }
            match self.events.recv_timeout(Duration::from_millis(125)) {
                Ok(message) => return Ok(message),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("Codex đã ngắt kết nối.".into());
                }
            }
        }
    }

    fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let message = self.next(deadline)?;
            if message.get("method").is_none() && message["id"] == id {
                return if let Some(error) = message["error"]["message"].as_str() {
                    Err(error.to_owned())
                } else {
                    Ok(message["result"].clone())
                };
            }
            if message["method"] == "item/completed" || message["method"] == "turn/completed" {
                self.pending.push(message);
            }
        }
    }

    fn begin(&mut self, prompt: &str, files: &[PathBuf]) -> Result<(String, String)> {
        let thread = self.request(
            2,
            "thread/start",
            json!({
                "cwd":self.cwd,"ephemeral":true,"approvalPolicy":"never","sandbox":"workspace-write"
            }),
        )?;
        let thread_id = thread["thread"]["id"]
            .as_str()
            .ok_or("Codex không trả mã luồng.")?;
        let mut input = vec![json!({"type":"text","text":prompt})];
        input.extend(
            files
                .iter()
                .map(|path| json!({"type":"localImage","path":path})),
        );
        let turn = self.request(3, "turn/start", json!({"threadId":thread_id,"input":input}))?;
        let turn_id = turn["turn"]["id"]
            .as_str()
            .ok_or("Codex không trả mã lượt.")?;
        let active = (thread_id.to_owned(), turn_id.to_owned());
        self.active = Some(active.clone());
        Ok(active)
    }

    pub(super) fn image(&mut self, prompt: &str, files: &[PathBuf]) -> Result<Vec<u8>> {
        let (thread_id, turn_id) = self.begin(prompt, files)?;
        let mut pending = std::mem::take(&mut self.pending).into_iter();
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let message = if let Some(message) = pending.next() {
                message
            } else {
                self.next(deadline)?
            };
            let params = &message["params"];
            if params["threadId"] != thread_id {
                continue;
            }
            let item = &params["item"];
            if message["method"] == "item/completed"
                && params["turnId"] == turn_id
                && item["type"] == "imageGeneration"
                && item["failure"].is_null()
                && item["status"] != "failed"
            {
                if let Some(path) = item["savedPath"].as_str() {
                    match read_output(self.cwd, Path::new(path)) {
                        Ok(bytes) => return Ok(bytes),
                        Err(error) if item["result"].as_str().is_none() => return Err(error),
                        Err(_) => {}
                    }
                }
                if let Some(data) = item["result"].as_str() {
                    let encoded = data.strip_prefix("data:image/png;base64,").unwrap_or(data);
                    if encoded.len() as u64 > MAX_IMAGE_BYTES * 4 / 3 + 4 {
                        return Err("Tệp ảnh kết quả quá lớn.".into());
                    }
                    return png_bytes(
                        STANDARD
                            .decode(encoded)
                            .map_err(|error| error.to_string())?,
                    );
                }
            }
            if message["method"] == "turn/completed" && params["turn"]["id"] == turn_id {
                return Err(params["turn"]["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex chưa trả ảnh.")
                    .to_owned());
            }
        }
    }

    pub(super) fn text(&mut self, prompt: &str, files: &[PathBuf]) -> Result<String> {
        let (thread, turn) = self.begin(prompt, files)?;
        let mut pending = std::mem::take(&mut self.pending).into_iter();
        let mut answer = None;
        let deadline = Instant::now() + Duration::from_secs(75);
        loop {
            let message = if let Some(message) = pending.next() {
                message
            } else {
                self.next(deadline)?
            };
            let params = &message["params"];
            if params["threadId"] != thread {
                continue;
            }
            let item = &params["item"];
            if message["method"] == "item/completed"
                && params["turnId"] == turn
                && item["type"] == "agentMessage"
                && let Some(text) = item["text"]
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            {
                answer = Some(text.chars().take(1500).collect::<String>());
            }
            if message["method"] == "turn/completed" && params["turn"]["id"] == turn {
                return if params["turn"]["status"] == "completed" {
                    answer.ok_or_else(|| "Codex chưa trả prompt.".into())
                } else {
                    Err(params["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or("Codex chưa tối ưu được prompt.")
                        .to_owned())
                };
            }
        }
    }
}

impl Drop for Codex<'_> {
    fn drop(&mut self) {
        if self.cancel.load(Ordering::Relaxed)
            && let Some((thread, turn)) = self.active.take()
        {
            let _ = self.send(json!({"id":4,"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}}));
            let until = Instant::now() + Duration::from_millis(250);
            while let Some(time) = until.checked_duration_since(Instant::now()) {
                match self.events.recv_timeout(time) {
                    Ok(message) if message["id"] != 4 => continue,
                    _ => break,
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_output(cwd: &Path, path: &Path) -> Result<Vec<u8>> {
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    if !crate::chat_files::output_roots(cwd)
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| path.starts_with(root))
    {
        return Err("Codex trả ảnh ngoài thư mục kết quả.".into());
    }
    let file = path.metadata().map_err(|error| error.to_string())?;
    if !file.is_file() || file.len() > MAX_IMAGE_BYTES {
        return Err("Tệp ảnh kết quả quá lớn hoặc không hợp lệ.".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    png_bytes(bytes)
}

fn png_bytes(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("Tệp ảnh kết quả quá lớn.".into());
    }
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Codex không trả ảnh PNG.".into());
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn photo_ai_picks_the_image_from_its_own_turn_even_if_events_arrive_early() {
        let temp = tempfile::tempdir().unwrap();
        let png = temp.path().join("correct.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
            .save(&png)
            .unwrap();
        let script = r#"
            IFS= read -r init
            printf '%s\n' '{"id":1,"result":{}}'
            IFS= read -r initialized
            IFS= read -r thread
            printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread"}}}'
            IFS= read -r turn
            printf '%s\n' '{"method":"item/completed","params":{"threadId":"thread","turnId":"old","item":{"type":"imageGeneration","status":"completed","savedPath":"/not-the-result"}}}'
            printf '%s\n' "$1"
            printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn"}}}'
        "#;
        let right = json!({"method":"item/completed","params":{
            "threadId":"thread","turnId":"turn","item":{"type":"imageGeneration","status":"completed","savedPath":png}
        }});
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script, "fake-codex", &right.to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let cancel = AtomicBool::new(false);
        let result = Codex::spawn(temp.path(), &cancel, command)
            .unwrap()
            .image("test", &[])
            .unwrap();
        assert_eq!(result, std::fs::read(png).unwrap());
    }
}

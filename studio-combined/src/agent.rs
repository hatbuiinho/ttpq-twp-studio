use std::{
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use eframe::egui;
use serde_json::{Value, json};

use crate::{bridge::Bridge, settings::MemoryPreferences};

pub enum Event {
    Message(Value),
    Disconnected,
}

pub struct Agent {
    pub executable: PathBuf,
    pub bridge: Bridge,
    child: Child,
    input: ChildStdin,
    pub events: mpsc::Receiver<Event>,
}

impl Agent {
    pub fn start(ctx: &egui::Context, memory: MemoryPreferences) -> io::Result<Self> {
        let bridge = Bridge::start(ctx)?;
        let exe = std::env::current_exe()?;
        let mut cmd = app_server_command(bridge.cwd(), memory)?;
        cmd.args(["-c", &format!("mcp_servers.ttpq_designcraft.command={}", json!(exe))])
            .args(["-c", &format!("mcp_servers.ttpq_designcraft.args={}", json!(["--mcp", &bridge.socket().to_string_lossy()]))])
            .args(["-c", "mcp_servers.ttpq_designcraft.required=true"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.list_chat_folder.approval_mode=approve"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.read_chat_folder_file.approval_mode=approve"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.read_chat_attachment.approval_mode=approve"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.inspect_selection.approval_mode=approve"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.read_workflow_reference.approval_mode=approve"])
            .args(["-c", "mcp_servers.ttpq_designcraft.tools.replace_selected_image.approval_mode=approve"]);
        let executable = PathBuf::from(cmd.get_program());
        let mut child = cmd.spawn()?;
        let input = child.stdin.take().ok_or_else(|| io::Error::other("Missing Codex stdin"))?;
        let output = child.stdout.take().ok_or_else(|| io::Error::other("Missing Codex stdout"))?;
        let (sender, events) = mpsc::channel();
        let repaint = ctx.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(message) = serde_json::from_str::<Value>(&line) {
                    if sender.send(Event::Message(message)).is_err() { return; }
                    repaint.request_repaint();
                }
            }
            let _ = sender.send(Event::Disconnected);
            repaint.request_repaint();
        });
        Ok(Self { executable, bridge, child, input, events })
    }

    pub fn send(&mut self, message: Value) -> io::Result<()> {
        writeln!(self.input, "{message}")?;
        self.input.flush()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn app_server_command(cwd: &Path, memory: MemoryPreferences) -> io::Result<Command> {
    let mut cmd = Command::new(codex_executable()?);
    let memories_enabled = memory.use_memories || memory.generate_memories;
    cmd.current_dir(cwd)
        .args(["app-server", "--stdio", "--disable", "apps", "--disable", "plugins"])
        .args(["-c", &format!("features.memories={memories_enabled}")])
        .args(["-c", &format!("memories.use_memories={}", memory.use_memories)])
        .args(["-c", &format!("memories.generate_memories={}", memory.generate_memories)])
        .env_remove("CODEX_APP_TOOLS_PIPE_PATH")
        .env_remove("CODEX_THREAD_ID")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(target_os = "macos")]
    add_macos_search_path(&mut cmd);
    Ok(cmd)
}

#[cfg(target_os = "macos")]
fn add_macos_search_path(cmd: &mut Command) {
    // Finder-started apps often miss Homebrew or /usr/local, which an npm Codex launcher can need.
    let mut search: Vec<PathBuf> = std::env::var_os("PATH")
        .as_ref().map(std::env::split_paths).into_iter().flatten().collect();
    search.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    if let Ok(path) = std::env::join_paths(search) { cmd.env("PATH", path); }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ChatGptIdentity {
    pub email: String,
    pub plan: Option<String>,
}

fn parse_identity(reply: &Value) -> Option<ChatGptIdentity> {
    let account = &reply["account"];
    if account["type"] != "chatgpt" { return None; }
    let email = account["email"].as_str()?.trim();
    if email.is_empty() { return None; }
    Some(ChatGptIdentity {
        email: email.to_owned(),
        plan: account["planType"].as_str().map(str::to_owned),
    })
}

pub fn read_chatgpt_identity(
    cwd: PathBuf,
    ctx: &egui::Context,
) -> mpsc::Receiver<Result<Option<ChatGptIdentity>, String>> {
    let (tx, rx) = mpsc::channel();
    let repaint = ctx.clone();
    thread::spawn(move || {
        let result = query_chatgpt_identity(&cwd);
        let _ = tx.send(result);
        repaint.request_repaint();
    });
    rx
}

fn query_chatgpt_identity(cwd: &Path) -> Result<Option<ChatGptIdentity>, String> {
    // The session is read-only and uses the same CLI credential store as the chat. The override
    // only affects this child; no turn is started and no settings or credentials are written.
    let mut child = app_server_command(cwd, MemoryPreferences::default()).and_then(|mut cmd| {
        cmd.args(["-c", "model_provider=\"openai\""]).spawn()
    }).map_err(|e| e.to_string())?;
    let result = (|| {
        let mut input = child.stdin.take().ok_or("Codex không có kênh gửi yêu cầu.")?;
        let output = child.stdout.take().ok_or("Codex không có kênh trả kết quả.")?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(message) = serde_json::from_str::<Value>(&line)
                    && message["id"].is_u64()
                    && tx.send(message).is_err()
                {
                    break;
                }
            }
        });

        let mut send = |message: Value| {
            writeln!(input, "{message}").and_then(|_| input.flush()).map_err(|e| e.to_string())
        };
        let read = |id| -> Result<Value, String> {
            let message = rx.recv_timeout(Duration::from_secs(12)).map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => "Codex chưa trả thông tin tài khoản.".to_owned(),
                mpsc::RecvTimeoutError::Disconnected => "Codex đã đóng kênh thông tin tài khoản.".to_owned(),
            })?;
            if message["id"] != id || !message["result"].is_object() {
                return Err("Codex không cung cấp được thông tin tài khoản từ provider OpenAI.".into());
            }
            Ok(message["result"].clone())
        };
        send(json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"ttpq_account_reader","title":"TTPQ Studio","version":"0.4.2"}
        }}))?;
        read(1)?;
        send(json!({"method":"initialized"}))?;
        send(json!({"id":2,"method":"account/read","params":{"refreshToken":false}}))?;
        read(2).map(|account| parse_identity(&account))
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

pub(crate) fn codex_executable() -> io::Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = codex_executable_override() {
        return Ok(path);
    }
    if let Some((_, path)) = crate::codex_cli::installed() {
        return Ok(path);
    }
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    #[cfg(target_os = "macos")]
    candidates.extend(["/opt/homebrew/bin/codex", "/usr/local/bin/codex"].map(PathBuf::from));
    candidates.into_iter().find(|path| path.is_absolute() && path.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Không tìm thấy Codex CLI."))
}

pub(crate) fn codex_executable_override() -> Option<PathBuf> {
    std::env::var_os("TTPQ_CODEX_BIN").map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_email_and_plan_in_a_chatgpt_account_response() {
        let response = json!({"account":{"type":"chatgpt","email":"editor@example.com","planType":"plus"}});
        assert_eq!(parse_identity(&response),Some(ChatGptIdentity {email:"editor@example.com".into(),plan:Some("plus".into())}));
        assert!(parse_identity(&json!({"account":null})).is_none());
        assert!(parse_identity(&json!({"account":{"type":"apiKey"}})).is_none());
    }
}

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use reqwest::blocking::Client;
use serde_json::{Value, json};
use tungstenite::{
    Message, WebSocket, client::IntoClientRequest, http::HeaderValue, stream::MaybeTlsStream,
};

pub enum CommandMessage {
    RefreshState {
        mode: String,
    },
    LoadSession {
        mode: String,
        session: String,
    },
    LoadPending {
        mode: String,
        session: String,
    },
    Discard {
        mode: String,
        session: String,
        run_id: String,
    },
    OpenProject {
        id: Option<String>,
    },
    ArchiveSession {
        mode: String,
        session: String,
        archived: bool,
    },
    StartTurn(Value),
    UploadAttachments {
        id: u64,
        selection: AttachmentSelection,
        slots: usize,
        remaining_bytes: u64,
    },
    Decision(Value),
    Api(ApiRequest),
    Stop,
    SshConnectWs {
        tab_id: String,
    },
    SshInput {
        tab_id: String,
        data: String,
    },
    SshResize {
        tab_id: String,
        cols: usize,
        rows: usize,
    },
    SshDisconnectWs {
        tab_id: String,
    },
    PickSshKey,
    SftpUploadDialog {
        id: u64,
        tab_id: String,
        remote_dir: String,
    },
    SftpDownloadDialog {
        id: u64,
        tab_id: String,
        remote_path: String,
        filename: String,
    },
}

pub enum EventMessage {
    Status(String),
    Error(String),
    State {
        mode: String,
        value: Value,
    },
    Session {
        mode: String,
        id: String,
        value: Value,
    },
    Pending {
        mode: String,
        id: String,
        value: Value,
    },
    Turn(Value),
    TurnConnected,
    TurnClosed,
    AttachmentsUploaded {
        id: u64,
        result: Result<AttachmentBatch, String>,
    },
    ProjectChanged(Value),
    ProjectFailed(String),
    ArchiveFailed(String),
    SessionArchived {
        mode: String,
        id: String,
        archived: bool,
    },
    Api {
        id: u64,
        key: String,
        result: Result<Value, String>,
    },
    SshWs {
        tab_id: String,
        event: Value,
    },
    SshWsClosed {
        tab_id: String,
        error: Option<String>,
    },
    SshKeyPicked(Option<String>),
}

pub const ATTACHMENT_LIMIT: usize = 8;
pub const ATTACHMENT_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
const ATTACHMENT_MAX_BYTES: u64 = 12 * 1024 * 1024;

pub enum AttachmentSelection {
    Dropped(Vec<PathBuf>),
    PickFiles,
}

#[derive(Default)]
pub struct AttachmentBatch {
    pub files: Vec<(String, u64)>,
    pub issues: Vec<String>,
}

pub struct ApiRequest {
    pub id: u64,
    pub key: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub action: ApiAction,
}

pub enum ApiAction {
    Get,
    Post(Value),
    UploadZip,
    DownloadZip { filename: String },
}

#[derive(Clone)]
struct EventSender {
    sender: Sender<EventMessage>,
    context: eframe::egui::Context,
}

impl EventSender {
    fn send(&self, event: EventMessage) -> Result<(), mpsc::SendError<EventMessage>> {
        let result = self.sender.send(event);
        if result.is_ok() {
            self.context.request_repaint();
        }
        result
    }
}

enum SocketCommand {
    Send(Value),
    Stop,
}

enum SshSocketCmd {
    Send(Value),
    Close,
}

pub fn start(
    root: PathBuf,
    context: eframe::egui::Context,
) -> (Sender<CommandMessage>, Receiver<EventMessage>) {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let event_tx = EventSender {
        sender: event_tx,
        context,
    };
    let active_socket = Arc::new(Mutex::new(None::<Sender<SocketCommand>>));
    let ssh_sockets = Arc::new(Mutex::new(HashMap::<String, Sender<SshSocketCmd>>::new()));

    thread::Builder::new()
        .name("astro-native-network".to_owned())
        .spawn(move || run_worker(root, command_rx, event_tx, active_socket, ssh_sockets))
        .expect("start native network worker");

    (command_tx, event_rx)
}

fn run_worker(
    root: PathBuf,
    commands: Receiver<CommandMessage>,
    events: EventSender,
    active_socket: Arc<Mutex<Option<Sender<SocketCommand>>>>,
    ssh_sockets: Arc<Mutex<HashMap<String, Sender<SshSocketCmd>>>>,
) {
    let mut base_url = match start_or_reuse_backend(&root, &events) {
        Ok(base_url) => base_url,
        Err(error) => {
            let _ = events.send(EventMessage::Error(error));
            return;
        }
    };

    let client = match Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            let _ = events.send(EventMessage::Error(format!(
                "创建 HTTP 客户端失败：{error}"
            )));
            return;
        }
    };

    // Restore the last selected folder through the verified primary service.
    if let Ok(catalog) = get_json(&client, &format!("{base_url}/api/projects"))
        && let Some(id) = catalog["last_project"]
            .as_str()
            .filter(|id| Some(*id) != catalog["current"].as_str())
    {
        match open_project(&client, &base_url, json!({"id":id})) {
            Ok(value) => {
                if let Some(url) = value["base_url"].as_str() {
                    base_url = url.to_owned();
                }
            }
            Err(error) => {
                let _ = events.send(EventMessage::Status(format!(
                    "项目暂不可用，已打开默认项目：{error}"
                )));
            }
        }
    }

    while let Ok(command) = commands.recv() {
        match command {
            CommandMessage::OpenProject { id } => {
                let selection = match id {
                    Some(id) => Ok(Some(json!({"id":id}))),
                    None => choose_project_folder()
                        .map(|path| path.map(|path| json!({"path":path.to_string_lossy()}))),
                };
                match selection.and_then(|payload| {
                    payload
                        .map(|payload| open_project(&client, &base_url, payload))
                        .transpose()
                }) {
                    Ok(Some(value)) => {
                        if let Some(url) = value["base_url"].as_str() {
                            base_url = url.to_owned();
                            let _ = events.send(EventMessage::ProjectChanged(value));
                        } else {
                            let _ = events
                                .send(EventMessage::ProjectFailed("项目服务地址缺失".to_owned()));
                        }
                    }
                    Ok(None) => {
                        let _ = events.send(EventMessage::ProjectChanged(Value::Null));
                    }
                    Err(error) => {
                        let _ = events.send(EventMessage::ProjectFailed(error));
                    }
                }
            }
            CommandMessage::ArchiveSession {
                mode,
                session,
                archived,
            } => {
                let url = format!(
                    "{base_url}/api/sessions/{}/archive?mode={mode}",
                    crate::panels::segment(&session)
                );
                match post_json(&client, &base_url, &url, json!({"archived":archived})) {
                    Ok(_) => {
                        let _ = events.send(EventMessage::SessionArchived {
                            mode,
                            id: session,
                            archived,
                        });
                    }
                    Err(error) => {
                        let _ = events.send(EventMessage::ArchiveFailed(error));
                    }
                }
            }
            CommandMessage::Api(request) => {
                // Slow imports, dialogs and CDP requests must never block stop/approval dispatch.
                let client = client.clone();
                let base_url = base_url.clone();
                let events = events.clone();
                let id = request.id;
                let key = request.key.clone();
                let fallback = events.clone();
                let fallback_key = key.clone();
                if let Err(error) = thread::Builder::new()
                    .name("astro-native-api".to_owned())
                    .spawn(move || {
                        let result = execute_api(&client, &base_url, request);
                        let _ = events.send(EventMessage::Api { id, key, result });
                    })
                {
                    let _ = fallback.send(EventMessage::Api {
                        id,
                        key: fallback_key,
                        result: Err(format!("启动请求失败：{error}")),
                    });
                }
            }
            CommandMessage::UploadAttachments {
                id,
                selection,
                slots,
                remaining_bytes,
            } => {
                let client = client.clone();
                let base_url = base_url.clone();
                let worker_events = events.clone();
                if let Err(error) = thread::Builder::new()
                    .name("astro-native-attachments".into())
                    .spawn(move || {
                        let result = upload_attachments(
                            &client,
                            &base_url,
                            selection,
                            slots,
                            remaining_bytes,
                        );
                        let _ =
                            worker_events.send(EventMessage::AttachmentsUploaded { id, result });
                    })
                {
                    let _ = events.send(EventMessage::AttachmentsUploaded {
                        id,
                        result: Err(format!("无法启动附件上传：{error}")),
                    });
                }
            }
            CommandMessage::RefreshState { mode } => {
                let url = format!("{base_url}/api/state?mode={mode}&archived=all");
                match get_json(&client, &url) {
                    Ok(value) => {
                        let _ = events.send(EventMessage::State { mode, value });
                    }
                    Err(error) => {
                        let _ = events.send(EventMessage::Error(error));
                    }
                }
            }
            CommandMessage::LoadSession { mode, session } => {
                let url = format!("{base_url}/api/sessions/{session}?mode={mode}");
                send_get_result(
                    &client,
                    &url,
                    |value| EventMessage::Session {
                        mode,
                        id: session,
                        value,
                    },
                    &events,
                );
            }
            CommandMessage::LoadPending { mode, session } => {
                let url = format!("{base_url}/api/sessions/{session}/pending?mode={mode}");
                send_get_result(
                    &client,
                    &url,
                    |value| EventMessage::Pending {
                        mode,
                        id: session,
                        value,
                    },
                    &events,
                );
            }
            CommandMessage::Discard {
                mode,
                session,
                run_id,
            } => {
                let url = format!("{base_url}/api/sessions/{session}/discard?mode={mode}");
                let result = client
                    .post(&url)
                    .header("Origin", &base_url)
                    .json(&json!({"run_id": run_id}))
                    .send()
                    .map_err(|error| format!("提交放弃请求失败：{error}"))
                    .and_then(|response| {
                        let status = response.status();
                        if status.is_success() {
                            Ok(())
                        } else {
                            let body = response.text().unwrap_or_default();
                            Err(format!("工作台返回 HTTP {status}：{}", body.trim()))
                        }
                    });
                match result {
                    Ok(()) => {
                        let _ = events.send(EventMessage::Status("待处理任务已放弃".to_owned()));
                        let url = format!("{base_url}/api/sessions/{session}/pending?mode={mode}");
                        send_get_result(
                            &client,
                            &url,
                            |value| EventMessage::Pending {
                                mode,
                                id: session,
                                value,
                            },
                            &events,
                        );
                    }
                    Err(error) => {
                        let _ = events.send(EventMessage::Error(error));
                    }
                }
            }
            CommandMessage::StartTurn(payload) => {
                let (socket_tx, socket_rx) = mpsc::channel();
                if let Ok(mut active) = active_socket.lock() {
                    *active = Some(socket_tx);
                }
                let active = Arc::clone(&active_socket);
                let active_on_error = Arc::clone(&active_socket);
                let event_tx = events.clone();
                let ws_url = base_url.replacen("http://", "ws://", 1) + "/api/run";
                if let Err(error) = thread::Builder::new()
                    .name("astro-native-turn".to_owned())
                    .spawn(move || run_turn(ws_url, payload, event_tx, active, socket_rx))
                {
                    clear_active_socket(&active_on_error);
                    let _ = events.send(EventMessage::Error(format!("启动任务连接失败：{error}")));
                    let _ = events.send(EventMessage::TurnClosed);
                }
            }
            CommandMessage::Decision(value) => {
                send_socket_command(&active_socket, SocketCommand::Send(value));
            }
            CommandMessage::Stop => {
                send_socket_command(&active_socket, SocketCommand::Stop);
            }
            CommandMessage::SshConnectWs { tab_id } => {
                if let Ok(mut map) = ssh_sockets.lock()
                    && let Some(old) = map.remove(&tab_id)
                {
                    let _ = old.send(SshSocketCmd::Close);
                }
                let (ws_tx, ws_rx) = mpsc::channel();
                if let Ok(mut map) = ssh_sockets.lock() {
                    map.insert(tab_id.clone(), ws_tx);
                }
                let map_ref = Arc::clone(&ssh_sockets);
                let event_tx = events.clone();
                let origin_header = base_url.clone();
                let ws_url = format!(
                    "{}/api/ssh/ws/{}",
                    base_url.replacen("http://", "ws://", 1),
                    crate::panels::segment(&tab_id)
                );
                if let Err(error) = thread::Builder::new()
                    .name(format!("astro-ssh-ws-{tab_id}"))
                    .spawn(move || {
                        run_ssh_ws(tab_id, ws_url, origin_header, event_tx, map_ref, ws_rx)
                    })
                {
                    let _ =
                        events.send(EventMessage::Error(format!("无法启动 SSH 终端流：{error}")));
                }
            }
            CommandMessage::SshInput { tab_id, data } => {
                send_ssh_cmd(
                    &ssh_sockets,
                    &tab_id,
                    SshSocketCmd::Send(json!({"kind": "input", "data": data})),
                );
            }
            CommandMessage::SshResize { tab_id, cols, rows } => {
                send_ssh_cmd(
                    &ssh_sockets,
                    &tab_id,
                    SshSocketCmd::Send(json!({"kind": "resize", "cols": cols, "rows": rows})),
                );
            }
            CommandMessage::SshDisconnectWs { tab_id } => {
                if let Ok(mut map) = ssh_sockets.lock()
                    && let Some(tx) = map.remove(&tab_id)
                {
                    let _ = tx.send(SshSocketCmd::Close);
                }
            }
            CommandMessage::PickSshKey => {
                let events = events.clone();
                let _ = thread::Builder::new()
                    .name("astro-pick-ssh-key".into())
                    .spawn(move || {
                        let picked = choose_single_file("选择 SSH 私钥文件").ok().flatten();
                        let _ = events.send(EventMessage::SshKeyPicked(
                            picked.map(|p| p.to_string_lossy().into_owned()),
                        ));
                    });
            }
            CommandMessage::SftpUploadDialog {
                id,
                tab_id,
                remote_dir,
            } => {
                let client = client.clone();
                let base = base_url.clone();
                let events = events.clone();
                let _ = thread::Builder::new()
                    .name("astro-sftp-upload".into())
                    .spawn(move || {
                        let result = sftp_upload_dialog(&client, &base, &tab_id, &remote_dir);
                        let _ = events.send(EventMessage::Api {
                            id,
                            key: format!("ssh_sftp_upload:{tab_id}"),
                            result,
                        });
                    });
            }
            CommandMessage::SftpDownloadDialog {
                id,
                tab_id,
                remote_path,
                filename,
            } => {
                let client = client.clone();
                let base = base_url.clone();
                let events = events.clone();
                let _ = thread::Builder::new()
                    .name("astro-sftp-download".into())
                    .spawn(move || {
                        let result =
                            sftp_download_dialog(&client, &base, &tab_id, &remote_path, &filename);
                        let _ = events.send(EventMessage::Api {
                            id,
                            key: format!("ssh_sftp_download:{tab_id}"),
                            result,
                        });
                    });
            }
        }
    }
}

pub fn api_url(base: &str, path: &str, query: &[(String, String)]) -> Result<reqwest::Url, String> {
    if !path.starts_with("/api/") || path.contains(['?', '#', '\\']) {
        return Err("仅允许本项目 API 路径".to_owned());
    }
    let origin = reqwest::Url::parse(base).map_err(|_| "本机服务地址无效")?;
    let mut url = origin.join(path).map_err(|_| "API 地址无效")?;
    if url.origin() != origin.origin() || !url.path().starts_with("/api/") {
        return Err("拒绝跨服务请求".to_owned());
    }
    if !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query.iter().map(|(k, v)| (k, v)));
    }
    Ok(url)
}

fn upload_attachments(
    client: &Client,
    base: &str,
    selection: AttachmentSelection,
    slots: usize,
    mut remaining_bytes: u64,
) -> Result<AttachmentBatch, String> {
    let mut paths = match selection {
        AttachmentSelection::Dropped(paths) => paths,
        AttachmentSelection::PickFiles => choose_attachment_files()?,
    };
    let mut batch = AttachmentBatch::default();
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    let slots = slots.min(ATTACHMENT_LIMIT);
    if paths.len() > slots {
        batch.issues.push(format!(
            "每轮最多 {ATTACHMENT_LIMIT} 个附件，已跳过超出的文件。"
        ));
        paths.truncate(slots);
    }
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            batch.issues.push("已跳过无法识别文件名的条目。".into());
            continue;
        };
        match upload_one_attachment(client, base, &path, name, remaining_bytes) {
            Ok((path, size)) => {
                remaining_bytes -= size;
                batch.files.push((path, size));
            }
            Err(error) => batch.issues.push(format!("{name}：{error}")),
        }
    }
    Ok(batch)
}

fn upload_one_attachment(
    client: &Client,
    base: &str,
    path: &Path,
    name: &str,
    remaining_bytes: u64,
) -> Result<(String, u64), String> {
    use std::io::Read;
    if !path.is_absolute() || !path.is_file() {
        return Err("请选择本地文件，不支持整目录".into());
    }
    let file = fs::File::open(path).map_err(|_| "无法打开此文件")?;
    let limit = ATTACHMENT_MAX_BYTES.min(remaining_bytes);
    let size = file.metadata().map_err(|_| "无法读取文件大小")?.len();
    if size == 0 || size > limit {
        return Err("文件不能为空；单个最多 12 MiB，每轮合计最多 32 MiB".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取文件内容")?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err("文件为空或超过大小限制".into());
    }
    let size = bytes.len() as u64;
    let url = api_url(base, "/api/attachments", &[("name".into(), name.into())])?;
    let response = client
        .post(url)
        .header("Origin", base)
        .header("Content-Type", "application/octet-stream")
        .body(bytes)
        .send()
        .map_err(|_| "无法连接本机附件服务")?;
    if !response.status().is_success() {
        let mut body = String::new();
        let _ = response.take(1024).read_to_string(&mut body);
        return Err(if body.trim().is_empty() {
            "附件上传失败".into()
        } else {
            body.trim().into()
        });
    }
    let value: Value = response.json().map_err(|_| "本机附件响应无效")?;
    let path = value["path"]
        .as_str()
        .filter(|path| path.starts_with("@upload/") && path.rsplit('/').next() == Some(name))
        .filter(|_| value["size"].as_u64() == Some(size))
        .ok_or("本机附件响应无效")?;
    Ok((path.into(), size))
}

#[cfg(windows)]
fn pwsh_executable() -> Result<PathBuf, String> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("pwsh.exe");
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    for candidate in [
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\Program Files\PowerShell\7-preview\pwsh.exe",
        r"C:\Program Files (x86)\PowerShell\7\pwsh.exe",
    ] {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Ok(path);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let path = PathBuf::from(local)
            .join("Microsoft")
            .join("WindowsApps")
            .join("pwsh.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    Err("未找到 PowerShell 7（pwsh）。请先安装：winget install --id Microsoft.PowerShell".into())
}

fn choose_attachment_files() -> Result<Vec<PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pwsh = pwsh_executable()?;
        let script = "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.OpenFileDialog; $dialog.Title = '选择附件'; $dialog.Multiselect = $true; $dialog.CheckFileExists = $true; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write((ConvertTo-Json -Compress -InputObject @($dialog.FileNames))) }";
        let output = Command::new(pwsh)
            .args(["-NoProfile", "-STA", "-Command", script])
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|_| "无法打开文件选择器；也可以直接拖入附件")?;
        if !output.status.success() {
            return Err("文件选择器未能打开；也可以直接拖入附件".into());
        }
        if output.stdout.is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_slice(&output.stdout).map_err(|_| "文件路径编码无效".into())
    }
    #[cfg(not(windows))]
    {
        Err("请直接拖入附件".into())
    }
}

fn execute_api(client: &Client, base: &str, request: ApiRequest) -> Result<Value, String> {
    use std::io::{Read, Write};
    let url = api_url(base, &request.path, &request.query)?;
    let builder = match &request.action {
        ApiAction::Get | ApiAction::DownloadZip { .. } => client.get(url),
        ApiAction::Post(value) => client.post(url).header("Origin", base).json(value),
        ApiAction::UploadZip => {
            let Some(path) = choose_zip(false, "")? else {
                return Ok(json!({"cancelled": true}));
            };
            let file = fs::File::open(&path).map_err(|_| "无法打开所选 ZIP")?;
            if file.metadata().map_err(|_| "无法读取 ZIP 大小")?.len() > 32 * 1024 * 1024 {
                return Err("技能 ZIP 超过 32 MiB".to_owned());
            }
            let mut bytes = Vec::new();
            file.take(32 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "无法读取 ZIP")?;
            if bytes.len() > 32 * 1024 * 1024 {
                return Err("技能 ZIP 超过 32 MiB".to_owned());
            }
            client
                .post(url)
                .header("Origin", base)
                .header("Content-Type", "application/zip")
                .body(bytes)
        }
    };
    let mut response = builder
        .timeout(Duration::from_secs(90))
        .send()
        .map_err(|error| format!("本机 API 连接失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        let mut body = String::new();
        let _ = response.take(12 * 1024).read_to_string(&mut body);
        return Err(format!("HTTP {}：{}", status.as_u16(), body.trim()));
    }
    if let ApiAction::DownloadZip { filename } = request.action {
        let Some(path) = choose_zip(true, &filename)? else {
            return Ok(json!({"cancelled": true}));
        };
        let mut bytes = Vec::new();
        response
            .take(128 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "下载 ZIP 失败")?;
        if bytes.len() > 128 * 1024 * 1024 {
            return Err("导出超过 128 MiB，请减小实验导出范围".to_owned());
        }
        if !bytes.starts_with(b"PK") {
            return Err("导出响应不是 ZIP".to_owned());
        }
        // Never silently replace an existing user file, even if another process created it after the dialog.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| "不能保存 ZIP；请选择尚不存在的文件名")?;
        file.write_all(&bytes)
            .map_err(|_| "写入 ZIP 失败（文件可能不完整）")?;
        return Ok(json!({"saved_to": path.to_string_lossy(), "bytes": bytes.len()}));
    }
    let mut bytes = Vec::new();
    response
        .by_ref()
        .take(24 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取 API 响应失败")?;
    if bytes.len() > 24 * 1024 * 1024 {
        return Err("响应超过 24 MiB，请使用分页查看".to_owned());
    }
    serde_json::from_slice(&bytes).map_err(|_| "本机 API 返回了无效 JSON".to_owned())
}

fn choose_zip(save: bool, filename: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pwsh = pwsh_executable()?;
        // Arguments and filenames are data, not interpolated PowerShell source.
        let script = if save {
            "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.SaveFileDialog; $dialog.Filter = 'ZIP (*.zip)|*.zip'; $dialog.FileName = $env:ASTRO_EXPORT_FILENAME; $dialog.OverwritePrompt = $false; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($dialog.FileName) }"
        } else {
            "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.OpenFileDialog; $dialog.Filter = 'ZIP (*.zip)|*.zip'; $dialog.CheckFileExists = $true; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($dialog.FileName) }"
        };
        let output = Command::new(pwsh)
            .args(["-NoProfile", "-STA", "-Command", script])
            .env("ASTRO_EXPORT_FILENAME", filename)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|_| "无法打开原生文件选择器；请确认项目要求的 PowerShell 7（pwsh）可用")?;
        if !output.status.success() {
            return Err("文件选择器未能打开".to_owned());
        }
        let path = String::from_utf8(output.stdout).map_err(|_| "文件路径编码无效")?;
        Ok((!path.trim().is_empty()).then(|| PathBuf::from(path.trim())))
    }
    #[cfg(not(windows))]
    {
        let _ = (save, filename);
        Err("当前文件选择器仅支持 Windows".to_owned())
    }
}

fn choose_project_folder() -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pwsh = pwsh_executable()?;
        let script = "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.FolderBrowserDialog; $dialog.Description = '选择 Projects 项目文件夹'; $dialog.UseDescriptionForTitle = $true; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($dialog.SelectedPath) }";
        let output = Command::new(pwsh)
            .args(["-NoProfile", "-STA", "-Command", script])
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|_| "无法打开项目文件夹选择器".to_owned())?;
        if !output.status.success() {
            return Err("项目文件夹选择器未能打开".into());
        }
        let path = String::from_utf8(output.stdout).map_err(|_| "项目路径编码无效".to_owned())?;
        Ok((!path.trim().is_empty()).then(|| PathBuf::from(path.trim())))
    }
    #[cfg(not(windows))]
    {
        Err("当前项目文件夹选择器需要 Windows".into())
    }
}

fn post_json(client: &Client, base: &str, url: &str, payload: Value) -> Result<Value, String> {
    let response = client
        .post(url)
        .header("Origin", base)
        .json(&payload)
        .send()
        .map_err(|error| format!("提交请求失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}：{}",
            response.text().unwrap_or_default().trim()
        ));
    }
    response
        .json()
        .map_err(|_| "工作台返回了无效 JSON".to_owned())
}

fn open_project(client: &Client, base: &str, payload: Value) -> Result<Value, String> {
    let value = post_json(client, base, &format!("{base}/api/projects/open"), payload)?;
    let target = value["base_url"].as_str().ok_or("项目服务地址缺失")?;
    let url = reqwest::Url::parse(target).map_err(|_| "项目服务地址无效")?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("项目服务必须使用本机回环地址".into());
    }
    match health(client, target)? {
        Health::Project(workspace)
            if same_path(
                Path::new(&workspace),
                Path::new(value["path"].as_str().unwrap_or_default()),
            ) =>
        {
            Ok(value)
        }
        _ => Err("项目服务身份或工作区路径不匹配".into()),
    }
}

fn send_get_result(
    client: &Client,
    url: &str,
    event: impl FnOnce(Value) -> EventMessage,
    events: &EventSender,
) {
    match get_json(client, url) {
        Ok(value) => {
            let _ = events.send(event(value));
        }
        Err(error) => {
            let _ = events.send(EventMessage::Error(error));
        }
    }
}

fn start_or_reuse_backend(root: &Path, events: &EventSender) -> Result<String, String> {
    let mut port = configured_port(root);
    let client = Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(400))
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("创建本机连接失败：{error}"))?;

    let runtime_file = root.join(".workbench/native-backend.json");
    let saved_port = fs::read_to_string(&runtime_file)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["port"].as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0);
    let configured_url = format!("http://127.0.0.1:{port}");
    match health(&client, &configured_url)? {
        Health::Project(workspace) if same_path(Path::new(&workspace), root) => {
            let _ = fs::remove_file(&runtime_file);
            let _ = events.send(EventMessage::Status(format!("已连接项目服务 · {port}")));
            return Ok(configured_url);
        }
        Health::Project(workspace) => {
            return Err(format!("端口 {port} 已被另一个工作区占用：{workspace}"));
        }
        Health::Other => {
            return Err(format!("端口 {port} 已有其他服务，无法确认它属于当前项目"));
        }
        Health::Unavailable => {
            if let Some(saved_port) = saved_port.filter(|p| *p != port) {
                let saved_url = format!("http://127.0.0.1:{saved_port}");
                if matches!(health(&client, &saved_url)?, Health::Project(ref workspace) if same_path(Path::new(workspace), root))
                {
                    let _ = events.send(EventMessage::Status(format!(
                        "已连接项目服务 · {saved_port}"
                    )));
                    return Ok(saved_url);
                }
            }
            let _ = fs::remove_file(&runtime_file);
        }
        Health::Outdated(workspace) if same_path(Path::new(&workspace), root) => {
            if let Some(saved_port) = saved_port.filter(|p| *p != port) {
                let saved_url = format!("http://127.0.0.1:{saved_port}");
                if matches!(health(&client, &saved_url)?, Health::Project(ref saved_ws) if same_path(Path::new(saved_ws), root))
                {
                    let _ = events.send(EventMessage::Status(format!(
                        "已连接项目服务 · {saved_port}"
                    )));
                    return Ok(saved_url);
                }
            }
            let _ = fs::remove_file(&runtime_file);
            port = std::net::TcpListener::bind(("127.0.0.1", 0))
                .and_then(|listener| listener.local_addr())
                .map_err(|e| format!("分配本机端口失败：{e}"))?
                .port();
            let _ = events.send(EventMessage::Status(
                "检测到旧版服务，正在独立端口启动更新版本…".into(),
            ));
        }
        Health::Outdated(workspace) => {
            return Err(format!("端口 {port} 属于其他工作区：{workspace}"));
        }
    }
    let base_url = format!("http://127.0.0.1:{port}");

    let _ = events.send(EventMessage::Status(
        "正在启动 Python 工作台服务…".to_owned(),
    ));
    launch_python(root, port)?;

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(250));
        match health(&client, &base_url)? {
            Health::Project(workspace) if same_path(Path::new(&workspace), root) => {
                let _ = events.send(EventMessage::Status(format!("已连接项目服务 · {port}")));
                let _ = fs::write(&runtime_file, json!({"port":port}).to_string());
                return Ok(base_url);
            }
            Health::Project(workspace) => {
                return Err(format!("端口 {port} 已被另一个工作区占用：{workspace}"));
            }
            Health::Other => {
                return Err(format!("端口 {port} 已有其他服务，无法确认它属于当前项目"));
            }
            Health::Unavailable => {}
            Health::Outdated(_) => {
                return Err("启动的服务版本与原生工作台不匹配，请重新启动工作台。".into());
            }
        }
    }

    Err("等待 Python 工作台服务启动超时。请检查 .conda 环境和项目依赖。".to_owned())
}

enum Health {
    Project(String),
    Outdated(String),
    Other,
    Unavailable,
}

fn health(client: &Client, base_url: &str) -> Result<Health, String> {
    let response = match client.get(format!("{base_url}/api/health")).send() {
        Ok(response) => response,
        Err(_) => return Ok(Health::Unavailable),
    };
    if !response.status().is_success() {
        return Ok(Health::Other);
    }
    let value: Value = match response.json() {
        Ok(value) => value,
        Err(_) => return Ok(Health::Other),
    };
    if value["service"] == "astro-agent-workbench"
        && value["protocol"] == 2
        && let Some(workspace) = value["workspace"].as_str()
    {
        let compatible = [
            "native_workbench_v1",
            "session_archive",
            "projects",
            "approval_modes",
            "message_details_v1",
            "agent_attachments",
            "ssh_workbench_v1",
            "mode_prompts_v1",
        ]
        .iter()
        .all(|required| {
            value["capabilities"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(required)))
        });
        if !compatible || value["source_changed"] == true {
            return Ok(Health::Outdated(workspace.to_owned()));
        }
        return Ok(Health::Project(workspace.to_owned()));
    }
    Ok(Health::Other)
}

fn launch_python(root: &Path, port: u16) -> Result<(), String> {
    let candidates = [
        root.join(".conda/python.exe"),
        root.join(".conda/Scripts/python.exe"),
    ];
    let python = candidates
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            "未找到项目 Python。请先创建 .conda 环境并安装 requirements.txt。".to_owned()
        })?;

    let mut command = Command::new(python);
    command
        .current_dir(root)
        .arg("workspace.py")
        .arg("--port")
        .arg(port.to_string())
        .arg("--no-warmup");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }

    command
        .spawn()
        .map_err(|error| format!("启动 Python 工作台失败：{error}"))?;
    Ok(())
}

fn configured_port(root: &Path) -> u16 {
    fs::read_to_string(root.join(".workbench/settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value["port"].as_u64())
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .unwrap_or(8765)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn get_json(client: &Client, url: &str) -> Result<Value, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| format!("连接工作台服务失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(format!("工作台返回 HTTP {status}：{}", body.trim()));
    }
    response
        .json()
        .map_err(|error| format!("读取工作台响应失败：{error}"))
}

fn run_turn(
    url: String,
    payload: Value,
    events: EventSender,
    active_socket: Arc<Mutex<Option<Sender<SocketCommand>>>>,
    socket_rx: Receiver<SocketCommand>,
) {
    if let Err(error) = open_turn(&url, payload, &events, socket_rx) {
        let _ = events.send(EventMessage::Error(error));
    }
    clear_active_socket(&active_socket);
    let _ = events.send(EventMessage::TurnClosed);
}

fn open_turn(
    url: &str,
    payload: Value,
    events: &EventSender,
    socket_rx: Receiver<SocketCommand>,
) -> Result<(), String> {
    let mut request = url
        .into_client_request()
        .map_err(|error| format!("创建 WebSocket 请求失败：{error}"))?;
    let origin = url
        .strip_prefix("ws://")
        .and_then(|rest| rest.split('/').next())
        .ok_or_else(|| "工作台地址格式无效".to_owned())?;
    let origin = format!("http://{origin}");
    request.headers_mut().insert(
        "Origin",
        HeaderValue::from_str(&origin).map_err(|error| format!("设置 Origin 失败：{error}"))?,
    );

    let (mut socket, _) = tungstenite::connect(request)
        .map_err(|error| format!("连接工作台 WebSocket 失败：{error}"))?;
    set_read_timeout(&mut socket)?;
    socket
        .send(Message::Text(payload.to_string().into()))
        .map_err(|error| format!("提交任务失败：{error}"))?;

    let _ = events.send(EventMessage::TurnConnected);
    let mut terminal_event_received = false;

    loop {
        for command in socket_rx.try_iter() {
            let value = match command {
                SocketCommand::Send(value) => value,
                SocketCommand::Stop => json!({"kind": "stop"}),
            };
            socket
                .send(Message::Text(value.to_string().into()))
                .map_err(|error| format!("发送任务控制请求失败：{error}"))?;
        }

        match socket.read() {
            Ok(Message::Text(text)) => {
                let event: Value = serde_json::from_str(text.as_ref())
                    .map_err(|error| format!("解析工作台事件失败：{error}"))?;
                terminal_event_received |= is_terminal_turn_event(&event);
                let _ = events.send(EventMessage::Turn(event));
            }
            Ok(Message::Close(_)) => {
                if !terminal_event_received {
                    return Err(premature_close_error());
                }
                break;
            }
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => {}
            Ok(Message::Binary(_)) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                if !terminal_event_received {
                    return Err(premature_close_error());
                }
                break;
            }
            Err(error) => return Err(format!("WebSocket 连接中断：{error}")),
        }
    }

    Ok(())
}

fn send_ssh_cmd(
    ssh_sockets: &Arc<Mutex<HashMap<String, Sender<SshSocketCmd>>>>,
    tab_id: &str,
    cmd: SshSocketCmd,
) {
    if let Ok(map) = ssh_sockets.lock()
        && let Some(tx) = map.get(tab_id)
    {
        let _ = tx.send(cmd);
    }
}

fn run_ssh_ws(
    tab_id: String,
    ws_url: String,
    origin_header: String,
    events: EventSender,
    ssh_sockets: Arc<Mutex<HashMap<String, Sender<SshSocketCmd>>>>,
    ws_rx: Receiver<SshSocketCmd>,
) {
    let mut request = match ws_url.into_client_request() {
        Ok(r) => r,
        Err(err) => {
            let _ = events.send(EventMessage::SshWsClosed {
                tab_id,
                error: Some(format!("SSH 终端地址无效：{err}")),
            });
            return;
        }
    };
    if let Ok(origin) = HeaderValue::from_str(&origin_header) {
        request.headers_mut().insert("Origin", origin);
    }
    let (mut socket, _) = match tungstenite::connect(request) {
        Ok(pair) => pair,
        Err(err) => {
            if let Ok(mut map) = ssh_sockets.lock() {
                map.remove(&tab_id);
            }
            let _ = events.send(EventMessage::SshWsClosed {
                tab_id,
                error: Some(format!("连接 SSH 终端 WebSocket 失败：{err}")),
            });
            return;
        }
    };
    if let Err(err) = set_ssh_read_timeout(&mut socket) {
        if let Ok(mut map) = ssh_sockets.lock() {
            map.remove(&tab_id);
        }
        let _ = events.send(EventMessage::SshWsClosed {
            tab_id,
            error: Some(err),
        });
        return;
    }

    let mut close_err: Option<String> = None;
    'outer: loop {
        for cmd in ws_rx.try_iter() {
            match cmd {
                SshSocketCmd::Send(val) => {
                    if let Err(err) = socket.send(Message::Text(val.to_string().into())) {
                        close_err = Some(format!("发送终端输入失败：{err}"));
                        break 'outer;
                    }
                }
                SshSocketCmd::Close => {
                    let _ = socket.close(None);
                    break 'outer;
                }
            }
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(event) = serde_json::from_str::<Value>(text.as_ref()) {
                    let closed = event["kind"].as_str() == Some("closed");
                    let _ = events.send(EventMessage::SshWs {
                        tab_id: tab_id.clone(),
                        event,
                    });
                    if closed {
                        break;
                    }
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) | Ok(Message::Frame(_)) | Ok(Message::Binary(_)) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                thread::sleep(Duration::from_millis(8));
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => break,
            Err(error) => {
                close_err = Some(format!("SSH 终端流中断：{error}"));
                break;
            }
        }
    }
    if let Ok(mut map) = ssh_sockets.lock() {
        map.remove(&tab_id);
    }
    let _ = events.send(EventMessage::SshWsClosed {
        tab_id,
        error: close_err,
    });
}

fn set_ssh_read_timeout(socket: &mut WebSocket<MaybeTlsStream<std::net::TcpStream>>) -> Result<(), String> {
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .map_err(|_| "设置 SSH 终端读取超时失败".to_owned()),
        _ => Ok(()),
    }
}

fn choose_single_file(title: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pwsh = pwsh_executable()?;
        let script = "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.OpenFileDialog; $dialog.Title = $env:ASTRO_PICK_TITLE; $dialog.CheckFileExists = $true; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($dialog.FileName) }";
        let output = Command::new(pwsh)
            .args(["-NoProfile", "-STA", "-Command", script])
            .env("ASTRO_PICK_TITLE", title)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|_| "无法打开文件选择器".to_owned())?;
        if !output.status.success() {
            return Err("文件选择器未能打开".into());
        }
        let path = String::from_utf8(output.stdout).map_err(|_| "文件路径编码无效".to_owned())?;
        Ok((!path.trim().is_empty()).then(|| PathBuf::from(path.trim())))
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Err("当前文件选择器仅支持 Windows".into())
    }
}

fn choose_save_file(filename: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let pwsh = pwsh_executable()?;
        let script = "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.SaveFileDialog; $dialog.FileName = $env:ASTRO_SAVE_FILENAME; $dialog.OverwritePrompt = $true; if ($dialog.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); [Console]::Write($dialog.FileName) }";
        let output = Command::new(pwsh)
            .args(["-NoProfile", "-STA", "-Command", script])
            .env("ASTRO_SAVE_FILENAME", filename)
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|_| "无法打开保存对话框".to_owned())?;
        if !output.status.success() {
            return Err("保存对话框未能打开".into());
        }
        let path = String::from_utf8(output.stdout).map_err(|_| "文件路径编码无效".to_owned())?;
        Ok((!path.trim().is_empty()).then(|| PathBuf::from(path.trim())))
    }
    #[cfg(not(windows))]
    {
        let _ = filename;
        Err("当前保存对话框仅支持 Windows".into())
    }
}

fn sftp_upload_dialog(
    client: &Client,
    base: &str,
    tab_id: &str,
    remote_dir: &str,
) -> Result<Value, String> {
    let paths = choose_attachment_files()?;
    if paths.is_empty() {
        return Ok(json!({"cancelled": true}));
    }
    let url = format!(
        "{base}/api/ssh/tabs/{}/sftp/upload-local",
        crate::panels::segment(tab_id)
    );
    let mut uploaded = Vec::new();
    for p in paths {
        let res = post_json(
            client,
            base,
            &url,
            json!({
                "local_path": p.to_string_lossy(),
                "remote_dir": remote_dir,
            }),
        )?;
        uploaded.push(res);
    }
    Ok(json!({"ok": true, "count": uploaded.len(), "files": uploaded}))
}

fn sftp_download_dialog(
    client: &Client,
    base: &str,
    tab_id: &str,
    remote_path: &str,
    filename: &str,
) -> Result<Value, String> {
    let Some(dst) = choose_save_file(filename)? else {
        return Ok(json!({"cancelled": true}));
    };
    let url = format!(
        "{base}/api/ssh/tabs/{}/sftp/download-local",
        crate::panels::segment(tab_id)
    );
    post_json(
        client,
        base,
        &url,
        json!({
            "remote_path": remote_path,
            "local_path": dst.to_string_lossy(),
        }),
    )
}

fn is_terminal_turn_event(event: &Value) -> bool {
    matches!(
        event["kind"].as_str(),
        Some("done" | "error" | "stopped" | "compact")
    )
}

fn premature_close_error() -> String {
    "工作台在发送最终结果前关闭了 WebSocket；本轮未收到 done、error、stopped 或 compact 事件。"
        .to_owned()
}

fn set_read_timeout(
    socket: &mut WebSocket<MaybeTlsStream<std::net::TcpStream>>,
) -> Result<(), String> {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|error| format!("设置 WebSocket 读取间隔失败：{error}")),
        _ => Err("本机 WebSocket 未建立为明文回环连接".to_owned()),
    }
}

fn send_socket_command(
    active_socket: &Arc<Mutex<Option<Sender<SocketCommand>>>>,
    command: SocketCommand,
) {
    if let Ok(active) = active_socket.lock()
        && let Some(sender) = active.as_ref()
    {
        let _ = sender.send(command);
    }
}

fn clear_active_socket(active_socket: &Arc<Mutex<Option<Sender<SocketCommand>>>>) {
    if let Ok(mut active) = active_socket.lock() {
        *active = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EventMessage, EventSender, is_terminal_turn_event, open_turn, premature_close_error,
    };
    use serde_json::json;
    use std::{net::TcpListener, sync::mpsc, thread};
    use tungstenite::Message;

    fn mock_server(events: Vec<serde_json::Value>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut socket = tungstenite::accept(stream).unwrap();
            let _request = socket.read().unwrap();
            for event in events {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .unwrap();
            }
            socket.send(Message::Close(None)).unwrap();
        });
        (format!("ws://{address}/api/run"), server)
    }

    fn test_event_sender() -> (EventSender, mpsc::Receiver<EventMessage>) {
        let (sender, receiver) = mpsc::channel();
        (
            EventSender {
                sender,
                context: eframe::egui::Context::default(),
            },
            receiver,
        )
    }

    #[test]
    fn only_terminal_turn_events_allow_a_clean_websocket_close() {
        for kind in ["done", "error", "stopped", "compact"] {
            assert!(is_terminal_turn_event(&json!({"kind": kind})));
        }
        for kind in ["session", "status", "delta", "tool", "approval", "question"] {
            assert!(!is_terminal_turn_event(&json!({"kind": kind})));
        }
    }

    #[test]
    fn premature_close_error_explains_that_no_final_event_arrived() {
        let error = premature_close_error();
        assert!(error.contains("最终结果前关闭"));
        assert!(error.contains("done"));
    }

    #[test]
    fn websocket_close_before_terminal_event_is_reported_as_an_error() {
        let (url, server) = mock_server(vec![json!({"kind":"session","id":"test"})]);
        let (events, _receiver) = test_event_sender();
        let (_socket_tx, socket_rx) = mpsc::channel();

        let result = open_turn(&url, json!({"text":"test"}), &events, socket_rx);

        assert!(result.unwrap_err().contains("最终结果前关闭"));
        server.join().unwrap();
    }

    #[test]
    fn websocket_close_after_terminal_event_is_clean() {
        let (url, server) = mock_server(vec![json!({"kind":"done","markdown":"ok"})]);
        let (events, receiver) = test_event_sender();
        let (_socket_tx, socket_rx) = mpsc::channel();

        open_turn(&url, json!({"text":"test"}), &events, socket_rx).unwrap();

        assert!(
            matches!(receiver.try_iter().last(), Some(EventMessage::Turn(event)) if event["kind"] == "done")
        );
        server.join().unwrap();
    }
}

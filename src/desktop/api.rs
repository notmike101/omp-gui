use std::{
    net::IpAddr,
    process::{Child, Command},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

#[derive(Clone, Deserialize)]
pub(super) struct HostFile {
    url: String,
    token: String,
}

impl HostFile {
    pub(super) fn validate_url(raw: &str) -> Option<&str> {
        let origin = raw.strip_suffix('/').unwrap_or(raw);
        let (host, port) = origin.strip_prefix("http://")?.rsplit_once(':')?;
        let ip = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host)
            .parse::<IpAddr>()
            .ok()?;
        let port = port.parse::<u16>().ok()?;
        (ip.is_loopback() && port != 0).then_some(origin)
    }

    fn read() -> Result<Self, String> {
        let path = super::state::data_dir()
            .ok_or("No absolute per-user data directory")?
            .join("host.json");
        let bytes = std::fs::read(path).map_err(|error| format!("Reading host.json: {error}"))?;
        let mut file: Self = serde_json::from_slice(&bytes).map_err(|_| "Invalid host.json")?;
        file.url = Self::validate_url(&file.url)
            .ok_or("host.json must specify a loopback HTTP origin with a port")?
            .to_owned();
        if file.token.is_empty() || !file.token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("Invalid host token in host.json".into());
        }
        Ok(file)
    }

    fn request<T: DeserializeOwned>(
        &self,
        agent: &ureq::Agent,
        method: &str,
        path: &str,
        query: &[(&'static str, String)],
        body: Option<Value>,
    ) -> Result<T, String> {
        let url = format!("{}{path}", self.url);
        let mut request = agent
            .request(method, &url)
            .set("Authorization", &format!("Bearer {}", self.token))
            .set("Accept", "application/json");
        if method == "POST" && path.starts_with("/v1/engine/") {
            request = request.timeout(Duration::from_secs(780));
        } else if path == "/v1/engine/releases"
            || path.starts_with("/v1/providers")
            || (path.starts_with("/v1/workspaces/") && path.contains("/management"))
        {
            request = request.timeout(Duration::from_secs(180));
        } else if path == "/v1/environments" {
            request = request.timeout(Duration::from_secs(22));
        }
        for (key, value) in query {
            request = request.query(key, value);
        }
        let response = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        match response {
            Ok(response) if response.status() == 204 => serde_json::from_value(Value::Null)
                .map_err(|_| "The host returned an empty response".into()),
            Ok(response) if (200..300).contains(&response.status()) => response
                .into_json()
                .map_err(|_| "The host returned invalid JSON".into()),
            Ok(response) | Err(ureq::Error::Status(_, response)) => {
                let status = response.status();
                Err(response
                    .into_json::<ApiError>()
                    .map(|body| body.error)
                    .unwrap_or_else(|_| format!("Host returned HTTP {status}")))
            }
            Err(ureq::Error::Transport(error)) => {
                Err(format!("Host connection failed ({:?})", error.kind()))
            }
        }
    }
}

#[derive(Deserialize)]
struct ApiError {
    error: String,
}

#[derive(Deserialize)]
pub(super) struct Hello {
    pub version: u32,
    pub engine: Engine,
    pub capabilities: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct Engine {
    pub path: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Workspace {
    pub id: String,
    pub project: String,
    pub name: String,
    pub roots: Vec<Root>,
    pub revision: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Root {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub path: String,
    pub environment: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct Session {
    pub id: String,
    pub workspace_id: String,
    pub root_id: String,
    pub name: String,
    pub status: String,
    pub interruption_reason: Option<InterruptionReason>,
    pub model: Option<Value>,
    pub cwd: String,
    #[serde(default = "windows_environment")]
    pub environment: String,
    pub archived: bool,
    pub pinned: bool,
    pub omp_file: Option<String>,
    pub root_registered: Option<bool>,
    pub execution_block: Option<ExecutionBlock>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum ExecutionBlock {
    RootRelocated,
    RootRemoved,
    ContextChanged,
    EnvironmentUnavailable,
    #[serde(other)]
    Unknown,
}

fn windows_environment() -> String {
    "windows".into()
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InterruptionReason {
    HostShutdown,
    HostExit,
    HostRestartUnknown,
    OsRestart,
    EngineExit,
    #[serde(other)]
    Unknown,
}

impl Session {
    pub fn execution_block_message(&self) -> Option<&'static str> {
        match self.execution_block {
            Some(ExecutionBlock::RootRelocated) => {
                Some("This session belongs to the root’s original checkout.")
            }
            Some(ExecutionBlock::ContextChanged) => {
                Some("This session’s context roots changed. Restore them or start a new session.")
            }
            Some(ExecutionBlock::RootRemoved) => Some("This session’s execution root was removed."),
            Some(ExecutionBlock::EnvironmentUnavailable) => {
                Some("This session uses WSL, which is unavailable in this build.")
            }
            Some(ExecutionBlock::Unknown) => {
                Some("This session’s execution target is unavailable.")
            }
            None if self.root_registered == Some(false) => {
                Some("This session’s execution root was removed.")
            }
            None => None,
        }
    }

    pub fn status_label(&self) -> &str {
        if self.status != "interrupted" {
            return &self.status;
        }
        match self.interruption_reason {
            Some(InterruptionReason::HostShutdown) => "Interrupted by host shutdown",
            Some(InterruptionReason::HostExit) => "Interrupted by unexpected host exit",
            Some(InterruptionReason::HostRestartUnknown) => "Interrupted after host restart",
            Some(InterruptionReason::OsRestart) => "Interrupted by Windows restart",
            Some(InterruptionReason::EngineExit) => "Interrupted by OMP exit",
            _ => &self.status,
        }
    }

    pub fn uses_directory(&self, environment: &str, path: &str) -> bool {
        !self.archived
            && self.environment == environment
            && (self.cwd == path
                || (environment == "windows" && self.cwd.to_lowercase() == path.to_lowercase()))
    }
}

#[derive(Deserialize)]
pub(super) struct ShutdownPreview {
    pub affected: Vec<Session>,
    #[serde(default)]
    pub terminals: Vec<ShutdownTerminal>,
    pub engine_change: Option<ShutdownEngineChange>,
}

#[derive(Deserialize)]
pub(super) struct ShutdownEngineChange {
    pub operation: String,
    pub environment: String,
}

#[derive(Deserialize)]
pub(super) struct ShutdownTerminal {
    pub id: String,
    pub cwd: String,
    pub shell: String,
    pub environment: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct EventPage {
    pub events: Vec<Event>,
    pub cursor: u64,
    pub gap: bool,
    pub status: String,
    pub interruption_reason: Option<InterruptionReason>,
    pub epoch: String,
    pub pending: Vec<Value>,
    pub attached: bool,
    #[serde(default)]
    pub mcp_lifecycle: bool,
    #[serde(default)]
    pub mcp_oauth: bool,
    #[serde(default)]
    pub goal_editing: bool,
    #[serde(default)]
    pub guided_goal: bool,
    #[serde(default)]
    pub loop_supported: bool,
    #[serde(default)]
    pub plan_supported: bool,
    #[serde(default)]
    pub vibe_supported: bool,
    pub deletable_session_id: Option<String>,
    #[serde(default)]
    pub mcp_unauth: bool,
    pub mcp_auth_url: Option<String>,
    pub extension_presentation: Option<omp_gui::extension_presentation::ExtensionPresentation>,
    pub root_registered: Option<bool>,
    pub execution_block: Option<ExecutionBlock>,
}

#[derive(Deserialize)]
pub(super) struct Event {
    pub seq: u64,
    pub event: Value,
}

#[derive(Deserialize)]
pub(super) struct Review {
    pub branch: Option<String>,
    pub status: String,
    pub diff: String,
    pub staged: String,
    pub token: String,
    #[serde(default)]
    pub files: Vec<ReviewFile>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Deserialize)]
pub(super) struct ReviewFile {
    pub path: String,
    pub old_path: Option<String>,
    pub index: char,
    pub worktree: char,
    pub binary: bool,
}

#[derive(Deserialize)]
pub(super) struct FileReview {
    pub file: ReviewFile,
    pub token: String,
    pub diff: String,
    pub staged: String,
    pub hunks: Vec<ReviewHunk>,
}

#[derive(Deserialize)]
pub(super) struct ReviewHunk {
    pub id: String,
    pub side: String,
    pub header: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Files {
    Directory {
        entries: Vec<FileEntry>,
    },
    Text {
        text: String,
        path: String,
        omp_mention: Option<String>,
    },
}

#[derive(Deserialize)]
pub(super) struct FileEntry {
    pub name: String,
    pub path: String,
    pub directory: bool,
}

#[derive(Clone)]
pub(super) enum Reply {
    Connect,
    Disconnected,
    Workspaces,
    Sessions,
    HistoryList(String),
    SavedHistory { request: uuid::Uuid, page: usize },
    HistoryExport,
    SharedDraftRead(String),
    SharedDraftWrite(String),
    WorkspaceCreated,
    WorkspaceEdited,
    SessionCreated,
    SessionRenamed,
    Events(String),
    Action { session: String, id: String },
    Detach(String),
    ShutdownPreview,
    ShutdownConfirm,
    Engine(uuid::Uuid),
    EngineChanged(uuid::Uuid),
    EngineProgress,
    EngineRelease(String),
    Providers,
    ProviderSaved,
    ProviderRemoved,
    ProviderChecked,
    ProviderAccounts,
    Remote { method: &'static str },
    Worktrees(super::worktrees::Operation),
    Management(uuid::Uuid),
    Terminals,
    TerminalCreated,
    TerminalEvents(String),
    TerminalResized(String, u16, u16),
    TerminalInput,
    TerminalClosed(String),
    TerminalStopped(String),
    Review(u64),
    Files(u64),
    FileSearch(String),
    ReviewFile(u64),
    EditorOpened,
}

pub(super) enum Request {
    Connect,
    ProfileSettings {
        id: uuid::Uuid,
        executable: Option<std::path::PathBuf>,
        route: &'static str,
        edit: Option<Value>,
    },
    Http {
        reply: Reply,
        path: String,
        query: Vec<(&'static str, String)>,
        body: Option<Value>,
    },
}

pub(super) struct Worker {
    pub send: Sender<Request>,
    pub receive: Receiver<(Reply, Result<Value, String>)>,
}

impl Worker {
    #[cfg(all(test, windows))]
    pub(super) fn disconnected() -> (Self, Receiver<Request>) {
        let (send, requests) = mpsc::channel();
        let (_, receive) = mpsc::channel();
        (Self { send, receive }, requests)
    }

    pub(super) fn start(ctx: egui::Context) -> Self {
        let (send, requests) = mpsc::channel();
        let (results, receive) = mpsc::channel();
        thread::spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .try_proxy_from_env(false)
                .redirects(0)
                .timeout_connect(Duration::from_millis(550))
                .timeout(Duration::from_secs(5))
                .build();
            let mut host: Option<HostFile> = None;
            let mut child: Option<Child> = None;
            while let Ok(request) = requests.recv() {
                let (reply, result) = match request {
                    Request::Connect => {
                        let result = connect(&agent, &mut child).map(|(file, hello)| {
                            host = Some(file);
                            hello
                        });
                        if result.is_err() {
                            host = None;
                        }
                        (Reply::Connect, result)
                    }
                    Request::ProfileSettings {
                        id,
                        executable,
                        route,
                        edit,
                    } => {
                        let results = results.clone();
                        let ctx = ctx.clone();
                        thread::spawn(move || {
                            let result = (|| {
                                let exe = match executable {
                                    Some(exe) => exe,
                                    None => omp_gui::install::discover_candidates(&super::state::data_dir().ok_or("Cannot locate the OMP GUI data directory")?, None)
                                        .into_iter().find(|exe| omp_gui::install::probe_engine(exe).is_ok())
                                        .ok_or_else(|| "Could not find the supported OMP executable for profile settings.".to_owned())?,
                                };
                                omp_gui::local_profile_settings(exe, route, edit)
                                    .map_err(|e| e.to_string())
                            })();
                            let _ = results.send((Reply::Management(id), result));
                            ctx.request_repaint();
                        });
                        continue;
                    }
                    Request::Http {
                        reply,
                        path,
                        query,
                        body,
                    } => {
                        let method = if let Reply::Remote { method } = &reply {
                            *method
                        } else if matches!(reply, Reply::TerminalClosed(_) | Reply::ProviderRemoved)
                        {
                            "DELETE"
                        } else if matches!(
                            reply,
                            Reply::SessionRenamed
                                | Reply::WorkspaceEdited
                                | Reply::SharedDraftWrite(_)
                        ) {
                            "PATCH"
                        } else if body.is_some() {
                            "POST"
                        } else {
                            "GET"
                        };
                        if matches!(
                            reply,
                            Reply::EngineChanged(_)
                                | Reply::EngineProgress
                                | Reply::Engine(_)
                                | Reply::EngineRelease(_)
                                | Reply::Management(_)
                                | Reply::Providers
                                | Reply::ProviderSaved
                                | Reply::ProviderRemoved
                                | Reply::ProviderChecked
                                | Reply::ProviderAccounts
                        ) {
                            let host = host.clone();
                            let agent = agent.clone();
                            let results = results.clone();
                            let ctx = ctx.clone();
                            thread::spawn(move || {
                                let result = host
                                    .as_ref()
                                    .ok_or_else(|| "Connect to the host first".to_owned())
                                    .and_then(|file| {
                                        file.request(&agent, method, &path, &query, body)
                                    });
                                let _ = results.send((reply, result));
                                ctx.request_repaint();
                            });
                            continue;
                        }
                        let result = host
                            .as_ref()
                            .ok_or("Connect to the host first".into())
                            .and_then(|file| file.request(&agent, method, &path, &query, body));
                        // A deleted session can fail polling while its host is still healthy.
                        if result.is_err()
                            && matches!(reply, Reply::Sessions | Reply::Events(_))
                            && host.as_ref().is_some_and(|file| {
                                file.request::<Hello>(&agent, "GET", "/v1/hello", &[], None)
                                    .is_err()
                            })
                        {
                            host = None;
                            let _ = results.send((Reply::Disconnected, Ok(Value::Null)));
                        }
                        (reply, result)
                    }
                };
                if results.send((reply, result)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { send, receive }
    }
}

fn probe(agent: &ureq::Agent) -> Result<(HostFile, Value), String> {
    let file = HostFile::read()?;
    let hello: Value = file.request(agent, "GET", "/v1/hello", &[], None)?;
    let envelope: Hello = serde_json::from_value(hello.clone())
        .map_err(|_| "Host returned an invalid hello envelope")?;
    if envelope.version != 1 {
        return Err(format!("Unsupported host API version {}", envelope.version));
    }
    Ok((file, hello))
}

fn connect(agent: &ureq::Agent, child: &mut Option<Child>) -> Result<(HostFile, Value), String> {
    let previous_error = match probe(agent) {
        Ok(ready) => return Ok(ready),
        Err(error) if error.starts_with("Unsupported host API version") => return Err(error),
        Err(error) => error,
    };
    if let Some(process) = child
        && process.try_wait().is_ok_and(|status| status.is_some())
    {
        *child = None;
    }
    if child.is_none() {
        let executable = std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name(if cfg!(windows) {
                "omp-host.exe"
            } else {
                "omp-host"
            });
        let mut command = Command::new(executable);
        command.arg("--host");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        match command.spawn() {
            Ok(process) => *child = Some(process),
            Err(error) => {
                return Err(format!(
                    "{previous_error}. Starting sibling omp-host: {error}"
                ));
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        match probe(agent) {
            Ok(ready) => return Ok(ready),
            Err(error) if Instant::now() >= deadline => {
                return Err(format!("Host did not become ready. {error}"));
            }
            Err(_) => thread::sleep(Duration::from_millis(160)),
        }
    }
}

pub(super) fn segment(id: &str) -> String {
    let mut result = String::new();
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
            result.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

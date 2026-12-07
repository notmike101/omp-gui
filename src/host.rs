mod drafts;
mod engines;
mod history;
mod management;
mod operations;
mod providers;
mod saved_history;
mod session;
mod store;
mod terminals;
#[cfg(test)]
mod tests;
mod workspace_edit;
mod worktree_api;
use engines::EngineInfo;
use operations::{files, review, shutdown_host};
use session::{action, detach, events};

use crate::{
    engine::{Engine, EngineEvent},
    workspace::{self, Root},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs, io,
    io::{BufRead, BufReader, Read},
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};
use subtle::ConstantTimeEq;
use tokio::sync::watch;
use uuid::Uuid;

const MAX_REPLAY_BYTES: usize = 8 * 1024 * 1024;
const MAX_REPLAY_EVENTS: usize = 2048;
const MAX_LIVE: usize = 16;

type Result<T> = std::result::Result<T, ApiError>;

#[derive(Clone, Debug)]
struct ApiError(StatusCode, String);

impl ApiError {
    fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, message.into())
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, message.into())
    }
    fn internal(message: impl Into<String>) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, message.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(result: rusqlite::Error) -> Self {
        match result {
            rusqlite::Error::QueryReturnedNoRows => {
                Self(StatusCode::NOT_FOUND, "Record not found".into())
            }
            rusqlite::Error::SqliteFailure(err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Self::conflict("A conflicting record already exists or the record is still in use")
            }
            _ => Self::internal("Could not read or update the local database"),
        }
    }
}

impl From<io::Error> for ApiError {
    fn from(result: io::Error) -> Self {
        let status = match result.kind() {
            io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
            io::ErrorKind::PermissionDenied => StatusCode::FORBIDDEN,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        Self(status, result.to_string())
    }
}

struct Host {
    db: Connection,
    engine: EngineInfo,
    live: HashMap<String, Live>,
    journal: HashMap<String, Replay>,
    stopping: bool,
    engine_changes: VecDeque<engines::EngineChange>,
    bun_update: engines::BunUpdate,
    worktree_previews: worktree_api::Previews,
}

impl Host {
    fn require_omp_available(&self, environment: &str) -> Result<()> {
        self.bun_update.require_available(environment)?;
        if environment == "windows" && engines::pending_repair(&self.db, &self.engine)? {
            return Err(ApiError::conflict(engines::REPAIR_MESSAGE));
        }
        Ok(())
    }
}

#[derive(Clone)]
struct App {
    host: Arc<Mutex<Host>>,
    stop: watch::Sender<bool>,
    token: String,
    authority: String,
    epoch: Uuid,
    root: PathBuf,
    profile: Arc<crate::management::Scratch>,
    engine_update: Arc<tokio::sync::Mutex<()>>,
    terminals: Arc<crate::terminal::TerminalManager>,
    terminal_records: Arc<tokio::sync::Mutex<HashMap<Uuid, terminals::Terminal>>>,
}

impl App {
    fn lock(&self) -> Result<MutexGuard<'_, Host>> {
        self.host
            .lock()
            .map_err(|_| ApiError::internal("Host state unavailable"))
    }
}

#[derive(Clone, Serialize)]
struct Event {
    seq: u64,
    event: Value,
}

#[derive(Default)]
struct Replay {
    events: VecDeque<(Event, usize)>,
    bytes: usize,
    cursor: u64,
}

impl Replay {
    fn push(&mut self, event: Value) {
        self.cursor += 1;
        let size = event.to_string().len();
        self.bytes += size;
        self.events.push_back((
            Event {
                seq: self.cursor,
                event,
            },
            size,
        ));
        while self.bytes > MAX_REPLAY_BYTES || self.events.len() > MAX_REPLAY_EVENTS {
            let (_, expired) = self.events.pop_front().expect("journal contains an event");
            self.bytes -= expired;
        }
    }

    fn after(&self, after: u64) -> (bool, u64, Vec<Event>) {
        let first = self
            .events
            .front()
            .map_or(self.cursor + 1, |item| item.0.seq);
        let gap = after.saturating_add(1) < first || after > self.cursor;
        let mut bytes = 0;
        let events: Vec<_> = self
            .events
            .iter()
            .filter(|(event, _)| gap || event.seq > after)
            .take_while(|(_, size)| {
                let fits = bytes == 0 || bytes + *size <= 4 * 1024 * 1024;
                bytes += *size;
                fits
            })
            .map(|(event, _)| event.clone())
            .collect();
        let cursor = events.last().map_or(self.cursor, |event| event.seq);
        (gap, cursor, events)
    }
}

struct Live {
    engine: Engine,
    generation: Uuid,
    pending: HashMap<String, Value>,
    prompts: HashSet<String>,
    pending_resume: Option<String>,
    settled: bool,
    started_from: String,
    ready: bool,
    environment: String,
    fork: Option<session::Fork>,
    mcp_check: Option<session::McpCheck>,
    supports_mcp_lifecycle: bool,
    mcp_lifecycle: Option<String>,
    supports_mcp_oauth: bool,
    supports_goal_editing: bool,
    supports_guided_goal: bool,
    supports_loop: bool,
    supports_plan_mode: bool,
    supports_vibe_mode: bool,
    supports_session_delete: bool,
    saved_session_id: Option<String>,
    supports_session_diagnostics: bool,
    supports_mcp_unauth: bool,
    supports_resource_reload: bool,
    resources_stale: bool,
    reloading_resources: bool,
    mcp_auth: Option<session::McpAuth>,
    extension_presentation: crate::extension_presentation::ExtensionPresentation,
    view_history: Option<(String, std::time::Instant)>,
}

pub fn is_session_delete_command(text: &str) -> bool {
    let text = text.trim();
    let (name, args) = text
        .split_once(|character: char| character == ':' || character.is_whitespace())
        .unwrap_or((text, ""));
    (name == "/delete" && args.trim().is_empty())
        || (name == "/session" && args.trim().eq_ignore_ascii_case("delete"))
}

impl Live {
    fn is_settled(&self) -> bool {
        self.settled && self.pending_resume.is_none() && self.mcp_lifecycle.is_none()
    }
}

fn api() -> Router<App> {
    Router::new()
        .route("/v1/hello", get(hello))
        .route("/v1/environments", get(environments))
        .route("/v1/workspaces", get(workspaces).post(add_workspace))
        .route("/v1/workspaces/{id}", patch(workspace_edit::edit))
        .route("/v1/sessions", get(sessions).post(add_session))
        .route("/v1/sessions/{id}", patch(session::metadata))
        .route(
            "/v1/sessions/{id}/draft",
            get(drafts::get).patch(drafts::edit),
        )
        .route("/v1/sessions/{id}/events", get(events))
        .route("/v1/sessions/{id}/export", post(history::export))
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/sessions",
            get(history::discover),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/foreign-sessions/{source}",
            get(history::discover_foreign).post(history::import_foreign),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/search",
            get(operations::search),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/review/file",
            get(operations::review_file),
        )
        .route(
            "/v1/management/global",
            get(management::inspect_global).post(management::edit_global),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/management",
            get(management::inspect),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/management/skills",
            get(management::skills),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/management/config",
            post(management::config),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/management/resource",
            post(management::resource),
        )
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/management/plugin",
            post(management::plugin),
        )
        .route("/v1/sessions/{id}/actions", post(action))
        .route(
            "/v1/sessions/{id}/history-page",
            post(session::history_page),
        )
        .route("/v1/sessions/{id}/saved-history", post(saved_history::page))
        .route("/v1/sessions/{id}/detach", post(detach))
        .route("/v1/engine", get(engines::status))
        .route("/v1/engine/releases", get(engines::releases))
        .route("/v1/engine/change", get(engines::change_status))
        .route("/v1/engine/bun-update", post(engines::update_bun))
        .route("/v1/engine/install", post(engines::install_pinned))
        .route("/v1/engine/rollback", post(engines::rollback))
        .route("/v1/engine/path", post(engines::choose_path))
        .route("/v1/shutdown", post(shutdown_host))
        .route("/v1/worktrees", get(worktree_api::list))
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/worktrees",
            post(worktree_api::create),
        )
        .route("/v1/worktrees/{id}/cleanup", post(worktree_api::cleanup))
        .route("/v1/providers", get(providers::list))
        .route("/v1/providers/check", post(providers::check))
        .route("/v1/providers/accounts", post(providers::accounts))
        .route(
            "/v1/providers/custom",
            post(providers::save).delete(providers::remove),
        )
        .route("/v1/terminals", get(terminals::list).post(terminals::start))
        .route("/v1/terminals/resume", post(terminals::resume))
        .route(
            "/v1/terminals/provider-login",
            post(terminals::provider_login),
        )
        .route(
            "/v1/terminals/{id}",
            get(terminals::output).delete(terminals::close),
        )
        .route("/v1/terminals/{id}/input", post(terminals::input))
        .route("/v1/terminals/{id}/resize", post(terminals::resize))
        .route("/v1/terminals/{id}/terminate", post(terminals::terminate))
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/review",
            get(review).post(operations::change_index),
        )
        .route("/v1/workspaces/{workspace}/roots/{root}/files", get(files))
        .route(
            "/v1/workspaces/{workspace}/roots/{root}/editor",
            post(operations::open_editor),
        )
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
}

async fn local_auth(
    State(app): State<App>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if !token.is_some_and(|candidate| bool::from(candidate.as_bytes().ct_eq(app.token.as_bytes())))
        || headers.contains_key(header::ORIGIN)
        || headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(app.authority.as_str())
    {
        return ApiError(
            StatusCode::UNAUTHORIZED,
            "Local host authorization required".into(),
        )
        .into_response();
    }
    uncached(next.run(request).await)
}

fn uncached(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

#[cfg(windows)]
fn boot_marker() -> Option<u64> {
    use std::{
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    let system = PathBuf::from(env::var_os("SystemRoot")?);
    if !system.is_absolute() {
        return None;
    }
    let mut command = Command::new(system.join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    let mut child = workspace::hidden(&mut command)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "[Console]::Write((Get-CimInstance -ClassName Win32_OperatingSystem -Property LastBootUpTime -ErrorAction Stop).LastBootUpTime.ToUniversalTime().Ticks)"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut value = String::new();
    child
        .stdout
        .take()?
        .take(64)
        .read_to_string(&mut value)
        .ok()?;
    value.trim().parse::<u64>().ok().filter(|value| *value > 0)
}

#[cfg(not(windows))]
fn boot_marker() -> Option<u64> {
    None
}

pub async fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = env::var_os("OMP_GUI_DATA_DIR")
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("OMP GUI").into_os_string())
        })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("No absolute per-user data directory")?;
    fs::create_dir_all(&root)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("host.lock"))?;
    lock.try_lock_exclusive()?;
    let db = store::open_with_boot(&root.join("workbench.db"), boot_marker())?;
    let engine = EngineInfo::discover(&root, &db).map_err(|error| io::Error::other(error.1))?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let authority = listener.local_addr()?.to_string();
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let (stop, mut shutdown) = watch::channel(false);
    let app = App {
        host: Arc::new(Mutex::new(Host {
            db,
            engine,
            live: HashMap::new(),
            journal: HashMap::new(),
            stopping: false,
            engine_changes: Default::default(),
            bun_update: Default::default(),
            worktree_previews: HashMap::new(),
        })),
        stop,
        token: token.clone(),
        authority: authority.clone(),
        epoch: Uuid::new_v4(),
        root: root.clone(),
        profile: Arc::new(crate::management::Scratch::profile()?),
        engine_update: Arc::default(),
        terminals: Arc::default(),
        terminal_records: Arc::default(),
    };
    let remote = crate::remote::Remote::from_env().map_err(io::Error::other)?;
    let mut routes = api().with_state(app.clone());
    let mut remote_task = None;
    if let Some(remote) = remote {
        let socket = tokio::net::TcpListener::bind(remote.bind_addr()).await?;
        routes = routes.merge(remote.local_routes());
        let public = remote.public_routes(api().with_state(app.clone()));
        let mut remote_shutdown = app.stop.subscribe();
        remote_task = Some(tokio::spawn(async move {
            axum::serve(socket, public)
                .with_graceful_shutdown(async move {
                    let _ = remote_shutdown.wait_for(|stop| *stop).await;
                })
                .await
        }));
    }
    let routes = routes.route_layer(middleware::from_fn_with_state(app.clone(), local_auth));
    let temporary = root.join("host.json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec(&json!({"url": format!("http://{authority}"), "token":token}))?,
    )?;
    fs::rename(&temporary, root.join("host.json"))?;
    let result = axum::serve(listener, routes)
        .with_graceful_shutdown(async move {
            let _ = shutdown.wait_for(|stop| *stop).await;
        })
        .await;
    if let Some(task) = remote_task {
        task.await??;
    }
    if let Ok(mut host) = app.host.lock() {
        host.live.clear();
    }
    let _ = fs::remove_file(root.join("host.json"));
    result?;
    Ok(())
}

async fn hello(State(app): State<App>) -> Result<Json<Value>> {
    let host = app.lock()?;
    Ok(Json(json!({
        "version": 1, "epoch":app.epoch, "engine": host.engine,
        "capabilities":["workspaces","sessions","rpc-ui","files","review","worktrees",
            "terminals","providers","manage-engine","environments","detach","workspace-edit",
            "session-history","view-history","saved-history","shared-draft","image-attachments","queue-actions","file-search",
            "file-review","management","provider-check","provider-accounts","provider-discovery","provider-discovery-only","engine-release-check","terminal-resume","provider-login",
            "terminal-terminate","terminal-model","provider-login-target","provider-profile","mcp-check","clear-context","model-picker","session-goals","engine-change-status","extension-terminal"]
    })))
}

async fn workspaces(State(app): State<App>) -> Result<Json<Vec<store::Workspace>>> {
    Ok(Json(store::workspaces(&app.lock()?.db)?))
}

#[derive(Deserialize)]
struct NewWorkspace {
    project: String,
    name: String,
    #[serde(default)]
    paths: Vec<PathBuf>,
    #[serde(default)]
    roots: Vec<NewRoot>,
}

#[derive(Deserialize)]
struct NewRoot {
    path: PathBuf,
    environment: String,
}

async fn environments() -> Result<Json<Value>> {
    Ok(Json(json!({"windows":true,"wsl":[],"wsl_error":null})))
}

fn normalize_root(NewRoot { path, environment }: NewRoot) -> Result<(PathBuf, String)> {
    if environment != "windows" {
        return Err(ApiError::bad(
            "Choose a Windows root. WSL is unavailable in this build.",
        ));
    }
    Ok((workspace::canonical_dir(&path)?, environment))
}

fn label(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 120 || value.chars().any(char::is_control) {
        return Err(ApiError::bad("Use a name of 1–120 printable characters"));
    }
    Ok(value.to_string())
}

async fn add_workspace(
    State(app): State<App>,
    Json(input): Json<NewWorkspace>,
) -> Result<Json<store::Workspace>> {
    let project = label(&input.project)?;
    let name = label(&input.name)?;
    if !input.paths.is_empty() && !input.roots.is_empty() {
        return Err(ApiError::bad(
            "Choose explicit environment roots or Windows path shorthand",
        ));
    }
    let roots = if input.roots.is_empty() {
        input
            .paths
            .into_iter()
            .map(|path| NewRoot {
                path,
                environment: "windows".into(),
            })
            .collect()
    } else {
        input.roots
    };
    if !(1..=32).contains(&roots.len()) {
        return Err(ApiError::bad("Choose 1–32 root folders"));
    }
    let paths = tokio::task::spawn_blocking(move || {
        roots
            .into_iter()
            .map(normalize_root)
            .collect::<Result<Vec<_>>>()
    })
    .await
    .map_err(|_| ApiError::internal("Workspace discovery worker stopped"))??;
    let unique: HashSet<_> = paths
        .iter()
        .map(|(path, environment)| {
            let path = path.to_string_lossy();
            (
                environment.as_str(),
                if environment == "windows" {
                    path.to_lowercase()
                } else {
                    path.into_owned()
                },
            )
        })
        .collect();
    if unique.len() != paths.len() {
        return Err(ApiError::bad("A root can appear only once in a workspace"));
    }
    Ok(Json(store::add_workspace(
        &mut app.lock()?.db,
        project,
        name,
        paths,
    )?))
}

async fn sessions(State(app): State<App>) -> Result<Json<Vec<store::Session>>> {
    Ok(Json(store::sessions(&app.lock()?.db)?))
}

#[derive(Deserialize)]
struct NewSession {
    workspace_id: String,
    root_id: String,
    name: String,
    model: Option<String>,
    resume: Option<String>,
    #[serde(default)]
    context_root_ids: Vec<String>,
}

fn history_location(path: &str, environment: &str) -> io::Result<PathBuf> {
    if environment != "windows" {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "WSL history is unavailable in this build",
        ));
    }
    if !FsPath::new(path).is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an absolute OMP session path",
        ));
    }
    workspace::canonical(FsPath::new(path))
}

fn validate_resume(path: &str, root: &Root) -> Result<(String, String)> {
    if FsPath::new(path).extension().and_then(|x| x.to_str()) != Some("jsonl") {
        return Err(ApiError::bad("Choose an absolute OMP session .jsonl file"));
    }
    let file = history_location(path, &root.environment)?;
    let header = history::read_header(&file)?;
    if !history::same_root(&header, root)? {
        return Err(ApiError::bad(
            "The OMP session belongs to a different working directory",
        ));
    }
    let selected = if root.environment == "windows" {
        file.to_string_lossy().into_owned()
    } else {
        path.into()
    };
    Ok((selected, header.id))
}

fn valid_model_selector(model: &str) -> bool {
    model.len() <= 256
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
        && model
            .split_once('/')
            .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
}

async fn add_session(
    State(app): State<App>,
    Json(input): Json<NewSession>,
) -> Result<Json<store::Session>> {
    let name = label(&input.name)?;
    if input
        .model
        .as_deref()
        .is_some_and(|model| !valid_model_selector(model))
    {
        return Err(ApiError::bad(
            "Choose a model using its provider/model selector",
        ));
    }
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let root = store::root(&host.db, &input.workspace_id, &input.root_id)?;
    let id = Uuid::new_v4().to_string();
    let child_roots: HashSet<_> = input.context_root_ids.iter().collect();
    if child_roots.len() != input.context_root_ids.len()
        || child_roots.contains(&input.root_id)
        || child_roots.len() > 31
    {
        return Err(ApiError::bad(
            "Select only distinct context roots outside the primary root",
        ));
    }
    for root_id in &input.context_root_ids {
        let context = store::root(&host.db, &input.workspace_id, root_id)?;
        if context.environment != root.environment {
            return Err(ApiError::bad(
                "A session can use context roots from its own environment",
            ));
        }
    }
    let resume = input
        .resume
        .as_deref()
        .map(|file| validate_resume(file, &root).map(|(path, _)| path))
        .transpose()?;
    let contexts = serde_json::to_string(&input.context_root_ids)
        .map_err(|_| ApiError::bad("Invalid roots"))?;
    let tx = host.db.transaction()?;
    tx.execute(
        "INSERT INTO session (id,workspace_id,root_id,name,status,omp_file,context_ids,model,omp_environment,execution_cwd)
         VALUES (?1,?2,?3,?4,'detached',?5,?6,?7,?8,?9)",
        params![id,input.workspace_id,input.root_id,name,resume,contexts,input.model,root.environment,root.path.to_string_lossy()],
    )?;
    tx.execute(
        "INSERT INTO session_context SELECT ?1,r.id,r.path,r.environment
         FROM json_each(?2) c JOIN root r ON r.id=c.value",
        params![id, contexts],
    )?;
    let session = store::session(&tx, &id)?;
    tx.commit()?;
    Ok(Json(session))
}

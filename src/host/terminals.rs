use super::*;
use crate::remote::RemoteTerminalAccess;
use crate::terminal::{OmpResume, SpawnRequest, TerminalId, TerminalPurpose, TerminalShell};
use axum::Extension;

type BrowserAccess = Option<Extension<RemoteTerminalAccess>>;

#[derive(Clone, Serialize)]
pub(super) struct Terminal {
    id: Uuid,
    workspace_id: String,
    pub(super) root_id: String,
    pub(super) cwd: PathBuf,
    environment: String,
    shell: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    session_id: Option<String>,
    #[serde(skip)]
    pub(super) context_ids: Vec<String>,
    #[serde(skip)]
    internal: TerminalId,
}

#[derive(Deserialize)]
pub(super) struct Create {
    id: Uuid,
    workspace_id: String,
    root_id: String,
    shell: String,
    model: Option<String>,
    #[serde(skip)]
    login: Option<LoginTarget>,
    #[serde(skip)]
    profile: bool,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
pub(super) struct Resume {
    id: Uuid,
    session_id: String,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
pub(super) struct ProviderLogin {
    id: Uuid,
    #[serde(flatten)]
    target: providers::Target,
    cols: u16,
    rows: u16,
    provider: Option<String>,
    expected_path: Option<String>,
    expected_environment: Option<String>,
}

struct LoginTarget {
    provider: String,
    expected_root: Option<(String, String)>,
}

pub(super) fn require_unbound(app: &App, id: &str) -> Result<()> {
    // Terminal creation takes the records lock before the host lock.
    let records = app
        .terminal_records
        .try_lock()
        .map_err(|_| ApiError::conflict("Terminal state is changing. Try again."))?;
    if records
        .values()
        .any(|record| record.session_id.as_deref() == Some(id))
    {
        return Err(ApiError::conflict(
            "Exit and remove the OMP terminal before reopening this session",
        ));
    }
    Ok(())
}

impl Terminal {
    pub(super) fn uses_omp(&self, environment: &str) -> bool {
        self.environment.eq_ignore_ascii_case(environment)
            && matches!(self.shell.as_str(), "omp" | "omp-login")
    }

    fn visible_to(&self, browser: &BrowserAccess) -> bool {
        self.shell != "omp-login" || browser.as_ref().is_none_or(|access| access.admin)
    }
}

pub(super) async fn list(State(app): State<App>, browser: BrowserAccess) -> Json<Vec<Terminal>> {
    Json(
        app.terminal_records
            .lock()
            .await
            .values()
            .filter(|terminal| terminal.visible_to(&browser))
            .cloned()
            .collect(),
    )
}

pub(super) async fn start(
    State(app): State<App>,
    Json(input): Json<Create>,
) -> Result<Json<Terminal>> {
    if input.shell == "omp-login" {
        return Err(ApiError::bad("Use the provider sign-in action"));
    }
    if input
        .model
        .as_deref()
        .is_some_and(|model| input.shell != "omp" || !valid_model_selector(model))
    {
        return Err(ApiError::bad(
            "Choose a provider/model selector for a new OMP terminal",
        ));
    }
    launch(app, input, None).await
}

pub(super) async fn provider_login(
    State(app): State<App>,
    Json(input): Json<ProviderLogin>,
) -> Result<Json<Terminal>> {
    let profile = input.target.is_profile()?;
    let login = match (
        input.provider,
        input.expected_path,
        input.expected_environment,
    ) {
        (None, None, None) => None,
        (Some(provider), None, None) if profile && providers::valid_provider_id(&provider) => {
            Some(LoginTarget {
                provider,
                expected_root: None,
            })
        }
        (Some(provider), Some(expected_path), Some(expected_environment))
            if !profile && providers::valid_provider_id(&provider) =>
        {
            Some(LoginTarget {
                provider,
                expected_root: Some((expected_path, expected_environment)),
            })
        }
        _ => {
            return Err(ApiError::bad(
                "Choose a valid provider ID and review its execution root",
            ));
        }
    };
    launch(
        app,
        Create {
            id: input.id,
            workspace_id: input.target.workspace_id,
            root_id: input.target.root_id,
            shell: "omp-login".into(),
            model: None,
            login,
            profile,
            cols: input.cols,
            rows: input.rows,
        },
        None,
    )
    .await
}

pub(super) async fn resume(
    State(app): State<App>,
    Json(input): Json<Resume>,
) -> Result<Json<Terminal>> {
    let session = store::session(&app.lock()?.db, &input.session_id)?;
    session::require_execution(&session)?;
    launch(
        app,
        Create {
            id: input.id,
            workspace_id: session.workspace_id,
            root_id: session.root_id,
            shell: "omp".into(),
            model: None,
            login: None,
            profile: false,
            cols: input.cols,
            rows: input.rows,
        },
        Some(input.session_id),
    )
    .await
}

async fn launch(app: App, input: Create, session_id: Option<String>) -> Result<Json<Terminal>> {
    let records = app.terminal_records.clone().lock_owned().await;
    // Continue recording a spawned terminal if the client disconnects before receiving its reply.
    tokio::task::spawn_blocking(move || launch_locked(app, records, input, session_id))
        .await
        .map_err(|_| ApiError::internal("Terminal start worker stopped"))?
}

fn launch_locked(
    app: App,
    mut records: tokio::sync::OwnedMutexGuard<HashMap<Uuid, Terminal>>,
    input: Create,
    session_id: Option<String>,
) -> Result<Json<Terminal>> {
    let provider = input.login.as_ref().map(|target| &target.provider);
    if let Some(terminal) = records.get(&input.id) {
        if terminal.workspace_id == input.workspace_id
            && terminal.root_id == input.root_id
            && terminal.shell == input.shell
            && terminal.model == input.model
            && terminal.provider.as_ref() == provider
            && terminal.session_id == session_id
        {
            return Ok(Json(terminal.clone()));
        }
        return Err(ApiError::conflict("Terminal identifier already used"));
    }
    let (cwd, environment, shell, resume, context_ids) = {
        let host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        let root = if input.profile {
            None
        } else {
            Some(store::root(&host.db, &input.workspace_id, &input.root_id)?)
        };
        let (path, environment) = root.as_ref().map_or_else(
            || (app.profile.path(), "windows"),
            |root| (root.path.as_path(), root.environment.as_str()),
        );
        if let Some((expected_path, expected_environment)) = input
            .login
            .as_ref()
            .and_then(|target| target.expected_root.as_ref())
            && (path.to_string_lossy() != *expected_path || environment != expected_environment)
        {
            return Err(ApiError::conflict(
                "The sign-in root changed. Refresh the provider list.",
            ));
        }
        if matches!(input.shell.as_str(), "omp" | "omp-login") {
            host.require_omp_available(environment)?;
        }
        let mut context_ids = Vec::new();
        let resume = session_id
            .as_ref()
            .map(|id| -> Result<OmpResume> {
                let root = root
                    .as_ref()
                    .ok_or_else(|| ApiError::bad("Select the session checkout"))?;
                let row = store::session(&host.db, id)?;
                session::require_execution(&row)?;
                if row.archived || row.root_id != root.id {
                    return Err(ApiError::conflict(
                        "Restore the session and select its original environment",
                    ));
                }
                if host.live.contains_key(id)
                    || records
                        .values()
                        .any(|terminal| terminal.session_id.as_ref() == Some(id))
                {
                    return Err(ApiError::conflict(
                        "Detach the workbench engine or close the terminal using this session",
                    ));
                }
                let file = row.omp_file.as_deref().ok_or_else(|| {
                    ApiError::conflict("Save an OMP turn before opening its history in a terminal")
                })?;
                let (path, canonical_id) = validate_resume(file, root)?;
                session::verify_free(history::selected_program(&host, root)?, &canonical_id)?;
                let contexts = session::context_paths(&host, &row)?;
                context_ids = row.context_ids;
                Ok(OmpResume { path, contexts })
            })
            .transpose()?;
        let wsl = root.as_ref().map(Root::wsl).transpose()?.flatten();
        let shell = match (wsl, input.shell.as_str()) {
            (Some(target), "powershell" | "wsl") => TerminalShell::WslWorkspace {
                target,
                executable: None,
            },
            (Some(target), "omp" | "omp-login") => {
                let selection =
                    engines::wsl_selection(&host.db, root.as_ref().expect("WSL checkout"))?;
                let executable = engines::probe_wsl_selection(&target, &selection)?;
                TerminalShell::WslWorkspace {
                    target,
                    executable: Some(executable),
                }
            }
            (None, "powershell") => TerminalShell::PowerShell,
            (None, "omp" | "omp-login") => {
                let executable = host.engine.native_launch_path()?.to_path_buf();
                TerminalShell::Omp { executable }
            }
            _ => {
                return Err(ApiError::bad(
                    "Choose the selected environment's shell or the separate OMP terminal",
                ));
            }
        };
        (
            path.to_owned(),
            environment.to_owned(),
            shell,
            resume,
            context_ids,
        )
    };
    let cwd = if environment == "windows" {
        workspace::canonical_dir(&cwd)?
    } else {
        cwd
    };
    let request = SpawnRequest {
        cwd: cwd.clone(),
        shell,
        purpose: if input.shell == "omp-login" {
            TerminalPurpose::ProviderLogin(provider.cloned())
        } else if let Some(model) = &input.model {
            TerminalPurpose::FreshWithModel(model.clone())
        } else {
            resume.map_or(TerminalPurpose::Normal, TerminalPurpose::Resume)
        },
        cols: input.cols,
        rows: input.rows,
    };
    let internal = app.terminals.spawn(request)?;
    let terminal = Terminal {
        id: input.id,
        workspace_id: input.workspace_id,
        root_id: input.root_id,
        cwd,
        environment,
        shell: input.shell,
        model: input.model,
        provider: provider.cloned(),
        session_id,
        context_ids,
        internal,
    };
    records.insert(terminal.id, terminal.clone());
    Ok(Json(terminal))
}

async fn resolve(app: &App, id: Uuid, browser: &BrowserAccess) -> Result<TerminalId> {
    let records = app.terminal_records.lock().await;
    let terminal = records
        .get(&id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Terminal not found".into()))?;
    if !terminal.visible_to(browser) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Provider sign-in requires Admin scope".into(),
        ));
    }
    Ok(terminal.internal)
}

#[derive(Deserialize)]
pub(super) struct Cursor {
    #[serde(default)]
    after: u64,
}

pub(super) async fn output(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    browser: BrowserAccess,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id, &browser).await?;
    let result = app.terminals.output(internal, cursor.after)?;
    Ok(Json(
        json!({"bytes":result.bytes,"cursor":result.next_cursor,"gap":result.dropped_bytes != 0,
        "exit_code":result.exit_code,"closed":result.output_closed}),
    ))
}

#[derive(Deserialize)]
pub(super) struct Input {
    text: Option<String>,
    bytes: Option<Vec<u8>>,
}

pub(super) async fn input(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    browser: BrowserAccess,
    Json(input): Json<Input>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id, &browser).await?;
    let bytes = match (input.text, input.bytes) {
        (Some(text), None) => text.into_bytes(),
        (None, Some(bytes)) => bytes,
        _ => return Err(ApiError::bad("Provide terminal text or bytes")),
    };
    if bytes.len() > 16384 {
        return Err(ApiError::bad(
            "Terminal input is limited to 16 KiB per request",
        ));
    }
    tokio::task::spawn_blocking(move || app.terminals.write(internal, &bytes))
        .await
        .map_err(|_| ApiError::internal("Terminal input worker stopped"))??;
    Ok(Json(json!({"accepted":true})))
}

#[derive(Deserialize)]
pub(super) struct Size {
    cols: u16,
    rows: u16,
}

pub(super) async fn resize(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    browser: BrowserAccess,
    Json(size): Json<Size>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id, &browser).await?;
    tokio::task::spawn_blocking(move || app.terminals.resize(internal, size.cols, size.rows))
        .await
        .map_err(|_| ApiError::internal("Terminal resize worker stopped"))??;
    Ok(Json(json!({"accepted":true})))
}

#[derive(Deserialize)]
pub(super) struct Terminate {
    #[serde(default)]
    confirmed: bool,
}

pub(super) async fn terminate(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    browser: BrowserAccess,
    Json(input): Json<Terminate>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id, &browser).await?;
    if !input.confirmed {
        return Err(ApiError::bad("Confirm stopping the selected terminal"));
    }
    tokio::task::spawn_blocking(move || app.terminals.kill(internal))
        .await
        .map_err(|_| ApiError::internal("Terminal stop worker stopped"))??;
    Ok(Json(json!({"accepted":true})))
}

pub(super) async fn close(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    browser: BrowserAccess,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id, &browser).await?;
    let manager = app.terminals.clone();
    tokio::task::spawn_blocking(move || manager.remove(internal))
        .await
        .map_err(|_| ApiError::internal("Terminal close worker stopped"))??;
    app.terminal_records.lock().await.remove(&id);
    Ok(Json(json!({"closed":true})))
}

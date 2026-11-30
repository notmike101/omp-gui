use super::*;
use crate::terminal::{SpawnRequest, TerminalId, TerminalShell};

#[derive(Clone, Serialize)]
pub(super) struct Terminal {
    id: Uuid,
    workspace_id: String,
    pub(super) root_id: String,
    pub(super) cwd: PathBuf,
    shell: String,
    #[serde(skip)]
    internal: TerminalId,
}

#[derive(Deserialize)]
pub(super) struct Create {
    id: Uuid,
    workspace_id: String,
    root_id: String,
    shell: String,
    cols: u16,
    rows: u16,
}

pub(super) async fn list(State(app): State<App>) -> Json<Vec<Terminal>> {
    Json(
        app.terminal_records
            .lock()
            .await
            .values()
            .cloned()
            .collect(),
    )
}

pub(super) async fn start(
    State(app): State<App>,
    Json(input): Json<Create>,
) -> Result<Json<Terminal>> {
    let mut records = app.terminal_records.lock().await;
    if let Some(terminal) = records.get(&input.id) {
        if terminal.workspace_id == input.workspace_id
            && terminal.root_id == input.root_id
            && terminal.shell == input.shell
        {
            return Ok(Json(terminal.clone()));
        }
        return Err(ApiError::conflict("Terminal identifier already used"));
    }
    let (selected, shell) = {
        let host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        let root = store::root(&host.db, &input.workspace_id, &input.root_id)?;
        let shell = match (root.wsl()?, input.shell.as_str()) {
            (Some(target), "powershell" | "wsl") => {
                TerminalShell::WslWorkspace { target, omp: false }
            }
            (Some(target), "omp") => TerminalShell::WslWorkspace { target, omp: true },
            (None, "powershell") => TerminalShell::PowerShell,
            (None, "omp") => {
                if let Some(error) = &host.engine.error {
                    return Err(ApiError::conflict(error));
                }
                let executable = host
                    .engine
                    .path
                    .clone()
                    .ok_or_else(|| ApiError::conflict("OMP is unavailable"))?;
                TerminalShell::Omp { executable }
            }
            _ => {
                return Err(ApiError::bad(
                    "Choose PowerShell or the separate OMP terminal",
                ));
            }
        };
        (root, shell)
    };
    let cwd = if selected.environment == "windows" {
        workspace::canonical_dir(&selected.path)?
    } else {
        selected.path
    };
    let request = SpawnRequest {
        cwd: cwd.clone(),
        shell,
        cols: input.cols,
        rows: input.rows,
    };
    let manager = app.terminals.clone();
    let internal = tokio::task::spawn_blocking(move || manager.spawn(request))
        .await
        .map_err(|_| ApiError::internal("Terminal start worker stopped"))??;
    let terminal = Terminal {
        id: input.id,
        workspace_id: input.workspace_id,
        root_id: input.root_id,
        cwd,
        shell: input.shell,
        internal,
    };
    records.insert(terminal.id, terminal.clone());
    Ok(Json(terminal))
}

async fn resolve(app: &App, id: Uuid) -> Result<TerminalId> {
    app.terminal_records
        .lock()
        .await
        .get(&id)
        .map(|terminal| terminal.internal)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Terminal not found".into()))
}

#[derive(Deserialize)]
pub(super) struct Cursor {
    #[serde(default)]
    after: u64,
}

pub(super) async fn output(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id).await?;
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
    Json(input): Json<Input>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id).await?;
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
    Json(size): Json<Size>,
) -> Result<Json<Value>> {
    let internal = resolve(&app, id).await?;
    tokio::task::spawn_blocking(move || app.terminals.resize(internal, size.cols, size.rows))
        .await
        .map_err(|_| ApiError::internal("Terminal resize worker stopped"))??;
    Ok(Json(json!({"accepted":true})))
}

pub(super) async fn close(State(app): State<App>, Path(id): Path<Uuid>) -> Result<Json<Value>> {
    let internal = resolve(&app, id).await?;
    let manager = app.terminals.clone();
    tokio::task::spawn_blocking(move || manager.remove(internal))
        .await
        .map_err(|_| ApiError::internal("Terminal close worker stopped"))??;
    app.terminal_records.lock().await.remove(&id);
    Ok(Json(json!({"closed":true})))
}

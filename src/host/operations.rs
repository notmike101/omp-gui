use super::*;

pub(super) async fn shutdown_host(
    State(app): State<App>,
    Json(input): Json<Shutdown>,
) -> Result<Json<Value>> {
    let terminals = app.terminal_records.lock().await;
    let mut host = app.lock()?;
    let ids: Vec<_> = host.live.keys().cloned().collect();
    let affected: Vec<_> = ids
        .iter()
        .map(|id| store::session(&host.db, id))
        .collect::<rusqlite::Result<_>>()?;
    let confirmed: HashSet<_> = input.sessions.iter().collect();
    let affected_terminals: Vec<_> = terminals.values().cloned().collect();
    let confirmed_terminals: HashSet<_> = input.terminals.iter().copied().collect();
    let engine_change = host
        .engine_changes
        .back()
        .filter(|change| change.is_running());
    if engine_change.is_some()
        || !input.confirmed
        || !ids.iter().all(|id| confirmed.contains(id))
        || !terminals.keys().all(|id| confirmed_terminals.contains(id))
    {
        return Ok(Json(
            json!({"stopping":false,"affected":affected,"terminals":affected_terminals,
                   "engine_change":engine_change}),
        ));
    }
    store::record_shutdown(&host.db)?;
    host.stopping = true;
    let live = std::mem::take(&mut host.live);
    drop(host);
    drop(live);
    let _ = app.stop.send(true);
    Ok(Json(
        json!({"stopping":true,"affected":affected,"terminals":affected_terminals}),
    ))
}

#[derive(Deserialize)]
pub(super) struct Shutdown {
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    sessions: Vec<String>,
    #[serde(default)]
    terminals: Vec<Uuid>,
}

fn resolve(app: &App, workspace_id: &str, root_id: &str) -> Result<Root> {
    Ok(store::root(&app.lock()?.db, workspace_id, root_id)?)
}

#[derive(Deserialize)]
pub(super) struct EditorFile {
    path: String,
    line: u32,
}

pub(super) async fn open_editor(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Json(input): Json<EditorFile>,
) -> Result<Json<Value>> {
    if input.line == 0 {
        return Err(ApiError::bad("Line numbers start at 1"));
    }
    let root = resolve(&app, &workspace_id, &root_id)?;
    tokio::task::spawn_blocking(move || {
        let file = workspace::under_root(&root.visible_path()?, &input.path)?;
        if !file.is_file() { return Err(ApiError::bad("Choose a file in the selected root")); }
        let editor = env::var_os("OMP_GUI_EDITOR").map(PathBuf::from)
            .or_else(|| env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Programs/Microsoft VS Code/Code.exe")))
            .filter(|path| path.is_absolute() && path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
            .ok_or_else(|| ApiError::conflict("Set OMP_GUI_EDITOR to a trusted absolute VS Code-compatible .exe path and restart the host"))?;
        let mut location = file.into_os_string();
        location.push(format!(":{}",input.line));
        let mut command = std::process::Command::new(editor);
        let mut child = workspace::hidden(&mut command).arg("--goto").arg(location)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
        std::thread::spawn(move || { let _ = child.wait(); });
        Ok(Json(json!({"opened":true})))
    }).await.map_err(|_| ApiError::internal("Editor worker stopped"))?
}

pub(super) async fn review(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
) -> Result<Json<workspace::Review>> {
    let root = resolve(&app, &workspace_id, &root_id)?;
    let review = tokio::task::spawn_blocking(move || workspace::review(&root))
        .await
        .map_err(|_| ApiError::internal("Review worker stopped"))??;
    Ok(Json(review))
}

#[derive(Deserialize)]
pub(super) struct IndexChange {
    kind: workspace::ReviewAction,
    path: String,
    token: String,
    hunk: Option<String>,
    #[serde(default)]
    confirmed: bool,
}

pub(super) async fn change_index(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Json(input): Json<IndexChange>,
) -> Result<Json<workspace::Review>> {
    if input.kind == workspace::ReviewAction::Discard && !input.confirmed {
        return Err(ApiError::bad("Confirm discarding the selected change"));
    }
    let root = resolve(&app, &workspace_id, &root_id)?;
    let review = tokio::task::spawn_blocking(move || {
        workspace::change_review(
            &root,
            &input.path,
            &input.token,
            input.kind,
            input.hunk.as_deref(),
        )
    })
    .await
    .map_err(|_| ApiError::internal("Review worker stopped"))?
    .map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            ApiError::conflict(error.to_string())
        } else {
            error.into()
        }
    })?;
    Ok(Json(review))
}

pub(super) async fn review_file(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Query(query): Query<FilePath>,
) -> Result<Json<workspace::FileReview>> {
    let root = resolve(&app, &workspace_id, &root_id)?;
    let file = tokio::task::spawn_blocking(move || workspace::review_file(&root, &query.path))
        .await
        .map_err(|_| ApiError::internal("Review worker stopped"))??;
    Ok(Json(file))
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    q: String,
    #[serde(default)]
    path: String,
}

pub(super) async fn search(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<workspace::Search>> {
    let root = resolve(&app, &workspace_id, &root_id)?;
    let matches =
        tokio::task::spawn_blocking(move || workspace::search(&root, &query.path, &query.q))
            .await
            .map_err(|_| ApiError::internal("Search worker stopped"))??;
    Ok(Json(matches))
}

#[derive(Deserialize)]
pub(super) struct FilePath {
    #[serde(default)]
    path: String,
}

pub(super) async fn files(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Query(query): Query<FilePath>,
) -> Result<Json<workspace::Files>> {
    let root = resolve(&app, &workspace_id, &root_id)?;
    let entries = tokio::task::spawn_blocking(move || {
        let mut entries = workspace::files(&root.visible_path()?, &query.path)?;
        if let workspace::Files::Text {
            path, omp_mention, ..
        } = &mut entries
        {
            let absolute = if root.environment == "windows" {
                root.path.join(path.as_str()).to_string_lossy().into_owned()
            } else {
                format!(
                    "{}/{}",
                    root.path.to_string_lossy().trim_end_matches('/'),
                    path.replace('\\', "/")
                )
            };
            *omp_mention = file_mention(&absolute);
        }
        Ok::<_, io::Error>(entries)
    })
    .await
    .map_err(|_| ApiError::internal("File worker stopped"))??;
    Ok(Json(entries))
}

fn file_mention(path: &str) -> Option<String> {
    // OMP's quoted mention syntax does not support escapes inside the path.
    if path.trim() != path || path.is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let quote = if !path.contains('"') {
        '"'
    } else if !path.contains('\'') {
        '\''
    } else {
        return None;
    };
    Some(format!("@{quote}{path}{quote}"))
}

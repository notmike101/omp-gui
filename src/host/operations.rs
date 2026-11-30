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
    if !input.confirmed
        || !ids.iter().all(|id| confirmed.contains(id))
        || !terminals.keys().all(|id| confirmed_terminals.contains(id))
    {
        return Ok(Json(
            json!({"stopping":false,"affected":affected,"terminals":affected_terminals}),
        ));
    }
    host.stopping = true;
    host.db.execute(
        "UPDATE session SET status = CASE WHEN status IN ('starting','working','waiting','stopping')
         THEN 'interrupted' ELSE 'detached' END WHERE status IN ('starting','working','waiting','stopping','idle')",
        [],
    )?;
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
    kind: String,
    path: String,
    token: String,
}

pub(super) async fn change_index(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Json(input): Json<IndexChange>,
) -> Result<Json<workspace::Review>> {
    let stage = match input.kind.as_str() {
        "stage" => true,
        "unstage" => false,
        _ => return Err(ApiError::bad("Choose stage or unstage")),
    };
    let root = resolve(&app, &workspace_id, &root_id)?;
    let review = tokio::task::spawn_blocking(move || {
        workspace::change_index(&root, &input.path, &input.token, stage)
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
    let entries =
        tokio::task::spawn_blocking(move || workspace::files(&root.visible_path()?, &query.path))
            .await
            .map_err(|_| ApiError::internal("File worker stopped"))??;
    Ok(Json(entries))
}

use super::*;

pub(super) async fn shutdown_host(
    State(app): State<App>,
    Json(input): Json<Shutdown>,
) -> Result<Json<Value>> {
    let mut host = app.lock()?;
    let ids: Vec<_> = host.live.keys().cloned().collect();
    let affected: Vec<_> = ids
        .iter()
        .map(|id| store::session(&host.db, id))
        .collect::<rusqlite::Result<_>>()?;
    let confirmed: HashSet<_> = input.sessions.iter().collect();
    if !input.confirmed || !ids.iter().all(|id| confirmed.contains(id)) {
        return Ok(Json(json!({"stopping":false,"affected":affected})));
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
    Ok(Json(json!({"stopping":true,"affected":affected})))
}

#[derive(Deserialize)]
pub(super) struct Shutdown {
    #[serde(default)]
    confirmed: bool,
    #[serde(default)]
    sessions: Vec<String>,
}

fn resolve(app: &App, workspace_id: &str, root_id: &str) -> Result<Root> {
    Ok(store::root(&app.lock()?.db, workspace_id, root_id)?)
}

pub(super) async fn review(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
) -> Result<Json<workspace::Review>> {
    let root = resolve(&app, &workspace_id, &root_id)?;
    let review = tokio::task::spawn_blocking(move || workspace::review(&root.path))
        .await
        .map_err(|_| ApiError::internal("Review worker stopped"))??;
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
    let entries = tokio::task::spawn_blocking(move || workspace::files(&root.path, &query.path))
        .await
        .map_err(|_| ApiError::internal("File worker stopped"))??;
    Ok(Json(entries))
}

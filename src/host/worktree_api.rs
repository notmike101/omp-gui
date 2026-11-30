use super::*;
use crate::worktrees::{self, Backend, CleanupPreview, Registration};
use std::time::{Duration, Instant};

#[derive(Serialize)]
pub(super) struct Worktree {
    id: Uuid,
    workspace_id: String,
    root_id: String,
    source_root_id: String,
    path: PathBuf,
    branch: String,
    merge_ref: String,
    environment: String,
}

#[derive(Deserialize)]
pub(super) struct Create {
    id: Uuid,
}

#[derive(Deserialize)]
pub(super) struct Confirm {
    confirmation: Option<Uuid>,
}

pub(super) type Previews = HashMap<Uuid, (Uuid, Instant, CleanupPreview)>;

fn decode(value: &str) -> Result<Registration> {
    serde_json::from_str(value)
        .map_err(|_| ApiError::internal("Could not read worktree registration"))
}

fn describe(
    registration: &Registration,
    workspace_id: String,
    source_root_id: String,
    root_id: String,
) -> Worktree {
    Worktree {
        id: registration.id(),
        workspace_id,
        source_root_id,
        root_id,
        path: registration.path().into(),
        branch: registration.branch(),
        merge_ref: registration.merge_ref().into(),
        environment: registration.environment().into(),
    }
}

fn registered(host: &Host, id: Uuid) -> Result<Option<(Worktree, Registration)>> {
    let row: Option<(String, String, String, String)> = host
        .db
        .query_row(
            "SELECT workspace_id,source_root_id,root_id,registration FROM worktree WHERE id=?1",
            [id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((workspace, source_root, root, serialized)) = row else {
        return Ok(None);
    };
    let registration = decode(&serialized)?;
    Ok(Some((
        describe(&registration, workspace, source_root, root),
        registration,
    )))
}

pub(super) async fn list(State(app): State<App>) -> Result<Json<Vec<Worktree>>> {
    let host = app.lock()?;
    let mut query = host.db.prepare(
        "SELECT workspace_id, source_root_id, root_id, registration FROM worktree ORDER BY id",
    )?;
    let rows = query.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut list = Vec::new();
    for row in rows {
        let (workspace, source_root, root, serialized) = row?;
        list.push(describe(
            &decode(&serialized)?,
            workspace,
            source_root,
            root,
        ));
    }
    Ok(Json(list))
}

pub(super) async fn create(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Json(input): Json<Create>,
) -> Result<Json<Worktree>> {
    tokio::task::spawn_blocking(move || {
        let mut host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        if let Some((previous, _)) = registered(&host, input.id)? {
            if previous.workspace_id == workspace_id && previous.source_root_id == root_id {
                return Ok(Json(previous));
            }
            return Err(ApiError::conflict("Worktree identifier is already in use"));
        }
        let root = store::root(&host.db, &workspace_id, &root_id)?;
        let backend = Backend::for_environment(&root.environment)
            .map_err(|error| ApiError::bad(error.to_string()))?;
        let registration = worktrees::create(backend, &app.root, &root.path, input.id)
            .map_err(|error| ApiError::conflict(error.to_string()))?;
        let stored = serde_json::to_string(&registration)
            .map_err(|_| ApiError::internal("Could not encode worktree registration"))?;
        let isolated = Uuid::new_v4().to_string();
        let tx = host.db.transaction()?;
        tx.execute(
            "INSERT INTO root (id,workspace_id,path,position,environment) VALUES
            (?1,?2,?3,COALESCE((SELECT MAX(position)+1 FROM root WHERE workspace_id=?2),0),?4)",
            params![
                isolated,
                workspace_id,
                registration.path().to_string_lossy(),
                registration.environment()
            ],
        )?;
        tx.execute(
            "INSERT INTO worktree VALUES (?1,?2,?3,?4,?5)",
            params![
                input.id.to_string(),
                workspace_id,
                root_id,
                isolated,
                stored
            ],
        )?;
        tx.commit()?;
        Ok(Json(describe(
            &registration,
            workspace_id,
            root_id,
            isolated,
        )))
    })
    .await
    .map_err(|_| ApiError::internal("Worktree worker stopped"))?
}

pub(super) async fn cleanup(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>> {
    let lock = app.terminal_records.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let mut host = app.lock()?;
        let (record, registration) = registered(&host, id)?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Worktree is not app-owned".into()))?;
        let source = store::root(&host.db, &record.workspace_id, &record.source_root_id)?;
        let backend = Backend::for_environment(&source.environment)
            .map_err(|error| ApiError::conflict(error.to_string()))?;
        let has_session = store::sessions(&host.db)?.iter().any(|session| {
            !session.archived
                && (session.root_id == record.root_id
                    || session.context_ids.contains(&record.root_id)
                    || session.environment == registration.environment()
                        && backend.contains(registration.path(), FsPath::new(&session.cwd)))
        });
        let mut has_terminal = false;
        for terminal in lock.values() {
            if terminal.root_id == record.root_id {
                has_terminal = true;
                break;
            }
            if backend.contains(registration.path(), &terminal.cwd) {
                let environment: Option<String> = host
                    .db
                    .query_row(
                        "SELECT environment FROM root WHERE id=?1",
                        [&terminal.root_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if environment.as_deref() == Some(registration.environment()) {
                    has_terminal = true;
                    break;
                }
            }
        }

        let preview = worktrees::preview_cleanup(
            backend,
            &app.root,
            &source.path,
            &registration,
            has_session || has_terminal,
        )
        .map_err(|error| ApiError::conflict(error.to_string()))?;
        let now = Instant::now();
        host.worktree_previews
            .retain(|_, (_, until, _)| *until > now);
        if let Some(token) = input.confirmation {
            let saved = host
                .worktree_previews
                .remove(&id)
                .filter(|(key, _, _)| *key == token)
                .ok_or_else(|| ApiError::conflict("Preview cleanup again before confirming"))?;
            worktrees::cleanup(
                backend,
                &app.root,
                &source.path,
                &registration,
                has_session || has_terminal,
                &saved.2,
            )
            .map_err(|error| ApiError::conflict(error.to_string()))?;
            let tx = host.db.transaction()?;
            tx.execute("UPDATE root SET removed=1 WHERE id=?1", [&record.root_id])?;
            tx.execute("DELETE FROM worktree WHERE id=?1", [id.to_string()])?;
            tx.commit()?;
            Ok(Json(json!({"removed":true,"worktree":record})))
        } else {
            let token = Uuid::new_v4();
            host.worktree_previews
                .insert(id, (token, now + Duration::from_secs(300), preview));
            Ok(Json(
                json!({"removed":false,"confirmation":token,"worktree":record}),
            ))
        }
    })
    .await
    .map_err(|_| ApiError::internal("Worktree cleanup worker stopped"))?
}

use super::*;

#[derive(Deserialize)]
pub(super) struct Change {
    expected: Option<String>,
    name: Option<String>,
    project: Option<String>,
    roots: Option<Vec<EditRoot>>,
}

#[derive(Deserialize)]
struct EditRoot {
    id: Option<String>,
    #[serde(flatten)]
    root: NewRoot,
}

fn get(db: &Connection, id: &str) -> Result<store::Workspace> {
    store::workspaces(db)?
        .into_iter()
        .find(|workspace| workspace.id == id)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Workspace not found".into()))
}

pub(super) async fn edit(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<Change>,
) -> Result<Json<store::Workspace>> {
    let before = {
        let host = app.lock()?;
        get(&host.db, &id)?
    };
    if input
        .expected
        .as_ref()
        .is_some_and(|rev| rev != &before.revision)
    {
        return Err(ApiError::conflict(
            "The workspace changed. Reopen its settings before saving.",
        ));
    }
    let project = input.project.as_deref().map(label).transpose()?;
    let name = input.name.as_deref().map(label).transpose()?;
    let roots = if let Some(roots) = input.roots {
        if roots.len() > 32 {
            return Err(ApiError::bad("Choose no more than 32 roots"));
        }
        let existing: HashMap<_, _> = before
            .roots
            .iter()
            .map(|r| (r.id.clone(), (r.path.clone(), r.environment.clone())))
            .collect();
        Some(tokio::task::spawn_blocking(move || {
            let mut ids = HashSet::new();
            let mut paths = HashSet::new();
            roots.into_iter().map(|edit| {
                let unchanged = edit.id.as_ref().and_then(|id| existing.get(id))
                    .is_some_and(|(path,environment)| path == &edit.root.path && environment == &edit.root.environment);
                let id = if let Some(id) = edit.id {
                    if !existing.contains_key(&id) || !ids.insert(id.clone()) {
                        return Err(ApiError::bad("Root identifiers must belong to this workspace and appear once"));
                    }
                    id
                } else { Uuid::new_v4().to_string() };
                let (path,environment) = if unchanged { (edit.root.path,edit.root.environment) } else { normalize_root(edit.root)? };
                let path_key = path.to_string_lossy();
                let path_key = if environment == "windows" { path_key.to_lowercase() } else { path_key.into_owned() };
                if !paths.insert((environment.clone(),path_key)) { return Err(ApiError::bad("A root can appear only once in the workspace")); }
                Ok((id,path,environment))
            }).collect::<Result<Vec<_>>>()
        }).await.map_err(|_| ApiError::internal("Workspace edit worker stopped"))??)
    } else {
        None
    };

    let terminals = app.terminal_records.lock().await;
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let current = get(&host.db, &id)?;
    if current.revision != before.revision {
        return Err(ApiError::conflict(
            "The workspace changed. Reopen its settings before saving.",
        ));
    }
    if let Some(after) = &roots {
        let changed: HashSet<_> = before
            .roots
            .iter()
            .filter(|root| {
                !after.iter().any(|(id, path, env)| {
                    id == &root.id && path == &root.path && env == &root.environment
                })
            })
            .map(|root| root.id.as_str())
            .collect();
        let live: Vec<_> = host
            .live
            .keys()
            .map(|id| store::session(&host.db, id))
            .collect::<rusqlite::Result<_>>()?;
        if live.iter().any(|session| {
            changed.contains(session.root_id.as_str())
                || session
                    .context_ids
                    .iter()
                    .any(|id| changed.contains(id.as_str()))
        }) || terminals.values().any(|terminal| {
            changed.contains(terminal.root_id.as_str())
                || terminal
                    .context_ids
                    .iter()
                    .any(|id| changed.contains(id.as_str()))
        }) {
            return Err(ApiError::conflict(
                "Detach engines and close terminals using the roots to remove or relocate",
            ));
        }
        for root in changed {
            let owned: bool = host.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM worktree WHERE root_id=?1 OR source_root_id=?1)",
                [root],
                |row| row.get(0),
            )?;
            if owned {
                return Err(ApiError::conflict(
                    "Clean up registered worktrees before removing or relocating their roots",
                ));
            }
        }
    }

    let tx = host.db.transaction()?;
    if let Some(name) = name {
        tx.execute(
            "UPDATE workspace SET name=?2 WHERE id=?1",
            params![id, name],
        )?;
    }
    if let Some(project) = project {
        tx.execute(
            "UPDATE project SET name=?2 WHERE id=?1",
            params![before.project_id, project],
        )?;
    }
    if let Some(roots) = roots {
        tx.execute(
            "UPDATE session SET execution_cwd=(SELECT path FROM root WHERE id=session.root_id)
             WHERE workspace_id=?1 AND execution_cwd IS NULL",
            [&id],
        )?;
        tx.execute("UPDATE root SET removed=1 WHERE workspace_id=?1", [&id])?;
        for (position, (root_id, path, environment)) in roots.into_iter().enumerate() {
            tx.execute("INSERT INTO root(id,workspace_id,path,position,environment,removed) VALUES (?1,?2,?3,?4,?5,0)
                ON CONFLICT(id) DO UPDATE SET path=excluded.path, position=excluded.position, environment=excluded.environment, removed=0",
                params![root_id,id,path.to_string_lossy(),position as i64,environment])?;
        }
    }
    tx.commit()?;
    Ok(Json(get(&host.db, &id)?))
}

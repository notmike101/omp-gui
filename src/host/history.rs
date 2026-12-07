use super::*;
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};

const MAX_CANDIDATES: usize = 16_384;
const MAX_MATCHES: usize = 300;
const MAX_EXPORT: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct Find {
    #[serde(default)]
    q: String,
}

#[derive(Serialize)]
struct Candidate {
    id: String,
    path: String,
    name: String,
    updated: u64,
    imported_id: Option<String>,
}

pub(super) struct Header {
    pub id: String,
    pub cwd: String,
    pub title: Option<String>,
}

pub(super) fn read_header(file: &FsPath) -> Result<Header> {
    read_header_from(BufReader::new(fs::File::open(file)?))
}

pub(super) fn read_header_from(reader: impl BufRead) -> Result<Header> {
    let mut reader = reader.take(128 * 1024);
    let mut line = || -> Result<Value> {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        serde_json::from_str(&line).map_err(|_| ApiError::bad("Invalid OMP session header"))
    };
    let mut header = line()?;
    let title = if header["type"] == "title" {
        let title = header["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .map(|title| {
                title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(120)
                    .collect()
            });
        header = line()?;
        title
    } else {
        None
    };
    if header["type"] != "session" {
        return Err(ApiError::bad("Choose an OMP session history file"));
    }
    let id = header["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))
        .ok_or_else(|| ApiError::bad("OMP session header has no valid ID"))?
        .into();
    let cwd = header["cwd"]
        .as_str()
        .ok_or_else(|| ApiError::bad("OMP session header has no working directory"))?
        .into();
    Ok(Header { id, cwd, title })
}

pub(super) fn same_root(header: &Header, root: &Root) -> io::Result<bool> {
    if root.environment == "windows" {
        Ok(workspace::canonical_dir(FsPath::new(&header.cwd))? == root.path)
    } else {
        Ok(FsPath::new(&header.cwd) == root.path)
    }
}

pub(super) fn selected_program(host: &Host, root: &Root) -> Result<Command> {
    host.require_omp_available(&root.environment)?;
    if let Some(target) = root.wsl()? {
        let selection = engines::wsl_selection(&host.db, root)?;
        return Ok(target.command(selection.executable())?);
    }
    if let Some(error) = &host.engine.error {
        return Err(ApiError::conflict(error));
    }
    let exe = host
        .engine
        .path
        .as_ref()
        .ok_or_else(|| ApiError::conflict("Configure the OMP executable first"))?;
    native_program(exe, root)
}

pub(super) fn native_program(exe: &FsPath, root: &Root) -> Result<Command> {
    let mut command = Command::new(exe);
    command.current_dir(workspace::canonical_dir(&root.path)?);
    Ok(command)
}

pub(super) fn probe(command: Command, args: &[&str]) -> Result<Vec<u8>> {
    let program = command.get_program().to_owned();
    let cwd = command.get_current_dir().map(FsPath::to_path_buf);
    let prefix: Vec<_> = command.get_args().map(std::ffi::OsStr::to_owned).collect();
    let (out, _) = crate::providers::probe(
        &|| {
            let mut command = Command::new(&program);
            command.args(&prefix);
            if let Some(cwd) = &cwd {
                command.current_dir(cwd);
            }
            command
        },
        args,
    )?;
    Ok(out)
}

pub(super) async fn discover(
    State(app): State<App>,
    Path((workspace_id, root_id)): Path<(String, String)>,
    Query(find): Query<Find>,
) -> Result<Json<Value>> {
    if find.q.len() > 256 {
        return Err(ApiError::bad("Search text is too long"));
    }
    let (root, program, known) = {
        let host = app.lock()?;
        let root = store::root(&host.db, &workspace_id, &root_id)?;
        let program = selected_program(&host, &root)?;
        let known: Vec<_> = store::sessions(&host.db)?
            .into_iter()
            .filter(|s| s.omp_environment == root.environment)
            .filter_map(|s| s.omp_file.map(|path| (path, s.id)))
            .collect();
        (root, program, known)
    };
    tokio::task::spawn_blocking(move || discover_in_scope(root, program, known, &find.q))
        .await
        .map_err(|_| ApiError::internal("Session discovery worker stopped"))?
}

fn foreign_program(app: &App, workspace: &str, root: &str, source: &str) -> Result<Command> {
    if !matches!(source, "claude" | "codex") {
        return Err(ApiError::bad("Choose Claude Code or Codex history"));
    }
    let host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let root = store::root(&host.db, workspace, root)?;
    if root.environment != "windows" {
        return Err(ApiError::conflict(
            "Foreign history requires a Windows checkout",
        ));
    }
    selected_program(&host, &root)
}

fn workstation_history(
    remote: Option<axum::Extension<crate::remote::RemoteTerminalAccess>>,
) -> Result<()> {
    if remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Import foreign history on the workstation".into(),
        ));
    }
    Ok(())
}

pub(super) async fn discover_foreign(
    State(app): State<App>,
    Path((workspace, root, source)): Path<(String, String, String)>,
    Query(find): Query<Find>,
    remote: Option<axum::Extension<crate::remote::RemoteTerminalAccess>>,
) -> Result<Json<Value>> {
    workstation_history(remote)?;
    if find.q.len() > 256 {
        return Err(ApiError::bad("Search text is too long"));
    }
    let program = foreign_program(&app, &workspace, &root, &source)?;
    tokio::task::spawn_blocking(move || {
        let query = format!("--query={}", find.q);
        let mut args = vec!["foreign-history", &source];
        if !find.q.is_empty() {
            args.push(&query);
        }
        let result = probe(program, &args)?;
        let listing: Value = serde_json::from_slice(&result)
            .map_err(|_| ApiError::conflict("OMP did not return a foreign history list"))?;
        if !listing["sessions"].is_array() {
            return Err(ApiError::conflict(
                "OMP did not return a foreign history list",
            ));
        }
        Ok(Json(listing))
    })
    .await
    .map_err(|_| ApiError::internal("Foreign history discovery did not finish"))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ForeignImport {
    id: String,
    path: String,
}

pub(super) async fn import_foreign(
    State(app): State<App>,
    Path((workspace_id, root_id, source)): Path<(String, String, String)>,
    remote: Option<axum::Extension<crate::remote::RemoteTerminalAccess>>,
    Json(selection): Json<ForeignImport>,
) -> Result<Json<store::Session>> {
    workstation_history(remote)?;
    if selection.id.is_empty()
        || selection.id.len() > 256
        || selection.path.is_empty()
        || selection.path.len() > 32_768
        || selection.id.chars().any(char::is_control)
        || selection.path.chars().any(char::is_control)
    {
        return Err(ApiError::bad("Choose a listed foreign session"));
    }
    let program = foreign_program(&app, &workspace_id, &root_id, &source)?;
    #[derive(Deserialize)]
    struct Imported {
        path: String,
        name: String,
    }
    let imported = tokio::task::spawn_blocking(move || {
        let output = probe(
            program,
            &[
                "foreign-history",
                &source,
                &format!("--id={}", selection.id),
                &format!("--path={}", selection.path),
            ],
        )?;
        serde_json::from_slice::<Imported>(&output)
            .map_err(|_| ApiError::conflict("OMP did not return an imported history file"))
    })
    .await
    .map_err(|_| ApiError::internal("Foreign history import did not finish"))??;
    let name: String = imported
        .name
        .chars()
        .filter(|character| !character.is_control())
        .take(120)
        .collect();
    add_session(
        State(app),
        Json(NewSession {
            workspace_id,
            root_id,
            name: if name.trim().is_empty() {
                "Imported conversation".into()
            } else {
                name
            },
            resume: Some(imported.path),
            model: None,
            context_root_ids: Vec::new(),
        }),
    )
    .await
}

fn key(path: &str, environment: &str) -> String {
    if environment == "windows" {
        workspace::canonical(FsPath::new(path))
            .map_or_else(
                |_| path.replace('/', "\\"),
                |path| path.to_string_lossy().into_owned(),
            )
            .to_lowercase()
    } else {
        path.into()
    }
}

fn discover_in_scope(
    root: Root,
    program: Command,
    known: Vec<(String, String)>,
    query: &str,
) -> Result<Json<Value>> {
    let out = probe(program, &["config", "path"])?;
    let scope = std::str::from_utf8(&out)
        .map_err(|_| ApiError::conflict("OMP returned an unreadable configuration path"))?
        .trim();
    if scope.is_empty() {
        return Err(ApiError::conflict(
            "OMP did not return its configuration path",
        ));
    }
    let windows = root.environment == "windows";
    let known: HashMap<_, _> = known
        .into_iter()
        .map(|(path, id)| (key(&path, &root.environment), id))
        .collect();
    let root_path = if windows {
        FsPath::new(scope)
            .join("sessions")
            .to_string_lossy()
            .into_owned()
    } else {
        format!("{}/sessions", scope.trim_end_matches('/'))
    };
    let physical = match history_location(&root_path, &root.environment) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Json(json!({"sessions":[],"truncated":false})));
        }
        Err(error) => return Err(error.into()),
    };
    if !physical.is_dir() {
        return Ok(Json(json!({"sessions":[],"truncated":false})));
    }
    let query = query.trim().to_lowercase();
    let mut count = 0;
    let mut truncated = false;
    let mut matches = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(8);
    // OMP's 19.3.0 store has exactly one project bucket level below its sessions directory.
    'buckets: for bucket in fs::read_dir(physical)? {
        count += 1;
        if count > MAX_CANDIDATES || Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let Ok(bucket) = bucket else {
            continue;
        };
        if !bucket
            .file_type()
            .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
        {
            continue;
        }
        let Some(bucket_name) = bucket.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(files) = fs::read_dir(bucket.path()) else {
            continue;
        };
        for file in files {
            count += 1;
            if count > MAX_CANDIDATES || Instant::now() >= deadline {
                truncated = true;
                break 'buckets;
            }
            let Ok(entry) = file else {
                continue;
            };
            let file = entry.path();
            if file.extension().and_then(|ext| ext.to_str()) != Some("jsonl")
                || !entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_file() && !kind.is_symlink())
            {
                continue;
            }
            let Ok(header) = read_header(&file) else {
                continue;
            };
            if !same_root(&header, &root).unwrap_or(false) {
                continue;
            }
            let Some(file_name) = file.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let name = header
                .title
                .unwrap_or_else(|| file_name.trim_end_matches(".jsonl").to_string());
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !header.id.to_lowercase().contains(&query)
            {
                continue;
            }
            let path = if windows {
                workspace::canonical(&file)?.to_string_lossy().into_owned()
            } else {
                format!("{root_path}/{bucket_name}/{file_name}")
            };
            let updated = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let lookup = if windows {
                path.to_lowercase()
            } else {
                path.clone()
            };
            matches.push(Candidate {
                id: header.id,
                imported_id: known.get(&lookup).cloned(),
                path,
                name,
                updated,
            });
        }
    }
    matches.sort_unstable_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    truncated |= matches.len() > MAX_MATCHES;
    matches.truncate(MAX_MATCHES);
    Ok(Json(json!({"sessions":matches,"truncated":truncated})))
}

struct ExportFile(PathBuf);

impl Drop for ExportFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(super) async fn export(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>> {
    let (root, source, program) = {
        let host = app.lock()?;
        let session = store::session(&host.db, &id)?;
        terminals::require_unbound(&app, &id)?;
        session::require_execution(&session)?;
        let source = session
            .omp_file
            .ok_or_else(|| ApiError::conflict("This session has no saved OMP history"))?;
        if host
            .live
            .get(&id)
            .is_some_and(|live| !live.is_settled() || live.fork.is_some())
        {
            return Err(ApiError::conflict(
                "Wait for the OMP session to settle before exporting",
            ));
        }
        let root = store::root(&host.db, &session.workspace_id, &session.root_id)?;
        let program = selected_program(&host, &root)?;
        (root, source, program)
    };
    tokio::task::spawn_blocking(move || {
        let (source, _) = validate_resume(&source, &root)?;
        let dir = app.root.join("exports");
        fs::create_dir_all(&dir)?;
        let file = ExportFile(dir.join(format!("{}.html", Uuid::new_v4())));
        let target = if let Some(wsl) = root.wsl()? {
            wsl.translate_windows_path(&file.0)?
        } else {
            file.0.clone()
        };
        let selection = format!("--export={source}");
        let target = target
            .to_str()
            .ok_or_else(|| ApiError::conflict("The OMP export path must be Unicode"))?;
        probe(program, &[&selection, target])?;
        let mut bytes = Vec::new();
        fs::File::open(&file.0)?
            .take(MAX_EXPORT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_EXPORT {
            return Err(ApiError::conflict(
                "OMP export exceeds the 16 MiB download limit",
            ));
        }
        let html = String::from_utf8(bytes)
            .map_err(|_| ApiError::conflict("OMP returned a non-UTF-8 export"))?;
        Ok(Json(json!({"filename":"omp-session.html","html":html})))
    })
    .await
    .map_err(|_| ApiError::internal("Session export worker stopped"))?
}

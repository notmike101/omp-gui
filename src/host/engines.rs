use super::*;
use crate::install::{self, ManagedCandidate, PINNED_VERSION};

#[derive(Clone, Serialize)]
pub(super) struct EngineInfo {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub error: Option<String>,
    pub source: &'static str,
    pub environment: &'static str,
}

#[derive(Default, Serialize, Deserialize)]
struct Selection {
    path: Option<PathBuf>,
    active: Option<ManagedCandidate>,
    previous: Option<ManagedCandidate>,
}

impl Selection {
    fn load(db: &Connection) -> Result<Self> {
        let value: Option<String> = db
            .query_row(
                "SELECT value FROM settings WHERE key = 'engine'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        value.map_or_else(
            || Ok(Self::default()),
            |value| {
                serde_json::from_str(&value)
                    .map_err(|_| ApiError::internal("The saved engine selection could not be read"))
            },
        )
    }

    fn save(&self, db: &Connection) -> Result<()> {
        let value = serde_json::to_string(self)
            .map_err(|_| ApiError::internal("The engine selection could not be saved"))?;
        db.execute("INSERT INTO settings VALUES ('engine',?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [value])?;
        Ok(())
    }

    fn probe(&self, root: &FsPath) -> EngineInfo {
        if let Some(candidate) = &self.active {
            return EngineInfo::from_probe(
                Some(candidate.path.clone()),
                "app-managed",
                install::probe_managed(root, candidate),
            );
        }
        if let Some(path) = self
            .path
            .clone()
            .or_else(|| env::var_os("OMP_GUI_OMP").map(PathBuf::from))
        {
            let result = if path.is_absolute() {
                install::probe_engine(&path)
            } else {
                Err("The OMP executable path must be absolute".into())
            };
            return EngineInfo::from_probe(Some(path), "configured path", result);
        }
        let user = env::var_os("USERPROFILE").map(PathBuf::from);
        let path = env::var_os("PATH").unwrap_or_default();
        let mut candidates: Vec<_> = env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("omp.exe"))
            .chain(user.map(|dir| dir.join(".bun").join("bin").join("omp.exe")))
            .filter(|exe| exe.is_file())
            .collect();
        candidates.extend(install::discover_candidates(root, None));
        let mut invalid = None;
        for path in candidates {
            let candidate = EngineInfo::from_probe(
                Some(path.clone()),
                "existing installation",
                install::probe_engine(&path),
            );
            if candidate.error.is_none() {
                return candidate;
            }
            if invalid.is_none() {
                invalid = Some(candidate);
            }
        }
        invalid.unwrap_or_else(|| {
            EngineInfo::from_probe(
                None,
                "none",
                Err(format!("Install or select OMP {PINNED_VERSION}")),
            )
        })
    }
}

impl EngineInfo {
    pub(super) fn discover(root: &FsPath, db: &Connection) -> Result<Self> {
        Ok(Selection::load(db)?.probe(root))
    }

    fn from_probe(
        path: Option<PathBuf>,
        source: &'static str,
        result: std::result::Result<String, String>,
    ) -> Self {
        let (version, error) = match result {
            Ok(version) => (Some(version), None),
            Err(message) => (None, Some(message)),
        };
        Self {
            path,
            version,
            error,
            source,
            environment: "windows",
        }
    }
}

pub(super) async fn status(State(app): State<App>) -> Result<Json<Value>> {
    let host = app.lock()?;
    let selection = Selection::load(&host.db)?;
    Ok(Json(
        json!({"engine":host.engine,"pinned":install::pinned_release().ok(),"previous":selection.previous,
        "rollback_to_existing": selection.active.is_some() && selection.previous.is_none(),
        "release_page":"https://github.com/can1357/oh-my-pi/releases",
        "remediation":"For a manager-owned copy, update through its original manager or choose the app-managed pin."}),
    ))
}

#[derive(Deserialize)]
pub(super) struct Confirm {
    confirmed: bool,
}

#[derive(Deserialize)]
pub(super) struct ChoosePath {
    path: PathBuf,
    confirmed: bool,
}

fn confirm(confirmed: bool) -> Result<()> {
    if confirmed {
        Ok(())
    } else {
        Err(ApiError::bad(
            "Confirm changing the OMP executable for new engine processes",
        ))
    }
}

pub(super) async fn install_pinned(
    State(app): State<App>,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    let _install = app
        .engine_update
        .try_lock()
        .map_err(|_| ApiError::conflict("An OMP installation change is already running"))?;
    let root = app.root.clone();
    let candidate = tokio::task::spawn_blocking(move || install::install_pinned(&root))
        .await
        .map_err(|_| ApiError::internal("Install worker stopped"))?
        .map_err(ApiError::conflict)?;
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let mut selection = Selection::load(&host.db)?;
    let engine = EngineInfo::from_probe(
        Some(candidate.path.clone()),
        "app-managed",
        Ok(candidate.version.clone()),
    );
    if selection.active.as_ref() != Some(&candidate) {
        selection.previous = selection.active.replace(candidate);
        selection.save(&host.db)?;
    }
    host.engine = engine.clone();
    Ok(Json(json!({"engine":engine})))
}

pub(super) async fn rollback(
    State(app): State<App>,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    let _install = app
        .engine_update
        .try_lock()
        .map_err(|_| ApiError::conflict("An OMP installation change is already running"))?;
    let mut selection = {
        let host = app.lock()?;
        Selection::load(&host.db)?
    };
    if selection.active.is_none() {
        return Err(ApiError::conflict("No managed engine is active"));
    }
    selection.active = selection.previous.take();
    let root = app.root.clone();
    let (selection, candidate) = tokio::task::spawn_blocking(move || {
        let candidate = selection.probe(&root);
        (selection, candidate)
    })
    .await
    .map_err(|_| ApiError::internal("Rollback worker stopped"))?;
    apply(&app, selection, candidate)
}

pub(super) async fn choose_path(
    State(app): State<App>,
    Json(input): Json<ChoosePath>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    let _install = app
        .engine_update
        .try_lock()
        .map_err(|_| ApiError::conflict("An OMP installation change is already running"))?;
    let root = app.root.clone();
    let mut selection = {
        let host = app.lock()?;
        Selection::load(&host.db)?
    };
    selection.path = Some(input.path);
    selection.previous = selection.active.take().or(selection.previous);
    let (selection, candidate) = tokio::task::spawn_blocking(move || {
        let candidate = selection.probe(&root);
        (selection, candidate)
    })
    .await
    .map_err(|_| ApiError::internal("Engine probe worker stopped"))?;
    apply(&app, selection, candidate)
}

fn apply(app: &App, selection: Selection, candidate: EngineInfo) -> Result<Json<Value>> {
    if let Some(error) = &candidate.error {
        return Err(ApiError::conflict(error));
    }
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    selection.save(&host.db)?;
    host.engine = candidate.clone();
    Ok(Json(json!({"engine":candidate})))
}

mod wsl;
pub(super) use wsl::{WslSelection, probe_wsl_selection, wsl_selection};

use super::*;
use crate::install::{self, ManagedCandidate, PINNED_VERSION};
use std::time::Duration;

const UPSTREAM_RELEASES: &str = "https://github.com/can1357/oh-my-pi/releases";
const LATEST_RELEASE: &str = "https://api.github.com/repos/can1357/oh-my-pi/releases/latest";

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
                if candidate.version == PINNED_VERSION {
                    install::probe_managed(root, candidate)
                } else {
                    Err(format!("This workbench requires OMP {PINNED_VERSION}"))
                },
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

pub(super) async fn status(
    State(app): State<App>,
    Query(target): Query<ReleaseTarget>,
) -> Result<Json<Value>> {
    if let Some(root) = scoped_wsl_root(&app, &target)? {
        let selection: WslSelection = wsl_selection(&app.lock()?.db, &root)?;
        let snapshot = tokio::task::spawn_blocking(move || {
            let target = root
                .wsl()?
                .ok_or_else(|| ApiError::bad("Choose a WSL workspace"))?;
            Ok::<_, ApiError>(wsl::status(&root, &target, &selection))
        })
        .await
        .map_err(|_| ApiError::internal("WSL engine status worker stopped"))??;
        return Ok(Json(snapshot));
    }
    let host = app.lock()?;
    let selection = Selection::load(&host.db)?;
    Ok(Json(
        json!({"engine":host.engine,"pinned":install::pinned_release().ok(),"previous":selection.previous,
        "rollback_to_existing": selection.active.is_some() && selection.previous.is_none(),
        "release_page":UPSTREAM_RELEASES,
        "remediation":"For a manager-owned copy, update through its original manager or choose the app-managed pin."}),
    ))
}

#[derive(Deserialize)]
pub(super) struct ReleaseTarget {
    workspace_id: Option<String>,
    root_id: Option<String>,
}

impl ReleaseTarget {
    fn root(&self, db: &Connection) -> Result<Option<Root>> {
        match (&self.workspace_id, &self.root_id) {
            (Some(workspace), Some(root)) => Ok(Some(store::root(db, workspace, root)?)),
            (None, None) => Ok(None),
            _ => Err(ApiError::bad("Supply both a workspace ID and root ID")),
        }
    }
}

fn scoped_wsl_root(app: &App, target: &ReleaseTarget) -> Result<Option<Root>> {
    let root = target.root(&app.lock()?.db)?;
    match root {
        Some(root) if root.wsl()?.is_some() => Ok(Some(root)),
        _ => Ok(None),
    }
}

#[derive(Deserialize)]
struct UpstreamRelease {
    tag_name: String,
    published_at: String,
}

fn describe_release(release: UpstreamRelease) -> std::result::Result<Value, &'static str> {
    let version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name);
    let components: Vec<_> = version.split('.').collect();
    if version.len() > 32
        || components.len() != 3
        || components
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err("Upstream returned an unrecognized stable release tag");
    }
    Ok(
        json!({"version":version,"tag":release.tag_name,"published_at":release.published_at,
        "url":format!("{UPSTREAM_RELEASES}/tag/{}",release.tag_name),"compatible":version == PINNED_VERSION}),
    )
}

fn latest_release() -> std::result::Result<Value, &'static str> {
    const MAX_BYTES: u64 = 512 * 1024;
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .redirects(0)
        .build()
        .get(LATEST_RELEASE)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", "OMP-GUI")
        .call()
        .map_err(|_| "Could not reach upstream releases. Check the network and try again.")?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the upstream release response")?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Upstream release response exceeded the size limit");
    }
    describe_release(
        serde_json::from_slice(&bytes).map_err(|_| "Upstream release metadata was invalid")?,
    )
}

pub(super) async fn releases(
    State(app): State<App>,
    Query(target): Query<ReleaseTarget>,
) -> Result<Json<Value>> {
    let (root, selection, engine) = {
        let host = app.lock()?;
        let root = target.root(&host.db)?;
        let selection = root
            .as_ref()
            .filter(|root| root.environment.starts_with("wsl:"))
            .map(|root| wsl_selection(&host.db, root))
            .transpose()?;
        (root, selection, host.engine.clone())
    };
    let result = tokio::task::spawn_blocking(move || -> Result<Value> {
        let target = root.as_ref().map(Root::wsl).transpose()?.flatten();
        let environment = root.as_ref().map_or("windows", |root| root.environment.as_str());
        let (installed, probe_error, source, external_check, path) =
            if let Some((target, selection)) = target.as_ref().zip(selection.as_ref()) {
                let engine = selection.inspect(target, environment);
                let check = (engine.source != "app-managed" && engine.version.is_some())
                    .then(|| json!({"executable":engine.path,"args":["update","--check"]}));
                (engine.version, engine.error, engine.source, check, Some(PathBuf::from(engine.path)))
            } else {
                let check = engine.path.as_ref().filter(|_| engine.source != "app-managed")
                    .map(|path| json!({"executable":path,"args":["update","--check"]}));
                let version = engine.version.or_else(|| {
                    engine.path.as_deref().and_then(|path| install::read_version(path).ok())
                });
                (version, engine.error, engine.source, check, engine.path)
            };
        let (available, release_error) = match latest_release() {
            Ok(release) => (Some(release), None),
            Err(error) => (None, Some(error)),
        };
        Ok(
            json!({"environment":environment,"installed":installed,"probe_error":probe_error,
            "source":source,"path":path,"app_version":env!("CARGO_PKG_VERSION"),"pinned":PINNED_VERSION,
            "available":available,"release_error":release_error,"external_check":external_check}),
        )
    })
    .await
    .map_err(|_| ApiError::internal("Release check worker stopped"))??;
    Ok(Json(result))
}

#[test]
fn release_tags_are_scoped_and_compatibility_is_exact() {
    let release = |tag: &str| {
        describe_release(UpstreamRelease {
            tag_name: tag.into(),
            published_at: "2026-11-30".into(),
        })
    };
    assert_eq!(
        release(&format!("v{PINNED_VERSION}")).unwrap()["compatible"],
        true
    );
    assert_eq!(release("v99.0.0").unwrap()["compatible"], false);
    assert!(release("../v19.3.0").is_err());
}

#[derive(Deserialize)]
pub(super) struct Confirm {
    confirmed: bool,
    #[serde(flatten)]
    target: ReleaseTarget,
}

#[derive(Deserialize)]
pub(super) struct ChoosePath {
    path: PathBuf,
    confirmed: bool,
    #[serde(flatten)]
    target: ReleaseTarget,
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
    if let Some(root) = scoped_wsl_root(&app, &input.target)? {
        return wsl::change(&app, root, wsl::Operation::Install).await;
    }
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
    if let Some(root) = scoped_wsl_root(&app, &input.target)? {
        return wsl::change(&app, root, wsl::Operation::Rollback).await;
    }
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
    if let Some(root) = scoped_wsl_root(&app, &input.target)? {
        return wsl::change(&app, root, wsl::Operation::Select(input.path)).await;
    }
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

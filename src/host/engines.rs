mod bun;
mod wsl;
pub(super) use bun::{BunUpdate, REPAIR_MESSAGE, pending_repair, update_bun};
pub(super) use wsl::{WslSelection, probe_wsl_selection, wsl_selection};

use super::*;
use crate::install::{self, ManagedCandidate, PINNED_VERSION};
use std::{future::Future, time::Duration};

const UPSTREAM_RELEASES: &str = "https://github.com/can1357/oh-my-pi/releases";
const LATEST_RELEASE: &str = "https://api.github.com/repos/can1357/oh-my-pi/releases/latest";
const MANAGER_LIMIT: u64 = 8192;

#[derive(Serialize)]
struct ExternalInstallation {
    resolved_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launcher_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    manager_path: Option<String>,
    owner: Option<String>,
    remediation: String,
}

impl ExternalInstallation {
    fn describe(resolved_path: Option<PathBuf>, owner: Option<String>) -> Self {
        let remediation = if owner.is_some() {
            "Use the detected manager to update this installation, then check again. Select or install the app's pinned version if the manager installs an incompatible release."
        } else {
            "Identify the original installer for this exact path before updating it. Install the app's pin side by side if ownership is unclear."
        };
        Self {
            resolved_path,
            launcher_path: None,
            manager_path: None,
            owner,
            remediation: remediation.into(),
        }
    }

    fn native(path: &FsPath) -> Self {
        let resolved = path
            .is_absolute()
            .then(|| workspace::canonical(path).ok())
            .flatten()
            .filter(|file| file.is_file());
        let owner = resolved.as_deref().and_then(|exe| {
            let manifest = exe.parent()?.parent()?.join("manager.json");
            let read_manifest = || {
                if !manifest.is_file() {
                    return None;
                }
                let mut bytes = Vec::new();
                fs::File::open(manifest)
                    .ok()?
                    .take(MANAGER_LIMIT + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                manager_name(&bytes)
            };
            read_manifest().or_else(|| {
                exe.with_extension("bunx")
                    .is_file()
                    .then(|| "Bun (launcher sidecar)".into())
            })
        });
        Self::describe(resolved, owner)
    }
}

fn manager_name(bytes: &[u8]) -> Option<String> {
    if bytes.len() as u64 > MANAGER_LIMIT {
        return None;
    }
    let data: Value = serde_json::from_slice(bytes).ok()?;
    ["name", "manager"].into_iter().find_map(|key| {
        let name = data[key].as_str()?.trim();
        (!name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
            .then(|| name.to_owned())
    })
}

fn observed_version(version: &str) -> bool {
    let (stable, prerelease) = version.split_once('-').unwrap_or((version, ""));
    install::valid_version(stable)
        && (version == stable
            || (!prerelease.is_empty()
                && prerelease.len() <= 32
                && prerelease
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))))
}

fn inspect_native_release(engine: &EngineInfo) -> (Option<String>, Option<String>) {
    let Some(path) = engine.path.as_deref().filter(|path| path.is_absolute()) else {
        return (None, engine.error.clone());
    };
    match install::read_version(path) {
        Ok(version) if version == PINNED_VERSION => (Some(version), None),
        Ok(version) if observed_version(&version) => {
            let error = format!(
                "Selected Windows OMP reports {version}. This workbench requires {PINNED_VERSION}."
            );
            (Some(version), Some(error))
        }
        Ok(_) => (
            None,
            Some("The selected Windows OMP did not report a release version".into()),
        ),
        Err(error) => (None, Some(error)),
    }
}

#[derive(Clone, PartialEq, Serialize)]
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
        let mut engine = Selection::load(db)?.probe(root);
        if bun::pending_repair(db, &engine)? {
            engine.error = Some(REPAIR_MESSAGE.into());
        }
        Ok(engine)
    }

    pub(super) fn native_launch_path(&self) -> Result<&FsPath> {
        let path = self
            .path
            .as_deref()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| ApiError::conflict("Configure an absolute OMP executable path first"))?;
        if self.source == "app-managed" {
            if let Some(error) = &self.error {
                return Err(ApiError::conflict(error));
            }
        } else if let (_, Some(error)) = inspect_native_release(self) {
            return Err(ApiError::conflict(error));
        }
        Ok(path)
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
    let scoped = target.wsl_root(&app.lock()?.db)?;
    if let Some(root) = scoped {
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

#[derive(Clone, Default, Deserialize, PartialEq, Eq)]
pub(super) struct ReleaseTarget {
    workspace_id: Option<String>,
    root_id: Option<String>,
    request_id: Option<Uuid>,
}

impl ReleaseTarget {
    fn root(&self, db: &Connection) -> Result<Option<Root>> {
        match (&self.workspace_id, &self.root_id) {
            (Some(workspace), Some(root)) => Ok(Some(store::root(db, workspace, root)?)),
            (None, None) => Ok(None),
            _ => Err(ApiError::bad("Supply both a workspace ID and root ID")),
        }
    }

    fn wsl_root(&self, db: &Connection) -> Result<Option<Root>> {
        match self.root(db)? {
            Some(root) if root.wsl()?.is_some() => Ok(Some(root)),
            _ => Ok(None),
        }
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
        host.bun_update
            .require_available(root.as_ref().map_or("windows", |root| &root.environment))?;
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
        let (installed, probe_error, source, external_installation, path, guest_update) =
            if let Some((target, selection)) = target.as_ref().zip(selection.as_ref()) {
                let root = root.as_ref().expect("WSL target has a registered root");
                let mut engine = selection.inspect(target, environment);
                bun::recheck_wsl(&app, root, target, selection, &mut engine)?;
                let external = (engine.source != "app-managed").then(|| {
                    wsl::external_installation(target, &engine.path)
                });
                let preview = if external.as_ref().is_some_and(|installation| installation.manager_path.is_some()) {
                    bun::preview_wsl(&app, root, target, selection, engine.version.as_deref())?
                } else { None };
                (engine.version, engine.error, engine.source, external, Some(PathBuf::from(engine.path)), preview)
            } else {
                let (version, error) = if engine.source == "app-managed" {
                    (engine.version.clone(), engine.error.clone())
                } else {
                    let (version, error) = inspect_native_release(&engine);
                    let error = bun::recheck_repair(&app, &engine, version.as_deref())?.or(error);
                    let mut host = app.lock()?;
                    if host.engine == engine {
                        host.engine.version = version.clone();
                        host.engine.error = error.clone();
                    }
                    (version, error)
                };
                let external = engine.path.as_deref().filter(|_| engine.source != "app-managed")
                    .map(ExternalInstallation::native);
                (version, error, engine.source, external, engine.path, None)
            };
        let (available, release_error) = match latest_release() {
            Ok(release) => (Some(release), None),
            Err(error) => (None, Some(error)),
        };
        let bun_update = if environment == "windows" && source != "app-managed" {
            bun::preview(&app, path.as_deref(), installed.as_deref())?
        } else { guest_update };
        Ok(
            json!({"environment":environment,"installed":installed,"probe_error":probe_error,
            "source":source,"path":path,"app_version":env!("CARGO_PKG_VERSION"),"pinned":PINNED_VERSION,
            "available":available,"release_error":release_error,"external_installation":external_installation,"bun_update":bun_update,
            "engine":{"version":installed,"error":probe_error,"source":source,"path":path,"environment":environment}}),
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

#[test]
fn owner_metadata_and_reported_versions_are_bounded() {
    assert_eq!(
        manager_name(br#"{"manager":"fallback","name":"Fixture Owner"}"#).as_deref(),
        Some("Fixture Owner")
    );
    assert_eq!(
        manager_name(br#"{"manager":"fixture","name":"\n"}"#).as_deref(),
        Some("fixture")
    );
    assert!(manager_name(br#"{"name":"ab\u0000cd"}"#).is_none());
    let oversized = format!("{{\"name\":\"x\"{}}}", " ".repeat(MANAGER_LIMIT as usize));
    assert!(manager_name(oversized.as_bytes()).is_none());
    assert!(observed_version("19.3.0-canary.1"));
    assert!(!observed_version("19.3.0-"));
    assert!(!observed_version("19.3.0-env:KEY"));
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

#[derive(Serialize)]
pub(super) struct EngineChange {
    id: Uuid,
    environment: String,
    operation: &'static str,
    state: &'static str,
    error: Option<String>,
    #[serde(skip)]
    target: ReleaseTarget,
    #[serde(skip)]
    result: Option<Result<Value>>,
}

impl EngineChange {
    pub(super) fn is_running(&self) -> bool {
        self.result.is_none()
    }
}

pub(super) async fn change_status(State(app): State<App>) -> Result<Json<Value>> {
    Ok(Json(json!({"change": app.lock()?.engine_changes.back()})))
}

pub(super) async fn run_change<F, Work>(
    app: App,
    target: ReleaseTarget,
    operation: &'static str,
    work: F,
) -> Result<Json<Value>>
where
    F: FnOnce(App, ReleaseTarget, Option<Root>) -> Work + Send + 'static,
    Work: Future<Output = Result<Json<Value>>> + Send + 'static,
{
    let id = target.request_id.unwrap_or_else(Uuid::new_v4);
    let (guard, root) = {
        let mut host = app.lock()?;
        if let Some(change) = host.engine_changes.iter().find(|change| change.id == id) {
            if change.target != target || change.operation != operation {
                return Err(ApiError::conflict(
                    "This request ID belongs to a different OMP change",
                ));
            }
            return match &change.result {
                Some(result) => result.clone().map(Json),
                None => Err(ApiError::conflict(
                    "This OMP change is still running. Check its status.",
                )),
            };
        }
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        let guard = app
            .engine_update
            .clone()
            .try_lock_owned()
            .map_err(|_| ApiError::conflict("An OMP installation change is already running"))?;
        let root = target.wsl_root(&host.db)?;
        if host.engine_changes.len() == 64 {
            host.engine_changes.pop_front();
        }
        host.engine_changes.push_back(EngineChange {
            id,
            environment: root
                .as_ref()
                .map_or("windows", |root| &root.environment)
                .into(),
            operation,
            state: "running",
            error: None,
            target: target.clone(),
            result: None,
        });
        (guard, root)
    };
    // The host owns the mutation even when the initiating HTTP connection drops.
    tokio::spawn(async move {
        let _guard = guard;
        let worker = app.clone();
        let result = match tokio::spawn(async move { work(worker, target, root).await }).await {
            Ok(result) => result,
            Err(_) => Err(ApiError::internal("OMP installation change worker stopped")),
        };
        if let Some(change) = app.lock()?.engine_changes.back_mut() {
            change.state = if result.is_ok() {
                "completed"
            } else {
                "failed"
            };
            change.error = result.as_ref().err().map(|error| error.1.clone());
            change.result = Some(
                result
                    .as_ref()
                    .map(|Json(value)| value.clone())
                    .map_err(Clone::clone),
            );
        }
        result
    })
    .await
    .map_err(|_| ApiError::internal("OMP installation change worker stopped"))?
}

async fn select_engine(
    app: App,
    target: ReleaseTarget,
    operation: &'static str,
    selection: wsl::Operation,
) -> Result<Json<Value>> {
    run_change(app, target, operation, |app, target, root| async move {
        if let Some(root) = root {
            return wsl::change(&app, &target, root, selection).await;
        }
        match selection {
            wsl::Operation::Install => install_native(&app).await,
            wsl::Operation::Rollback => rollback_native(&app).await,
            wsl::Operation::Select(path) => choose_native(&app, path).await,
        }
    })
    .await
}

pub(super) async fn install_pinned(
    State(app): State<App>,
    Json(input): Json<Confirm>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    select_engine(app, input.target, "install", wsl::Operation::Install).await
}

async fn install_native(app: &App) -> Result<Json<Value>> {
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
    select_engine(app, input.target, "rollback", wsl::Operation::Rollback).await
}

async fn rollback_native(app: &App) -> Result<Json<Value>> {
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
    apply(app, selection, candidate)
}

pub(super) async fn choose_path(
    State(app): State<App>,
    Json(input): Json<ChoosePath>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    select_engine(
        app,
        input.target,
        "path",
        wsl::Operation::Select(input.path),
    )
    .await
}

async fn choose_native(app: &App, path: PathBuf) -> Result<Json<Value>> {
    let root = app.root.clone();
    let mut selection = {
        let host = app.lock()?;
        Selection::load(&host.db)?
    };
    selection.path = Some(path);
    selection.previous = selection.active.take().or(selection.previous);
    let (selection, candidate) = tokio::task::spawn_blocking(move || {
        let candidate = selection.probe(&root);
        (selection, candidate)
    })
    .await
    .map_err(|_| ApiError::internal("Engine probe worker stopped"))?;
    apply(app, selection, candidate)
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

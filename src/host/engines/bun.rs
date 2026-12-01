use super::*;
mod guest;
pub(super) use guest::{
    Repair as WslRepair, preview as preview_wsl, recheck as recheck_wsl, verified as verified_wsl,
};
use std::{
    ffi::{OsStr, OsString},
    io::Write,
    process::{Command, Stdio},
    time::Instant,
};

const REGISTRY: &str = "https://registry.npmjs.org/";
const PACKAGES: [&str; 3] = [
    "@oh-my-pi/pi-coding-agent",
    "@oh-my-pi/pi-natives",
    "@oh-my-pi/pi-natives-win32-x64",
];
const PREVIEW_LIFETIME: Duration = Duration::from_secs(180);
pub(in crate::host) const REPAIR_MESSAGE: &str = "The last Bun update needs verification. Repair the original Bun installation and check OMP releases again, or select the app-managed pin.";

#[derive(Default)]
pub(in crate::host) struct BunUpdate {
    previews: HashMap<Uuid, (Instant, TargetPlan)>,
    running: Option<String>,
}

enum TargetPlan {
    Native(Plan),
    Wsl(guest::Plan),
}

impl BunUpdate {
    pub(in crate::host) fn require_available(&self, environment: &str) -> Result<()> {
        if self
            .running
            .as_deref()
            .is_some_and(|running| running.eq_ignore_ascii_case(environment))
        {
            return Err(ApiError::conflict(
                "Wait for the Bun-managed OMP update to finish",
            ));
        }
        Ok(())
    }
}

#[derive(PartialEq)]
struct Plan {
    launcher: PathBuf,
    bun: PathBuf,
    bun_version: String,
    version: String,
    sidecar: Vec<u8>,
    package_listing: [u8; 32],
    modules: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct Repair {
    launcher: PathBuf,
    modules: PathBuf,
}

fn repair_key(path: &FsPath) -> String {
    let physical = workspace::canonical(path).ok().or_else(|| {
        Some(
            workspace::canonical(path.parent()?)
                .ok()?
                .join(path.file_name()?),
        )
    });
    let key = physical
        .as_deref()
        .unwrap_or(path)
        .to_string_lossy()
        .to_ascii_lowercase();
    format!("bun-repair:{:x}", Sha256::digest(key.as_bytes()))
}

pub(in crate::host) fn pending_repair(db: &Connection, engine: &EngineInfo) -> Result<bool> {
    Ok(repair_record(db, engine)?.is_some())
}

fn repair_record(db: &Connection, engine: &EngineInfo) -> Result<Option<String>> {
    if let Some(path) = engine
        .path
        .as_deref()
        .filter(|_| engine.source != "app-managed")
    {
        return Ok(db
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [repair_key(path)],
                |row| row.get(0),
            )
            .optional()?);
    }
    Ok(None)
}

pub(super) fn recheck_repair(
    app: &App,
    engine: &EngineInfo,
    version: Option<&str>,
) -> Result<Option<String>> {
    let Some(record) = repair_record(&app.lock()?.db, engine)? else {
        return Ok(None);
    };
    let repair: Repair = serde_json::from_str(&record)
        .map_err(|_| ApiError::internal("Could not read Bun repair state"))?;
    if version == Some(PINNED_VERSION)
        && engine
            .path
            .as_deref()
            .and_then(|path| workspace::canonical(path).ok())
            .as_ref()
            == Some(&repair.launcher)
        && verified_packages(&repair.launcher, &repair.modules)
    {
        let path = engine.path.as_deref().expect("existing repair target");
        let host = app.lock()?;
        if host.bun_update.running.as_deref() != Some("windows") {
            host.db.execute(
                "DELETE FROM settings WHERE key=?1 AND value=?2",
                [repair_key(path), record],
            )?;
            return Ok(None);
        }
    }
    Ok(Some(REPAIR_MESSAGE.into()))
}

fn modules_in_listing(listing: &str) -> Option<PathBuf> {
    let (global, count) = listing
        .trim()
        .lines()
        .next()?
        .rsplit_once(" node_modules (")?;
    count.strip_suffix(" installed)")?.parse::<usize>().ok()?;
    let global = FsPath::new(global);
    if !global.is_absolute() {
        return None;
    }
    workspace::canonical(&global.join("node_modules")).ok()
}

fn read_sidecar(launcher: &FsPath) -> Option<Vec<u8>> {
    let marker = launcher.with_extension("bunx");
    if !marker.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(marker)
        .ok()?
        .take(65537)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= 65536).then_some(bytes)
}

fn shim_entry(launcher: &FsPath, bytes: &[u8]) -> Option<PathBuf> {
    // Bun 1.4.4's v5 Windows shim uses UTF-16LE and byte lengths in the trailer.
    let tail = bytes.get(bytes.len().checked_sub(10)?..)?;
    let path_len = u32::from_le_bytes(tail[..4].try_into().ok()?) as usize;
    let args_len = u32::from_le_bytes(tail[4..8].try_into().ok()?) as usize;
    let flags = u16::from_le_bytes(tail[8..].try_into().ok()?);
    if flags >> 4 != 2739
        || flags & 7 != 5
        || !path_len.is_multiple_of(2)
        || args_len < 2
        || !args_len.is_multiple_of(2)
        || path_len.checked_add(args_len)?.checked_add(14)? != bytes.len()
        || bytes.get(path_len..path_len + 4)? != [34, 0, 0, 0]
    {
        return None;
    }
    let path = String::from_utf16(
        &bytes[..path_len]
            .chunks_exact(2)
            .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
            .collect::<Vec<_>>(),
    )
    .ok()?;
    if path.is_empty() || path.chars().any(char::is_control) {
        return None;
    }
    let path = FsPath::new(&path);
    let resolved = if flags & 8 != 0 && path.is_absolute() {
        path.to_path_buf()
    } else if flags & 8 == 0
        && !path.has_root()
        && !matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(_))
        )
    {
        launcher.parent()?.parent()?.join(path)
    } else {
        return None;
    };
    workspace::canonical(&resolved).ok()
}

fn package_manifest(modules: &FsPath, package: &str, version: &str) -> Option<(PathBuf, Value)> {
    let package_dir = workspace::canonical(&modules.join(package)).ok()?;
    if !package_dir.starts_with(modules) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(package_dir.join("package.json"))
        .ok()?
        .take(524289)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 524288 {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;
    (manifest["name"] == package && manifest["version"] == version)
        .then_some((package_dir, manifest))
}

fn bound_shim(launcher: &FsPath, sidecar: &[u8], modules: &FsPath, version: &str) -> bool {
    let entry = (|| {
        let (directory, pkg) = package_manifest(modules, PACKAGES[0], version)?;
        let expected = workspace::canonical(&directory.join(pkg["bin"]["omp"].as_str()?)).ok()?;
        (expected.starts_with(&directory) && expected.is_file()).then_some(expected)
    })();
    entry.is_some() && entry == shim_entry(launcher, sidecar)
}

fn stable_triplet(version: &str) -> Option<[u32; 3]> {
    if !install::valid_version(version) {
        return None;
    }
    let mut parts = version.split('.');
    Some([
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ])
}

fn probe(bun: &FsPath, cwd: &FsPath, args: &[&str]) -> Option<String> {
    probe_config(bun, cwd, args, None)
}

fn probe_config(
    bun: &FsPath,
    cwd: &FsPath,
    args: &[&str],
    config: Option<&OsStr>,
) -> Option<String> {
    let mut command = Command::new(bun);
    command
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .args(args)
        .args(config);
    let (out, _) =
        crate::providers::probe_with_timeout(command, &[], Duration::from_secs(3)).ok()?;
    String::from_utf8(out).ok()
}

fn detect(path: &FsPath, version: &str, cwd: &FsPath) -> Option<Plan> {
    if !cfg!(all(windows, target_arch = "x86_64"))
        || !path.is_absolute()
        || stable_triplet(version)? >= stable_triplet(PINNED_VERSION)?
    {
        return None;
    }
    let launcher = workspace::canonical(path).ok()?;
    if !launcher.file_name()?.eq_ignore_ascii_case("omp.exe") {
        return None;
    }
    if launcher.parent()?.parent()?.join("manager.json").is_file() {
        return None;
    }
    let sidecar = read_sidecar(&launcher)?;
    let path = env::var_os("PATH")?;
    let bun = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("bun.exe"))
        .find(|exe| exe.is_file())
        .and_then(|exe| workspace::canonical(&exe).ok())?;
    let bun_version = probe(&bun, cwd, &["--version"])?.trim().to_owned();
    if stable_triplet(&bun_version)? < [1, 4, 4] {
        return None;
    }
    let bin = probe(&bun, cwd, &["pm", "bin", "-g"])?;
    let bin = FsPath::new(bin.trim());
    if !bin.is_absolute() || workspace::canonical(bin).ok()? != launcher.parent()? {
        return None;
    }
    let installed = probe(&bun, cwd, &["pm", "ls", "-g"])?;
    let modules = modules_in_listing(&installed)?;
    if !bound_shim(&launcher, &sidecar, &modules, version) {
        return None;
    }
    Some(Plan {
        launcher,
        bun,
        bun_version,
        version: version.into(),
        sidecar,
        package_listing: Sha256::digest(installed.trim().as_bytes()).into(),
        modules,
    })
}

pub(super) fn preview(
    app: &App,
    path: Option<&FsPath>,
    version: Option<&str>,
) -> Result<Option<Value>> {
    let Some((path, version)) = path.zip(version) else {
        return Ok(None);
    };
    let Some(plan) = detect(path, version, &app.root) else {
        return Ok(None);
    };
    let mut host = app.lock()?;
    if host.engine.path.as_deref() != Some(path) || host.bun_update.running.is_some() {
        return Ok(None);
    }
    let description = json!({"launcher":plan.launcher,"manager":plan.bun,"manager_version":plan.bun_version,"packages_dir":plan.modules,
        "installed":plan.version,"target":PINNED_VERSION,"registry":REGISTRY,"environment":"windows",
        "packages": PACKAGES.map(|name| format!("{name}@{PINNED_VERSION}"))});
    Ok(save_preview(
        &mut host.bun_update,
        TargetPlan::Native(plan),
        description,
    ))
}

fn save_preview(update: &mut BunUpdate, plan: TargetPlan, mut description: Value) -> Option<Value> {
    let now = Instant::now();
    update.previews.retain(|_, (expiry, _)| *expiry > now);
    if update.previews.len() >= 32 || update.running.is_some() {
        return None;
    }
    let id = Uuid::new_v4();
    description["confirmation"] = json!(id);
    update.previews.insert(id, (now + PREVIEW_LIFETIME, plan));
    Some(description)
}

#[derive(Deserialize)]
pub(in crate::host) struct BunConfirm {
    confirmed: bool,
    confirmation: Uuid,
    #[serde(flatten)]
    target: ReleaseTarget,
}

struct Updating(App);

impl Drop for Updating {
    fn drop(&mut self) {
        if let Ok(mut host) = self.0.lock() {
            host.bun_update.running = None;
        }
    }
}

pub(in crate::host) async fn update_bun(
    State(app): State<App>,
    Json(input): Json<BunConfirm>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    let confirmation = input.confirmation;
    run_change(app, input.target, "bun-update", move |app, target, root| {
        execute_update(app, target, root, confirmation)
    })
    .await
}

async fn execute_update(
    app: App,
    target: ReleaseTarget,
    root: Option<Root>,
    confirmation: Uuid,
) -> Result<Json<Value>> {
    let (updating, plan, engine) = {
        let terminals = app.terminal_records.lock().await;
        let mut host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        let environment = root.as_ref().map_or("windows", |root| &root.environment);
        let engine = host.engine.clone();
        let (_, plan) = host
            .bun_update
            .previews
            .remove(&confirmation)
            .filter(|(expiry, _)| *expiry > Instant::now())
            .ok_or_else(|| {
                ApiError::conflict("Check releases again to review a fresh Bun update")
            })?;
        let matches = match &plan {
            TargetPlan::Native(_) => environment == "windows",
            TargetPlan::Wsl(plan) => root.as_ref().is_some_and(|root| plan.matches_root(root)),
        };
        if !matches {
            return Err(ApiError::conflict(
                "The reviewed Bun update targets a different execution root",
            ));
        }
        if host
            .live
            .values()
            .any(|live| live.environment.eq_ignore_ascii_case(environment))
            || terminals
                .values()
                .any(|terminal| terminal.uses_omp(environment))
        {
            return Err(ApiError::conflict(
                "Detach OMP engines and close OMP terminals in this environment before updating the shared Bun install",
            ));
        }
        host.bun_update.previews.clear();
        host.bun_update.running = Some(environment.into());
        (Updating(app.clone()), plan, engine)
    };
    tokio::task::spawn_blocking(move || {
        let _updating = updating;
        let plan = match plan {
            TargetPlan::Native(plan) => plan,
            TargetPlan::Wsl(plan) => return guest::update(&app, target, plan),
        };
        let path = engine.path.as_deref().filter(|_| engine.source != "app-managed")
            .ok_or_else(|| ApiError::conflict("The selected external OMP installation changed"))?;
        let version = install::read_version(path).map_err(ApiError::conflict)?;
        if detect(path, &version, &app.root).as_ref() != Some(&plan) {
            return Err(ApiError::conflict("The Bun installation changed. Check releases again before updating."));
        }
        let (_config, flag) = prepare_registry(&plan, &app.root)?;
        let key = repair_key(path);
        let record = serde_json::to_string(&Repair { launcher: plan.launcher.clone(), modules: plan.modules.clone() })
            .map_err(|_| ApiError::internal("Could not record the Bun update"))?;
        app.lock()?.db.execute("INSERT INTO settings VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, record])?;
        let outcome = install_pin(&plan.bun, &app.root, flag);
        let (version, error) = inspect_native_release(&engine);
        let verified = outcome.is_ok() && error.is_none()
            && workspace::canonical(path).ok().as_ref() == Some(&plan.launcher)
            && verified_packages(&plan.launcher, &plan.modules);
        let mut host = app.lock()?;
        host.engine.version = version;
        if verified {
            host.db.execute("DELETE FROM settings WHERE key=?1", [key])?;
            host.engine.error = None;
        } else {
            host.engine.error = Some(REPAIR_MESSAGE.into());
        }
        outcome?;
        if !verified {
            return Err(ApiError::conflict("Bun finished but the selected launcher did not verify. Check it with Bun or use the app-managed pin."));
        }
        Ok(Json(json!({"engine":host.engine})))
    }).await.map_err(|_| ApiError::internal("Bun update worker stopped"))?
}

fn verified_packages(launcher: &FsPath, modules: &FsPath) -> bool {
    read_sidecar(launcher)
        .is_some_and(|sidecar| bound_shim(launcher, &sidecar, modules, PINNED_VERSION))
        && PACKAGES[1..]
            .iter()
            .all(|name| package_manifest(modules, name, PINNED_VERSION).is_some())
}

struct RegistryConfig(PathBuf);

impl Drop for RegistryConfig {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn prepare_registry(plan: &Plan, cwd: &FsPath) -> Result<(RegistryConfig, OsString)> {
    let path = cwd.join(format!("bun-registry-{}.toml", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let config = RegistryConfig(path);
    let written =
        file.write_all(format!("[install.scopes]\n\"@oh-my-pi\" = \"{REGISTRY}\"\n").as_bytes());
    drop(file);
    written?;
    let mut flag = OsString::from("--config=");
    flag.push(&config.0);
    let bin = probe_config(&plan.bun, cwd, &["pm", "bin", "-g"], Some(&flag)).and_then(|path| {
        let path = FsPath::new(path.trim());
        path.is_absolute()
            .then(|| workspace::canonical(path).ok())
            .flatten()
    });
    let listing = probe_config(&plan.bun, cwd, &["pm", "ls", "-g"], Some(&flag))
        .map(|listing| <[u8; 32]>::from(Sha256::digest(listing.trim().as_bytes())));
    if bin.as_deref() != plan.launcher.parent() || listing != Some(plan.package_listing) {
        return Err(ApiError::conflict(
            "The registry override did not preserve the selected Bun global installation. Use its original manager or the app-managed pin.",
        ));
    }
    Ok((config, flag))
}

fn install_pin(bun: &FsPath, cwd: &FsPath, registry: OsString) -> Result<()> {
    #[cfg(windows)]
    let job = crate::engine::windows_job::Job::new()?;
    let mut command = Command::new(bun);
    let mut child = workspace::hidden(&mut command)
        .current_dir(cwd)
        .args(["install", "-g", "--no-cache", "--ignore-scripts"])
        .arg(format!("--registry={REGISTRY}"))
        .arg(registry)
        .args(PACKAGES.map(|name| format!("{name}@{PINNED_VERSION}")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    #[cfg(windows)]
    if let Err(error) = job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error.into());
    }
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                return Err(ApiError::conflict(format!(
                    "Bun could not install the OMP pin ({status}). Check the registry, Bun permissions, or active CLI processes and recheck the installation."
                )));
            }
            None if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ApiError(
                    StatusCode::GATEWAY_TIMEOUT,
                    "Bun timed out. Check the selected installation before retrying.".into(),
                ));
            }
        }
    }
}

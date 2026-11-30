use super::*;
use std::{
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

#[derive(Default)]
pub(in crate::host) struct BunUpdate {
    previews: HashMap<Uuid, (Instant, Plan)>,
    running: bool,
}

impl BunUpdate {
    pub(in crate::host) fn require_available(&self, environment: &str) -> Result<()> {
        if self.running && environment == "windows" {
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
    let mut command = Command::new(bun);
    command.current_dir(cwd).env("NO_COLOR", "1");
    let (out, _) =
        crate::providers::probe_with_timeout(command, args, Duration::from_secs(3)).ok()?;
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
    let marker = launcher.with_extension("bunx");
    if !marker.is_file() {
        return None;
    }
    let mut sidecar = Vec::new();
    fs::File::open(marker)
        .ok()?
        .take(65537)
        .read_to_end(&mut sidecar)
        .ok()?;
    if sidecar.is_empty() || sidecar.len() > 65536 {
        return None;
    }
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
    let package = format!("{}@{version}", PACKAGES[0]);
    if !installed.split_whitespace().any(|entry| entry == package) {
        return None;
    }
    Some(Plan {
        launcher,
        bun,
        bun_version,
        version: version.into(),
        sidecar,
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
    if host.engine.path.as_deref() != Some(path) || host.bun_update.running {
        return Ok(None);
    }
    let now = Instant::now();
    host.bun_update
        .previews
        .retain(|_, (expiry, _)| *expiry > now);
    if host.bun_update.previews.len() >= 32 {
        return Ok(None);
    }
    let id = Uuid::new_v4();
    let description = json!({"confirmation":id,"launcher":plan.launcher,"manager":plan.bun,"manager_version":plan.bun_version,
        "installed":plan.version,"target":PINNED_VERSION,"registry":REGISTRY});
    host.bun_update
        .previews
        .insert(id, (now + PREVIEW_LIFETIME, plan));
    Ok(Some(description))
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
            host.bun_update.running = false;
        }
    }
}

pub(in crate::host) async fn update_bun(
    State(app): State<App>,
    Json(input): Json<BunConfirm>,
) -> Result<Json<Value>> {
    confirm(input.confirmed)?;
    let operation = app
        .engine_update
        .clone()
        .try_lock_owned()
        .map_err(|_| ApiError::conflict("An OMP installation change is already running"))?;
    let (updating, plan, engine) = {
        let terminals = app.terminal_records.lock().await;
        let mut host = app.lock()?;
        if host.stopping
            || input
                .target
                .root(&host.db)?
                .is_some_and(|root| root.environment != "windows")
        {
            return Err(ApiError::conflict(
                "Select the Windows engine to update through Bun",
            ));
        }
        if host.live.values().any(|live| live.environment == "windows")
            || terminals
                .values()
                .any(|terminal| terminal.uses_native_omp())
        {
            return Err(ApiError::conflict(
                "Detach Windows OMP engines and close their OMP terminals before updating the shared Bun install",
            ));
        }
        let engine = host.engine.clone();
        let (_, plan) = host
            .bun_update
            .previews
            .remove(&input.confirmation)
            .filter(|(expiry, _)| *expiry > Instant::now())
            .ok_or_else(|| {
                ApiError::conflict("Check releases again to review a fresh Bun update")
            })?;
        host.bun_update.previews.clear();
        host.bun_update.running = true;
        (Updating(app.clone()), plan, engine)
    };
    tokio::task::spawn_blocking(move || {
        let _operation = operation;
        let _updating = updating;
        let path = engine.path.as_deref().filter(|_| engine.source != "app-managed")
            .ok_or_else(|| ApiError::conflict("The selected external OMP installation changed"))?;
        let version = install::read_version(path).map_err(ApiError::conflict)?;
        if detect(path, &version, &app.root).as_ref() != Some(&plan) {
            return Err(ApiError::conflict("The Bun installation changed. Check releases again before updating."));
        }
        let outcome = install_pin(&plan.bun, &app.root);
        let (version, error) = inspect_native_release(&engine);
        let mut host = app.lock()?;
        host.engine.version = version;
        host.engine.error = error;
        outcome?;
        if host.engine.error.is_some() || !plan.launcher.with_extension("bunx").is_file() {
            return Err(ApiError::conflict("Bun finished but the selected launcher did not verify. Check it with Bun or use the app-managed pin."));
        }
        Ok(Json(json!({"engine":host.engine})))
    }).await.map_err(|_| ApiError::internal("Bun update worker stopped"))?
}

fn install_pin(bun: &FsPath, cwd: &FsPath) -> Result<()> {
    #[cfg(windows)]
    let job = crate::engine::windows_job::Job::new()?;
    let mut command = Command::new(bun);
    let mut child = workspace::hidden(&mut command)
        .current_dir(cwd)
        .args(["install", "-g", "--no-cache", "--ignore-scripts"])
        .arg(format!("--registry={REGISTRY}"))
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

use super::*;
use crate::{
    install::wsl::{self as linux, ManagedLinux},
    wsl::WslTarget,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Choice {
    #[default]
    System,
    External {
        path: String,
    },
    Managed {
        candidate: ManagedLinux,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::host) struct WslSelection {
    current: Choice,
    previous: Option<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bun_repair: Option<Box<bun::WslRepair>>,
}

fn key(root: &Root) -> String {
    format!("engine:{}", root.environment.to_ascii_lowercase())
}

pub(in crate::host) fn wsl_selection(db: &Connection, root: &Root) -> Result<WslSelection> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [key(root)],
            |row| row.get(0),
        )
        .optional()?;
    value.map_or_else(
        || Ok(WslSelection::default()),
        |value| {
            serde_json::from_str(&value)
                .map_err(|_| ApiError::internal("The saved WSL engine selection could not be read"))
        },
    )
}

impl WslSelection {
    /// Returns the selected Linux command without probing it.
    pub(in crate::host) fn executable(&self) -> &str {
        match &self.current {
            Choice::System => "omp",
            Choice::External { path } => path,
            Choice::Managed { candidate } => &candidate.path,
        }
    }

    pub(super) fn save(&self, db: &Connection, root: &Root) -> Result<()> {
        let value = serde_json::to_string(self)
            .map_err(|_| ApiError::internal("The WSL engine selection could not be saved"))?;
        db.execute("INSERT INTO settings (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key(root),value])?;
        Ok(())
    }

    fn select(&mut self, next: Choice) {
        if self.current != next {
            self.previous = Some(std::mem::replace(&mut self.current, next));
        }
    }

    fn restore(&mut self) -> Result<()> {
        self.current = self
            .previous
            .take()
            .ok_or_else(|| ApiError::conflict("No previous WSL engine selection is available"))?;
        Ok(())
    }

    fn previous_managed(&self) -> Option<&ManagedLinux> {
        match &self.previous {
            Some(Choice::Managed { candidate }) => Some(candidate),
            _ => None,
        }
    }

    fn external_rollback(&self) -> bool {
        matches!(
            self.previous,
            Some(Choice::System | Choice::External { .. })
        )
    }

    pub(super) fn inspect(&self, target: &WslTarget, environment: &str) -> EngineProbe {
        let path = self.executable();
        let source = match &self.current {
            Choice::System => "external WSL installation",
            Choice::External { .. } => "configured WSL path",
            Choice::Managed { .. } => "app-managed",
        };
        let result = match &self.current {
            Choice::Managed { candidate } => {
                linux::probe(target, candidate).map(|_| candidate.version.clone())
            }
            _ => target.omp_version(path).map_err(|err| {
                if err.kind() == io::ErrorKind::TimedOut {
                    "WSL OMP version probe timed out. Check WSL health and retry.".into()
                } else {
                    "Could not start the selected WSL OMP. Check its executable and runtime dependencies.".into()
                }
            }),
        };
        let (version, mut error) = match result {
            Ok(version) if version == PINNED_VERSION => (Some(version), None),
            Ok(version) if !observed_version(&version) => (
                None,
                Some("The selected WSL OMP did not report a release version".into()),
            ),
            Ok(version) => {
                let error = format!(
                    "WSL OMP reports {version}. Select OMP {PINNED_VERSION} for this distro."
                );
                (Some(version), Some(error))
            }
            Err(error) => (None, Some(error)),
        };
        if self.bun_repair.is_some() && source != "app-managed" {
            error = Some(bun::REPAIR_MESSAGE.into());
        }
        EngineProbe {
            path: path.into(),
            version,
            error,
            source,
            environment: environment.into(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct EngineProbe {
    pub(super) path: String,
    pub(super) version: Option<String>,
    pub(super) error: Option<String>,
    pub(super) source: &'static str,
    pub(super) environment: String,
}

pub(in crate::host) fn probe_wsl_selection(
    target: &WslTarget,
    selection: &WslSelection,
) -> Result<String> {
    let engine = selection.inspect(target, "wsl");
    if let Some(error) = engine.error {
        return Err(ApiError::conflict(error));
    }
    Ok(engine.path)
}

pub(super) fn status(root: &Root, target: &WslTarget, selection: &WslSelection) -> Value {
    let engine = selection.inspect(target, &root.environment);
    let (pinned, release_probe_error) = match linux::release(target) {
        Ok(release) => (Some(release), None),
        Err(error) => (None, Some(error)),
    };
    json!({
        "engine":engine,
        "pinned":pinned,
        "release_probe_error":release_probe_error,
        "previous":selection.previous_managed(),
        "rollback_to_existing":selection.external_rollback(),
        "rollback_available":selection.previous.is_some(),
        "release_page":UPSTREAM_RELEASES,
        "remediation":"Install or select the pinned Linux OMP in this distro."
    })
}

pub(super) fn external_installation(target: &WslTarget, executable: &str) -> ExternalInstallation {
    let Ok(omp) = target.external_installation(executable, MANAGER_LIMIT) else {
        return ExternalInstallation::describe(None, None);
    };
    let mut owner = manager_name(&omp.manifest);
    let mut manager_path = None;
    let nix = omp.resolved.starts_with("/nix/store/");
    if owner.is_none() && nix {
        owner = Some("Nix".into());
    }
    if owner.is_none()
        && omp.launcher != omp.resolved
        && omp
            .resolved
            .contains("/node_modules/@oh-my-pi/pi-coding-agent/")
        && let Ok(bun) = target.bun_installation(&omp)
    {
        owner = Some("Bun".into());
        manager_path = Some(bun.manager);
    }
    let mut installation = ExternalInstallation::describe(Some(PathBuf::from(omp.resolved)), owner);
    installation.launcher_path = Some(omp.launcher);
    if nix {
        installation.remediation = "Update the Nix profile or flake input that provides this launcher, then recheck it in this distro. Use the app-managed pin if the updated profile selects an incompatible version.".into();
    }
    if let Some(bun) = manager_path {
        installation.remediation = match linux::release(target).map(|release| release.asset) {
            Ok("omp-linux-x64") => bun_remediation("linux-x64"),
            Ok("omp-linux-arm64") => bun_remediation("linux-arm64"),
            Ok("omp-linux-musl-x64" | "omp-linux-musl-arm64") => format!(
                "The pinned OMP Bun packages require glibc. Select the app-managed musl build of OMP {PINNED_VERSION} in this distro.",
            ),
            _ => "Check the Linux architecture and C library before updating through Bun, or use the app-managed pin.".into(),
        };
        installation.manager_path = Some(bun);
    }
    installation
}

fn bun_remediation(platform: &str) -> String {
    format!(
        "Close OMP processes using this launcher. In this distro as the same user, use the original Bun configuration and run `bun install -g --no-cache --ignore-scripts @oh-my-pi/pi-coding-agent@{PINNED_VERSION} @oh-my-pi/pi-natives@{PINNED_VERSION} @oh-my-pi/pi-natives-{platform}@{PINNED_VERSION}`. Then check this launcher again."
    )
}

pub(super) enum Operation {
    Install,
    Rollback,
    Select(PathBuf),
}

pub(super) async fn change(
    app: &App,
    scope: &ReleaseTarget,
    root: Root,
    operation: Operation,
) -> Result<Json<Value>> {
    let mut selection = {
        let host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        wsl_selection(&host.db, &root)?
    };
    let (root, selection, engine) = tokio::task::spawn_blocking(move || {
        let target = root
            .wsl()?
            .ok_or_else(|| ApiError::bad("Choose a WSL workspace"))?;
        let mut engine = match operation {
            Operation::Install => {
                let candidate = linux::install(&target).map_err(ApiError::conflict)?;
                let engine = EngineProbe {
                    path: candidate.path.clone(),
                    version: Some(candidate.version.clone()),
                    error: None,
                    source: "app-managed",
                    environment: root.environment.clone(),
                };
                selection.select(Choice::Managed { candidate });
                engine
            }
            Operation::Rollback => {
                selection.restore()?;
                selection.inspect(&target, &root.environment)
            }
            Operation::Select(path) => {
                let path = path
                    .to_str()
                    .filter(|path| path.starts_with('/') && *path != "/")
                    .ok_or_else(|| ApiError::bad("Choose an absolute Linux executable path"))?;
                target.command(path)?;
                selection.select(Choice::External { path: path.into() });
                selection.inspect(&target, &root.environment)
            }
        };
        if engine.source != "app-managed"
            && engine.version.as_deref() == Some(PINNED_VERSION)
            && selection
                .bun_repair
                .as_ref()
                .is_some_and(|repair| bun::verified_wsl(&target, selection.executable(), repair))
        {
            selection.bun_repair = None;
            engine.error = None;
        }
        if let Some(error) = engine.error.as_ref() {
            return Err(ApiError::conflict(error));
        }
        Ok((root, selection, engine))
    })
    .await
    .map_err(|_| ApiError::internal("WSL engine worker stopped"))??;
    let host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    match scope.root(&host.db) {
        Ok(Some(current))
            if current.environment == root.environment && current.path == root.path => {}
        Ok(_) | Err(ApiError(StatusCode::NOT_FOUND, _)) => {
            return Err(ApiError::conflict(
                "The workspace root moved or was removed. Refresh it before changing OMP.",
            ));
        }
        Err(error) => return Err(error),
    }
    selection.save(&host.db, &root)?;
    Ok(Json(json!({"engine":engine})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_are_per_distro_and_reinstall_preserves_rollback() {
        let data = tempfile::tempdir().unwrap();
        let db = store::open(&data.path().join("workbench.db")).unwrap();
        let root = |distro: &str, path: &str| Root {
            id: Uuid::new_v4().to_string(),
            path: path.into(),
            environment: format!("wsl:{distro}"),
        };
        let alpine = root("Alpine", "/project");
        let other_root = root("ALPINE", "/other-project");
        let other_distro = root("Ubuntu", "/project");
        let managed = |version: &str| Choice::Managed {
            candidate: ManagedLinux {
                version: version.into(),
                path: format!("/home/fixture/managed/{version}/omp"),
                size: 1,
                sha256: "a".repeat(64),
            },
        };
        let mut selection = wsl_selection(&db, &alpine).unwrap();
        assert_eq!(selection.executable(), "omp");
        selection.select(Choice::External {
            path: "/usr/local/bin/omp".into(),
        });
        assert_eq!(selection.executable(), "/usr/local/bin/omp");
        selection.select(managed("19.2.0"));
        assert_eq!(selection.executable(), "/home/fixture/managed/19.2.0/omp");
        selection.select(managed("19.3.0"));
        let before = selection.clone();
        selection.select(managed("19.3.0"));
        assert_eq!(selection, before);
        selection.save(&db, &alpine).unwrap();
        assert_eq!(wsl_selection(&db, &other_root).unwrap(), before);
        assert_eq!(
            wsl_selection(&db, &other_distro).unwrap(),
            WslSelection::default()
        );
        selection.restore().unwrap();
        assert_eq!(selection.current, managed("19.2.0"));
        assert!(selection.previous.is_none());
        assert_eq!(wsl_selection(&db, &alpine).unwrap(), before);
    }
}

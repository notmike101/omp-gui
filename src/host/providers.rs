use super::*;
use crate::providers::{CUSTOM_PROVIDER_ID, CustomProvider, ProviderSetup};
use std::process::Command;

#[derive(Deserialize)]
pub(super) struct Target {
    workspace_id: String,
    root_id: String,
}

#[derive(Deserialize)]
pub(super) struct Save {
    #[serde(flatten)]
    target: Target,
    confirmed: bool,
    base_url: String,
    model_id: String,
    context_window: u32,
    max_tokens: u32,
    api_key: String,
}

#[derive(Deserialize)]
pub(super) struct Remove {
    #[serde(flatten)]
    target: Target,
    confirmed: bool,
}

#[derive(Deserialize)]
pub(super) struct Check {
    #[serde(flatten)]
    target: Target,
    model: String,
    confirmed: bool,
}

enum EngineTarget {
    Native {
        path: PathBuf,
        root: Root,
    },
    Wsl {
        root: Root,
        selection: engines::WslSelection,
    },
}

fn selected(app: &App, target: Target) -> Result<EngineTarget> {
    let host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let root = store::root(&host.db, &target.workspace_id, &target.root_id)?;
    host.bun_update.require_available(&root.environment)?;
    if root.wsl()?.is_some() {
        let selection = engines::wsl_selection(&host.db, &root)?;
        return Ok(EngineTarget::Wsl { root, selection });
    }
    if let Some(error) = &host.engine.error {
        return Err(ApiError::conflict(error));
    }
    let path = host
        .engine
        .path
        .clone()
        .ok_or_else(|| ApiError::conflict("OMP is unavailable"))?;
    Ok(EngineTarget::Native { path, root })
}

enum Operation {
    Inspect,
    Save(CustomProvider, String),
    Remove,
}

impl EngineTarget {
    fn wsl_omp(
        root: &Root,
        selection: &engines::WslSelection,
    ) -> io::Result<crate::providers::WslOmp> {
        let target = root
            .wsl()?
            .ok_or_else(|| io::Error::other("Choose a WSL workspace"))?;
        let executable = engines::probe_wsl_selection(&target, selection)
            .map_err(|error| io::Error::other(error.1))?;
        crate::providers::WslOmp::new(root, executable)
    }

    fn check(self, model: &str) -> io::Result<()> {
        match self {
            Self::Native { path, root } => {
                let cwd = workspace::canonical_dir(&root.path)?;
                crate::providers::check_native(
                    &|| {
                        let mut command = Command::new(&path);
                        command.current_dir(&cwd);
                        command
                    },
                    model,
                )
            }
            Self::Wsl { root, selection } => {
                Self::wsl_omp(&root, &selection)?.check_provider(model)
            }
        }
    }

    fn run(self, operation: Operation) -> io::Result<ProviderSetup> {
        match self {
            Self::Native { path, root } => {
                let cwd = workspace::canonical_dir(&root.path)?;
                let omp = || {
                    let mut command = Command::new(&path);
                    workspace::hidden(&mut command).current_dir(&cwd);
                    command
                };
                match operation {
                    Operation::Inspect => ProviderSetup::inspect(&omp),
                    Operation::Save(provider, key) => {
                        ProviderSetup::save_custom(&omp, &provider, &key)
                    }
                    Operation::Remove => ProviderSetup::remove_custom(&omp),
                }
            }
            Self::Wsl { root, selection } => {
                let omp = Self::wsl_omp(&root, &selection)?;
                match operation {
                    Operation::Inspect => omp.inspect_providers(),
                    Operation::Save(provider, key) => omp.change_provider(Some((&provider, &key))),
                    Operation::Remove => omp.change_provider(None),
                }
            }
        }
    }
}

async fn run(
    operation: impl FnOnce() -> io::Result<ProviderSetup> + Send + 'static,
) -> Result<Json<Value>> {
    let setup = tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| ApiError::internal("Provider discovery worker stopped"))??;
    let models: Vec<_> = setup
        .models
        .into_iter()
        .map(|m| json!({"provider":m.provider,"id":m.id,"selector":m.selector}))
        .collect();
    Ok(Json(
        json!({"agent_dir":setup.agent_dir,"models":models,"custom_provider_id":CUSTOM_PROVIDER_ID}),
    ))
}

pub(super) async fn list(
    State(app): State<App>,
    Query(target): Query<Target>,
) -> Result<Json<Value>> {
    let omp = selected(&app, target)?;
    run(move || omp.run(Operation::Inspect)).await
}

pub(super) async fn save(State(app): State<App>, Json(input): Json<Save>) -> Result<Json<Value>> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm changing the OMP user provider configuration",
        ));
    }
    let omp = selected(&app, input.target)?;
    let _change = app.engine_update.try_lock().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    let definition = CustomProvider {
        base_url: input.base_url,
        model_id: input.model_id,
        context_window: input.context_window,
        max_tokens: input.max_tokens,
    };
    run(move || omp.run(Operation::Save(definition, input.api_key))).await
}

pub(super) async fn remove(
    State(app): State<App>,
    Json(input): Json<Remove>,
) -> Result<Json<Value>> {
    if !input.confirmed {
        return Err(ApiError::bad("Confirm removing the GUI-owned provider"));
    }
    let omp = selected(&app, input.target)?;
    let _change = app.engine_update.try_lock().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    run(move || omp.run(Operation::Remove)).await
}
pub(super) async fn check(State(app): State<App>, Json(input): Json<Check>) -> Result<Json<Value>> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm a model request that may incur provider charges",
        ));
    }
    let target = selected(&app, input.target)?;
    let _change = app.engine_update.try_lock().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    let model = input.model;
    tokio::task::spawn_blocking(move || {
        target.check(&model).map_err(|error| match error.kind() {
            io::ErrorKind::InvalidInput => ApiError::bad(error.to_string()),
            io::ErrorKind::TimedOut => ApiError(
                StatusCode::GATEWAY_TIMEOUT,
                "The provider connection check timed out".into(),
            ),
            _ => ApiError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "OMP could not complete the provider check. Verify the selected model, credentials, and endpoint in this OMP environment.".into(),
            ),
        })?;
        Ok(Json(json!({"ok": true, "model": model})))
    })
    .await
    .map_err(|_| ApiError::internal("Provider connection worker stopped"))?
}

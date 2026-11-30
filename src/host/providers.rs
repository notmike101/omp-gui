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

fn command(app: &App, target: Target) -> Result<impl Fn() -> Command + use<>> {
    let host = app.lock()?;
    if let Some(error) = &host.engine.error {
        return Err(ApiError::conflict(error));
    }
    let path = host
        .engine
        .path
        .clone()
        .ok_or_else(|| ApiError::conflict("OMP is unavailable"))?;
    let root = store::root(&host.db, &target.workspace_id, &target.root_id)?;
    let cwd = workspace::canonical_dir(&root.path)?;
    Ok(move || {
        let mut command = Command::new(&path);
        workspace::hidden(&mut command).current_dir(&cwd);
        command
    })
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
    let omp = command(&app, target)?;
    run(move || ProviderSetup::inspect(&omp)).await
}

pub(super) async fn save(State(app): State<App>, Json(input): Json<Save>) -> Result<Json<Value>> {
    if !input.confirmed {
        return Err(ApiError::bad(
            "Confirm changing the OMP user provider configuration",
        ));
    }
    let omp = command(&app, input.target)?;
    let _change = app.engine_update.try_lock().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    let definition = CustomProvider {
        base_url: input.base_url,
        model_id: input.model_id,
        context_window: input.context_window,
        max_tokens: input.max_tokens,
    };
    run(move || ProviderSetup::save_custom(&omp, &definition, &input.api_key)).await
}

pub(super) async fn remove(
    State(app): State<App>,
    Json(input): Json<Remove>,
) -> Result<Json<Value>> {
    if !input.confirmed {
        return Err(ApiError::bad("Confirm removing the GUI-owned provider"));
    }
    let omp = command(&app, input.target)?;
    let _change = app.engine_update.try_lock().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    run(move || ProviderSetup::remove_custom(&omp)).await
}

use super::*;
use crate::providers::{CUSTOM_PROVIDER_ID, CustomProvider, ProviderSetup};
use std::{
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub(super) struct Target {
    #[serde(default)]
    pub(super) workspace_id: String,
    #[serde(default)]
    pub(super) root_id: String,
    #[serde(default)]
    scope: TargetScope,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TargetScope {
    #[default]
    Checkout,
    Profile,
}

impl Target {
    pub(super) fn is_profile(&self) -> Result<bool> {
        match self.scope {
            TargetScope::Profile if self.workspace_id.is_empty() && self.root_id.is_empty() => {
                Ok(true)
            }
            TargetScope::Checkout if !self.workspace_id.is_empty() && !self.root_id.is_empty() => {
                Ok(false)
            }
            _ => Err(ApiError::bad(
                "Choose either the Windows OMP profile or one registered checkout",
            )),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Save {
    #[serde(flatten)]
    target: Target,
    confirmed: bool,
    base_url: String,
    #[serde(default)]
    model_id: String,
    #[serde(default)]
    context_window: u32,
    #[serde(default)]
    max_tokens: u32,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    discover_models: bool,
    #[serde(default)]
    no_auth: bool,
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

#[derive(Deserialize)]
pub(super) struct Accounts {
    #[serde(flatten)]
    target: Target,
    #[serde(flatten)]
    action: AccountAction,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum AccountAction {
    Providers,
    List {
        provider: String,
    },
    Remove {
        provider: String,
        credential_id: u64,
        revision: String,
        confirmed: bool,
        expected_path: Option<String>,
        expected_environment: Option<String>,
    },
}

impl AccountAction {
    fn request(&self) -> Result<Value> {
        let provider = match self {
            Self::Providers => return Ok(json!({"type":"get_login_providers","id":"accounts"})),
            Self::List { provider } | Self::Remove { provider, .. } => provider,
        };
        if !valid_provider_id(provider) {
            return Err(ApiError::bad("Choose a valid OMP provider identifier"));
        }
        match self {
            Self::Providers => unreachable!(),
            Self::List { .. } => {
                Ok(json!({"type":"get_logout_accounts","id":"accounts","providerId":provider}))
            }
            Self::Remove {
                credential_id,
                confirmed,
                revision,
                ..
            } => {
                if !confirmed || !(1..=9_007_199_254_740_991).contains(credential_id) {
                    return Err(ApiError::bad(
                        "Confirm removal of the selected OMP credential",
                    ));
                }
                if revision.len() != 64 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(ApiError::bad(
                        "Review the current OMP account list before removing a credential",
                    ));
                }
                Ok(
                    json!({"type":"logout","id":"accounts","providerId":provider,"credentialId":credential_id}),
                )
            }
        }
    }
}

pub(super) fn valid_provider_id(provider: &str) -> bool {
    provider.len() <= 128
        && provider
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && provider
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

enum EngineTarget {
    Native {
        path: PathBuf,
        cwd: PathBuf,
        root: Option<Root>,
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
    let root = if target.is_profile()? {
        None
    } else {
        Some(store::root(
            &host.db,
            &target.workspace_id,
            &target.root_id,
        )?)
    };
    host.require_omp_available(
        root.as_ref()
            .map_or("windows", |root| root.environment.as_str()),
    )?;
    let root = if let Some(root) = root {
        if root.wsl()?.is_some() {
            let selection = engines::wsl_selection(&host.db, &root)?;
            return Ok(EngineTarget::Wsl { root, selection });
        }
        Some(root)
    } else {
        None
    };
    if let Some(error) = &host.engine.error {
        return Err(ApiError::conflict(error));
    }
    let path = host
        .engine
        .path
        .clone()
        .ok_or_else(|| ApiError::conflict("OMP is unavailable"))?;
    let cwd = root
        .as_ref()
        .map_or_else(|| app.profile.path(), |root| root.path.as_path())
        .to_owned();
    Ok(EngineTarget::Native { path, cwd, root })
}

enum Operation {
    Inspect,
    Save(CustomProvider, String),
    Remove,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    credential_id: u64,
    label: String,
    #[serde(rename = "type")]
    kind: String,
    active: bool,
}

impl EngineTarget {
    fn root(&self) -> Option<&Root> {
        match self {
            Self::Native { root, .. } => root.as_ref(),
            Self::Wsl { root, .. } => Some(root),
        }
    }

    fn account_command(self, frame: Value, revision: Option<String>, epoch: Uuid) -> Result<Value> {
        let verb = frame["type"].as_str().expect("account command type");
        let provider = &frame["providerId"];
        let mut wsl = None;
        let executable = match &self {
            Self::Native { path, .. } => path.clone(),
            Self::Wsl { root, selection } => {
                let target = root
                    .wsl()?
                    .ok_or_else(|| ApiError::bad("Choose a WSL root"))?;
                let executable = engines::probe_wsl_selection(&target, selection)?;
                wsl = Some((target, executable.clone()));
                PathBuf::from(executable)
            }
        };
        let command = || match &wsl {
            Some((target, executable)) => Ok(target.command(executable)?),
            None => {
                let Self::Native { cwd, .. } = &self else {
                    unreachable!()
                };
                history::native_program(&executable, cwd)
            }
        };
        let profile = if verb == "get_login_providers" {
            String::new()
        } else {
            let output = history::probe(command()?, &["config", "path"])?;
            crate::providers::agent_path_text(&output)?.to_owned()
        };
        let account_revision = |account: &Account| {
            format!(
                "{:x}",
                Sha256::digest(
                    json!([
                        epoch,
                        self.root(),
                        executable,
                        profile,
                        provider,
                        account.credential_id,
                        account.label,
                        account.kind
                    ])
                    .to_string()
                    .as_bytes()
                )
            )
        };
        let mut command = command()?;
        command.arg("--no-session");
        let (send, reply) = mpsc::sync_channel(2);
        let mut engine = Engine::spawn_target(
            command,
            None,
            &[],
            None,
            |path| {
                wsl.as_ref().map_or_else(
                    || Ok(path.to_path_buf()),
                    |(target, _)| target.translate_windows_path(path),
                )
            },
            move |event| match event {
                EngineEvent::Frame(frame)
                    if frame["type"] == "response"
                        && matches!(frame["id"].as_str(), Some("accounts" | "account-review")) =>
                {
                    let _ = send.try_send(Some(frame));
                }
                EngineEvent::Exited | EngineEvent::ProtocolError(_) => {
                    let _ = send.try_send(None);
                }
                _ => {}
            },
        )?;
        let deadline = Instant::now() + Duration::from_secs(40);
        let mut query = |request: &Value| -> Result<Value> {
            let wait = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::GATEWAY_TIMEOUT,
                        "The provider account review timed out".into(),
                    )
                })?;
            engine.send(request)?;
            reply.recv_timeout(wait).ok().flatten().filter(|response|
                response["id"] == request["id"] && response["command"] == request["type"] && response["success"] == true
            ).map(|mut response| response["data"].take()).ok_or_else(|| ApiError(StatusCode::UNPROCESSABLE_ENTITY,
                "OMP could not confirm the account operation. Refresh the account list before retrying.".into()))
        };
        if let Some(revision) = revision {
            let current = query(
                &json!({"type":"get_logout_accounts","id":"account-review","providerId":provider}),
            )?;
            let accounts: Vec<Account> = decode_accounts(&current["accounts"])?;
            if !accounts.iter().any(|account| {
                frame["credentialId"].as_u64() == Some(account.credential_id)
                    && account_revision(account) == revision
            }) {
                engine.close()?;
                return Err(ApiError::conflict(
                    "The reviewed credential changed or is no longer available. List accounts again.",
                ));
            }
        }
        let data = query(&frame)?;
        engine.close()?;
        match verb {
            "get_login_providers" => {
                #[derive(Serialize, Deserialize)]
                struct Provider {
                    id: String,
                    name: String,
                    available: bool,
                    authenticated: bool,
                }
                let providers: Vec<Provider> = decode_accounts(&data["providers"])?;
                Ok(json!({"providers":providers}))
            }
            "get_logout_accounts" => {
                let accounts: Vec<Account> = decode_accounts(&data["accounts"])?;
                let accounts: Vec<_> = accounts.iter().map(|account| json!({
                    "credentialId":account.credential_id, "label":account.label, "type":account.kind,
                    "active":account.active, "revision":account_revision(account)
                })).collect();
                Ok(json!({"accounts":accounts}))
            }
            _ => Ok(
                json!({"removed": true, "still_authenticated": data["remainingSource"].is_string(),
                  "disconnect_failed": data["signOutError"].is_string()}),
            ),
        }
    }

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
            Self::Native { path, cwd, .. } => {
                let cwd = workspace::canonical_dir(&cwd)?;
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
            Self::Native { path, cwd, .. } => {
                let cwd = workspace::canonical_dir(&cwd)?;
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

fn decode_accounts<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T> {
    serde_json::from_value(value.clone())
        .map_err(|_| ApiError::internal("OMP returned invalid account metadata"))
}

pub(super) async fn accounts(
    State(app): State<App>,
    Json(input): Json<Accounts>,
) -> Result<Json<Value>> {
    let frame = input.action.request()?;
    let guard = app.engine_update.clone().try_lock_owned().map_err(|_| {
        ApiError::conflict("An OMP installation or provider change is already running")
    })?;
    let target = selected(&app, input.target)?;
    if let AccountAction::Remove {
        expected_path,
        expected_environment,
        ..
    } = &input.action
        && match target.root() {
            Some(root) => {
                expected_path.as_deref() != Some(&root.path.to_string_lossy())
                    || expected_environment.as_deref() != Some(&root.environment)
            }
            None => expected_path.is_some() || expected_environment.is_some(),
        }
    {
        return Err(ApiError::conflict(
            "The provider root changed. Refresh and review the account again.",
        ));
    }
    let revision = match input.action {
        AccountAction::Remove { revision, .. } => Some(revision),
        _ => None,
    };
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        target.account_command(frame, revision, app.epoch).map(Json)
    })
    .await
    .map_err(|_| ApiError::internal("Provider account worker stopped"))?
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
        json!({"agent_dir":setup.agent_dir,"models":models,"custom_provider_id":CUSTOM_PROVIDER_ID,"custom":setup.custom}),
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
        discover_models: input.discover_models,
        no_auth: input.no_auth,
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

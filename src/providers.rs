//! Provider setup for the pinned OMP command-line engine.

use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;

pub const CUSTOM_PROVIDER_ID: &str = "omp-gui-custom";
const OWNED_MODEL_PREFIX: &str = "OMP GUI: ";
const DISCOVERY_OWNER_KEY: &str = "x-omp-gui-custom-owner";
const DISCOVERY_OWNER: &str = "omp-gui-custom/v1";
const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_MODELS_FILE: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelChoice {
    pub provider: String,
    pub id: String,
    pub selector: String,
}

#[derive(Debug)]
pub struct ProviderSetup {
    pub agent_dir: PathBuf,
    pub models: Vec<ModelChoice>,
    pub custom: Option<CustomProviderSettings>,
}

pub struct CustomProvider {
    pub base_url: String,
    pub model_id: String,
    pub context_window: u32,
    pub max_tokens: u32,
    pub discover_models: bool,
    pub no_auth: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CustomProviderSettings {
    pub model_id: String,
    pub context_window: Option<u32>,
    pub max_tokens: Option<u32>,
    pub discover_models: bool,
    pub no_auth: bool,
}

impl ProviderSetup {
    /// Use a factory for the pinned executable with the workspace and profile environment.
    pub fn inspect(omp: &impl Fn() -> Command) -> io::Result<Self> {
        let agent_dir = inspect_agent_dir(omp)?;
        let models = list_models(&|| Ok(omp()))?;
        let custom = read_custom(&agent_dir);
        Ok(Self {
            agent_dir,
            models,
            custom,
        })
    }

    /// Create or replace the GUI-owned entry, including its API key.
    pub fn save_custom(
        omp: &impl Fn() -> Command,
        model: &CustomProvider,
        api_key: &str,
    ) -> io::Result<Self> {
        let definition = model.definition(api_key)?;
        change_custom(
            &|| Ok(omp()),
            inspect_agent_dir(omp)?,
            None,
            Some(definition),
            model.fallback_model_id(),
        )
    }

    /// Remove the GUI-owned entry and its API key. Repeated removal is harmless.
    pub fn remove_custom(omp: &impl Fn() -> Command) -> io::Result<Self> {
        change_custom(&|| Ok(omp()), inspect_agent_dir(omp)?, None, None, None)
    }
}

const CHECK_OVERLAY: &str = "autoResume: false\nretry:\n  enabled: false\n  modelFallback: false\n";
const CHECK_PROMPT: &str = "Reply with only OK.";
const CHECK_SYSTEM: &str = "--system-prompt=This is a connection check. Answer briefly.";

pub(crate) fn check_native(omp: &impl Fn() -> Command, model: &str) -> io::Result<()> {
    let models = || list_models(&|| Ok(omp()));
    check_connection(model, models, |args| {
        let overlay =
            std::env::temp_dir().join(format!("omp-gui-provider-check-{}.yml", Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&overlay)?;
        let written = file.write_all(CHECK_OVERLAY.as_bytes());
        drop(file);
        let result = written.and_then(|()| {
            let mut command = omp();
            command.arg("--config").arg(&overlay);
            probe_command(command, args).map(|(out, _)| out)
        });
        let _ = fs::remove_file(overlay);
        result
    })
}

fn check_connection(
    selector: &str,
    catalog: impl FnOnce() -> io::Result<Vec<ModelChoice>>,
    invoke: impl FnOnce(&[&str]) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    if selector.len() > 512
        || selector
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
        || selector.starts_with(['-', '@'])
        || !selector.contains('/')
    {
        return Err(invalid_input(
            "Select an exact provider/model from the OMP catalog",
        ));
    }
    let model = catalog()?
        .into_iter()
        .find(|model| {
            model.selector == selector && selector == format!("{}/{}", model.provider, model.id)
        })
        .ok_or_else(|| invalid_input("The selected model is not available in this OMP catalog"))?;
    let model_flag = format!("--model={selector}");
    let args = [
        "--mode=json",
        "--no-session",
        "--no-tools",
        "--no-extensions",
        "--no-context-files",
        "--no-skills",
        "--no-rules",
        "--no-title",
        "--offline",
        "--thinking=off",
        "--max-time=15s",
        CHECK_SYSTEM,
        &model_flag,
        CHECK_PROMPT,
    ];
    let output = invoke(&args).map_err(|error| {
        io::Error::new(error.kind(), "The OMP provider connection check failed")
    })?;
    let matched = output
        .split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .rfind(|event| event["type"] == "message_end" && event["message"]["role"] == "assistant")
        .is_some_and(|event| {
            let message = &event["message"];
            message["provider"] == model.provider
                && message["model"] == model.id
                && matches!(message["stopReason"].as_str(), Some("stop" | "length"))
        });
    if !matched {
        return Err(invalid_data(
            "OMP returned no successful response from the selected model",
        ));
    }
    Ok(())
}

pub fn login_command(omp: &impl Fn() -> Command) -> Command {
    let mut command = omp();
    command
        .arg("login")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    command
}

impl CustomProvider {
    fn fallback_model_id(&self) -> Option<&str> {
        (!self.model_id.is_empty()).then_some(self.model_id.as_str())
    }

    fn definition(&self, api_key: &str) -> io::Result<Value> {
        let bad_url = || {
            invalid_input("Enter an HTTP(S) API base URL without credentials, query, or fragment")
        };
        let url = Url::parse(&self.base_url).map_err(|_| bad_url())?;
        if !matches!(url.scheme(), "http" | "https")
            || !self.base_url.starts_with(&format!("{}://", url.scheme()))
            || self
                .base_url
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(bad_url());
        }
        if let Some(id) = self.fallback_model_id() {
            if id.starts_with('/') || id.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
                return Err(invalid_input("Enter a valid model ID"));
            }
            if self.max_tokens == 0 || self.max_tokens > self.context_window {
                return Err(invalid_input(
                    "Maximum output tokens must be positive and fit the context window",
                ));
            }
        } else if !self.discover_models {
            return Err(invalid_input("Enter a model ID or enable model discovery"));
        }
        if !self.no_auth
            && (api_key.is_empty()
                || api_key.starts_with('!')
                || !api_key.bytes().all(|byte| byte.is_ascii_graphic()))
        {
            return Err(invalid_input(
                "Enter a literal API key using printable characters without spaces",
            ));
        }

        let mut data = serde_json::json!({
            "baseUrl": url.as_str().trim_end_matches('/'),
            "api": "openai-completions",
        });
        if self.fallback_model_id().is_some() {
            data["models"] = serde_json::json!([{
                "id": self.model_id,
                "name": format!("{OWNED_MODEL_PREFIX}{}", self.model_id),
                "contextWindow": self.context_window,
                "maxTokens": self.max_tokens,
            }]);
        }
        if self.no_auth {
            data["auth"] = serde_json::json!("none");
        } else {
            data["apiKey"] = serde_json::json!(api_key);
        }
        if self.discover_models {
            data["discovery"] = serde_json::json!({"type":"openai-models-list","injectV1":false});
        }
        serde_yaml_ng::to_value(data)
            .map_err(|_| invalid_data("Could not encode the provider configuration"))
    }
}

fn inspect_agent_dir(omp: &impl Fn() -> Command) -> io::Result<PathBuf> {
    let (stdout, _) = probe(omp, &["config", "path"])?;
    let dir = PathBuf::from(agent_path_text(&stdout)?);
    if !dir.is_absolute() {
        return Err(invalid_data("OMP returned an invalid agent directory"));
    }
    Ok(dir)
}

pub(crate) fn agent_path_text(stdout: &[u8]) -> io::Result<&str> {
    let path = std::str::from_utf8(stdout)
        .map_err(|_| invalid_data("OMP returned an invalid agent directory"))?
        .trim_end_matches(['\r', '\n']);
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err(invalid_data("OMP returned an invalid agent directory"));
    }
    Ok(path)
}

pub(crate) fn list_models(omp: &impl Fn() -> io::Result<Command>) -> io::Result<Vec<ModelChoice>> {
    #[derive(Deserialize)]
    struct Catalog {
        models: Vec<ModelChoice>,
    }

    let (stdout, stderr) = probe_command(omp()?, &["models", "ls", "--kind", "chat", "--json"])?;
    if String::from_utf8_lossy(&stderr).contains("models.yml validation failed") {
        return Err(invalid_data(
            "OMP rejected its models configuration. Correct it in the agent directory and retry.",
        ));
    }
    let catalog: Catalog = serde_json::from_slice(&stdout)
        .map_err(|_| invalid_data("OMP returned an invalid model catalog"))?;
    Ok(catalog.models)
}

pub(crate) fn probe(omp: &impl Fn() -> Command, args: &[&str]) -> io::Result<(Vec<u8>, Vec<u8>)> {
    probe_command(omp(), args)
}

fn probe_command(command: Command, args: &[&str]) -> io::Result<(Vec<u8>, Vec<u8>)> {
    probe_input(command, args, None, PROBE_TIMEOUT)
}

pub(crate) fn probe_with_timeout(
    command: Command,
    args: &[&str],
    timeout: Duration,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    probe_input(command, args, None, timeout)
}

fn probe_input(
    mut command: Command,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
) -> io::Result<(Vec<u8>, Vec<u8>)> {
    crate::workspace::hidden(&mut command);
    let mut child = command
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let writer = input.map(|input| {
        let mut sink = child.stdin.take().expect("piped input");
        let input = input.to_vec();
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(sink.write_all(&input));
        });
        receive
    });
    let stdout = capture(child.stdout.take().expect("piped stdout"));
    let stderr = capture(child.stderr.take().expect("piped stderr"));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "OMP provider probe timed out")
                }));
            }
        }
    };
    if !status.success() {
        return Err(io::Error::other(format!(
            "OMP {} probe exited with {status}",
            args.first().copied().unwrap_or("WSL")
        )));
    }
    let receive = |pipe: mpsc::Receiver<io::Result<Vec<u8>>>| {
        pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Could not read OMP provider probe output",
                )
            })?
    };
    if let Some(writer) = writer {
        writer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| io::Error::other("Could not deliver OMP configuration input"))??;
    }
    Ok((receive(stdout)?, receive(stderr)?))
}

fn capture(stream: impl Read + Send + 'static) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stream
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .and_then(|_| {
                if bytes.len() > 16 * 1024 * 1024 {
                    return Err(invalid_data("OMP provider probe output exceeded its limit"));
                }
                Ok(bytes)
            });
        let _ = send.send(result);
    });
    receive
}

pub(crate) fn lock_models(directory: &Path) -> io::Result<fs::File> {
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(".omp-gui-providers.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;
    Ok(lock)
}

fn change_custom(
    omp: &impl Fn() -> io::Result<Command>,
    agent_dir: PathBuf,
    linux: Option<&WslOmp>,
    definition: Option<Value>,
    model_id: Option<&str>,
) -> io::Result<ProviderSetup> {
    let directory = match linux {
        Some(linux) => linux.config_dir(
            agent_dir
                .to_str()
                .ok_or_else(|| invalid_data("Invalid Linux agent directory"))?,
            true,
        )?,
        None => agent_dir.clone(),
    };
    let _native_lock = if linux.is_none() {
        fs::create_dir_all(&directory)?;
        Some(lock_models(&directory)?)
    } else {
        None
    };
    let replace = |path: &Path, expected: Option<&[u8]>, next: Option<&[u8]>| {
        if let Some(linux) = linux {
            linux.replace(path, expected, next)
        } else if let Some(next) = next {
            replace_models(path, next)
        } else {
            fs::remove_file(path)
        }
    };
    // OMP validates the active document here and may migrate the legacy models.json.
    if let Some(linux) = linux {
        linux.check_model_files(&directory)?;
    }
    let before = list_models(omp)?;
    let path = models_path(&directory)?;
    let previous = read_models(&path)?;
    let mut config = parse_models(previous.as_deref())?;
    let saving = definition.is_some();
    if saving
        && config["providers"].get(CUSTOM_PROVIDER_ID).is_none()
        && before
            .iter()
            .any(|model| model.provider == CUSTOM_PROVIDER_ID)
    {
        return Err(invalid_data(
            "OMP already exposes a provider with the GUI provider ID",
        ));
    }
    if !edit_custom(&mut config, definition)? {
        return Ok(ProviderSetup {
            agent_dir,
            models: before,
            custom: custom_preferences(&config),
        });
    }

    let next = serde_yaml_ng::to_string(&config)
        .map_err(|_| invalid_data("Could not encode the models configuration"))?;
    let next = next.as_bytes();
    if next.len() > MAX_MODELS_FILE || parse_models(Some(next))? != config {
        return Err(invalid_data(
            "Could not round-trip the models configuration",
        ));
    }
    if models_path(&directory)? != path || read_models(&path)? != previous {
        return Err(io::Error::other(
            "The models configuration changed. Retry provider setup.",
        ));
    }
    replace(&path, previous.as_deref(), Some(next))?;

    let checked = list_models(omp).and_then(|models| {
        let registered = models.iter().any(|model| {
            model.provider == CUSTOM_PROVIDER_ID && model_id.is_none_or(|id| id == model.id)
        });
        if saving && model_id.is_none() && !registered {
            return Err(invalid_input("OMP did not discover a usable chat model. Check the endpoint or enter a fallback model ID."));
        }
        if registered != saving
            || models_path(&directory)? != path
            || read_models(&path)?.as_deref() != Some(next)
        {
            return Err(invalid_data("OMP did not confirm the GUI provider change"));
        }
        Ok(models)
    });
    match checked {
        Ok(models) => Ok(ProviderSetup {
            agent_dir,
            models,
            custom: custom_preferences(&config),
        }),
        Err(error) => {
            if matches!(read_models(&path), Ok(Some(bytes)) if bytes == next) {
                let restored = replace(&path, Some(next), previous.as_deref());
                if restored.is_ok() {
                    return Err(error);
                }
            }
            Err(io::Error::other(
                "OMP could not verify the provider change or restore the previous models configuration",
            ))
        }
    }
}

pub(crate) fn models_path(agent_dir: &Path) -> io::Result<PathBuf> {
    for name in ["models.yml", "models.yaml", "models.json"] {
        let path = agent_dir.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(invalid_data(
                    "OMP models configuration must be a regular file",
                ));
            }
            Ok(_) if name == "models.json" => {
                return Err(invalid_data(
                    "OMP could not migrate the legacy models.json configuration",
                ));
            }
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(agent_dir.join("models.yml"))
}

fn read_models(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(invalid_data(
                "OMP models configuration must be a regular file",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take((MAX_MODELS_FILE + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MODELS_FILE {
        return Err(invalid_data("OMP models configuration exceeds 4 MiB"));
    }
    Ok(Some(bytes))
}

fn parse_models(bytes: Option<&[u8]>) -> io::Result<Value> {
    let value = match bytes {
        Some(bytes) => serde_yaml_ng::from_slice(bytes)
            .map_err(|_| invalid_data("Could not parse OMP models configuration as YAML"))?,
        None => Value::Null,
    };
    match value {
        Value::Null => Ok(Value::Mapping(Mapping::new())),
        Value::Mapping(_) => Ok(value),
        _ => Err(invalid_data(
            "OMP models configuration must be a YAML mapping",
        )),
    }
}

fn owned_custom(existing: &Value, marked: bool) -> bool {
    existing.as_mapping().is_some_and(|entry| {
        let discovery = entry.get("discovery");
        let auth_matches = (existing["apiKey"].is_string() && entry.get("auth").is_none())
            || (existing["auth"] == "none" && entry.get("apiKey").is_none());
        let models = entry.get("models");
        entry.len() == 3 + usize::from(discovery.is_some()) + usize::from(models.is_some())
            && existing["api"] == "openai-completions"
            && existing["baseUrl"].is_string()
            && auth_matches
            && discovery.is_none_or(|value| {
                value.as_mapping().is_some_and(|fields| {
                    fields.len() == 2
                        && value["type"] == "openai-models-list"
                        && value["injectV1"] == false
                })
            })
            && (models.is_none() && discovery.is_some() && marked
                || existing["models"].as_sequence().is_some_and(|models| {
                    let [model] = models.as_slice() else {
                        return false;
                    };
                    model.as_mapping().is_some_and(|fields| fields.len() == 4)
                        && model["contextWindow"].is_number()
                        && model["maxTokens"].is_number()
                        && model["id"].as_str().is_some_and(|id| {
                            model["name"].as_str() == Some(&format!("{OWNED_MODEL_PREFIX}{id}"))
                        })
                }))
    })
}

fn custom_preferences(config: &Value) -> Option<CustomProviderSettings> {
    let entry = &config["providers"][CUSTOM_PROVIDER_ID];
    if !owned_custom(entry, config[DISCOVERY_OWNER_KEY] == DISCOVERY_OWNER) {
        return None;
    }
    let model = &entry["models"][0];
    Some(CustomProviderSettings {
        model_id: model["id"].as_str().unwrap_or_default().to_owned(),
        context_window: model["contextWindow"]
            .as_u64()
            .and_then(|value| value.try_into().ok()),
        max_tokens: model["maxTokens"]
            .as_u64()
            .and_then(|value| value.try_into().ok()),
        no_auth: entry["auth"] == "none",
        discover_models: entry.get("discovery").is_some(),
    })
}

fn read_custom(directory: &Path) -> Option<CustomProviderSettings> {
    let bytes = read_models(&models_path(directory).ok()?).ok()??;
    custom_preferences(&parse_models(Some(&bytes)).ok()?)
}

fn edit_custom(config: &mut Value, definition: Option<Value>) -> io::Result<bool> {
    let root = config.as_mapping_mut().expect("parsed mapping");
    let providers_key = Value::from("providers");
    let provider_key = Value::from(CUSTOM_PROVIDER_ID);
    let owner_key = Value::from(DISCOVERY_OWNER_KEY);
    let owner = root.get(&owner_key);
    let marked = owner.is_some_and(|value| *value == DISCOVERY_OWNER);
    let discovery_only = definition
        .as_ref()
        .is_some_and(|value| value.get("models").is_none());
    if discovery_only && owner.is_some() && !marked {
        return Err(invalid_data(
            "The models file already uses the GUI discovery ownership key",
        ));
    }
    if !root.contains_key(&providers_key) {
        if definition.is_none() {
            return Ok(false);
        }
        root.insert(providers_key.clone(), Value::Mapping(Mapping::new()));
    }
    let providers = root
        .get_mut(&providers_key)
        .and_then(Value::as_mapping_mut)
        .ok_or_else(|| invalid_data("OMP models providers must be a YAML mapping"))?;
    if providers
        .get(&provider_key)
        .is_some_and(|existing| !owned_custom(existing, marked))
    {
        return Err(invalid_data(
            "The GUI provider ID is already in use by a provider it does not own",
        ));
    }
    let changed = match definition {
        Some(value) => {
            providers.insert(provider_key, value);
            true
        }
        None => providers.remove(&provider_key).is_some(),
    };
    if changed && discovery_only {
        root.insert(owner_key, Value::from(DISCOVERY_OWNER));
    } else if changed && marked {
        root.remove(&owner_key);
    }
    Ok(changed)
}

fn replace_models(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = path.with_file_name(format!(".omp-gui-models-{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staged)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

fn invalid_data(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_preserves_other_providers_and_refuses_unowned_collision() {
        let mut config = parse_models(Some(
            b"# user config\nproviders: {other: {apiKey: 'unrelated-test-key'}}\n",
        ))
        .unwrap();
        let other = config["providers"]["other"].clone();
        let model = CustomProvider {
            base_url: "https://endpoint.invalid/v1".into(),
            model_id: "namespace/test-model".into(),
            context_window: 8192,
            max_tokens: 1024,
            discover_models: false,
            no_auth: false,
        };
        let first = model.definition("test-first").unwrap();
        edit_custom(&mut config, Some(first)).unwrap();
        let second = model.definition("test-second").unwrap();
        edit_custom(&mut config, Some(second)).unwrap();
        assert_eq!(
            config["providers"][CUSTOM_PROVIDER_ID]["apiKey"],
            "test-second"
        );
        edit_custom(&mut config, None).unwrap();
        assert_eq!(config["providers"]["other"], other);
        assert!(config["providers"].get(CUSTOM_PROVIDER_ID).is_none());

        config["providers"][CUSTOM_PROVIDER_ID] = other;
        let unchanged = config.clone();
        assert!(edit_custom(&mut config, None).is_err());
        assert_eq!(config, unchanged);
        assert!(model.definition("!echo forbidden").is_err());
    }

    #[test]
    fn discovery_only_ownership_survives_edits_and_protects_other_definitions() {
        let mut config = parse_models(Some(b"user-metadata: keep\n")).unwrap();
        let mut model = CustomProvider {
            base_url: "https://endpoint.invalid/compat".into(),
            model_id: String::new(),
            context_window: 8192,
            max_tokens: 1024,
            discover_models: true,
            no_auth: true,
        };
        let discovery = model.definition("").unwrap();
        edit_custom(&mut config, Some(discovery.clone())).unwrap();
        assert_eq!(config[DISCOVERY_OWNER_KEY], DISCOVERY_OWNER);
        assert!(
            custom_preferences(&config)
                .unwrap()
                .context_window
                .is_none()
        );
        model.model_id = "offline-model".into();
        edit_custom(&mut config, Some(model.definition("").unwrap())).unwrap();
        assert!(config.get(DISCOVERY_OWNER_KEY).is_none());
        edit_custom(&mut config, None).unwrap();
        assert_eq!(config["user-metadata"], "keep");
        config["providers"][CUSTOM_PROVIDER_ID] = discovery.clone();
        assert!(edit_custom(&mut config, None).is_err());
        config["providers"]
            .as_mapping_mut()
            .unwrap()
            .remove(CUSTOM_PROVIDER_ID);
        config[DISCOVERY_OWNER_KEY] = "other value".into();
        assert!(edit_custom(&mut config, Some(discovery)).is_err());
        assert_eq!(config[DISCOVERY_OWNER_KEY], "other value");
    }

    #[test]
    fn pinned_omp_provider_lifecycle() {
        let Some(exe) = std::env::var_os("OMP_GUI_PROVIDER_TEST_OMP") else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        let agent_dir = root.path().join("isolated-agent");
        let omp = || {
            let mut omp = Command::new(&exe);
            omp.env_clear()
                .env("HOME", root.path())
                .env("USERPROFILE", root.path())
                .env("LOCALAPPDATA", root.path())
                .env("APPDATA", root.path())
                .env("PI_CODING_AGENT_DIR", &agent_dir)
                .current_dir(root.path());
            for key in ["SystemRoot", "TEMP", "TMP", "PATH"] {
                if let Some(value) = std::env::var_os(key) {
                    omp.env(key, value);
                }
            }
            omp
        };
        assert_eq!(inspect_agent_dir(&omp).unwrap(), agent_dir);
        assert!(ProviderSetup::inspect(&omp).unwrap().models.is_empty());
        let model = CustomProvider {
            base_url: "https://endpoint.invalid/v1".into(),
            model_id: "namespace/test-model".into(),
            context_window: 8192,
            max_tokens: 1024,
            discover_models: false,
            no_auth: false,
        };
        let setup = ProviderSetup::save_custom(&omp, &model, "test-first").unwrap();
        assert_eq!(
            setup.models[0].selector,
            "omp-gui-custom/namespace/test-model"
        );
        assert_eq!(
            serde_json::to_value(&setup.models[0]).unwrap(),
            serde_json::json!({
                "provider": CUSTOM_PROVIDER_ID,
                "id": model.model_id,
                "selector": "omp-gui-custom/namespace/test-model",
            }),
        );
        let mut rpc = omp();
        rpc.args(["--mode", "rpc-ui", "--model", &setup.models[0].selector])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = rpc.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(b"{\"id\":\"provider-test\",\"type\":\"get_state\"}\n")
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("\"id\":\"provider-test\"") {
                    let _ = send.send(line);
                    break;
                }
            }
        });
        let response = receive.recv_timeout(Duration::from_secs(20));
        let _ = child.kill();
        let _ = child.wait();
        let response: serde_json::Value = serde_json::from_str(&response.unwrap()).unwrap();
        assert_eq!(response["success"], true);
        assert_eq!(response["data"]["model"]["id"], model.model_id);

        ProviderSetup::save_custom(&omp, &model, "test-second").unwrap();
        let file = agent_dir.join("models.yml");
        let contents = fs::read_to_string(&file).unwrap();
        assert!(contents.contains("test-second"));
        assert!(!contents.contains("test-first"));
        assert!(
            ProviderSetup::remove_custom(&omp)
                .unwrap()
                .models
                .is_empty()
        );
        assert!(!fs::read_to_string(&file).unwrap().contains("test-second"));
        let alternate = file.with_extension("yaml");
        fs::rename(&file, &alternate).unwrap();
        let other =
            "providers:\n  other: {baseUrl: https://other.invalid/v1, apiKey: preserve-test-key}\n";
        fs::write(&alternate, other).unwrap();
        ProviderSetup::save_custom(&omp, &model, "test-third").unwrap();
        let expected = parse_models(Some(other.as_bytes())).unwrap();
        let written = parse_models(read_models(&alternate).unwrap().as_deref()).unwrap();
        assert_eq!(
            written["providers"]["other"],
            expected["providers"]["other"]
        );
        assert!(!file.exists());

        let invalid =
            "providers: {bad: {apiKey: sensitive-test-value, models: [{id: missing-base-url}]}}\n";
        fs::write(&alternate, invalid).unwrap();
        let error = ProviderSetup::save_custom(&omp, &model, "test-fourth").unwrap_err();
        assert!(!error.to_string().contains("sensitive-test-value"));
        assert_eq!(fs::read_to_string(alternate).unwrap(), invalid);
    }
}

static WSL_PROVIDER_EDIT: Mutex<()> = Mutex::new(());

/// Uses the same executable and default Linux user as a registered WSL session.
#[derive(Clone)]
pub(crate) struct WslOmp {
    target: crate::wsl::WslTarget,
    executable: String,
    distribution: String,
    share: PathBuf,
    cwd: String,
}

impl WslOmp {
    pub(crate) fn new(root: &crate::workspace::Root, executable: String) -> io::Result<Self> {
        let target = root
            .wsl()?
            .ok_or_else(|| invalid_input("Expected a WSL workspace"))?;
        let distribution = root
            .environment
            .strip_prefix("wsl:")
            .expect("WSL root")
            .to_owned();
        let (version, _) = probe_command(target.command(&executable)?, &["--version"])?;
        let version = agent_path_text(&version)?;
        if version.strip_prefix("omp/").unwrap_or(version) != crate::install::PINNED_VERSION {
            return Err(invalid_input(
                "Install the pinned OMP version in the selected WSL distro",
            ));
        }
        let (cwd, _) = probe_command(target.command("pwd")?, &["-P"])?;
        let cwd = agent_path_text(&cwd)?.to_owned();
        let share = Self::map(&distribution, "/")?;
        Self::map(&distribution, &cwd)?;
        Ok(Self {
            target,
            executable,
            distribution,
            share,
            cwd,
        })
    }

    fn map(distribution: &str, path: &str) -> io::Result<PathBuf> {
        crate::wsl::WslTarget::new(distribution, path, crate::wsl::WslUser::Default)?.unc_path()
    }

    pub(crate) fn omp_command(&self) -> io::Result<Command> {
        self.target.command(&self.executable)
    }

    pub(crate) fn cwd(&self) -> &str {
        &self.cwd
    }

    pub(crate) fn linux_path(&self, path: &Path) -> io::Result<String> {
        let relative = path
            .strip_prefix(&self.share)
            .map_err(|_| invalid_input("File is outside the selected WSL distribution"))?;
        let parts = relative
            .components()
            .map(|component| match component {
                std::path::Component::Normal(part) => part
                    .to_str()
                    .ok_or_else(|| invalid_input("Invalid WSL filename")),
                _ => Err(invalid_input("Invalid WSL filename")),
            })
            .collect::<io::Result<Vec<_>>>()?;
        let linux = format!("/{}", parts.join("/"));
        Self::map(&self.distribution, &linux)?;
        Ok(linux)
    }

    pub(crate) fn agent_dir(&self) -> io::Result<String> {
        let (raw, _) = probe_command(self.omp_command()?, &["config", "path"])?;
        let dir = agent_path_text(&raw)?;
        Self::map(&self.distribution, dir)?;
        Ok(dir.to_owned())
    }

    pub(crate) fn config_dir(&self, path: &str, create: bool) -> io::Result<PathBuf> {
        let mapped = Self::map(&self.distribution, path)?;
        const CHECK: &str = r#"
set -eu
p=$1
while [ ! -e "$p" ]; do
    [ ! -L "$p" ] || exit 2
    p=$(dirname -- "$p")
done
[ -d "$p" ] && [ "$(realpath -- "$p")" = "$p" ] || exit 2
if [ "$2" = create ]; then
    umask 077
    mkdir -p -- "$1"
fi
"#;
        self.script(
            CHECK,
            &[path, if create { "create" } else { "check" }],
            None,
        )?;
        Ok(mapped)
    }

    pub(crate) fn check_file(&self, path: &Path) -> io::Result<()> {
        let path = self.linux_path(path)?;
        const CHECK: &str = r#"
set -eu
file=$1
[ ! -L "$file" ] || exit 2
if [ -e "$file" ]; then
    [ -f "$file" ] && [ "$(realpath -- "$file")" = "$file" ] || exit 2
fi
"#;
        self.script(CHECK, &[&path], None)?;
        Ok(())
    }

    pub(crate) fn check_model_files(&self, directory: &Path) -> io::Result<()> {
        let dir = self.linux_path(directory)?;
        const CHECK: &str = r#"
set -eu
[ -O "$1" ] || exit 2
for file in "$1/models.yml" "$1/models.yaml" "$1/models.json"; do
    [ ! -L "$file" ] || exit 2
    if [ -e "$file" ]; then
        [ -f "$file" ] && [ -O "$file" ] || exit 2
    fi
done
"#;
        self.script(CHECK, &[&dir], None)?;
        Ok(())
    }

    fn script(&self, script: &str, args: &[&str], input: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let mut command = self.target.command("/bin/sh")?;
        command.args(["-c", script, "omp-gui"]).args(args);
        let (out, _) = probe_input(command, &[], input, PROBE_TIMEOUT).map_err(|error| {
            io::Error::new(
                error.kind(),
                "WSL could not safely access the selected configuration",
            )
        })?;
        Ok(out)
    }

    pub(crate) fn replace(
        &self,
        path: &Path,
        existing: Option<&[u8]>,
        next: Option<&[u8]>,
    ) -> io::Result<()> {
        use sha2::{Digest, Sha256};
        let path = self.linux_path(path)?;
        const WRITE: &str = r#"
set -eu
umask 077
file=$1
parent=$(dirname -- "$file")
[ "$(realpath -- "$parent")" = "$parent" ] || exit 2
[ ! -L "$file" ] || exit 2
if [ "$2" = absent ]; then
    [ ! -e "$file" ] || exit 2
else
    [ -f "$file" ] && [ -O "$file" ] || exit 2
    current=$(sha256sum < "$file")
    [ "${current%% *}" = "$2" ] || exit 2
fi
if [ "$3" = remove ]; then
    rm -- "$file"
    exit
fi
staged=$(mktemp "$parent/.omp-gui-XXXXXXXXXX")
trap 'rm -f -- "$staged"' EXIT
chmod 600 -- "$staged"
[ "$(stat -c %a -- "$staged")" = 600 ] || exit 2
cat > "$staged"
sync -f -- "$staged"
if [ "$2" = absent ]; then
    ln -- "$staged" "$file"
else
    mv -fT -- "$staged" "$file"
fi
"#;
        let expected = existing.map(|bytes| format!("{:x}", Sha256::digest(bytes)));
        self.script(
            WRITE,
            &[
                &path,
                expected.as_deref().unwrap_or("absent"),
                if next.is_some() { "write" } else { "remove" },
            ],
            next,
        )?;
        Ok(())
    }

    pub(crate) fn validate_setting(&self, key: &str, value: &str) -> io::Result<Vec<u8>> {
        const VALIDATE: &str = r#"
set -eu
umask 077
scratch=$(mktemp -d /tmp/omp-gui-config-XXXXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
cat > "$scratch/value"
value=$(cat "$scratch/value"; printf '.')
value=${value%.}
cd "$scratch"
unset OMP_PROFILE PI_PROFILE PI_CONFIG_FILES
PI_CONFIG_DIR="$scratch" PI_CODING_AGENT_DIR="$scratch/agent" \
    "$2" config set --json -- "$1" "$value"
"#;
        self.script(VALIDATE, &[key, &self.executable], Some(value.as_bytes()))
    }

    pub(crate) fn check_provider(&self, model: &str) -> io::Result<()> {
        const CHECK: &str = r#"
set -eu
umask 077
scratch=$(mktemp /tmp/omp-gui-provider-check-XXXXXXXXXX)
trap 'rm -f -- "$scratch"' EXIT
cat > "$scratch"
engine=$1
shift
"$engine" --config "$scratch" "$@"
"#;
        check_connection(
            model,
            || list_models(&|| self.omp_command()),
            |args| {
                let executable_and_args: Vec<_> = std::iter::once(self.executable.as_str())
                    .chain(args.iter().copied())
                    .collect();
                self.script(CHECK, &executable_and_args, Some(CHECK_OVERLAY.as_bytes()))
            },
        )
    }

    pub(crate) fn inspect_providers(&self) -> io::Result<ProviderSetup> {
        let directory = self.agent_dir()?;
        let agent_dir = PathBuf::from(&directory);
        let models = list_models(&|| self.omp_command())?;
        let custom = self
            .config_dir(&directory, false)
            .ok()
            .and_then(|path| read_custom(&path));
        Ok(ProviderSetup {
            agent_dir,
            models,
            custom,
        })
    }

    pub(crate) fn change_provider(
        &self,
        input: Option<(&CustomProvider, &str)>,
    ) -> io::Result<ProviderSetup> {
        let _guard = WSL_PROVIDER_EDIT
            .lock()
            .map_err(|_| io::Error::other("WSL provider setup is unavailable"))?;
        let definition = input
            .map(|(model, key)| model.definition(key))
            .transpose()?;
        change_custom(
            &|| self.omp_command(),
            PathBuf::from(self.agent_dir()?),
            Some(self),
            definition,
            input.and_then(|(model, _)| model.fallback_model_id()),
        )
    }
}

#[cfg(all(test, windows))]
#[test]
fn wsl_configuration_paths_stay_inside_the_selected_share() {
    use crate::wsl::{WslTarget, WslUser};
    let distribution = "Synthetic-Distro";
    let target = WslTarget::new(distribution, "/synthetic project", WslUser::Default).unwrap();
    let share = WslOmp::map(distribution, "/").unwrap();
    let linux = WslOmp {
        target,
        executable: "/home/fixture/.local/omp gui/omp".into(),
        distribution: distribution.into(),
        share,
        cwd: "/synthetic project".into(),
    };
    let command = linux.omp_command().unwrap();
    assert!(
        command
            .get_args()
            .any(|arg| arg == "/home/fixture/.local/omp gui/omp")
    );
    let path = WslOmp::map(distribution, "/home/fixture/.omp/agent/models.yml").unwrap();
    assert_eq!(
        linux.linux_path(&path).unwrap(),
        "/home/fixture/.omp/agent/models.yml"
    );
    assert!(
        linux
            .linux_path(Path::new(r"\\wsl.localhost\Other-Distro\home\fixture"))
            .is_err()
    );
    assert!(
        linux
            .linux_path(Path::new(
                r"\\wsl.localhost\Synthetic-Distro\home\..\fixture"
            ))
            .is_err()
    );
    assert!(WslOmp::map(distribution, "/home/fixture/unsafe:name").is_err());
}

#[cfg(test)]
#[test]
fn pinned_omp_connection_check_uses_only_the_fixture_prompt_and_redacts_failure() {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };
    let Some(exe) = std::env::var_os("OMP_GUI_PROVIDER_TEST_OMP") else {
        return;
    };
    let parent = std::env::var_os("OMP_GUI_MANAGEMENT_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let fixture = tempfile::tempdir_in(parent).unwrap();
    let home = fixture.path().join("home");
    let cwd = fixture.path().join("project");
    let agent = home.join("agent");
    fs::create_dir_all(&agent).unwrap();
    fs::create_dir_all(cwd.join(".omp/extensions")).unwrap();
    fs::write(cwd.join("AGENTS.md"), "fixture-context-marker").unwrap();
    fs::write(
        cwd.join(".omp/extensions/test.ts"),
        "throw new Error('fixture-extension-marker');",
    )
    .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for success in [true, false] {
            let deadline = Instant::now() + Duration::from_secs(25);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err)
                        if err.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(err) => panic!("Fixture did not receive the scoped request: {err}"),
                }
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut len = None;
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            assert!(request.starts_with("POST /v1/chat/completions "));
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = value.trim().parse::<usize>().ok();
                }
            }
            let mut bytes = vec![0; len.expect("fixture request body length")];
            reader.read_exact(&mut bytes).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let encoded = body.to_string();
            assert!(!encoded.contains("fixture-context-marker"));
            assert!(!encoded.contains("fixture-extension-marker"));
            assert_eq!(body["model"], "fixture-model");
            assert!(body["tools"].as_array().is_none_or(Vec::is_empty));
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 2);
            assert!(
                messages[0]["content"]
                    .to_string()
                    .contains("This is a connection check.")
            );
            assert!(messages[1]["content"].to_string().contains(CHECK_PROMPT));
            if success {
                let payload = [
                    (serde_json::json!({"role":"assistant","content":"OK"}), serde_json::Value::Null),
                    (serde_json::json!({}), serde_json::json!("stop")),
                ].into_iter().map(|(delta, reason)| format!("data: {}\n\n", serde_json::json!({
                    "id":"fixture-completion","object":"chat.completion.chunk","created":1,
                    "model":"fixture-model","choices":[{"index":0,"delta":delta,"finish_reason":reason}]
                }))).collect::<String>() + "data: [DONE]\n\n";
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", payload.len(), payload).unwrap();
            } else {
                let payload = r#"{"error":{"message":"fixture-provider-private-diagnostic"}}"#;
                write!(stream, "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", payload.len(), payload).unwrap();
            }
        }
    });

    let omp = || {
        let mut command = Command::new(&exe);
        command.current_dir(&cwd).env_clear();
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "PATH",
            "TEMP",
            "TMP",
            "COMSPEC",
            "PATHEXT",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            command.env(key, &home);
        }
        command.env("PI_CODING_AGENT_DIR", &agent);
        command
    };
    let model = CustomProvider {
        base_url: format!("http://{address}/v1"),
        model_id: "fixture-model".into(),
        context_window: 8192,
        max_tokens: 32,
        discover_models: false,
        no_auth: false,
    };
    let setup = ProviderSetup::save_custom(&omp, &model, "fixture-only-key").unwrap();
    let model = &setup
        .models
        .iter()
        .find(|entry| entry.provider == CUSTOM_PROVIDER_ID)
        .unwrap()
        .selector;
    assert!(check_native(&omp, "fixture-model").is_err());
    check_native(&omp, model).unwrap();
    let failed = check_native(&omp, model).unwrap_err().to_string();
    assert!(!failed.contains("fixture-provider-private-diagnostic"));
    assert!(!failed.contains("fixture-only-key"));
    server.join().unwrap();
}

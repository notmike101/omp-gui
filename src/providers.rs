//! Provider setup for the pinned OMP command-line engine.

use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;

pub const CUSTOM_PROVIDER_ID: &str = "omp-gui-custom";
const OWNED_MODEL_PREFIX: &str = "OMP GUI: ";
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
}

pub struct CustomProvider {
    pub base_url: String,
    pub model_id: String,
    pub context_window: u32,
    pub max_tokens: u32,
}

impl ProviderSetup {
    /// Use a factory for the pinned executable with the workspace and profile environment.
    pub fn inspect(omp: &impl Fn() -> Command) -> io::Result<Self> {
        let agent_dir = inspect_agent_dir(omp)?;
        let models = list_models(omp)?;
        Ok(Self { agent_dir, models })
    }

    /// Create or replace the GUI-owned entry, including its API key.
    pub fn save_custom(
        omp: &impl Fn() -> Command,
        model: &CustomProvider,
        api_key: &str,
    ) -> io::Result<Self> {
        let definition = model.definition(api_key)?;
        change_custom(omp, Some(definition), Some(&model.model_id))
    }

    /// Remove the GUI-owned entry and its API key. Repeated removal is harmless.
    pub fn remove_custom(omp: &impl Fn() -> Command) -> io::Result<Self> {
        change_custom(omp, None, None)
    }
}

/// Run the returned command in an interactive terminal and inspect again after exit.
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
        if self.model_id.is_empty()
            || self.model_id.starts_with('/')
            || self
                .model_id
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(invalid_input("Enter a valid model ID"));
        }
        if self.max_tokens == 0 || self.max_tokens > self.context_window {
            return Err(invalid_input(
                "Maximum output tokens must be positive and fit the context window",
            ));
        }
        if api_key.is_empty()
            || api_key.starts_with('!')
            || !api_key.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(invalid_input(
                "Enter a literal API key using printable characters without spaces",
            ));
        }

        let data = serde_json::json!({
            "baseUrl": url.as_str().trim_end_matches('/'),
            "api": "openai-completions",
            "apiKey": api_key,
            "models": [{
                "id": self.model_id,
                "name": format!("{OWNED_MODEL_PREFIX}{}", self.model_id),
                "contextWindow": self.context_window,
                "maxTokens": self.max_tokens,
            }],
        });
        serde_yaml_ng::to_value(data)
            .map_err(|_| invalid_data("Could not encode the provider configuration"))
    }
}

fn inspect_agent_dir(omp: &impl Fn() -> Command) -> io::Result<PathBuf> {
    let (stdout, _) = probe(omp, &["config", "path"])?;
    let path = std::str::from_utf8(&stdout)
        .map_err(|_| invalid_data("OMP returned an invalid agent directory"))?
        .trim_end_matches(['\r', '\n']);
    let dir = PathBuf::from(path);
    if !dir.is_absolute() || path.chars().any(char::is_control) {
        return Err(invalid_data("OMP returned an invalid agent directory"));
    }
    Ok(dir)
}

fn list_models(omp: &impl Fn() -> Command) -> io::Result<Vec<ModelChoice>> {
    #[derive(Deserialize)]
    struct Catalog {
        models: Vec<ModelChoice>,
    }

    let (stdout, stderr) = probe(omp, &["models", "ls", "--kind", "chat", "--json"])?;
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
    let mut command = omp();
    crate::workspace::hidden(&mut command);
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = capture(child.stdout.take().expect("piped stdout"));
    let stderr = capture(child.stderr.take().expect("piped stderr"));
    let deadline = Instant::now() + PROBE_TIMEOUT;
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
            args[0]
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

fn change_custom(
    omp: &impl Fn() -> Command,
    definition: Option<Value>,
    model_id: Option<&str>,
) -> io::Result<ProviderSetup> {
    let agent_dir = inspect_agent_dir(omp)?;
    fs::create_dir_all(&agent_dir)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(agent_dir.join(".omp-gui-providers.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock)?;

    // OMP validates the active document here and may migrate the legacy models.json.
    let before = list_models(omp)?;
    let path = models_path(&agent_dir)?;
    let previous = read_models(&path)?;
    let mut config = parse_models(previous.as_deref())?;
    if model_id.is_some()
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
    if models_path(&agent_dir)? != path || read_models(&path)? != previous {
        return Err(io::Error::other(
            "The models configuration changed. Retry provider setup.",
        ));
    }
    replace_models(&path, next)?;

    let checked = list_models(omp).and_then(|models| {
        let registered = models.iter().any(|model| {
            model.provider == CUSTOM_PROVIDER_ID && model_id.is_none_or(|id| id == model.id)
        });
        if registered != model_id.is_some()
            || models_path(&agent_dir)? != path
            || read_models(&path)?.as_deref() != Some(next)
        {
            return Err(invalid_data("OMP did not confirm the GUI provider change"));
        }
        Ok(models)
    });
    match checked {
        Ok(models) => Ok(ProviderSetup { agent_dir, models }),
        Err(error) => {
            if matches!(read_models(&path), Ok(Some(bytes)) if bytes == next) {
                let restored = match previous {
                    Some(bytes) => replace_models(&path, &bytes),
                    None => fs::remove_file(&path),
                };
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

fn models_path(agent_dir: &Path) -> io::Result<PathBuf> {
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

fn edit_custom(config: &mut Value, definition: Option<Value>) -> io::Result<bool> {
    let root = config.as_mapping_mut().expect("parsed mapping");
    let providers_key = Value::from("providers");
    let provider_key = Value::from(CUSTOM_PROVIDER_ID);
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
    if let Some(existing) = providers.get(&provider_key) {
        let owned = existing.as_mapping().is_some_and(|entry| {
            entry.len() == 4
                && existing["api"] == "openai-completions"
                && existing["baseUrl"].is_string()
                && existing["apiKey"].is_string()
                && existing["models"].as_sequence().is_some_and(|models| {
                    let [model] = models.as_slice() else {
                        return false;
                    };
                    model.as_mapping().is_some_and(|fields| fields.len() == 4)
                        && model["contextWindow"].is_number()
                        && model["maxTokens"].is_number()
                        && model["id"].as_str().is_some_and(|id| {
                            model["name"].as_str() == Some(&format!("{OWNED_MODEL_PREFIX}{id}"))
                        })
                })
        });
        if !owned {
            return Err(invalid_data(
                "The GUI provider ID is already in use by a provider it does not own",
            ));
        }
    }
    Ok(match definition {
        Some(value) => {
            providers.insert(provider_key, value);
            true
        }
        None => providers.remove(&provider_key).is_some(),
    })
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

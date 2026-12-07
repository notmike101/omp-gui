//! Native OMP 19.3.0 management for a registered Windows project root.

use crate::providers::WslOmp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const LIMIT: usize = 1024 * 1024;
static MUTATIONS: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    User,
    Project,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Skill,
    Extension,
    Agent,
    Rule,
    HookPre,
    HookPost,
    Template,
    Command,
    Instructions,
    Context,
    SystemPrompt,
    SystemTemplate,
    StickyRules,
}

impl ResourceKind {
    const ALL: [Self; 13] = [
        Self::Skill,
        Self::Extension,
        Self::Agent,
        Self::Rule,
        Self::HookPre,
        Self::HookPost,
        Self::Template,
        Self::Command,
        Self::Instructions,
        Self::Context,
        Self::SystemPrompt,
        Self::SystemTemplate,
        Self::StickyRules,
    ];

    fn layout(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Skill => ("skills", &["md"]),
            Self::Extension => ("extensions", &["ts", "js"]),
            Self::Agent => ("agents", &["md"]),
            Self::Rule => ("rules", &["md", "mdc"]),
            Self::HookPre => ("hooks/pre", &["ts", "js"]),
            Self::HookPost => ("hooks/post", &["ts", "js"]),
            Self::Template => ("prompts", &["md"]),
            Self::Command => ("commands", &["md"]),
            Self::Instructions => ("instructions", &["md"]),
            Self::Context => ("AGENTS.md", &[]),
            Self::SystemPrompt => ("SYSTEM.md", &[]),
            Self::SystemTemplate => ("SYSTEM_TEMPLATE.md", &[]),
            Self::StickyRules => ("RULES.md", &[]),
        }
    }

    fn relative(self, name: &str) -> io::Result<PathBuf> {
        let (location, extensions) = self.layout();
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let serial = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"));
        if !identifier(name)
            || name.starts_with('.')
            || name.ends_with('.')
            || matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
            || serial
                .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
        {
            return Err(invalid("Invalid resource filename"));
        }
        if extensions.is_empty() && name == location {
            return Ok(PathBuf::from(location));
        }
        if self == Self::Skill {
            return Ok(Path::new(location).join(name).join("SKILL.md"));
        }
        if extension(name).is_some_and(|ext| extensions.contains(&ext)) {
            return Ok(Path::new(location).join(name));
        }
        Err(invalid("Resource filename does not match its kind"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigKind {
    Setting,
    Role,
    Mcp,
    Provider,
    McpDisabled,
    McpEnabled,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigEdit {
    pub scope: Scope,
    pub kind: ConfigKind,
    pub key: String,
    pub value: Option<Value>,
    pub confirmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceEdit {
    pub scope: Scope,
    pub kind: ResourceKind,
    pub name: String,
    pub content: Option<String>,
    pub revision: Option<String>,
    pub confirmed: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginAction {
    Install,
    Uninstall,
    Upgrade,
    Enable,
    Disable,
    Link,
    MarketplaceAdd,
    MarketplaceRemove,
    MarketplaceUpdate,
    ConfigSet,
    ConfigDelete,
    FeatureEnable,
    FeatureDisable,
    SkillInstall,
    SkillUpdate,
    SkillUninstall,
    SkillForget,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginEdit {
    pub scope: Scope,
    pub action: PluginAction,
    pub target: String,
    #[serde(default)]
    pub option: String,
    #[serde(default)]
    pub value: String,
    pub confirmed: bool,
    #[serde(default)]
    pub approval: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct SkillScriptFile {
    pub path: String,
    pub executable: bool,
}

#[derive(Deserialize, Serialize)]
pub struct SkillScriptReview {
    pub id: String,
    pub version: String,
    pub files: Vec<SkillScriptFile>,
    pub approval: String,
}

#[derive(Serialize)]
pub struct ResourceContent {
    pub content: String,
    pub revision: String,
}

#[derive(Serialize)]
struct Resource {
    scope: Scope,
    kind: ResourceKind,
    name: String,
    path: PathBuf,
    editable: bool,
}

pub struct Management {
    omp: PathBuf,
    cwd: PathBuf,
    linux: Option<WslOmp>,
    #[cfg(test)]
    fixture: Option<PathBuf>,
}

/// Read or update the native user's OMP profile without a host or project cwd.
pub fn local_profile_settings(omp: PathBuf, route: &str, edit: Option<Value>) -> io::Result<Value> {
    let cwd = Scratch::profile()?;
    let management = Management::new(omp, cwd.path().to_owned())?;
    profile_settings(&management, route, edit)
}

fn profile_settings(
    management: &Management,
    route: &str,
    edit: Option<Value>,
) -> io::Result<Value> {
    if let Some(body) = edit {
        if body["scope"] != "user" {
            return Err(invalid("A local profile operation requires global scope"));
        }
        let bad_request = |_| invalid("Invalid local profile operation");
        match route {
            "config" => {
                management.edit_config(serde_json::from_value(body).map_err(bad_request)?)?
            }
            "resource" => {
                management.edit_resource(serde_json::from_value(body).map_err(bad_request)?)?
            }
            "plugin" => {
                if let Some(review) =
                    management.edit_plugin(serde_json::from_value(body).map_err(bad_request)?)?
                {
                    return Ok(json!({"script_review":review}));
                }
            }
            "skills" => return management.skills(body["q"].as_str()),
            "plugin_option" => {
                let name = body["name"]
                    .as_str()
                    .ok_or_else(|| invalid("Missing plugin name"))?;
                let option = body["option"]
                    .as_str()
                    .ok_or_else(|| invalid("Missing plugin option"))?;
                return management.plugin_option(Scope::User, name, option);
            }
            "read" => {
                let kind = serde_json::from_value(body["kind"].clone()).map_err(bad_request)?;
                return serde_json::to_value(
                    management.read_resource(
                        Scope::User,
                        kind,
                        body["name"]
                            .as_str()
                            .ok_or_else(|| invalid("Missing resource name"))?,
                    )?,
                )
                .map_err(io::Error::other);
            }
            _ => return Err(invalid("Unknown profile operation")),
        }
        return Ok(json!({"ok":true}));
    }
    let mut inventory = management.inspect()?;
    let dir = management.directory(Scope::User)?;
    inventory["config_path"] = json!(settings_path(&dir, Scope::User, false)?);
    Ok(inventory)
}

impl Management {
    pub(crate) fn windows_cwd(&self) -> Option<&Path> {
        self.linux.is_none().then_some(&self.cwd)
    }

    pub fn new(omp: PathBuf, cwd: PathBuf) -> io::Result<Self> {
        if !omp.is_absolute() || !omp.is_file() {
            return Err(invalid("Select the pinned native OMP executable"));
        }
        #[cfg(windows)]
        if !omp
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid("Select the pinned native OMP executable"));
        }
        Ok(Self {
            omp,
            linux: None,
            cwd: crate::workspace::canonical_dir(&cwd)?,
            #[cfg(test)]
            fixture: None,
        })
    }

    pub(crate) fn for_wsl(root: &crate::workspace::Root, executable: String) -> io::Result<Self> {
        let linux = WslOmp::new(root, executable)?;
        Ok(Self {
            cwd: linux.config_dir(linux.cwd(), false)?,
            omp: PathBuf::new(),
            linux: Some(linux),
            #[cfg(test)]
            fixture: None,
        })
    }

    fn command(&self) -> io::Result<Command> {
        if let Some(linux) = &self.linux {
            return linux.omp_command();
        }
        let mut command = Command::new(&self.omp);
        command.current_dir(&self.cwd);
        #[cfg(test)]
        if let Some(home) = &self.fixture {
            command.env_clear();
            for key in ["SystemRoot", "WINDIR", "ComSpec", "PATH", "PATHEXT"] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            for key in [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "TEMP",
                "TMP",
                "BUN_INSTALL",
                "BUN_INSTALL_CACHE_DIR",
            ] {
                command.env(key, home);
            }
            command.env("PI_CODING_AGENT_DIR", home.join("agent"));
        }
        Ok(command)
    }

    fn cli(&self, args: &[&str]) -> io::Result<Vec<u8>> {
        run(self.command()?, args, Duration::from_secs(20))
    }

    fn json(&self, args: &[&str]) -> io::Result<Value> {
        serde_json::from_slice(&self.cli(args)?)
            .map_err(|_| invalid("OMP returned invalid management JSON"))
    }

    fn directory(&self, scope: Scope) -> io::Result<PathBuf> {
        if let Some(linux) = &self.linux {
            let path = match scope {
                Scope::User => linux.agent_dir()?,
                Scope::Project => format!("{}/.omp", linux.cwd().trim_end_matches('/')),
            };
            return linux.config_dir(&path, false);
        }
        if scope == Scope::Project {
            return Ok(self.cwd.join(".omp"));
        }
        let raw = self.cli(&["config", "path"])?;
        let text = std::str::from_utf8(&raw)
            .map_err(|_| invalid("OMP returned an invalid agent directory"))?
            .trim_end_matches(['\r', '\n']);
        let path = PathBuf::from(text);
        if !path.is_absolute() || text.chars().any(char::is_control) {
            return Err(invalid("OMP returned an invalid agent directory"));
        }
        Ok(path)
    }

    pub fn global_settings(&self) -> io::Result<Value> {
        let effective = self.json(&["config", "list", "--json"])?;
        let global = self.json(&["config", "list", "--scope", "global", "--json"])?;
        Ok(json!({"settings":{"effective":effective,"user":global}}))
    }

    pub fn skills(&self, query: Option<&str>) -> io::Result<Value> {
        if let Some(query) = query {
            let query = query.trim();
            if query.is_empty() || query.len() > 256 || query.chars().any(char::is_control) {
                return Err(invalid("Enter a skill registry search up to 256 bytes"));
            }
            self.json(&["skill", "search", "--json", "--", query])
        } else {
            self.json(&["skill", "learned", "--json"])
                .map_err(|_| invalid("Learned skills require the OMP companion engine"))
        }
    }

    pub fn inspect(&self) -> io::Result<Value> {
        let mut warnings = Vec::new();
        let mut query = |label: &str, args: &[&str], fallback: Value| {
            self.json(args).unwrap_or_else(|_| {
                warnings.push(format!("Could not read {label} from OMP"));
                fallback
            })
        };
        let effective = query(
            "effective settings",
            &["config", "list", "--json"],
            json!({}),
        );
        let user = query(
            "user settings",
            &["config", "list", "--scope", "global", "--json"],
            json!({}),
        );
        let project = query(
            "project settings",
            &["config", "list", "--scope", "project", "--json"],
            json!({}),
        );
        let unconfigured_global: Vec<_> = project
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .filter(|key| user.get(*key).is_none())
            .collect();
        let skills = query(
            "effective skills",
            &["skill", "list", "--json"],
            json!({"skills":[],"warnings":[]}),
        );
        let mut plugins = query(
            "installed plugins",
            &["plugin", "list", "--json"],
            json!({"npm":[],"marketplace":[]}),
        );
        if let Some(installed) = plugins.get_mut("npm").and_then(Value::as_array_mut) {
            for plugin in installed {
                if let Some(settings) = plugin
                    .get_mut("manifest")
                    .and_then(|manifest| manifest.get_mut("settings"))
                    .and_then(Value::as_object_mut)
                {
                    for schema in settings.values_mut().filter_map(Value::as_object_mut) {
                        if schema.get("secret").is_some_and(|secret| secret == true) {
                            schema.remove("default");
                        }
                    }
                }
            }
        }
        // Stock 19.3.0 prints human-readable discovery output even with --json.
        let marketplace_catalogs = self
            .json(&["plugin", "discover", "--json"])
            .ok()
            .filter(Value::is_array);
        let mut global_effective = Map::new();
        if self.linux.is_none() && !unconfigured_global.is_empty() {
            let read_global = || -> io::Result<Value> {
                let cwd = Scratch(
                    std::env::temp_dir().join(format!("omp-gui-profile-{}", Uuid::new_v4())),
                );
                fs::create_dir(&cwd.0)?;
                let mut command = self.command()?;
                command.current_dir(&cwd.0);
                let bytes = run(
                    command,
                    &["config", "list", "--json"],
                    Duration::from_secs(20),
                )?;
                serde_json::from_slice(&bytes).map_err(io::Error::other)
            };
            match read_global() {
                Ok(values) => global_effective.extend(
                    unconfigured_global
                        .into_iter()
                        .filter_map(|key| Some((key.clone(), values.get(key)?.clone()))),
                ),
                Err(_) => {
                    warnings.push("Could not read global values for project overrides".into())
                }
            }
        }
        let agent_dir = self.directory(Scope::User)?;
        let provider_details = match provider_document(&agent_dir, self.linux.as_ref()) {
            Ok((_, _, doc)) => doc["providers"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, definition)| (name.clone(), provider_details(definition)))
                .collect::<Map<_, _>>(),
            Err(_) => {
                warnings
                    .push("Could not read provider definitions from models configuration".into());
                Map::new()
            }
        };
        let providers: Vec<_> = provider_details.keys().collect();
        let project_dir = self.directory(Scope::Project)?;
        let mut resources = Vec::new();
        let mut mcp = Vec::new();
        for (scope, dir) in [
            (Scope::User, &agent_dir),
            (Scope::Project, &project_dir),
            (Scope::Project, &self.cwd),
        ] {
            if dir != &self.cwd && inventory(dir, scope, &mut resources).is_err() {
                warnings.push(format!(
                    "Could not fully inspect {scope:?} native resources"
                ));
            }
            for relative in ["mcp.json", ".mcp.json"] {
                match mcp_inventory(dir, relative, scope, dir != &self.cwd) {
                    Ok(Some(source)) => mcp.push(source),
                    Ok(None) => {}
                    Err(_) => warnings.push(format!("Could not read {scope:?} {relative}")),
                }
            }
        }
        let (agent_dir, project_dir) = if let Some(linux) = &self.linux {
            for resource in &mut resources {
                resource.path = PathBuf::from(linux.linux_path(&resource.path)?);
            }
            for source in &mut mcp {
                if let Some(path) = source["path"].as_str() {
                    source["path"] = json!(linux.linux_path(Path::new(path))?);
                }
            }
            (
                PathBuf::from(linux.linux_path(&agent_dir)?),
                PathBuf::from(linux.linux_path(&project_dir)?),
            )
        } else {
            (agent_dir, project_dir)
        };
        resources.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(json!({
            "agent_dir": agent_dir, "project_dir": project_dir,
            "settings": {"effective":effective,"user":user,"project":project,"global_effective":global_effective},
            "skills": skills, "plugins": plugins, "marketplace_catalogs":marketplace_catalogs,
            "providers":providers, "provider_details":provider_details,
            "resources": resources, "mcp": mcp, "warnings": warnings
        }))
    }

    pub fn read_resource(
        &self,
        scope: Scope,
        kind: ResourceKind,
        name: &str,
    ) -> io::Result<ResourceContent> {
        let path = scoped_path(&self.directory(scope)?, &kind.relative(name)?, false)?;
        if let Some(linux) = &self.linux {
            linux.check_file(&path)?;
        }
        let bytes = read_file(&path)?.ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let revision = digest(&bytes);
        let content =
            String::from_utf8(bytes).map_err(|_| invalid("Resource must be UTF-8 text"))?;
        Ok(ResourceContent { content, revision })
    }

    pub fn plugin_option(&self, scope: Scope, name: &str, option: &str) -> io::Result<Value> {
        let package_segment = |segment: &str| {
            segment
                .bytes()
                .next()
                .is_some_and(|byte| byte.is_ascii_alphanumeric() || b"-~".contains(&byte))
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
        };
        let package_name = if let Some(scoped) = name.strip_prefix('@') {
            scoped
                .split_once('/')
                .is_some_and(|(scope, package)| package_segment(scope) && package_segment(package))
        } else {
            package_segment(name)
        };
        let marketplace = marketplace_plugin_id(name);
        if !(marketplace || package_name && scope == Scope::User)
            || name.len() > 256
            || option.is_empty()
            || option.len() > 256
            || option.chars().any(char::is_control)
        {
            return Err(invalid("Invalid plugin name or option"));
        }
        let mut args = vec!["plugin", "config", "list", "--json"];
        if marketplace {
            args.extend(["--scope", plugin_scope(scope)]);
        }
        args.extend(["--", name]);
        let config = self.json(&args)?;
        plugin_option_value(&config, option)
    }

    pub fn edit_resource(&self, edit: ResourceEdit) -> io::Result<()> {
        let _guard = write_guard(edit.confirmed)?;
        let relative = edit.kind.relative(&edit.name)?;
        if let Some(content) = &edit.content {
            validate_resource(edit.kind, content)?;
        }
        let path = scoped_path(
            &self.directory(edit.scope)?,
            &relative,
            edit.content.is_some(),
        )?;
        if let Some(linux) = &self.linux {
            linux.check_file(&path)?;
        }
        let previous = read_file(&path)?;
        if previous.as_deref().map(digest) != edit.revision {
            return Err(conflict(
                "Resource changed. Reload it before saving or removing",
            ));
        }
        if let Some(content) = edit.content {
            replace(
                &path,
                previous.as_deref(),
                content.as_bytes(),
                self.linux.as_ref(),
            )?;
        } else if previous.is_some() {
            if let Some(linux) = &self.linux {
                linux.replace(&path, previous.as_deref(), None)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    pub fn edit_config(&self, edit: ConfigEdit) -> io::Result<()> {
        let _guard = write_guard(edit.confirmed)?;
        let dir = self.directory(edit.scope)?;
        let valid_key = match edit.kind {
            ConfigKind::Setting => true,
            ConfigKind::Mcp | ConfigKind::McpDisabled | ConfigKind::McpEnabled => {
                valid_mcp_server_name(&edit.key)
            }
            _ => identifier(&edit.key),
        };
        if !valid_key {
            return Err(invalid("Invalid OMP entry name"));
        }
        match edit.kind {
            ConfigKind::Provider => {
                if edit.scope != Scope::User {
                    return Err(invalid("Provider definitions belong to the OMP profile"));
                }
                ensure_dir(&dir, true)?;
                let _lock = if self.linux.is_none() {
                    Some(crate::providers::lock_models(&dir)?)
                } else {
                    None
                };
                let (path, previous, mut doc) = provider_document(&dir, self.linux.as_ref())?;
                let providers = doc
                    .as_object_mut()
                    .expect("validated document")
                    .entry("providers")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or_else(|| invalid("Invalid providers mapping"))?;
                if let Some(value) = edit.value {
                    let patch = value
                        .as_object()
                        .filter(|map| !map.is_empty())
                        .ok_or_else(|| invalid("Enter provider fields as a JSON object"))?;
                    let provider = providers
                        .entry(edit.key)
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                        .ok_or_else(|| invalid("Invalid existing provider definition"))?;
                    for (field, value) in patch {
                        if value.is_null() {
                            provider.remove(field);
                        } else {
                            provider.insert(field.clone(), value.clone());
                        }
                    }
                } else {
                    providers.remove(&edit.key);
                }
                let yaml = serde_yaml_ng::to_string(&doc)
                    .map_err(|_| invalid("Could not serialize models configuration"))?;
                let next = yaml.as_bytes();
                replace(&path, previous.as_deref(), next, self.linux.as_ref())?;
                if let Err(error) = crate::providers::list_models(&|| self.command()) {
                    if read_file(&path)?.as_deref() != Some(next) {
                        return Err(conflict(
                            "The provider file changed during validation. Review the current document.",
                        ));
                    }
                    if let Some(old) = previous {
                        replace(&path, Some(next), &old, self.linux.as_ref())?;
                    } else if let Some(linux) = &self.linux {
                        linux.replace(&path, Some(next), None)?;
                    } else {
                        fs::remove_file(&path)?;
                    }
                    return Err(error);
                }
                Ok(())
            }
            ConfigKind::Mcp => edit_mcp(&dir, &edit.key, edit.value, self.linux.as_ref()),
            ConfigKind::McpDisabled | ConfigKind::McpEnabled => {
                if edit.scope != Scope::User {
                    return Err(invalid("MCP allow and deny entries require user scope"));
                }
                let include = match edit.value {
                    Some(Value::Bool(value)) => value,
                    None => false,
                    _ => return Err(invalid("MCP allow and deny entries require a boolean")),
                };
                let field = if matches!(edit.kind, ConfigKind::McpDisabled) {
                    "disabledServers"
                } else {
                    "enabledServers"
                };
                change_mcp(&dir, self.linux.as_ref(), |config| {
                    if !include && !config.contains_key(field) {
                        return Ok(());
                    }
                    let list = config
                        .entry(field)
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .ok_or_else(|| invalid("Invalid existing MCP server list"))?;
                    list.retain(|name| name.as_str() != Some(&edit.key));
                    if include {
                        list.push(Value::String(edit.key));
                    }
                    Ok(())
                })
            }
            ConfigKind::Role => {
                if let Some(value) = &edit.value {
                    if !value
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
                    {
                        return Err(invalid("Enter a model selector for the role"));
                    }
                    self.validate_setting("modelRoles", &json!({edit.key.as_str():value}))?;
                }
                let path = settings_path(&dir, edit.scope, edit.value.is_some())?;
                change_yaml(
                    &path,
                    &["modelRoles", &edit.key],
                    edit.value,
                    self.linux.as_ref(),
                )
            }
            ConfigKind::Setting => {
                if !edit.key.split('.').all(|part| {
                    identifier(part) && part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                }) || edit.key.split('.').next() == Some("modelRoles")
                {
                    return Err(invalid(
                        "Enter an OMP setting key. Use role edits for modelRoles",
                    ));
                }
                if let Some(value) = &edit.value {
                    self.validate_setting(&edit.key, value)?;
                } else {
                    self.cli(&["config", "get", &edit.key, "--json"])?;
                }
                let path = settings_path(&dir, edit.scope, edit.value.is_some())?;
                change_yaml(
                    &path,
                    &edit.key.split('.').collect::<Vec<_>>(),
                    edit.value,
                    self.linux.as_ref(),
                )
            }
        }
    }

    fn validate_setting(&self, key: &str, value: &Value) -> io::Result<()> {
        let arg = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        let output = if let Some(linux) = &self.linux {
            linux.validate_setting(key, &arg)?
        } else {
            #[cfg(test)]
            let parent = self.fixture.clone().unwrap_or_else(std::env::temp_dir);
            #[cfg(not(test))]
            let parent = std::env::temp_dir();
            let scratch = Scratch(parent.join(format!("omp-gui-config-{}", Uuid::new_v4())));
            fs::create_dir(&scratch.0)?;
            let mut command = self.command()?;
            command
                .current_dir(&scratch.0)
                .env("PI_CONFIG_DIR", &scratch.0)
                .env("PI_CODING_AGENT_DIR", scratch.0.join("agent"))
                .env_remove("PI_CONFIG_FILES")
                .env_remove("OMP_PROFILE");
            run(
                command,
                &["config", "set", "--json", "--", key, &arg],
                Duration::from_secs(20),
            )?
        };
        let saved: Value = serde_json::from_slice(&output)
            .map_err(|_| invalid("OMP returned invalid setting JSON"))?;
        if saved.get("value") != Some(value) {
            return Err(invalid("Enter a JSON value matching the OMP setting type"));
        }
        Ok(())
    }

    pub fn edit_plugin(&self, edit: PluginEdit) -> io::Result<Option<SkillScriptReview>> {
        let _guard = write_guard(edit.confirmed)?;
        use PluginAction::*;
        let target = edit.target.as_str();
        let project = edit.scope == Scope::Project;
        let skill_action = match edit.action {
            SkillInstall => Some("install"),
            SkillUpdate => Some("update"),
            SkillUninstall => Some("uninstall"),
            _ => None,
        };
        if matches!(edit.action, SkillForget) {
            if project || !valid_learned_skill_name(target) {
                return Err(invalid("Choose a learned skill from the global profile"));
            }
            self.cli(&["skill", "forget", "--yes", "--", target])?;
            return Ok(None);
        }
        if let Some(action) = skill_action {
            if target.is_empty()
                || target.len() > 256
                || target.starts_with('-')
                || target.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(invalid("Enter a skill package name or versioned spec"));
            }
            let mut args = vec!["skill", action];
            if !project {
                args.push("--global");
            }
            if action != "uninstall" {
                args.push("--json");
                if let Some(approval) = &edit.approval {
                    if approval.len() != 64
                        || !approval.bytes().all(|byte| byte.is_ascii_hexdigit())
                    {
                        return Err(invalid("Invalid skill script approval"));
                    }
                    args.extend(["--script-approval", approval]);
                }
            }
            args.extend(["--", target]);
            let output = run(self.command()?, &args, Duration::from_secs(120))?;
            if action == "uninstall" || (!output.starts_with(b"{") && edit.approval.is_none()) {
                return Ok(None);
            }
            let result: Value = serde_json::from_slice(&output).map_err(io::Error::other)?;
            if result["ok"] == true {
                return Ok(None);
            }
            let review = serde_json::from_value(result["script_review"].clone())
                .map_err(|_| invalid("OMP returned an invalid skill script review"))?;
            return Ok(Some(review));
        }
        let marketplace = matches!(
            edit.action,
            MarketplaceAdd | MarketplaceRemove | MarketplaceUpdate
        );
        if target.is_empty()
            || target.trim() != target
            || target.len() > 1024
            || target.starts_with('-')
            || target.chars().any(char::is_control)
            || (project && (marketplace || matches!(edit.action, Link)))
        {
            return Err(invalid("Invalid plugin target or scope"));
        }
        if matches!(
            edit.action,
            ConfigSet | ConfigDelete | FeatureEnable | FeatureDisable
        ) {
            let config = matches!(edit.action, ConfigSet | ConfigDelete);
            let marketplace_option = config && marketplace_plugin_id(target);
            if (project && !marketplace_option)
                || edit.option.is_empty()
                || edit.option.starts_with('-')
                || edit.option.chars().any(char::is_control)
            {
                return Err(invalid("Enter a plugin option or feature in global scope"));
            }
            let args = match edit.action {
                ConfigSet | ConfigDelete => {
                    let set = matches!(edit.action, ConfigSet);
                    let mut args = vec!["plugin", "config", if set { "set" } else { "delete" }];
                    if marketplace_option {
                        args.extend(["--scope", plugin_scope(edit.scope)]);
                    }
                    args.extend(["--", target, &edit.option]);
                    if set {
                        args.push(&edit.value);
                    }
                    args
                }
                FeatureEnable => vec!["plugin", "features", "--enable", &edit.option, "--", target],
                FeatureDisable => vec![
                    "plugin",
                    "features",
                    "--disable",
                    &edit.option,
                    "--",
                    target,
                ],
                _ => unreachable!(),
            };
            self.cli(&args)?;
            return Ok(None);
        }
        if project {
            if !marketplace_plugin_id(target) {
                return Err(invalid(
                    "Project plugins require an explicit name@marketplace",
                ));
            }
            let dir = self.directory(Scope::Project)?;
            let install = matches!(edit.action, Install);
            let registry = scoped_path(&dir, Path::new("plugins/installed_plugins.json"), install)?;
            if let Some(linux) = &self.linux {
                linux.check_file(&registry)?;
            }
            if metadata(&registry)?.is_some_and(|data| !data.is_file() || linked(&data)) {
                return Err(invalid("Project plugin registry must be a regular file"));
            }
            if !matches!(edit.action, Install) {
                let installed = self.json(&["plugin", "list", "--json"])?;
                let found = installed["marketplace"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["id"] == target && item["scope"] == "project")
                });
                if !found {
                    return Err(conflict("The plugin is not installed in the project scope"));
                }
            }
        }
        let action = match edit.action {
            Install => "install",
            Uninstall => "uninstall",
            Upgrade => "upgrade",
            Enable => "enable",
            Disable => "disable",
            Link => "link",
            MarketplaceAdd => "add",
            MarketplaceRemove => "remove",
            MarketplaceUpdate => "update",
            SkillInstall | SkillUpdate | SkillUninstall | SkillForget | ConfigSet
            | ConfigDelete | FeatureEnable | FeatureDisable => unreachable!(),
        };
        let args = if marketplace {
            vec!["plugin", "marketplace", action, target]
        } else if matches!(edit.action, Link) {
            vec!["plugin", action, target]
        } else {
            vec![
                "plugin",
                action,
                "--scope",
                plugin_scope(edit.scope),
                target,
            ]
        };
        run(self.command()?, &args, Duration::from_secs(120))?;
        Ok(None)
    }
}

fn marketplace_plugin_id(target: &str) -> bool {
    target
        .split_once('@')
        .is_some_and(|(name, catalog)| identifier(name) && identifier(catalog))
}

fn plugin_scope(scope: Scope) -> &'static str {
    match scope {
        Scope::Project => "project",
        Scope::User => "user",
    }
}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 100
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

// OMP's config writer accepts colon-delimited namespaces and single spaces in names.
pub fn valid_mcp_server_name(text: &str) -> bool {
    text.len() <= 100
        && text.split(' ').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
        })
}

fn extension(text: &str) -> Option<&str> {
    Path::new(text).extension().and_then(|ext| ext.to_str())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn conflict(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

fn write_guard(confirmed: bool) -> io::Result<std::sync::MutexGuard<'static, ()>> {
    if !confirmed {
        return Err(invalid(
            "Confirm that you trust this OMP configuration change",
        ));
    }
    MUTATIONS
        .lock()
        .map_err(|_| io::Error::other("OMP management is unavailable"))
}

fn linked(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn ensure_dir(path: &Path, create: bool) -> io::Result<()> {
    match metadata(path)? {
        Some(metadata) if metadata.is_dir() && !linked(&metadata) => Ok(()),
        Some(_) => Err(invalid("OMP managed directories must be real directories")),
        None if create => {
            let parent = path
                .parent()
                .ok_or_else(|| invalid("Invalid OMP directory"))?;
            ensure_dir(parent, true)?;
            match fs::create_dir(path) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    ensure_dir(path, false)
                }
                result => result,
            }
        }
        None => Ok(()),
    }
}

fn scoped_path(dir: &Path, relative: &Path, create: bool) -> io::Result<PathBuf> {
    ensure_dir(dir, create)?;
    let mut path = dir.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(part) = part else {
            return Err(invalid("Invalid resource path"));
        };
        path.push(part);
        if parts.peek().is_some() {
            ensure_dir(&path, create)?;
        }
    }
    Ok(path)
}

fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let Some(metadata) = metadata(path)? else {
        return Ok(None);
    };
    if !metadata.is_file() || linked(&metadata) {
        return Err(invalid("OMP managed files must be regular files"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(invalid("OMP managed file exceeds the size limit"));
    }
    Ok(Some(bytes))
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn replace(
    path: &Path,
    previous: Option<&[u8]>,
    next: &[u8],
    linux: Option<&WslOmp>,
) -> io::Result<()> {
    if next.len() > LIMIT {
        return Err(invalid("OMP managed file exceeds the size limit"));
    }
    if let Some(linux) = linux {
        return linux.replace(path, previous, Some(next));
    }
    let staged = path.with_file_name(format!(".omp-gui-{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let written = (|| {
        if previous.is_some() {
            file.set_permissions(fs::metadata(path)?.permissions())?;
        }
        file.write_all(next)?;
        file.sync_all()
    })();
    drop(file);
    let result = written.and_then(|()| {
        if read_file(path)?.as_deref() != previous {
            return Err(conflict("OMP configuration changed while editing"));
        }
        if previous.is_none() {
            fs::hard_link(&staged, path)
        } else {
            fs::rename(&staged, path)
        }
    });
    let _ = fs::remove_file(staged);
    result
}

fn plugin_option_value(config: &Value, option: &str) -> io::Result<Value> {
    let schema = config["schema"]
        .get(option)
        .filter(|entry| entry.is_object())
        .ok_or_else(|| invalid("This plugin no longer declares the option"))?;
    let declared_type = schema["type"].as_str();
    let valid_value = |value: &&Value| match declared_type {
        Some("string" | "enum") => value.is_string(),
        Some("number") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        _ => false,
    };
    let configured = config["settings"]
        .get(option)
        .filter(|value| !value.is_null());
    let default = schema.get("default").filter(|value| !value.is_null());
    let (value, source) = if let Some(value) = configured {
        (Some(value), "configured")
    } else if let Some(value) = default {
        (Some(value), "default")
    } else {
        (None, "unset")
    };
    let secret = schema["secret"] == true;
    Ok(json!({
        "source": source,
        "secret": secret,
        "value": if secret { None } else { value.filter(valid_value) },
    }))
}

fn provider_details(definition: &Value) -> Value {
    let endpoint = definition["baseUrl"]
        .as_str()
        .filter(|value| !value.is_empty());
    let origin = endpoint
        .and_then(|value| url::Url::parse(value).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| url.origin().ascii_serialization());
    let model_ids: Vec<_> = definition["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["id"].as_str())
        .collect();
    json!({
        "endpoint_origin": origin,
        "endpoint_configured": endpoint.is_some(),
        "api": definition["api"].as_str(),
        "auth": definition["auth"].as_str(),
        "api_key_configured": definition["apiKey"].as_str().is_some_and(|value| !value.is_empty()),
        "auth_header": definition["authHeader"].as_bool(),
        "disable_strict_tools": definition["disableStrictTools"].as_bool(),
        "discovery": definition["discovery"]["type"].as_str(),
        "model_ids": model_ids,
    })
}

fn provider_document(
    dir: &Path,
    linux: Option<&WslOmp>,
) -> io::Result<(PathBuf, Option<Vec<u8>>, Value)> {
    ensure_dir(dir, false)?;
    if let Some(linux) = linux {
        linux.check_model_files(dir)?;
    }
    let path = crate::providers::models_path(dir)?;
    let previous = read_file(&path)?;
    let doc: Value = match &previous {
        Some(bytes) => {
            serde_yaml_ng::from_slice(bytes).map_err(|_| invalid("Invalid models YAML"))?
        }
        None => json!({}),
    };
    if !doc.is_object() || doc.get("providers").is_some_and(|v| !v.is_object()) {
        return Err(invalid("Invalid models configuration"));
    }
    Ok((path, previous, doc))
}

fn settings_path(dir: &Path, scope: Scope, create: bool) -> io::Result<PathBuf> {
    let path = scoped_path(dir, Path::new("config.yml"), create)?;
    if scope == Scope::User && metadata(&path)?.is_none() {
        let alternate = dir.join("config.yaml");
        if metadata(&alternate)?.is_some() {
            return Ok(alternate);
        }
    }
    Ok(path)
}

fn change_yaml(
    path: &Path,
    keys: &[&str],
    value: Option<Value>,
    linux: Option<&WslOmp>,
) -> io::Result<()> {
    use serde_yaml_ng::{Mapping, Value as Yaml};
    if let Some(linux) = linux {
        linux.check_file(path)?;
    }
    let previous = read_file(path)?;
    let mut root: Mapping = match &previous {
        Some(bytes) if !bytes.is_empty() => serde_yaml_ng::from_slice(bytes)
            .map_err(|_| invalid("Invalid existing OMP settings YAML"))?,
        _ => Mapping::new(),
    };
    let (last, ancestors) = keys
        .split_last()
        .ok_or_else(|| invalid("Missing setting key"))?;
    let mut current = &mut root;
    for &segment in ancestors {
        let key = Yaml::String(segment.into());
        if value.is_none() && !current.contains_key(&key) {
            return Ok(());
        }
        current = current
            .entry(key)
            .or_insert_with(|| Yaml::Mapping(Mapping::new()))
            .as_mapping_mut()
            .ok_or_else(|| invalid("An existing OMP setting is not a mapping"))?;
    }
    let key = Yaml::String((*last).into());
    if let Some(value) = value {
        current.insert(
            key,
            serde_yaml_ng::to_value(value).map_err(|_| invalid("Invalid setting value"))?,
        );
    } else if current.remove(&key).is_none() {
        return Ok(());
    }
    let output = serde_yaml_ng::to_string(&root)
        .map_err(|_| invalid("Could not encode OMP settings YAML"))?;
    replace(path, previous.as_deref(), output.as_bytes(), linux)
}

fn change_mcp(
    dir: &Path,
    linux: Option<&WslOmp>,
    change: impl FnOnce(&mut Map<String, Value>) -> io::Result<()>,
) -> io::Result<()> {
    let path = scoped_path(dir, Path::new("mcp.json"), false)?;
    if let Some(linux) = linux {
        linux.check_file(&path)?;
    }
    let previous = read_file(&path)?;
    let mut config = match &previous {
        Some(bytes) => {
            serde_json::from_slice(bytes).map_err(|_| invalid("Invalid existing OMP MCP JSON"))?
        }
        None => Map::new(),
    };
    let before = config.clone();
    change(&mut config)?;
    if before == config {
        return Ok(());
    }
    let mut bytes =
        serde_json::to_vec_pretty(&config).map_err(|_| invalid("Could not encode OMP MCP JSON"))?;
    bytes.push(b'\n');
    ensure_dir(dir, true)?;
    replace(&path, previous.as_deref(), &bytes, linux)
}

fn edit_mcp(dir: &Path, key: &str, value: Option<Value>, linux: Option<&WslOmp>) -> io::Result<()> {
    if !valid_mcp_server_name(key) {
        return Err(invalid("Invalid MCP server name"));
    }
    change_mcp(dir, linux, |config| {
        if value.is_none() && !config.contains_key("mcpServers") {
            return Ok(());
        }
        let servers = config
            .entry("mcpServers")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| invalid("Invalid existing MCP server mapping"))?;
        if let Some(value) = value {
            let patch = value
                .as_object()
                .ok_or_else(|| invalid("Enter an MCP server object"))?;
            let server = servers.entry(key).or_insert_with(|| json!({}));
            let server = server
                .as_object_mut()
                .ok_or_else(|| invalid("Invalid existing MCP server"))?;
            for (field, value) in patch {
                if value.is_null() {
                    server.remove(field);
                } else {
                    server.insert(field.clone(), value.clone());
                }
            }
            validate_mcp(server)?;
        } else {
            servers.remove(key);
        }
        Ok(())
    })
}

fn validate_mcp(server: &Map<String, Value>) -> io::Result<()> {
    let nonempty = |name: &str| {
        server
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && !value.chars().any(char::is_control))
    };
    let transport = match server.get("type") {
        None if !server.contains_key("command") && server.contains_key("url") => "http",
        None => "stdio",
        Some(value) => value
            .as_str()
            .ok_or_else(|| invalid("Invalid MCP transport"))?,
    };
    match transport {
        "stdio" if nonempty("command").is_some() && !server.contains_key("url") => {}
        "http" | "sse" if !server.contains_key("command") => {
            let url = nonempty("url").ok_or_else(|| invalid("Enter an MCP HTTP(S) URL"))?;
            let url = url::Url::parse(url).map_err(|_| invalid("Enter an MCP HTTP(S) URL"))?;
            if !matches!(url.scheme(), "http" | "https")
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(invalid(
                    "Enter an MCP HTTP(S) URL without embedded credentials",
                ));
            }
        }
        _ => return Err(invalid("MCP transport does not match its command or URL")),
    }
    for field in ["env", "headers"] {
        if server.get(field).is_some_and(|v| {
            !v.as_object()
                .is_some_and(|map| map.values().all(Value::is_string))
        }) {
            return Err(invalid("MCP env and headers must be string maps"));
        }
    }
    if server.get("args").is_some_and(|v| {
        !v.as_array()
            .is_some_and(|args| args.iter().all(Value::is_string))
    }) {
        return Err(invalid("MCP args must be an array of strings"));
    }
    if server.get("enabled").is_some_and(|v| !v.is_boolean()) {
        return Err(invalid("MCP enabled must be a boolean"));
    }
    Ok(())
}

fn mcp_inventory(
    dir: &Path,
    relative: &str,
    scope: Scope,
    managed: bool,
) -> io::Result<Option<Value>> {
    let path = scoped_path(dir, Path::new(relative), false)?;
    let Some(bytes) = read_file(&path)? else {
        return Ok(None);
    };
    let data: Value =
        serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid OMP MCP JSON"))?;
    let mut servers = Vec::new();
    if let Some(entries) = data.get("mcpServers") {
        for (name, server) in entries
            .as_object()
            .ok_or_else(|| invalid("Invalid OMP MCP mapping"))?
        {
            let transport = match server["type"].as_str() {
                Some(known @ ("stdio" | "http" | "sse")) => known,
                _ if server["url"].is_string() && !server["command"].is_string() => "http",
                _ => "stdio",
            };
            servers.push(json!({"name":name,"transport":transport,"enabled":server["enabled"].as_bool().unwrap_or(true)}));
        }
    }
    let list = |field: &str| {
        data[field]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| valid_mcp_server_name(name))
            .collect::<Vec<_>>()
    };
    Ok(Some(json!({
        "scope":scope,"path":path,"servers":servers,"editable":managed && relative == "mcp.json",
        "disabled_servers":list("disabledServers"),"enabled_servers":list("enabledServers")
    })))
}

fn validate_resource(kind: ResourceKind, content: &str) -> io::Result<()> {
    if content.is_empty() || content.len() > LIMIT || content.contains('\0') {
        return Err(invalid(
            "Enter nonempty UTF-8 resource text within the size limit",
        ));
    }
    if matches!(kind, ResourceKind::Skill | ResourceKind::Agent) {
        let mut lines = content.lines();
        if lines.next().map(str::trim) != Some("---") {
            return Err(invalid("Skill and agent files require YAML frontmatter"));
        }
        let frontmatter = lines
            .by_ref()
            .take_while(|line| line.trim() != "---")
            .collect::<Vec<_>>()
            .join("\n");
        let metadata: serde_yaml_ng::Mapping = serde_yaml_ng::from_str(&frontmatter)
            .map_err(|_| invalid("Invalid skill or agent frontmatter"))?;
        if lines.all(|line| line.trim().is_empty())
            || ["name", "description"].iter().any(|key| {
                metadata
                    .get(*key)
                    .and_then(serde_yaml_ng::Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
            })
        {
            return Err(invalid(
                "Skill and agent files require a name, description, and body",
            ));
        }
    }
    Ok(())
}

fn inventory(dir: &Path, scope: Scope, result: &mut Vec<Resource>) -> io::Result<()> {
    ensure_dir(dir, false)?;
    for kind in ResourceKind::ALL {
        let (location, extensions) = kind.layout();
        let path = scoped_path(dir, Path::new(location), false)?;
        if extensions.is_empty() {
            if let Some(data) = metadata(&path)? {
                result.push(Resource {
                    scope,
                    kind,
                    name: location.into(),
                    path,
                    editable: data.is_file() && !linked(&data),
                });
            }
            continue;
        }
        let Some(data) = metadata(&path)? else {
            continue;
        };
        if !data.is_dir() || linked(&data) {
            continue;
        }
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let data = fs::symlink_metadata(entry.path())?;
            let path = if kind == ResourceKind::Skill && data.is_dir() && !linked(&data) {
                let skill = entry.path().join("SKILL.md");
                if metadata(&skill)?.is_none() {
                    continue;
                }
                skill
            } else if kind == ResourceKind::Extension && (data.is_dir() || linked(&data))
                || extension(&name).is_some_and(|ext| extensions.contains(&ext))
                || kind == ResourceKind::Skill && linked(&data)
            {
                entry.path()
            } else {
                continue;
            };
            let editable = kind
                .relative(&name)
                .ok()
                .is_some_and(|relative| dir.join(relative) == path)
                && metadata(&path)?.is_some_and(|data| data.is_file() && !linked(&data));
            result.push(Resource {
                scope,
                kind,
                name,
                path,
                editable,
            });
            if result.len() >= 4096 {
                return Err(invalid("OMP resource inventory exceeded 4096 entries"));
            }
        }
    }
    Ok(())
}

fn valid_learned_skill_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    name.len() <= 64 && bytes.next().is_some_and(word) && bytes.all(|b| word(b) || b == b'-')
}

pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn profile() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("omp-gui-profile-{}", Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(mut command: Command, args: &[&str], timeout: Duration) -> io::Result<Vec<u8>> {
    crate::workspace::hidden(&mut command);
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut pipe = child.stdout.take().expect("piped OMP stdout");
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        const OUTPUT_LIMIT: usize = 8 * LIMIT;
        let mut bytes = Vec::new();
        let result = (&mut pipe)
            .take(OUTPUT_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .and_then(|_| {
                if bytes.len() > OUTPUT_LIMIT {
                    Err(invalid("OMP output exceeded the size limit"))
                } else {
                    Ok(bytes)
                }
            });
        let _ = send.send(result);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(result.err().unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "OMP management command timed out")
                }));
            }
        }
    };
    if !status.success() {
        return Err(invalid(&format!(
            "OMP {} {} failed ({status})",
            args[0], args[1]
        )));
    }
    receive
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Could not read OMP management output",
            )
        })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn scoped_config_preserves_unknown_keys_and_rejects_invalid_mcp() {
        let fixture = tempdir().unwrap();
        let project = fixture.path().join(".omp");
        fs::create_dir(&project).unwrap();
        let path = project.join("mcp.json");
        let original = r#"{"unknown":1,"mcpServers":{"other":{"command":"fixture"}}}"#;
        fs::write(&path, original).unwrap();
        assert!(edit_mcp(&project, "demo", Some(json!({"type":"stdio"})), None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert!(
            edit_mcp(
                &project,
                "demo  alias",
                Some(json!({"command":"fixture"})),
                None
            )
            .is_err()
        );
        edit_mcp(
            &project,
            "demo:server alias",
            Some(json!({"command":"fixture"})),
            None,
        )
        .unwrap();
        let config: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(config["unknown"], 1);
        assert_eq!(config["mcpServers"]["other"]["command"], "fixture");
        assert_eq!(
            config["mcpServers"]["demo:server alias"]["command"],
            "fixture"
        );
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires OMP_GUI_MANAGEMENT_ENGINE and OMP_GUI_MANAGEMENT_FIXTURES outside the user profile"]
fn real_omp_management_fixture() {
    let exe = PathBuf::from(std::env::var_os("OMP_GUI_MANAGEMENT_ENGINE").unwrap());
    let base = PathBuf::from(std::env::var_os("OMP_GUI_MANAGEMENT_FIXTURES").unwrap());
    assert!(base.is_absolute());
    let base = crate::workspace::canonical_dir(&base).unwrap();
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let profile = crate::workspace::canonical_dir(Path::new(&profile)).unwrap();
        assert!(
            !base.starts_with(profile),
            "Use a fixture parent outside USERPROFILE so OMP cannot discover ancestor skills"
        );
    }
    let fixture = tempfile::tempdir_in(base).unwrap();
    let cwd = fixture.path().join("project");
    let home = fixture.path().join("home");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(home.join("agent")).unwrap();
    let mut management = Management::new(exe, cwd.clone()).unwrap();
    management.fixture = Some(home.clone());
    let version = run(
        management.command().unwrap(),
        &["--version"],
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(String::from_utf8(version).unwrap().trim(), "omp/19.3.0");

    let config = |scope, kind, key: &str, value| {
        management.edit_config(ConfigEdit {
            scope,
            kind,
            key: key.into(),
            value,
            confirmed: true,
        })
    };
    fs::write(home.join("agent/config.yaml"), "fixtureUnknown: retained\n").unwrap();
    config(
        Scope::User,
        ConfigKind::Setting,
        "autoResume",
        Some(json!(false)),
    )
    .unwrap();
    config(
        Scope::Project,
        ConfigKind::Setting,
        "autoResume",
        Some(json!(true)),
    )
    .unwrap();
    assert!(
        config(
            Scope::Project,
            ConfigKind::Setting,
            "autoResume",
            Some(json!("true"))
        )
        .is_err()
    );
    config(
        Scope::Project,
        ConfigKind::Role,
        "fixture-role",
        Some(json!("fixture/model")),
    )
    .unwrap();
    let global_loop_mode =
        management.global_settings().unwrap()["settings"]["effective"]["loop.mode"]["value"]
            .clone();
    let project_loop_mode = if global_loop_mode == "reset" {
        "compact"
    } else {
        "reset"
    };
    config(
        Scope::Project,
        ConfigKind::Setting,
        "loop.mode",
        Some(json!(project_loop_mode)),
    )
    .unwrap();
    config(Scope::Project, ConfigKind::Mcp, "fixture", Some(json!({
        "type":"stdio", "command":"fixture-never-launched", "env":{"SECRET":"fixture-redaction-marker"}
    }))).unwrap();
    assert!(
        fs::read_to_string(home.join("agent/config.yaml"))
            .unwrap()
            .contains("fixtureUnknown: retained")
    );
    assert!(!home.join("agent/config.yml").exists());

    let edit_resource = |kind, name: &str, content: Option<&str>, revision, confirmed| {
        Management::edit_resource(
            &management,
            ResourceEdit {
                scope: Scope::Project,
                kind,
                name: name.into(),
                content: content.map(str::to_owned),
                revision,
                confirmed,
            },
        )
    };
    let skill =
        "---\nname: fixture-skill\ndescription: A synthetic skill\n---\nFixture instructions\n";
    assert!(
        edit_resource(
            ResourceKind::Skill,
            "fixture-skill",
            Some(skill),
            None,
            false
        )
        .is_err()
    );
    assert!(edit_resource(ResourceKind::Template, "..", Some("hello"), None, true).is_err());
    edit_resource(
        ResourceKind::Skill,
        "fixture-skill",
        Some(skill),
        None,
        true,
    )
    .unwrap();
    edit_resource(
        ResourceKind::Template,
        "fixture.md",
        Some("Fixture template"),
        None,
        true,
    )
    .unwrap();
    edit_resource(
        ResourceKind::Agent,
        "fixture.md",
        Some("---\nname: fixture\ndescription: Synthetic agent\n---\nFixture agent"),
        None,
        true,
    )
    .unwrap();
    edit_resource(
        ResourceKind::Rule,
        "fixture.mdc",
        Some("---\nalwaysApply: true\n---\nFixture rule"),
        None,
        true,
    )
    .unwrap();
    edit_resource(
        ResourceKind::Extension,
        "fixture.ts",
        Some("export default function () {}"),
        None,
        true,
    )
    .unwrap();
    edit_resource(
        ResourceKind::HookPre,
        "fixture.ts",
        Some("export default function () {}"),
        None,
        true,
    )
    .unwrap();
    let resource = management
        .read_resource(Scope::Project, ResourceKind::Skill, "fixture-skill")
        .unwrap();
    assert_eq!(resource.content, skill);
    assert!(edit_resource(ResourceKind::Skill, "fixture-skill", None, None, true).is_err());

    let marketplace = cwd.join("marketplace");
    fs::create_dir_all(marketplace.join(".omp-plugin")).unwrap();
    fs::create_dir_all(marketplace.join("package")).unwrap();
    fs::write(
        marketplace.join(".omp-plugin/marketplace.json"),
        json!({
            "name":"fixture-market","owner":{"name":"Fixture"},
            "plugins":[{"name":"fixture-plugin","source":"./package","version":"1.0.0"}]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        marketplace.join("package/package.json"),
        json!({
            "name":"fixture-plugin","version":"1.0.0","omp":{"extensions":["./index.ts"],"settings":{
                "mode":{"type":"enum","values":["project-a","project-b"],"default":"project-a"},
                "token":{"type":"string","secret":true,"default":"fixture-marketplace-secret"}
            }}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        marketplace.join("package/index.ts"),
        "export default function () {}",
    )
    .unwrap();
    let plugin = |scope, action, target: &str| {
        management.edit_plugin(PluginEdit {
            scope,
            action,
            target: target.into(),
            option: String::new(),
            value: String::new(),
            confirmed: true,
            approval: None,
        })
    };
    plugin(Scope::User, PluginAction::MarketplaceAdd, "./marketplace").unwrap();
    if std::env::var_os("OMP_GUI_EXPECT_MARKETPLACE_DISCOVERY").is_some() {
        let catalogs = management.inspect().unwrap()["marketplace_catalogs"].clone();
        assert_eq!(
            catalogs,
            json!([{
                "name":"fixture-market", "sourceType":"local", "plugins":[{"name":"fixture-plugin","version":"1.0.0"}]
            }])
        );
        let catalog = home.join(".omp/plugins/cache/marketplaces/fixture-market/marketplace.json");
        let backup = catalog.with_extension("backup");
        fs::rename(&catalog, &backup).unwrap();
        let unavailable = management.inspect().unwrap()["marketplace_catalogs"].clone();
        assert_eq!(unavailable[0]["name"], "fixture-market");
        assert!(
            unavailable[0]["error"]
                .as_str()
                .unwrap()
                .contains("Catalog unavailable")
        );
        fs::rename(&backup, &catalog).unwrap();
    }
    assert!(plugin(Scope::Project, PluginAction::Install, "fixture-package").is_err());
    plugin(
        Scope::Project,
        PluginAction::Install,
        "fixture-plugin@fixture-market",
    )
    .unwrap();

    let snapshot = management.inspect().unwrap();
    assert_eq!(snapshot["warnings"], json!([]));
    assert_eq!(
        snapshot["settings"]["effective"]["autoResume"]["value"],
        true
    );
    assert_eq!(snapshot["settings"]["user"]["autoResume"]["value"], false);
    assert_eq!(
        snapshot["settings"]["effective"]["loop.mode"]["value"],
        project_loop_mode
    );
    assert_eq!(
        snapshot["settings"]["global_effective"]["loop.mode"]["value"],
        global_loop_mode
    );
    assert_eq!(
        snapshot["settings"]["project"]["modelRoles"]["value"]["fixture-role"],
        "fixture/model"
    );
    assert_eq!(
        snapshot["skills"]["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| skill["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["fixture-skill"]
    );
    assert_eq!(snapshot["resources"].as_array().unwrap().len(), 6);
    assert_eq!(snapshot["mcp"][0]["servers"][0]["name"], "fixture");
    assert!(!snapshot.to_string().contains("fixture-redaction-marker"));
    assert_eq!(snapshot["plugins"]["marketplace"][0]["scope"], "project");

    let linked = cwd.join("local-options");
    fs::create_dir(&linked).unwrap();
    fs::write(
        linked.join("package.json"),
        json!({
            "name":"fixture-local-options","version":"1.0.0","omp":{"settings":{
                "mode":{"type":"enum","values":["safe","fast"],"default":"safe"},
                "token":{"type":"string","secret":true,"default":"fixture-secret-default"},
                "unused":{"type":"boolean"}
            }}
        })
        .to_string(),
    )
    .unwrap();
    plugin(Scope::User, PluginAction::Link, "./local-options").unwrap();
    let read = |option| {
        management
            .plugin_option(Scope::User, "fixture-local-options", option)
            .unwrap()
    };
    assert_eq!(
        read("mode"),
        json!({"source":"default","secret":false,"value":"safe"})
    );
    assert_eq!(
        read("token"),
        json!({"source":"default","secret":true,"value":null})
    );
    assert_eq!(
        read("unused"),
        json!({"source":"unset","secret":false,"value":null})
    );
    let visible = management.inspect().unwrap().to_string();
    assert!(visible.contains("fixture-local-options"));
    assert!(!visible.contains("fixture-secret-default"));
    management
        .edit_plugin(PluginEdit {
            scope: Scope::User,
            action: PluginAction::ConfigSet,
            target: "fixture-local-options".into(),
            option: "token".into(),
            value: "fixture-secret-override".into(),
            confirmed: true,
            approval: None,
        })
        .unwrap();
    assert_eq!(
        read("token"),
        json!({"source":"configured","secret":true,"value":null})
    );
    fs::write(
        cwd.join(".omp/plugin-overrides.json"),
        json!({
            "settings":{"fixture-local-options":{"mode":"fast","unlisted":"fixture-secret-misc"}}
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        read("mode"),
        json!({"source":"configured","secret":false,"value":"fast"})
    );
    assert!(
        management
            .plugin_option(Scope::User, "fixture-local-options", "unlisted")
            .is_err()
    );

    let mcp_path = cwd.join(".omp/mcp.json");
    let original_mcp = fs::read(&mcp_path).unwrap();
    let malformed_mcp = b"{ not a JSON object";
    fs::write(&mcp_path, malformed_mcp).unwrap();
    let malformed = management.inspect().unwrap();
    assert!(
        malformed["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| { warning == "Could not read Project mcp.json" })
    );
    assert!(config(Scope::Project, ConfigKind::Mcp, "fixture", None).is_err());
    assert_eq!(fs::read(&mcp_path).unwrap(), malformed_mcp);
    fs::write(&mcp_path, original_mcp).unwrap();
    assert_eq!(
        management.inspect().unwrap()["mcp"][0]["servers"][0]["name"],
        "fixture"
    );

    plugin(
        Scope::Project,
        PluginAction::Disable,
        "fixture-plugin@fixture-market",
    )
    .unwrap();
    let installed = management.json(&["plugin", "list", "--json"]).unwrap();
    assert_eq!(installed["marketplace"][0]["entries"][0]["enabled"], false);
    plugin(
        Scope::Project,
        PluginAction::Enable,
        "fixture-plugin@fixture-market",
    )
    .unwrap();
    if std::env::var_os("OMP_GUI_EXPECT_MARKETPLACE_DISCOVERY").is_some() {
        let id = "fixture-plugin@fixture-market";
        let settings = &management.inspect().unwrap()["plugins"]["marketplace"][0]["settings"];
        assert_eq!(
            settings["mode"]["values"],
            json!(["project-a", "project-b"])
        );
        assert!(!settings.to_string().contains("fixture-marketplace-secret"));
        assert_eq!(
            management
                .plugin_option(Scope::Project, id, "token")
                .unwrap(),
            json!({"source":"default","secret":true,"value":null})
        );
        assert!(management.plugin_option(Scope::User, id, "mode").is_err());
        fs::write(
            marketplace.join(".omp-plugin/marketplace.json"),
            json!({
                "name":"fixture-market","owner":{"name":"Fixture"},
                "plugins":[{"name":"fixture-plugin","source":"./package","version":"2.0.0"}]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(marketplace.join("package/package.json"), json!({
            "name":"fixture-global-runtime","version":"2.0.0","omp":{"extensions":["./index.ts"],"settings":{
                "mode":{"type":"enum","values":["global-a","global-b"],"default":"global-a"}
            }}
        }).to_string()).unwrap();
        plugin(
            Scope::User,
            PluginAction::MarketplaceUpdate,
            "fixture-market",
        )
        .unwrap();
        plugin(Scope::User, PluginAction::Install, id).unwrap();
        assert_eq!(
            management.plugin_option(Scope::User, id, "mode").unwrap()["value"],
            "global-a"
        );
        assert_eq!(
            management
                .plugin_option(Scope::Project, id, "mode")
                .unwrap()["value"],
            "project-a"
        );
        let edit = |scope, action, value: &str| {
            management.edit_plugin(PluginEdit {
                scope,
                action,
                target: id.into(),
                option: "mode".into(),
                value: value.into(),
                confirmed: true,
                approval: None,
            })
        };
        assert!(edit(Scope::Project, PluginAction::ConfigSet, "global-b").is_err());
        edit(Scope::Project, PluginAction::ConfigSet, "project-b").unwrap();
        edit(Scope::User, PluginAction::ConfigSet, "global-b").unwrap();
        assert_eq!(
            management
                .plugin_option(Scope::Project, id, "mode")
                .unwrap()["value"],
            "project-b"
        );
        assert_eq!(
            management.plugin_option(Scope::User, id, "mode").unwrap()["value"],
            "global-b"
        );
        edit(Scope::Project, PluginAction::ConfigDelete, "").unwrap();
        assert_eq!(
            management
                .plugin_option(Scope::Project, id, "mode")
                .unwrap()["value"],
            "project-a"
        );
        plugin(Scope::User, PluginAction::Uninstall, id).unwrap();
    }
    plugin(
        Scope::Project,
        PluginAction::Uninstall,
        "fixture-plugin@fixture-market",
    )
    .unwrap();
    plugin(
        Scope::User,
        PluginAction::MarketplaceRemove,
        "fixture-market",
    )
    .unwrap();
    assert_eq!(
        management.json(&["plugin", "list", "--json"]).unwrap()["marketplace"],
        json!([])
    );
    edit_resource(
        ResourceKind::Skill,
        "fixture-skill",
        None,
        Some(resource.revision),
        true,
    )
    .unwrap();
    config(Scope::Project, ConfigKind::Setting, "autoResume", None).unwrap();
    assert_eq!(
        management
            .json(&["config", "get", "autoResume", "--json"])
            .unwrap()["value"],
        false
    );
}

#[cfg(test)]
#[test]
#[ignore = "requires the installed OMP executable; all configuration is isolated in a temporary profile"]
fn native_profile_edits_without_workspace_or_host() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("home");
    fs::create_dir_all(profile.join("agent")).unwrap();
    let config = profile.join("agent/config.yml");
    fs::write(&config, "autoResume: false\n").unwrap();
    let exe = std::env::var_os("OMP_GUI_MANAGEMENT_ENGINE").unwrap();
    let mut management = Management::new(exe.into(), temp.path().into()).unwrap();
    management.fixture = Some(profile);
    let snapshot = profile_settings(&management, "inspect", None).unwrap();
    assert_eq!(
        PathBuf::from(snapshot["config_path"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        config.canonicalize().unwrap()
    );
    let write =
        json!({"scope":"user","kind":"setting","key":"autoResume","value":true,"confirmed":true});
    profile_settings(&management, "config", Some(write)).unwrap();
    assert_eq!(
        profile_settings(&management, "inspect", None).unwrap()["settings"]["user"]["autoResume"]["value"],
        true
    );
    let skill = json!({"kind":"skill","name":"demo","scope":"user","revision":null,
        "content":"---\nname: demo\ndescription: Synthetic skill\n---\nUse the fixture.","confirmed":true});
    profile_settings(&management, "resource", Some(skill)).unwrap();
    let read = json!({"kind":"skill","name":"demo","scope":"user"});
    assert!(
        profile_settings(&management, "read", Some(read)).unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("Synthetic skill")
    );
    let provider = |value| json!({"kind":"provider","key":"demo","scope":"user","confirmed":true,"value":value});
    profile_settings(&management,"config",Some(provider(json!({"baseUrl":"http://127.0.0.1:1/v1","api":"openai-completions","apiKey":"synthetic-only","models":[{"id":"fixture","name":"Fixture"}]})))).unwrap();
    let snapshot = profile_settings(&management, "inspect", None).unwrap();
    assert_eq!(snapshot["providers"], json!(["demo"]));
    assert_eq!(
        snapshot["provider_details"]["demo"],
        json!({
            "endpoint_origin":"http://127.0.0.1:1","endpoint_configured":true,
            "api":"openai-completions","api_key_configured":true,"auth":null,
            "auth_header":null,"disable_strict_tools":null,"discovery":null,
            "model_ids":["fixture"]
        })
    );
    assert!(!snapshot.to_string().contains("synthetic-only"));
    let models = config.with_file_name("models.yml");
    profile_settings(
        &management,
        "config",
        Some(provider(json!({"auth":"none","disableStrictTools":true}))),
    )
    .unwrap();
    let updated = profile_settings(&management, "inspect", None).unwrap();
    assert_eq!(updated["provider_details"]["demo"]["auth"], "none");
    assert_eq!(
        updated["provider_details"]["demo"]["disable_strict_tools"],
        true
    );
    let on_disk: Value = serde_yaml_ng::from_slice(&fs::read(&models).unwrap()).unwrap();
    assert_eq!(on_disk["providers"]["demo"]["apiKey"], "synthetic-only");
    assert_eq!(on_disk["providers"]["demo"]["models"][0]["id"], "fixture");
    let before = fs::read(&models).unwrap();
    assert!(profile_settings(&management, "config", Some(provider(json!({"models":42})))).is_err());
    assert_eq!(fs::read(&models).unwrap(), before);
    profile_settings(&management, "config", Some(provider(Value::Null))).unwrap();
    assert!(profile_settings(&management, "resource", Some(json!({"scope":"project"}))).is_err());
    assert!(!temp.path().join(".omp").exists());
}

#[test]
fn provider_details_exclude_secret_fields_and_endpoint_components() {
    let summary = provider_details(&json!({
        "baseUrl":"https://fixture-user:fixture-password@example.test:8443/fixture-path?key=fixture-query#fixture-fragment",
        "apiKey":"!fixture-command", "headers":{"Authorization":"fixture-header"},
        "api":"openai-completions", "auth":"oauth", "disableStrictTools":false,
        "models":[{"id":"demo","headers":{"Authorization":"fixture-model-secret"}}]
    }));
    assert_eq!(summary["endpoint_origin"], "https://example.test:8443");
    assert_eq!(summary["api_key_configured"], true);
    assert_eq!(summary["auth"], "oauth");
    assert_eq!(summary["model_ids"], json!(["demo"]));
    assert!(!summary.to_string().contains("fixture-"));
}

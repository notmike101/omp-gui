use eframe::egui::{self, ScrollArea, TextEdit};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Desktop, Selection,
    api::{self, Reply, Request},
};

const SCOPES: &[(&str, &str)] = &[("project", "Project"), ("user", "Global")];
const RESOURCE_KINDS: &[(&str, &str)] = &[
    ("skill", "Skill"),
    ("extension", "Extension"),
    ("agent", "Agent"),
    ("rule", "Rule"),
    ("hook_pre", "Pre hook"),
    ("hook_post", "Post hook"),
    ("template", "Prompt template"),
    ("command", "Command"),
    ("instructions", "Instructions"),
    ("context", "Context"),
    ("system_prompt", "System prompt"),
    ("system_template", "System template"),
    ("sticky_rules", "Sticky rules"),
];
const MCP_KINDS: &[(&str, &str)] = &[
    ("mcp", "Server definition"),
    ("mcp_enabled", "User allow list"),
    ("mcp_disabled", "User deny list"),
];
const SKILL_ACTIONS: &[(&str, &str)] = &[
    ("skill_install", "Install"),
    ("skill_update", "Update"),
    ("skill_uninstall", "Uninstall"),
];
const PROVIDER_PROTOCOLS: &[&str] = &[
    "openai-completions",
    "openai-responses",
    "openai-codex-responses",
    "azure-openai-responses",
    "anthropic-messages",
    "bedrock-converse-stream",
    "google-generative-ai",
    "google-vertex",
    "openrouter-decisions",
    "openai-decisions",
    "google-decisions",
    "workers-ai-systemone",
    "liquid-systemone",
    "nace-systemone",
    "typesafe",
];
const PLUGIN_ACTIONS: &[(&str, &str)] = &[
    ("install", "Install"),
    ("link", "Link"),
    ("config_set", "Set plugin option"),
    ("config_delete", "Reset plugin option"),
    ("feature_enable", "Enable feature"),
    ("feature_disable", "Disable feature"),
    ("upgrade", "Upgrade"),
    ("enable", "Enable"),
    ("disable", "Disable"),
    ("uninstall", "Uninstall"),
    ("marketplace_add", "Add marketplace"),
    ("marketplace_remove", "Remove marketplace"),
    ("marketplace_update", "Update marketplace"),
];
const ROLES: &[&str] = &[
    "default",
    "smol",
    "slow",
    "vision",
    "plan",
    "commit",
    "tiny",
    "memory",
    "task",
    "advisor",
    "image",
    "web",
    "speech",
    "dictation",
    "judge",
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Settings,
    Roles,
    Mcp,
    Skills,
    Resources,
    Providers,
    Plugins,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Settings,
        Self::Roles,
        Self::Providers,
        Self::Skills,
        Self::Mcp,
        Self::Resources,
        Self::Plugins,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Roles => "Model roles",
            Self::Mcp => "MCP",
            Self::Providers => "Providers",
            Self::Skills => "Skills",
            Self::Resources => "Resources",
            Self::Plugins => "Plugins",
        }
    }

    fn route(self) -> &'static str {
        match self {
            Self::Settings | Self::Roles | Self::Mcp | Self::Providers => "config",
            Self::Skills | Self::Resources => "resource",
            Self::Plugins => "plugin",
        }
    }
}

#[derive(Deserialize)]
struct ResourceText {
    content: String,
    revision: String,
}

struct Draft {
    tab: Tab,
    scope: String,
    kind: String,
    key: String,
    value: String,
    provider_fields: [String; 3],
    provider_details: Option<Value>,
    provider_options: [String; 3],
    plugin_option: String,
    plugin_schema: Value,
    plugin_option_status: Option<&'static str>,
    revision: Option<String>,
}

impl Draft {
    fn new(tab: Tab, scope: &str, kind: &str, key: &str) -> Self {
        Self {
            tab,
            scope: scope.into(),
            kind: kind.into(),
            key: key.into(),
            value: String::new(),
            provider_fields: Default::default(),
            provider_details: None,
            provider_options: Default::default(),
            plugin_option: String::new(),
            plugin_schema: Value::Null,
            plugin_option_status: None,
            revision: None,
        }
    }

    fn review(&self, remove: bool) -> Result<Write, &'static str> {
        let key = self.key.trim();
        if key.is_empty() {
            return Err("Enter a name or target.");
        }
        let (verb, body) = match self.tab {
            Tab::Skills if self.kind.starts_with("skill_") => (
                label(SKILL_ACTIONS, &self.kind),
                json!({"action":self.kind,"target":key}),
            ),
            Tab::Resources | Tab::Skills => {
                if !remove
                    && (self.value.is_empty()
                        || self.value.len() > 1024 * 1024
                        || self.value.contains('\0'))
                {
                    return Err("Enter nonempty UTF-8 text within 1 MiB.");
                }
                (
                    if remove { "Remove" } else { "Save" },
                    json!({"kind":self.kind,"name":key,"revision":self.revision,
                        "content":(!remove).then_some(&self.value)}),
                )
            }
            Tab::Plugins => {
                if self.scope == "project"
                    && (self.kind == "link"
                        || self.kind.starts_with("marketplace_")
                        || !key.split_once('@').is_some_and(|(name, catalog)| {
                            !name.is_empty() && !catalog.is_empty() && !catalog.contains('@')
                        }))
                {
                    return Err(
                        "Project plugin actions require name@marketplace. Use User scope for links and marketplaces.",
                    );
                }
                let mut body = json!({"action":self.kind,"target":key});
                if self.kind.starts_with("feature_") || self.kind.starts_with("config_") {
                    if (self.scope != "user" && self.kind.starts_with("feature_"))
                        || self.plugin_option.trim().is_empty()
                    {
                        return Err("Enter the option or feature name. Features use global scope.");
                    }
                    body["option"] = json!(self.plugin_option.trim());
                    if self.kind == "config_set" {
                        body["value"] = json!(self.value);
                    }
                }
                (label(PLUGIN_ACTIONS, &self.kind), body)
            }
            _ => {
                let policy = matches!(self.kind.as_str(), "mcp_enabled" | "mcp_disabled");
                let value = if policy {
                    Value::Bool(!remove)
                } else if remove {
                    Value::Null
                } else if self.tab == Tab::Providers {
                    let mut fields: serde_json::Map<String, Value> = if self.value.trim().is_empty()
                    {
                        Default::default()
                    } else {
                        serde_json::from_str(&self.value)
                            .map_err(|_| "Enter additional fields as a JSON object.")?
                    };
                    for (key, text) in ["baseUrl", "api", "apiKey"]
                        .into_iter()
                        .zip(&self.provider_fields)
                    {
                        if !text.trim().is_empty() {
                            fields.insert(key.into(), json!(text.trim()));
                        }
                    }
                    for (key, value) in ["auth", "authHeader", "disableStrictTools"]
                        .into_iter()
                        .zip(&self.provider_options)
                    {
                        match value.as_str() {
                            "" => {}
                            "true" | "false" => {
                                fields.insert(key.into(), json!(value == "true"));
                            }
                            _ => {
                                fields.insert(key.into(), json!(value));
                            }
                        }
                    }
                    if fields.is_empty() {
                        return Err("Enter at least one provider field.");
                    }
                    Value::Object(fields)
                } else if self.tab == Tab::Roles {
                    let selector = self.value.trim();
                    if selector.is_empty() || selector.chars().any(char::is_whitespace) {
                        return Err("Enter an OMP model selector without spaces.");
                    }
                    json!(selector)
                } else {
                    let value: Value = serde_json::from_str(&self.value)
                        .map_err(|_| "Enter a valid JSON value.")?;
                    if value.is_null() {
                        return Err("Use Remove to clear this entry.");
                    }
                    if self.tab == Tab::Mcp && value.as_object().is_none_or(|map| map.is_empty()) {
                        return Err("Enter a JSON object with at least one configuration field.");
                    }
                    value
                };
                (
                    if remove {
                        "Remove"
                    } else if policy {
                        "Add"
                    } else {
                        "Save"
                    },
                    json!({"kind":self.kind,"key":key,"value":value}),
                )
            }
        };
        let mut body = body;
        body["scope"] = json!(self.scope);
        if self.tab == Tab::Skills && matches!(self.kind.as_str(), "skill_install" | "skill_update")
        {
            // Older hosts accepted the generic confirmation as script approval.
            body["approval"] = Value::Null;
        }
        let kind = match self.tab {
            Tab::Skills | Tab::Resources => label(RESOURCE_KINDS, &self.kind),
            Tab::Mcp => label(MCP_KINDS, &self.kind),
            _ => self.tab.label(),
        };
        Ok(Write {
            route: if self.tab == Tab::Skills && self.kind.starts_with("skill_") {
                "plugin"
            } else {
                self.tab.route()
            },
            summary: if self.tab == Tab::Plugins && body.get("option").is_some() {
                if self.scope == "project" {
                    format!(
                        "{verb} · Global settings · Project installation · {key} · {}",
                        self.plugin_option.trim()
                    )
                } else {
                    format!("{verb} · Global · {key} · {}", self.plugin_option.trim())
                }
            } else {
                format!("{verb} · {} · {kind} · {key}", label(SCOPES, &self.scope))
            },
            trust: match self.tab {
                Tab::Settings | Tab::Roles => "This changes native OMP configuration.",
                Tab::Providers => {
                    "OMP loads these provider definitions to validate the model catalog. Credentials and command-backed fields use OMP's native behavior."
                }
                Tab::Mcp => {
                    "MCP configuration can start local programs or connect to remote servers. Continue only for commands and servers you trust."
                }
                Tab::Resources | Tab::Skills => {
                    "OMP can load these files as instructions or executable code. Continue only if you trust the contents."
                }
                Tab::Plugins => {
                    "Plugin and marketplace operations can fetch, install, or enable executable code. Continue only if you trust the source."
                }
            },
            body,
        })
    }
}

struct Write {
    route: &'static str,
    summary: String,
    trust: &'static str,
    body: Value,
}

impl Write {
    fn confirm(&mut self) {
        self.body["confirmed"] = Value::Bool(true);
    }
}

#[derive(Default)]
pub(super) struct ManagementWindow {
    target: Selection,
    root: Option<api::Root>,
    root_label: String,
    executable: Option<std::path::PathBuf>,
    open: bool,
    tab: Tab,
    project_scope: bool,
    browse_marketplaces: bool,
    skills_view: SkillsView,
    skill_query: String,
    skill_results: Option<Value>,
    load_skills: bool,
    search: String,
    category: String,
    inputs: std::collections::HashMap<(bool, String), String>,
    snapshot: Option<Value>,
    pending: Option<(Uuid, Operation)>,
    draft: Option<Draft>,
    confirmation: Option<Write>,
    script_review: Option<omp_gui::SkillScriptReview>,
    error: Option<String>,
    notice: Option<&'static str>,
}

enum Operation {
    Inspect,
    Skills(Option<String>),
    Read(Box<Draft>),
    Write(Write),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SkillsView {
    #[default]
    Installed,
    Registry,
    Learned,
}

fn management_path(target: &Selection, suffix: Option<&str>) -> String {
    let base = format!(
        "/v1/workspaces/{}/roots/{}/management",
        api::segment(&target.workspace),
        api::segment(&target.root)
    );
    suffix.map_or_else(|| base.clone(), |suffix| format!("{base}/{suffix}"))
}

impl ManagementWindow {
    fn show_skill_results(&mut self, ui: &mut egui::Ui) {
        let Some(results) = &self.skill_results else {
            return;
        };
        if self.skills_view == SkillsView::Registry {
            let hits = &results["hits"];
            let count = hits.as_array().map_or(0, Vec::len);
            if count == 0 {
                ui.label("No matching skills.");
            } else if let Some(total) = results["total"]
                .as_u64()
                .filter(|total| *total > count as u64)
            {
                ui.weak(format!(
                    "Showing {count} of {total} matches. Refine your search to narrow the results."
                ));
            }
            for hit in items(hits) {
                let (scope, name, version) = (
                    field(hit, "scope"),
                    field(hit, "name"),
                    field(hit, "version"),
                );
                if scope.is_empty() || name.is_empty() || version.is_empty() {
                    continue;
                }
                let package = format!("@{scope}/{name}@{version}");
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&package);
                    if ui.button("Install…").clicked() {
                        self.draft = Some(Draft::new(
                            Tab::Skills,
                            if self.root.is_some() {
                                "project"
                            } else {
                                "user"
                            },
                            "skill_install",
                            &package,
                        ));
                    }
                });
                ui.label(field(hit, "description"));
                if let Some(deprecated) = hit["deprecated"].as_str() {
                    ui.weak(format!("Deprecated · {deprecated}"));
                }
                ui.separator();
            }
        } else {
            if results["skills"].as_array().is_some_and(Vec::is_empty) {
                ui.label("No learned skills in this profile.");
            }
            for skill in items(&results["skills"]) {
                let name = field(skill, "name");
                ui.horizontal_wrapped(|ui| {
                    ui.strong(name).on_hover_text(field(skill, "path"));
                    if ui.button("Forget…").clicked() {
                        self.confirmation = Some(Write {
                            route: "plugin",
                            summary: format!("Forget learned skill · {name}"),
                            trust: "This removes the learned skill from the global OMP profile.",
                            body: json!({"scope":"user","action":"skill_forget","target":name}),
                        });
                    }
                });
                ui.label(field(skill, "description"));
                let origin = &skill["provenance"];
                if origin.is_object() {
                    ui.weak(format!(
                        "Updated {} · {}",
                        field(origin, "updated"),
                        field(origin, "generator")
                    ));
                    for path in items(&origin["projects"])
                        .chain(items(&origin["sessions"]))
                        .filter_map(Value::as_str)
                    {
                        ui.weak(path);
                    }
                } else {
                    ui.weak("No provenance recorded");
                }
                ui.separator();
            }
        }
    }

    fn send(&mut self, worker: &api::Worker, mut operation: Operation) {
        if self.pending.is_some() {
            return;
        }
        let id = Uuid::new_v4();
        let mut query = Vec::new();
        let mut body = None;
        let mut suffix = None;
        match &mut operation {
            Operation::Inspect => {}
            Operation::Skills(q) => {
                suffix = Some("skills");
                if self.root.is_none() {
                    body = Some(json!({"scope":"user","q":q}));
                } else if let Some(q) = q {
                    query.push(("q", q.clone()));
                }
            }
            Operation::Read(draft) if draft.tab == Tab::Plugins => {
                query.extend([
                    ("scope", draft.scope.clone()),
                    ("plugin", draft.key.clone()),
                    ("option", draft.plugin_option.clone()),
                ]);
            }
            Operation::Read(draft) => {
                query.extend([
                    ("scope", draft.scope.clone()),
                    ("kind", draft.kind.clone()),
                    ("name", draft.key.clone()),
                ]);
            }
            Operation::Write(write) => {
                suffix = Some(write.route);
                if write.body["confirmed"] != true {
                    return;
                }
                if let Some(root) = &self.root {
                    query.extend([
                        ("root_path", root.path.clone()),
                        ("root_environment", root.environment.clone()),
                    ]);
                }
                body = Some(write.body.clone());
            }
        }
        self.error = None;
        let request = if self.root.is_none() {
            if let Operation::Read(draft) = &operation {
                if draft.tab == Tab::Plugins {
                    suffix = Some("plugin_option");
                    body = Some(
                        json!({"scope":draft.scope,"name":draft.key,"option":draft.plugin_option}),
                    );
                } else {
                    suffix = Some("read");
                    body = Some(json!({"scope":draft.scope,"kind":draft.kind,"name":draft.key}));
                }
            }
            Request::ProfileSettings {
                route: suffix.unwrap_or("inspect"),
                id,
                executable: self.executable.clone(),
                edit: body,
            }
        } else {
            Request::Http {
                reply: Reply::Management(id),
                path: management_path(&self.target, suffix),
                query,
                body,
            }
        };
        if worker.send.send(request).is_ok() {
            self.pending = Some((id, operation));
        } else {
            self.error = Some("The host connection worker stopped.".into());
        }
    }

    fn apply(&mut self, worker: &api::Worker, id: Uuid, result: Result<Value, String>) {
        if self.pending.as_ref().map(|(pending, _)| *pending) != Some(id) {
            return;
        }
        let (_, operation) = self.pending.take().expect("matching request");
        let result = match (operation, result) {
            (Operation::Inspect, Ok(value)) if value.is_object() => {
                self.snapshot = Some(value);
                Ok(())
            }
            (Operation::Skills(q), Ok(value))
                if value[if q.is_some() { "hits" } else { "skills" }].is_array() =>
            {
                self.skill_results = Some(value);
                Ok(())
            }
            (Operation::Read(mut draft), result) if draft.tab == Tab::Plugins => {
                let result = result.and_then(|option| {
                    let status = match option["source"].as_str() {
                        Some("configured") => "Configured",
                        Some("default") => "Plugin default",
                        Some("unset") => "Unset",
                        _ => return Err("The host returned an invalid plugin option.".into()),
                    };
                    let secret = draft.plugin_schema["secret"] == true || option["secret"] == true;
                    draft.plugin_schema["secret"] = json!(secret);
                    draft.plugin_option_status = Some(status);
                    if !secret {
                        draft.value = match &option["value"] {
                            Value::String(value) => value.clone(),
                            Value::Bool(_) | Value::Number(_) => option["value"].to_string(),
                            _ => String::new(),
                        };
                    }
                    Ok(())
                });
                self.draft = Some(*draft);
                result
            }
            (Operation::Read(mut draft), Ok(value)) => {
                serde_json::from_value::<ResourceText>(value)
                    .map(|resource| {
                        draft.value = resource.content;
                        draft.revision = Some(resource.revision);
                        self.draft = Some(*draft);
                    })
                    .map_err(|_| "The host returned an invalid resource.".into())
            }
            (Operation::Write(mut write), Ok(value)) if value["script_review"].is_object() => {
                serde_json::from_value::<omp_gui::SkillScriptReview>(value["script_review"].clone())
                    .map(|review| {
                        write.body["approval"] = json!(review.approval);
                        self.confirmation = Some(write);
                        self.script_review = Some(review);
                    })
                    .map_err(|_| "OMP returned an invalid skill script review.".into())
            }
            (Operation::Write(write), Ok(value)) if value["ok"] == true => {
                self.load_skills |= write.body["action"] == "skill_forget";
                if let Some(key) = write.body["key"].as_str() {
                    self.inputs
                        .remove(&(write.body["scope"] == "project", key.to_owned()));
                }
                self.draft = None;
                self.notice = Some("Saved. Refreshing OMP inventory…");
                self.send(worker, Operation::Inspect);
                Ok(())
            }
            (Operation::Write(_), Err(error)) => Err(format!(
                "{error} If the connection was interrupted, refresh and check the result before retrying."
            )),
            (_, Err(error)) => Err(error),
            _ => Err("The host returned an invalid management response.".into()),
        };
        if let Err(error) = result {
            self.error = Some(error);
        } else if self.pending.is_none() && self.notice.is_some() {
            self.notice = Some("Change applied.");
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, worker: &api::Worker) {
        let ctx = ui.ctx().clone();
        let mut next = None;
        let busy = self.pending.is_some();
        if let Some(path) = self
            .snapshot
            .as_ref()
            .and_then(|s| s["config_path"].as_str())
        {
            ui.weak(path);
        } else {
            ui.weak(&self.root_label);
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy && self.draft.is_none(), |ui| {
                if ui
                    .add(egui::Button::new("Refresh").frame_when_inactive(false))
                    .clicked()
                {
                    self.notice = None;
                    next = Some(Operation::Inspect);
                }
            });
        });
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(match self.pending.as_ref().map(|(_, op)| op) {
                    Some(Operation::Write(_)) => "Applying change…",
                    Some(Operation::Read(draft)) if draft.tab == Tab::Plugins => {
                        "Reading plugin option…"
                    }
                    Some(Operation::Read(_)) => "Reading resource…",
                    Some(Operation::Skills(Some(_))) => "Searching the skill registry…",
                    Some(Operation::Skills(None)) => "Loading learned skills…",
                    _ => "Loading OMP inventory…",
                });
            });
        } else if let Some(notice) = self.notice {
            ui.label(notice);
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        let scoped = matches!(self.tab, Tab::Settings | Tab::Roles);
        if scoped && self.draft.is_none() {
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Edit scope");
                    ui.selectable_value(&mut self.project_scope, false, "Global");
                    ui.add_enabled_ui(self.root.is_some(), |ui| {
                        ui.selectable_value(&mut self.project_scope, true, "Project")
                    })
                    .response
                    .on_disabled_hover_text("Select a checkout to configure project overrides");
                })
            });
            ui.weak(if self.project_scope {
                "Overrides for this checkout. Remove an override to inherit again."
            } else {
                "Defaults for this OMP profile across projects."
            });
        }
        if self.tab == Tab::Skills && self.draft.is_none() {
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal(|ui| {
                    let previous = self.skills_view;
                    ui.selectable_value(&mut self.skills_view, SkillsView::Installed, "Installed");
                    ui.selectable_value(&mut self.skills_view, SkillsView::Registry, "Registry");
                    ui.selectable_value(&mut self.skills_view, SkillsView::Learned, "Learned");
                    if self.skills_view != previous {
                        self.skill_results = None;
                        self.error = None;
                        self.load_skills = self.skills_view == SkillsView::Learned;
                    }
                });
                if self.skills_view == SkillsView::Registry {
                    ui.horizontal_wrapped(|ui| {
                        let query = ui.add(
                            TextEdit::singleline(&mut self.skill_query)
                                .hint_text("Search the skill registry"),
                        );
                        let has_query = !self.skill_query.trim().is_empty();
                        let search =
                            ui.add_enabled(has_query, egui::Button::new("Search registry"));
                        self.load_skills |= search.clicked()
                            || (has_query
                                && query.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                    });
                }
            });
            if !busy && self.load_skills {
                self.load_skills = false;
                self.skill_results = None;
                next = match self.skills_view {
                    SkillsView::Registry => Some(Operation::Skills(Some(self.skill_query.clone()))),
                    SkillsView::Learned => Some(Operation::Skills(None)),
                    SkillsView::Installed => None,
                };
            }
        }
        let browsing_skills = self.tab == Tab::Skills && self.skills_view != SkillsView::Installed;
        if self.snapshot.is_some() && self.draft.is_none() && !browsing_skills {
            if self.tab == Tab::Plugins {
                ui.horizontal(|ui| {
                    let previous = self.browse_marketplaces;
                    ui.selectable_value(&mut self.browse_marketplaces, false, "Installed");
                    ui.selectable_value(&mut self.browse_marketplaces, true, "Marketplaces");
                    if previous != self.browse_marketplaces {
                        self.search.clear();
                    }
                });
            }
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .desired_width(ui.available_width())
                    .hint_text(format!("Search {}", self.tab.label().to_lowercase())),
            );
        }
        ScrollArea::vertical()
            .max_height(ui.available_height())
            .id_salt((self.tab.label(), self.draft.is_some()))
            .show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if let Some(draft) = &mut self.draft {
                        match edit(ui, draft, self.root.is_some()) {
                            Some(Edit::Review(remove)) => match draft.review(remove) {
                                Ok(write) => {
                                    self.error = None;
                                    self.confirmation = Some(write);
                                }
                                Err(error) => self.error = Some(error.into()),
                            },
                            Some(Edit::Cancel) => {
                                self.draft = None;
                                self.error = None;
                            }
                            None => {}
                        }
                    } else if browsing_skills {
                        self.show_skill_results(ui);
                    } else if let Some(snapshot) = &self.snapshot {
                        for warning in items(&snapshot["warnings"]).filter_map(Value::as_str) {
                            ui.label(warning);
                        }
                        if self.tab == Tab::Settings {
                            match settings_fields(
                                ui,
                                snapshot,
                                &self.search,
                                self.project_scope,
                                &mut self.inputs,
                                &mut self.category,
                            ) {
                                Ok(Some(write)) => self.confirmation = Some(write),
                                Err(error) => self.error = Some(error.into()),
                                _ => {}
                            }
                        } else if let Some((draft, read)) = inventory(
                            ui,
                            snapshot,
                            self.tab,
                            &self.search,
                            self.project_scope,
                            self.browse_marketplaces,
                            self.root.is_some(),
                        ) {
                            self.notice = None;
                            self.error = None;
                            let mut draft = draft;
                            if self.root.is_none() {
                                draft.scope = "user".into();
                            }
                            if read {
                                next = Some(Operation::Read(Box::new(draft)));
                            } else {
                                self.draft = Some(draft);
                            }
                        }
                    }
                });
            });
        if let Some(write) = &self.confirmation {
            let modal =
                egui::Modal::new(egui::Id::unique("omp-management-confirm")).show(&ctx, |ui| {
                    ui.set_width(440.0_f32.min(ctx.content_rect().width() - 40.0));
                    let review = self.script_review.as_ref();
                    ui.heading(if review.is_some() {
                        "Review skill scripts"
                    } else {
                        "Confirm OMP change"
                    });
                    ui.label(&write.summary);
                    ui.label(&self.root_label);
                    if let Some(review) = review {
                        ui.label(format!("{}@{}", review.id, review.version));
                        ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                            for file in &review.files {
                                ui.monospace(if file.executable {
                                    format!("{} (executable)", file.path)
                                } else {
                                    file.path.clone()
                                });
                            }
                        });
                    } else {
                        ui.label(write.trust);
                    }
                    ui.horizontal(|ui| {
                        let cancel = ui.button("Cancel").clicked();
                        let confirm = ui
                            .button(if review.is_some() {
                                "Approve scripts and apply"
                            } else {
                                "Confirm and apply"
                            })
                            .clicked();
                        (cancel, confirm)
                    })
                    .inner
                });
            if modal.inner.1 {
                self.script_review = None;
                let mut write = self.confirmation.take().expect("visible confirmation");
                write.confirm();
                next = Some(Operation::Write(write));
            } else if modal.inner.0 || modal.should_close() {
                self.confirmation = None;
                self.script_review = None;
            }
        }
        if let Some(operation) = next {
            self.send(worker, operation);
        }
    }
}

impl Desktop {
    pub(super) fn open_management_command(&mut self, command: &str, args: &str) -> bool {
        let tab = match (command, args) {
            ("/settings", "") => Tab::Settings,
            ("/setup" | "/providers", "" | "providers") => Tab::Providers,
            ("/plugin" | "/plugins", "" | "list") => Tab::Plugins,
            ("/skills", _)
                if matches!(args, "" | "installed" | "learned") || args.starts_with("search ") =>
            {
                Tab::Skills
            }
            _ => return false,
        };
        self.open_management();
        if self.management.tab != tab {
            self.management.search.clear();
            self.management.tab = tab;
        }
        if tab == Tab::Skills {
            self.management.skill_results = None;
            self.management.load_skills = true;
            self.management.skills_view = if let Some(query) = args.strip_prefix("search ") {
                self.management.skill_query = query.trim().into();
                SkillsView::Registry
            } else if args == "learned" {
                SkillsView::Learned
            } else {
                SkillsView::Installed
            };
        }
        true
    }

    pub(super) fn open_management(&mut self) {
        self.settings = Some(super::view::SettingsPage::Omp);
        let target = &self.local.view.selected;
        if self.management.open && self.management.target == *target {
            return;
        }
        let root = self.connected_management_root().cloned();
        let root_label = root.as_ref().map_or_else(
            || "Windows OMP profile".to_owned(),
            |root| format!("{} · {}", root.environment, root.path),
        );
        self.management = ManagementWindow {
            target: target.clone(),
            root,
            root_label,
            executable: self.hello.as_ref().and_then(|h| {
                (h.engine.version.as_deref() == Some(omp_gui::install::PINNED_VERSION)
                    && h.engine.error.is_none())
                .then(|| h.engine.path.as_ref().map(std::path::PathBuf::from))
                .flatten()
            }),
            open: true,
            ..ManagementWindow::default()
        };
        self.management.send(&self.worker, Operation::Inspect);
    }

    fn connected_management_root(&self) -> Option<&api::Root> {
        self.selected_root()
            .filter(|_| self.hello.is_some() && !self.connecting)
    }

    pub(super) fn validate_management_target(&mut self) {
        if !self.management.open {
            return;
        }
        if self.management.target != self.local.view.selected
            || self
                .connected_management_root()
                .map(|r| (&r.path, &r.environment))
                != self
                    .management
                    .root
                    .as_ref()
                    .map(|r| (&r.path, &r.environment))
        {
            self.management = ManagementWindow::default();
        }
    }

    pub(super) fn settings_navigation(&mut self, ui: &mut egui::Ui) {
        let active = self.settings == Some(super::view::SettingsPage::Omp);
        for tab in Tab::ALL {
            let name = if tab == Tab::Settings {
                "OMP configuration"
            } else {
                tab.label()
            };
            ui.add_enabled_ui(
                self.management.draft.is_none() || self.management.tab == tab,
                |ui| {
                    if super::view::flat_row(ui, active && self.management.tab == tab, name)
                        .clicked()
                    {
                        self.open_management();
                        if self.management.tab != tab {
                            self.management.search.clear();
                        }
                        self.management.tab = tab;
                    }
                },
            );
        }
    }

    pub(super) fn management_title(&self) -> &str {
        if self.management.tab == Tab::Settings {
            "OMP configuration"
        } else {
            self.management.tab.label()
        }
    }

    pub(super) fn management_page(&mut self, ui: &mut egui::Ui) {
        if !self.management.open {
            self.open_management();
        }
        let provider_location = self
            .connected_management_root()
            .map(|root| format!("{} · {}", root.environment, root.path))
            .or_else(|| {
                self.profile_provider_scope(&self.local.view.selected)
                    .then(|| "Windows OMP profile".to_owned())
            });
        if self.management.tab == Tab::Providers
            && let Some(location) = provider_location
        {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Sign in to a provider…")
                    .on_hover_text(&location)
                    .clicked()
                {
                    self.provider_login();
                }
                if ui
                    .button("Models and connection test…")
                    .on_hover_text(location)
                    .clicked()
                {
                    self.open_providers();
                }
            });
        }
        self.management.show(ui, &self.worker);
    }

    pub(super) fn apply_management(&mut self, id: Uuid, result: Result<Value, String>) {
        self.management.apply(&self.worker, id, result);
    }
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn entries(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn label<'a>(options: &'a [(&str, &str)], key: &'a str) -> &'a str {
    options
        .iter()
        .find(|(value, _)| *value == key)
        .map_or(key, |(_, label)| *label)
}

fn select(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[(&str, &str)]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(options, value))
        .show_ui(ui, |ui| {
            for (key, label) in options {
                ui.selectable_value(value, (*key).to_owned(), *label);
            }
        });
}

enum Edit {
    Review(bool),
    Cancel,
}

fn edit(ui: &mut egui::Ui, draft: &mut Draft, has_project: bool) -> Option<Edit> {
    let existing_resource = draft.revision.is_some();
    let declared_option = !draft.plugin_schema.is_null();
    ui.heading(draft.tab.label());
    let policy = matches!(draft.kind.as_str(), "mcp_enabled" | "mcp_disabled");
    ui.horizontal_wrapped(|ui| {
        ui.label(
            if declared_option
                && draft
                    .key
                    .rsplit_once('@')
                    .is_some_and(|(name, _)| !name.is_empty())
            {
                "Installation scope"
            } else {
                "Scope"
            },
        );
        if !has_project
            || draft.tab == Tab::Providers
            || existing_resource
            || declared_option
            || policy
            || matches!(draft.tab, Tab::Settings | Tab::Roles)
        {
            ui.label(label(SCOPES, &draft.scope));
        } else {
            select(ui, "omp-scope", &mut draft.scope, SCOPES);
        }
        match draft.tab {
            Tab::Skills if draft.kind.starts_with("skill_") => {
                select(ui, "skill-action", &mut draft.kind, SKILL_ACTIONS)
            }
            Tab::Resources if !existing_resource => {
                select(ui, "omp-resource-kind", &mut draft.kind, RESOURCE_KINDS);
            }
            Tab::Resources | Tab::Skills => {
                ui.label(label(RESOURCE_KINDS, &draft.kind));
            }
            Tab::Plugins if declared_option => select(
                ui,
                "omp-plugin-action",
                &mut draft.kind,
                &[
                    ("config_set", "Set option"),
                    ("config_delete", "Reset option"),
                ],
            ),
            Tab::Plugins => select(ui, "omp-plugin-action", &mut draft.kind, PLUGIN_ACTIONS),
            Tab::Mcp => {
                let previous = draft.kind.clone();
                select(ui, "omp-mcp-kind", &mut draft.kind, MCP_KINDS);
                if draft.kind != previous {
                    draft.value.clear();
                }
                if draft.kind != "mcp" {
                    draft.scope = "user".into();
                }
            }
            _ => {}
        }
    });
    let key_label = match draft.tab {
        Tab::Settings => "Setting key",
        Tab::Roles => "Role name",
        Tab::Mcp => "Server name",
        Tab::Skills if draft.kind.starts_with("skill_") => "Package",
        Tab::Skills | Tab::Resources => "Resource name",
        Tab::Providers => "Provider ID",
        Tab::Plugins => "Target",
    };
    ui.label(key_label);
    if existing_resource || declared_option || draft.provider_details.is_some() {
        ui.monospace(&draft.key);
    } else {
        ui.add(TextEdit::singleline(&mut draft.key).desired_width(f32::INFINITY));
    }
    let policy = matches!(draft.kind.as_str(), "mcp_enabled" | "mcp_disabled");
    match draft.tab {
        Tab::Settings => unreachable!("settings use inline fields"),
        Tab::Roles => {
            ui.label("New model selector");
            ui.add(
                TextEdit::singleline(&mut draft.value)
                    .desired_width(f32::INFINITY)
                    .hint_text("provider/model, provider/model:high, or @role"),
            );
        }
        Tab::Providers => {
            let details = draft.provider_details.as_ref().unwrap_or(&Value::Null);
            let endpoint_hint = details["endpoint_origin"].as_str().unwrap_or_else(|| {
                if details["endpoint_configured"] == true {
                    "Configured endpoint · enter replacement"
                } else {
                    "https://example.com/v1"
                }
            });
            let [endpoint, protocol, api_key] = &mut draft.provider_fields;
            ui.label("Base URL");
            ui.add(
                TextEdit::singleline(endpoint)
                    .desired_width(f32::INFINITY)
                    .hint_text(endpoint_hint),
            );
            if details["endpoint_origin"].is_string() {
                ui.weak("The endpoint preview shows its origin. Enter the full URL to replace it.");
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("API protocol");
                let keep = format!(
                    "Keep · {}",
                    details["api"].as_str().unwrap_or("Provider default")
                );
                let mut choices = vec![("", keep.as_str())];
                choices.extend(PROVIDER_PROTOCOLS.iter().map(|api| (*api, *api)));
                select(ui, "provider-protocol", protocol, &choices);
            });
            ui.label("API key or environment variable");
            ui.add(
                TextEdit::singleline(api_key)
                    .desired_width(f32::INFINITY)
                    .password(true)
                    .hint_text(if details["api_key_configured"] == true {
                        "Configured · enter replacement"
                    } else {
                        "MY_API_KEY"
                    }),
            );
            let defaults = [("true", "On"), ("false", "Off")];
            let auth = [("apiKey", "API key"), ("oauth", "OAuth"), ("none", "None")];
            for ((key, label, options), value) in [
                ("auth", "Authentication", auth.as_slice()),
                (
                    "auth_header",
                    "Send authentication header",
                    defaults.as_slice(),
                ),
                (
                    "disable_strict_tools",
                    "Disable strict tool schemas",
                    defaults.as_slice(),
                ),
            ]
            .into_iter()
            .zip(&mut draft.provider_options)
            {
                let current = if let Some(on) = details[key].as_bool() {
                    if on { "On" } else { "Off" }
                } else {
                    match details[key].as_str() {
                        Some("apiKey") => "API key",
                        Some("oauth") => "OAuth",
                        Some("none") => "None",
                        _ => "Provider default",
                    }
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    let keep = format!("Keep · {current}");
                    let mut choices = vec![("", keep.as_str())];
                    choices.extend_from_slice(options);
                    select(ui, key, value, &choices);
                });
            }
            if let Some(discovery) = details["discovery"].as_str() {
                ui.label(format!("Model discovery · {discovery}"));
            }
            let models: Vec<_> = items(&details["model_ids"])
                .filter_map(Value::as_str)
                .collect();
            if !models.is_empty() {
                ui.weak(format!("Configured models · {}", models.join(", ")));
            }
            egui::CollapsingHeader::new("Additional fields (JSON)").show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft.value)
                        .code_editor()
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .hint_text(r#"{"models":[{"id":"model-id","name":"Model"}]}"#),
                );
                ui.weak("Omit a field to keep its value. Use null to clear it.");
            });
        }
        Tab::Mcp if !policy => {
            ui.label("JSON patch. Omitted fields are kept. Set a field to null to clear it.");
            ui.label("Use type stdio with command and args, or http/sse with url. Supply env or headers only when replacing that whole map.");
            ui.add(
                TextEdit::multiline(&mut draft.value)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .code_editor()
                    .hint_text(r#"{"type":"stdio","command":"program","args":[]}"#),
            );
        }
        Tab::Mcp => {
            ui.label(if draft.kind == "mcp_enabled" {
                "The user allow list can force-enable a server. The deny list takes precedence."
            } else {
                "The user deny list suppresses this server across discovery sources."
            });
        }
        Tab::Skills if draft.kind.starts_with("skill_") => {
            ui.weak("Enter a registry package such as @owner/skill or a versioned spec.");
        }
        Tab::Resources | Tab::Skills => {
            if !existing_resource {
                ui.label(match draft.kind.as_str() {
                    "skill" => "Use a directory name. OMP stores it as SKILL.md with name and description frontmatter.",
                    "agent" => "Use a .md filename with name and description frontmatter.",
                    "extension" | "hook_pre" | "hook_post" => "Use a .ts or .js filename.",
                    "rule" => "Use a .md or .mdc filename.",
                    "context" => "Use AGENTS.md.",
                    "system_prompt" => "Use SYSTEM.md.",
                    "system_template" => "Use SYSTEM_TEMPLATE.md.",
                    "sticky_rules" => "Use RULES.md.",
                    _ => "Use a .md filename.",
                });
            }
            ui.add(
                TextEdit::multiline(&mut draft.value)
                    .desired_rows(14)
                    .desired_width(f32::INFINITY)
                    .code_editor(),
            );
        }
        Tab::Plugins => {
            if draft.kind.starts_with("feature_") || draft.kind.starts_with("config_") {
                if draft.kind.starts_with("feature_") {
                    draft.scope = "user".into();
                }
                ui.label(if draft.kind.starts_with("feature_") {
                    "Feature"
                } else {
                    "Option key"
                });
                if declared_option {
                    ui.monospace(&draft.plugin_option);
                    if let Some(status) = draft.plugin_option_status {
                        ui.weak(status);
                    }
                    if has_project {
                        ui.weak("Shows the effective value in this checkout. Edits apply to the global profile.");
                    }
                } else {
                    ui.text_edit_singleline(&mut draft.plugin_option);
                }
                if draft.kind == "config_set" {
                    ui.label("Value");
                    let ty = field(&draft.plugin_schema, "type");
                    if matches!(ty, "boolean" | "enum") && draft.plugin_schema["secret"] != true {
                        let options = if ty == "boolean" {
                            vec![("true", "On"), ("false", "Off")]
                        } else {
                            items(&draft.plugin_schema["values"])
                                .filter_map(Value::as_str)
                                .map(|value| (value, value))
                                .collect()
                        };
                        egui::ComboBox::from_id_salt("plugin-option-value")
                            .selected_text(if draft.value.is_empty() {
                                "Select value…"
                            } else {
                                label(&options, &draft.value)
                            })
                            .show_ui(ui, |ui| {
                                for (value, name) in options {
                                    ui.selectable_value(&mut draft.value, value.to_owned(), name);
                                }
                            });
                    } else {
                        ui.add(TextEdit::singleline(&mut draft.value).password(
                            draft.plugin_schema.is_null() || draft.plugin_schema["secret"] == true,
                        ));
                    }
                }
            }
            if !declared_option {
                ui.label(match draft.kind.as_str() {
                    "link" => "Enter a local plugin path. Links use User scope.",
                    "marketplace_add" => "Enter a marketplace source or local path. Marketplaces use User scope.",
                    "marketplace_remove" | "marketplace_update" => "Enter the configured marketplace name. Marketplaces use User scope.",
                    _ => "Enter a package name or name@marketplace. Project scope requires name@marketplace.",
                });
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        let save = ui
            .button(if draft.tab == Tab::Plugins || policy {
                "Review action"
            } else {
                "Review save"
            })
            .clicked();
        let remove = (existing_resource
            || !matches!(draft.tab, Tab::Skills | Tab::Resources | Tab::Plugins))
            && ui
                .button(
                    if matches!(draft.tab, Tab::Settings | Tab::Roles) && draft.scope == "project" {
                        "Remove project override"
                    } else {
                        "Review removal"
                    },
                )
                .clicked();
        let cancel = ui.button("Cancel").clicked();
        if save {
            Some(Edit::Review(false))
        } else if remove {
            Some(Edit::Review(true))
        } else if cancel {
            Some(Edit::Cancel)
        } else {
            None
        }
    })
    .inner
}

fn settings_fields(
    ui: &mut egui::Ui,
    data: &Value,
    search: &str,
    project: bool,
    inputs: &mut std::collections::HashMap<(bool, String), String>,
    category: &mut String,
) -> Result<Option<Write>, &'static str> {
    static ENUMS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("omp-enums.json")).expect("pinned OMP enum catalog")
    });
    let settings = &data["settings"];
    let scope = if project { "project" } else { "user" };
    let terms = search.to_lowercase();
    let group = |key: &str| {
        key.split_once('.')
            .map_or("General".to_owned(), |(name, _)| name.to_owned())
    };
    if search.trim().is_empty() {
        let categories = entries(&settings["effective"])
            .map(|(key, _)| group(key))
            .collect::<std::collections::BTreeSet<_>>();
        egui::ComboBox::from_id_salt("settings-category")
            .selected_text(if category.is_empty() {
                "All categories"
            } else {
                category.as_str()
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(category, String::new(), "All categories");
                for name in categories {
                    ui.selectable_value(category, name.clone(), name);
                }
            });
    }
    let rows: Vec<_> = entries(&settings["effective"])
        .filter(|(key, meta)| {
            if *key == "modelRoles"
                || (search.trim().is_empty() && !category.is_empty() && group(key) != *category)
            {
                return false;
            }
            let text = format!(
                "{} {} {}",
                key,
                field(meta, "label"),
                field(meta, "description")
            )
            .to_lowercase();
            terms.split_whitespace().all(|term| text.contains(term))
        })
        .collect();
    ui.weak(format!("{} settings", rows.len()));
    let mut result = Ok(None);
    for (key, meta) in rows {
        ui.push_id((scope, key), |ui| {
            let layer = settings[scope].get(key);
            let inherited = project && layer.is_none();
            let effective = if !project && settings["project"].get(key).is_some() {
                layer.or_else(|| settings["global_effective"].get(key))
            } else {
                layer.or(Some(meta))
            };
            let redacted = effective.is_some_and(|entry| entry["redacted"] == true);
            let value = effective
                .filter(|v| v["redacted"] != true)
                .and_then(|v| v.get("value"));
            let mut action = None;
            ui.separator();
            let title = meta["label"].as_str().unwrap_or(key);
            let choices = meta["choices"].as_array().or_else(|| ENUMS[key].as_array());
            ui.horizontal_wrapped(|ui| {
                ui.strong(title).on_hover_text(key);
                let ty = field(meta, "type");
                match ty {
                    "boolean" => {
                        for (on, name) in [(true, "On"), (false, "Off")] {
                            if ui
                                .radio(value.and_then(Value::as_bool) == Some(on), name)
                                .clicked()
                            {
                                action = Some(Some(json!(on)));
                            }
                        }
                    }
                    "enum" if let Some(choices) = choices => {
                        egui::ComboBox::from_id_salt("value")
                            .selected_text(value.and_then(Value::as_str).unwrap_or("Select..."))
                            .show_ui(ui, |ui| {
                                for option in choices.iter().filter_map(Value::as_str) {
                                    if ui
                                        .selectable_label(
                                            value.and_then(Value::as_str) == Some(option),
                                            option,
                                        )
                                        .clicked()
                                    {
                                        action = Some(Some(json!(option)));
                                    }
                                }
                            });
                    }
                    _ => {
                        let id = (project, key.clone());
                        let initial = value
                            .filter(|v| !v.is_null())
                            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                            .unwrap_or_default();
                        let mut text = inputs.get(&id).cloned().unwrap_or_else(|| initial.clone());
                        let structured = matches!(ty, "record" | "array");
                        let widget = if structured {
                            TextEdit::multiline(&mut text).desired_rows(1)
                        } else {
                            TextEdit::singleline(&mut text).password(
                                redacted
                                    || matches!(
                                        key.as_str(),
                                        "searxng.token"
                                            | "searxng.basicPassword"
                                            | "hindsight.apiToken"
                                            | "live.apiKey"
                                            | "mnemopi.embeddingApiKey"
                                            | "mnemopi.llmApiKey"
                                            | "dev.autoqaPush.token"
                                            | "auth.broker.token"
                                            | "images.urls.credentials"
                                    ),
                            )
                        };
                        if ui
                            .add(widget.desired_width(200.0).hint_text(if redacted {
                                "Configured · enter replacement"
                            } else if structured {
                                "JSON value"
                            } else {
                                ty
                            }))
                            .changed()
                        {
                            if text == initial {
                                inputs.remove(&id);
                            } else {
                                inputs.insert(id.clone(), text.clone());
                            }
                        }
                        if ui
                            .add_enabled(inputs.contains_key(&id), egui::Button::new("Save"))
                            .clicked()
                        {
                            match ty {
                                "enum" | "string" => action = Some(Some(json!(text))),
                                _ => match serde_json::from_str(&text) {
                                    Ok(v) if v != Value::Null => action = Some(Some(v)),
                                    _ => result = Err("Enter a valid non-null JSON value."),
                                },
                            }
                        }
                    }
                }
                if layer.is_some()
                    && ui
                        .small_button(if project {
                            "Remove project override"
                        } else {
                            "Reset"
                        })
                        .clicked()
                {
                    action = Some(None);
                }
                if inherited {
                    ui.weak("Inherited");
                }
            });
            if !field(meta, "description").is_empty() {
                ui.weak(field(meta, "description"));
            }
            if let Some(value) = action {
                let mut draft = Draft::new(Tab::Settings, scope, "setting", key);
                let remove = value.is_none();
                if let Some(value) = value {
                    draft.value = value.to_string();
                }
                result = draft.review(remove).map(Some);
            }
        });
    }
    result
}

fn inventory(
    ui: &mut egui::Ui,
    data: &Value,
    tab: Tab,
    search: &str,
    project_scope: bool,
    browse_marketplaces: bool,
    has_project: bool,
) -> Option<(Draft, bool)> {
    let edit_scope = if project_scope { "project" } else { "user" };
    let terms = search.to_lowercase();
    let mut matched = 0;
    let mut chosen = None;
    let (button, kind) = match tab {
        Tab::Settings => unreachable!("settings use inline fields"),
        Tab::Roles => ("Set role", "role"),
        Tab::Mcp => ("Configure MCP", "mcp"),
        Tab::Skills => ("New skill", "skill"),
        Tab::Providers => ("Add provider", "provider"),
        Tab::Resources => ("New resource", "agent"),
        Tab::Plugins => ("Install plugin…", "install"),
    };
    ui.horizontal_wrapped(|ui| {
        let scope = if matches!(tab, Tab::Settings | Tab::Roles) {
            edit_scope
        } else if matches!(tab, Tab::Providers | Tab::Plugins) {
            "user"
        } else {
            "project"
        };
        if ui.button(button).clicked() {
            chosen = Some((Draft::new(tab, scope, kind, ""), false));
        }
        if tab == Tab::Skills && ui.button("Install skill package…").clicked() {
            chosen = Some((Draft::new(tab, edit_scope, "skill_install", ""), false));
        }
        if tab == Tab::Plugins && ui.button("Add marketplace…").clicked() {
            chosen = Some((Draft::new(tab, "user", "marketplace_add", ""), false));
        }
    });
    let mut row = |name: &str, detail: &str, draft: Option<Draft>| {
        let searchable = format!("{name} {detail}").to_lowercase();
        if !terms
            .split_whitespace()
            .all(|term| searchable.contains(term))
        {
            return;
        }
        matched += 1;
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(name);
            if let Some(draft) = draft {
                let read =
                    matches!(draft.tab, Tab::Skills | Tab::Resources) || draft.kind == "config_set";
                if ui
                    .small_button(if draft.kind == "config_set" {
                        "Edit option"
                    } else if tab == Tab::Plugins {
                        label(PLUGIN_ACTIONS, &draft.kind)
                    } else {
                        "Edit"
                    })
                    .clicked()
                {
                    chosen = Some((draft, read));
                }
            }
        });
        if !detail.is_empty() {
            ui.weak(detail);
        }
    };
    match tab {
        Tab::Settings => unreachable!("settings render their own controls"),
        Tab::Providers => {
            for name in items(&data["providers"]).filter_map(Value::as_str) {
                let details = &data["provider_details"][name];
                let summary = [details["api"].as_str(), details["endpoint_origin"].as_str()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let mut draft = Draft::new(tab, "user", kind, name);
                draft.provider_details = Some(details.clone());
                row(name, &summary, Some(draft));
            }
        }
        Tab::Roles => {
            let roles = |scope: &str| &data["settings"][scope]["modelRoles"]["value"];
            let mut names = std::collections::BTreeSet::from_iter(ROLES.iter().copied());
            for scope in ["effective", "user", "project"] {
                names.extend(entries(roles(scope)).map(|(key, _)| key.as_str()));
            }
            for name in names {
                let scopes = [("project", "Project"), ("user", "Global")]
                    .into_iter()
                    .filter_map(|(scope, label)| roles(scope).get(name).map(|_| label))
                    .collect::<Vec<_>>();
                let detail = if scopes.is_empty() {
                    if roles("effective").get(name).is_some() {
                        "Configured".into()
                    } else {
                        "No explicit assignment".into()
                    }
                } else {
                    format!("Configured in {}", scopes.join(", "))
                };
                row(name, &detail, Some(Draft::new(tab, edit_scope, kind, name)));
            }
        }
        Tab::Mcp => {
            for source in items(&data["mcp"]) {
                let scope = field(source, "scope");
                let path = field(source, "path");
                let editable = source["editable"] == true;
                for server in items(&source["servers"]) {
                    let name = field(server, "name");
                    let detail = format!(
                        "{} · {} · {} · {}",
                        label(SCOPES, scope),
                        field(server, "transport"),
                        enabled(&server["enabled"]),
                        path
                    );
                    row(
                        name,
                        &detail,
                        editable.then(|| Draft::new(tab, scope, kind, name)),
                    );
                }
                for (field, kind) in [
                    ("disabled_servers", "mcp_disabled"),
                    ("enabled_servers", "mcp_enabled"),
                ] {
                    for name in items(&source[field]).filter_map(Value::as_str) {
                        let detail = format!(
                            "{} · {} · {path}",
                            label(SCOPES, scope),
                            label(MCP_KINDS, kind)
                        );
                        row(
                            name,
                            &detail,
                            (editable && scope == "user")
                                .then(|| Draft::new(tab, scope, kind, name)),
                        );
                    }
                }
            }
        }
        Tab::Resources | Tab::Skills => {
            for resource in items(&data["resources"]) {
                let scope = field(resource, "scope");
                let kind = field(resource, "kind");
                if (tab == Tab::Skills) != (kind == "skill") {
                    continue;
                }
                let name = field(resource, "name");
                let detail = format!(
                    "{} · {} · {}",
                    label(SCOPES, scope),
                    label(RESOURCE_KINDS, kind),
                    field(resource, "path")
                );
                row(
                    name,
                    &detail,
                    (resource["editable"] == true).then(|| Draft::new(tab, scope, kind, name)),
                );
            }
            for skill in items(&data["skills"]["skills"]).filter(|_| tab == Tab::Skills) {
                let name = field(skill, "name");
                let path = field(skill, "path");
                if !name.is_empty()
                    && !items(&data["resources"]).any(|resource| {
                        resource["kind"] == "skill"
                            && ((!path.is_empty() && resource["path"] == path)
                                || (path.is_empty() && resource["name"] == name))
                    })
                {
                    row(name, &format!("Effective skill · {path}"), None);
                }
            }
        }
        Tab::Plugins if browse_marketplaces => {
            if data["marketplace_catalogs"].is_null() {
                row(
                    "Catalog data unavailable. Use the bundled OMP companion engine to browse.",
                    "",
                    None,
                );
            }
            for catalog in items(&data["marketplace_catalogs"]) {
                let name = field(catalog, "name");
                let description = catalog["error"]
                    .as_str()
                    .unwrap_or("Configured marketplace");
                row(
                    name,
                    description,
                    Some(Draft::new(tab, "user", "marketplace_update", name)),
                );
                for plugin in items(&catalog["plugins"]) {
                    let id = format!("{}@{name}", field(plugin, "name"));
                    let installed = |scope| {
                        items(&data["plugins"]["marketplace"])
                            .any(|entry| entry["id"] == id && entry["scope"] == scope)
                    };
                    let global = installed("user");
                    let project = installed("project");
                    let status = match (global, project) {
                        (true, true) => "Installed globally and in this project",
                        (true, false) => "Installed globally",
                        (false, true) => "Installed in this project",
                        (false, false) => "",
                    };
                    let detail = [
                        field(plugin, "version"),
                        field(plugin, "description"),
                        status,
                    ]
                    .into_iter()
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                    let draft = if !global {
                        Some(Draft::new(tab, "user", "install", &id))
                    } else if has_project && !project {
                        Some(Draft::new(tab, "project", "install", &id))
                    } else {
                        None
                    };
                    row(&id, &detail, draft);
                }
            }
        }
        Tab::Plugins => {
            let option_rows = |row: &mut dyn FnMut(&str, &str, Option<Draft>),
                               settings: &Value,
                               target: &str,
                               scope: &str,
                               title: &str| {
                for (option, schema) in entries(settings) {
                    let mut draft = Draft::new(tab, scope, "config_set", target);
                    draft.plugin_option = option.clone();
                    draft.plugin_schema = json!({
                        "type": schema["type"], "values": schema["values"], "secret": schema["secret"]
                    });
                    row(
                        &format!("{title} · {option}"),
                        &format!(
                            "{} · {}",
                            field(schema, "type"),
                            field(schema, "description")
                        ),
                        Some(draft),
                    );
                }
            };
            for plugin in items(&data["plugins"]["npm"]) {
                let name = field(plugin, "name");
                let detail = format!(
                    "Global · npm · {} · {}  {}",
                    field(plugin, "version"),
                    enabled(&plugin["enabled"]),
                    field(&plugin["manifest"], "description"),
                );
                row(
                    name,
                    &detail,
                    Some(Draft::new(
                        tab,
                        "user",
                        plugin_toggle(&plugin["enabled"]),
                        name,
                    )),
                );
                for (feature, schema) in entries(&plugin["manifest"]["features"]) {
                    let active = plugin["enabledFeatures"].as_array().map_or_else(
                        || schema["default"] == true,
                        |features| features.iter().any(|value| value == feature),
                    );
                    let mut draft = Draft::new(
                        tab,
                        "user",
                        if active {
                            "feature_disable"
                        } else {
                            "feature_enable"
                        },
                        name,
                    );
                    draft.plugin_option = feature.clone();
                    row(
                        &format!("{name} · {feature}"),
                        &format!(
                            "Feature · {} · {}",
                            if active { "Enabled" } else { "Disabled" },
                            field(schema, "description")
                        ),
                        Some(draft),
                    );
                }
                option_rows(
                    &mut row,
                    &plugin["manifest"]["settings"],
                    name,
                    "user",
                    name,
                );
            }
            for plugin in items(&data["plugins"]["marketplace"]) {
                let id = field(plugin, "id");
                let scope = field(plugin, "scope");
                let entry = &plugin["entries"][0];
                let active = entry["enabled"].as_bool().unwrap_or(true);
                let detail = format!(
                    "{} · Marketplace · {} · {}",
                    label(SCOPES, scope),
                    field(entry, "version"),
                    if active { "Enabled" } else { "Disabled" }
                );
                row(
                    id,
                    &detail,
                    Some(Draft::new(
                        tab,
                        scope,
                        if active { "disable" } else { "enable" },
                        id,
                    )),
                );
                option_rows(
                    &mut row,
                    &plugin["settings"],
                    id,
                    scope,
                    &format!("{id} · {}", label(SCOPES, scope)),
                );
            }
        }
    }
    if matched == 0 {
        ui.label(if terms.trim().is_empty() {
            "No entries."
        } else {
            "No matching entries."
        });
    }
    chosen
}

fn enabled(value: &Value) -> &'static str {
    match value.as_bool() {
        Some(true) => "Enabled",
        Some(false) => "Disabled",
        None => "Status unavailable",
    }
}

fn plugin_toggle(value: &Value) -> &'static str {
    if value == true { "disable" } else { "enable" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn inventory_search_draws_metadata_and_hides_credential_values() {
        let snapshot = json!({
            "settings": {"effective": {
                "fixture.option": {"type":"string","description":"Searchable fixture","redacted":true,"value":"private-marker"},
                "other": {"type":"boolean","description":"Unrelated option"}
            }},
            "mcp":[{"scope":"project","path":".omp/mcp.json","editable":true,"servers":[
                {"name":"local-fixture","transport":"stdio","enabled":false,"env":{"SECRET":"private-marker"}}
            ]}],
            "plugins":{"marketplace":[
                {"id":"default-plugin@fixture","scope":"project","entries":[{"version":"1.0.0"}]},
                {"id":"disabled-plugin@fixture","scope":"project","entries":[{"version":"1.0.0","enabled":false}]}
            ]}
        });
        let ctx = egui::Context::default();
        for (tab, query, expected) in [
            (Tab::Settings, "FiXtUrE searchable", "fixture.option"),
            (Tab::Mcp, "local-fixture disabled", "local-fixture"),
            (
                Tab::Plugins,
                "default-plugin enabled",
                "default-plugin@fixture",
            ),
            (
                Tab::Plugins,
                "disabled-plugin disabled",
                "disabled-plugin@fixture",
            ),
        ] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if tab == Tab::Settings {
                    settings_fields(
                        ui,
                        &snapshot,
                        query,
                        false,
                        &mut Default::default(),
                        &mut String::new(),
                    )
                    .unwrap();
                } else {
                    inventory(ui, &snapshot, tab, query, false, false, false);
                }
            });
            output.textures_delta.clear();
            let text = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(text.contains(&expected), "{text:?}");
            assert!(!text.contains(&"other"));
            assert!(!text.iter().any(|text| text.contains("private-marker")));
        }
    }

    #[test]
    fn worker_reads_scoped_resources_and_refreshes_confirmed_writes() {
        let (send, requests) = mpsc::channel();
        let (_, receive) = mpsc::channel();
        let worker = api::Worker { send, receive };
        let mut window = ManagementWindow {
            root: Some(api::Root {
                id: "fixture".into(),
                path: "/tmp/project root".into(),
                environment: "wsl:Fixture".into(),
            }),
            ..ManagementWindow::default()
        };
        let draft = Draft::new(Tab::Resources, "project", "skill", "demo");
        window.send(&worker, Operation::Read(Box::new(draft)));
        let Request::Http {
            reply: Reply::Management(id),
            query,
            body,
            ..
        } = requests.try_recv().unwrap()
        else {
            panic!("expected management GET")
        };
        assert_eq!(
            query,
            [
                ("scope", "project".into()),
                ("kind", "skill".into()),
                ("name", "demo".into())
            ]
        );
        assert!(body.is_none());
        let response = json!({"content":"synthetic text","revision":"fixture"});
        window.apply(&worker, Uuid::new_v4(), Ok(response.clone()));
        assert!(window.draft.is_none());
        window.apply(&worker, id, Ok(response));
        let draft = window.draft.as_ref().unwrap();
        assert_eq!(draft.value, "synthetic text");
        let write = draft.review(false).unwrap();
        window.send(&worker, Operation::Write(write));
        assert!(requests.try_recv().is_err());
        let mut write = window.draft.as_ref().unwrap().review(false).unwrap();
        write.confirm();
        window.send(&worker, Operation::Write(write));
        let Request::Http {
            reply: Reply::Management(id),
            path,
            query,
            body: Some(body),
            ..
        } = requests.try_recv().unwrap()
        else {
            panic!("expected management POST")
        };
        assert!(path.ends_with("/management/resource"));
        assert_eq!(
            query,
            [
                ("root_path", "/tmp/project root".into()),
                ("root_environment", "wsl:Fixture".into())
            ]
        );
        assert_eq!(body["confirmed"], true);
        assert_eq!(body["revision"], "fixture");
        window.apply(&worker, id, Ok(json!({"ok":true})));
        assert!(window.draft.is_none());
        assert!(matches!(
            requests.try_recv().unwrap(),
            Request::Http { body: None, .. }
        ));
    }

    #[test]
    fn host_paths_and_resource_revision() {
        let target = Selection {
            workspace: "story / demo".into(),
            root: "a#b".into(),
        };
        assert_eq!(
            management_path(&target, None),
            "/v1/workspaces/story%20%2F%20demo/roots/a%23b/management"
        );
        assert!(management_path(&target, Some("resource")).ends_with("/management/resource"));
        let mut draft = Draft::new(Tab::Resources, "project", "skill", "demo");
        draft.revision = Some("synthetic-revision".into());
        let mut write = draft.review(true).unwrap();
        assert_eq!(
            write.body,
            json!({"scope":"project","kind":"skill","name":"demo",
            "revision":"synthetic-revision","content":null})
        );
        write.confirm();
        assert_eq!(write.body["confirmed"], true);
    }

    #[test]
    fn writes_use_upstream_model_mcp_and_plugin_fields() {
        let mut role = Draft::new(Tab::Roles, "user", "role", "plan");
        role.value = "fixture/model:high,@slow".into();
        assert_eq!(
            role.review(false).unwrap().body["value"],
            "fixture/model:high,@slow"
        );
        let mut mcp = Draft::new(Tab::Mcp, "project", "mcp", "fixture");
        mcp.value = r#"{"enabled":false}"#.into();
        assert_eq!(
            mcp.review(false).unwrap().body["value"],
            json!({"enabled":false})
        );
        let policy = Draft::new(Tab::Mcp, "user", "mcp_disabled", "fixture");
        assert_eq!(policy.review(true).unwrap().body["value"], false);
        let mut plugin = Draft::new(Tab::Plugins, "project", "install", "fixture");
        assert!(plugin.review(false).is_err());
        plugin.key = "fixture@catalog".into();
        assert_eq!(
            plugin.review(false).unwrap().body["target"],
            "fixture@catalog"
        );
    }
}

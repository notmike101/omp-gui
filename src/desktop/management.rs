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
const PLUGIN_ACTIONS: &[(&str, &str)] = &[
    ("install", "Install"),
    ("link", "Link"),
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
    Resources,
    Plugins,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Settings,
        Self::Roles,
        Self::Mcp,
        Self::Resources,
        Self::Plugins,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Roles => "Model roles",
            Self::Mcp => "MCP",
            Self::Resources => "Resources",
            Self::Plugins => "Plugins",
        }
    }

    fn route(self) -> &'static str {
        match self {
            Self::Settings | Self::Roles | Self::Mcp => "config",
            Self::Resources => "resource",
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
    detail: String,
    boolean_setting: bool,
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
            detail: String::new(),
            boolean_setting: false,
            revision: None,
        }
    }

    fn review(&self, remove: bool) -> Result<Write, &'static str> {
        let key = self.key.trim();
        if key.is_empty() {
            return Err("Enter a name or target.");
        }
        let (verb, body) = match self.tab {
            Tab::Resources => {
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
                (
                    label(PLUGIN_ACTIONS, &self.kind),
                    json!({"action":self.kind,"target":key}),
                )
            }
            _ => {
                let policy = matches!(self.kind.as_str(), "mcp_enabled" | "mcp_disabled");
                let value = if policy {
                    Value::Bool(!remove)
                } else if remove {
                    Value::Null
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
                        return Err("Enter a JSON object with at least one MCP field.");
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
        let kind = match self.tab {
            Tab::Resources => label(RESOURCE_KINDS, &self.kind),
            Tab::Mcp => label(MCP_KINDS, &self.kind),
            _ => self.tab.label(),
        };
        Ok(Write {
            route: self.tab.route(),
            summary: format!("{verb} · {} · {kind} · {key}", label(SCOPES, &self.scope)),
            trust: match self.tab {
                Tab::Settings | Tab::Roles => "This changes native OMP configuration.",
                Tab::Mcp => {
                    "MCP configuration can start local programs or connect to remote servers. Continue only for commands and servers you trust."
                }
                Tab::Resources => {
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
    open: bool,
    tab: Tab,
    project_scope: bool,
    search: String,
    snapshot: Option<Value>,
    pending: Option<(Uuid, Operation)>,
    draft: Option<Draft>,
    confirmation: Option<Write>,
    error: Option<String>,
    notice: Option<&'static str>,
}

enum Operation {
    Inspect,
    Read(Draft),
    Write(Write),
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
                body = Some(std::mem::take(&mut write.body));
            }
        }
        self.error = None;
        if worker
            .send
            .send(Request::Http {
                reply: Reply::Management(id),
                path: if self.root.is_none() {
                    "/v1/management/global".into()
                } else {
                    management_path(&self.target, suffix)
                },
                query,
                body,
            })
            .is_ok()
        {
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
            (Operation::Inspect, Err(error))
                if self.root.is_none() && error == "Host returned HTTP 404" =>
            {
                Err("This host needs a selected checkout to manage global settings. Select a checkout in Projects, then reopen Settings and choose Global. To configure OMP before adding a checkout, finish active work, shut down the host in Settings → Host & providers, and launch the GUI beside the updated omp-host.exe.".into())
            }
            (Operation::Read(mut draft), Ok(value)) => {
                serde_json::from_value::<ResourceText>(value)
                    .map(|resource| {
                        draft.value = resource.content;
                        draft.revision = Some(resource.revision);
                        self.draft = Some(draft);
                    })
                    .map_err(|_| "The host returned an invalid resource.".into())
            }
            (Operation::Write(_), Ok(value)) if value["ok"] == true => {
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
        ui.weak(&self.root_label);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!busy && self.draft.is_none(), |ui| {
                for tab in Tab::ALL {
                    if self.root.is_none() && !matches!(tab, Tab::Settings | Tab::Roles) {
                        continue;
                    }
                    if super::view::inline_tab(
                        ui,
                        egui::Button::new(tab.label()),
                        tab.label(),
                        self.tab == tab,
                    )
                    .clicked()
                    {
                        self.tab = tab;
                    }
                }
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
                    Some(Operation::Read(_)) => "Reading resource…",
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
        if self.snapshot.is_some() && self.draft.is_none() {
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
                        match edit(ui, draft) {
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
                    } else if let Some(snapshot) = &self.snapshot {
                        for warning in items(&snapshot["warnings"]).filter_map(Value::as_str) {
                            ui.label(warning);
                        }
                        if let Some((draft, read)) =
                            inventory(ui, snapshot, self.tab, &self.search, self.project_scope)
                        {
                            self.notice = None;
                            self.error = None;
                            if read {
                                next = Some(Operation::Read(draft));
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
                    ui.heading("Confirm OMP change");
                    ui.label(&write.summary);
                    ui.label(&self.root_label);
                    ui.label(write.trust);
                    ui.horizontal(|ui| {
                        let cancel = ui.button("Cancel").clicked();
                        let confirm = ui.button("Confirm and apply").clicked();
                        (cancel, confirm)
                    })
                    .inner
                });
            if modal.inner.1 {
                let mut write = self.confirmation.take().expect("visible confirmation");
                write.confirm();
                next = Some(Operation::Write(write));
            } else if modal.inner.0 || modal.should_close() {
                self.confirmation = None;
            }
        }
        if let Some(operation) = next {
            self.send(worker, operation);
        }
    }
}

impl Desktop {
    pub(super) fn open_management(&mut self) {
        self.settings = Some(super::view::SettingsPage::Omp);
        let target = &self.local.view.selected;
        if self.hello.is_none() || self.connecting {
            self.error = Some("Connect to the host to manage the selected root.".into());
            return;
        }
        if self.management.open && self.management.target == *target {
            return;
        }
        let root = self.selected_root().cloned();
        let root_label = root.as_ref().map_or_else(
            || "Windows OMP profile".to_owned(),
            |root| format!("{} · {}", root.environment, root.path),
        );
        self.management = ManagementWindow {
            target: target.clone(),
            root,
            root_label,
            open: true,
            ..ManagementWindow::default()
        };
        self.management.send(&self.worker, Operation::Inspect);
    }

    pub(super) fn validate_management_target(&mut self) {
        if !self.management.open {
            return;
        }
        if self.hello.is_none()
            || self.connecting
            || self.management.target != self.local.view.selected
            || self.selected_root().map(|r| (&r.path, &r.environment))
                != self
                    .management
                    .root
                    .as_ref()
                    .map(|r| (&r.path, &r.environment))
        {
            self.management = ManagementWindow::default();
        }
    }

    pub(super) fn management_page(&mut self, ui: &mut egui::Ui) {
        if self.hello.is_none() || self.connecting {
            ui.label("Connect to the host to view OMP configuration.");
            if ui
                .add_enabled(!self.connecting, egui::Button::new("Reconnect"))
                .clicked()
            {
                self.connect();
            }
        } else {
            if !self.management.open {
                self.open_management();
            }
            self.management.show(ui, &self.worker);
        }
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

fn edit(ui: &mut egui::Ui, draft: &mut Draft) -> Option<Edit> {
    let existing_resource = draft.revision.is_some();
    ui.heading(draft.tab.label());
    let policy = matches!(draft.kind.as_str(), "mcp_enabled" | "mcp_disabled");
    ui.horizontal_wrapped(|ui| {
        ui.label("Scope");
        if existing_resource || policy || matches!(draft.tab, Tab::Settings | Tab::Roles) {
            ui.label(label(SCOPES, &draft.scope));
        } else {
            select(ui, "omp-scope", &mut draft.scope, SCOPES);
        }
        match draft.tab {
            Tab::Resources if !existing_resource => {
                select(ui, "omp-resource-kind", &mut draft.kind, RESOURCE_KINDS);
            }
            Tab::Resources => {
                ui.label(label(RESOURCE_KINDS, &draft.kind));
            }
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
        Tab::Resources => "Resource name",
        Tab::Plugins => "Target",
    };
    ui.label(key_label);
    if existing_resource || draft.boolean_setting {
        ui.monospace(&draft.key);
    } else {
        ui.add(TextEdit::singleline(&mut draft.key).desired_width(f32::INFINITY));
    }
    if !draft.detail.is_empty() {
        ui.label(&draft.detail);
    }
    let policy = matches!(draft.kind.as_str(), "mcp_enabled" | "mcp_disabled");
    match draft.tab {
        Tab::Settings if draft.boolean_setting => {
            ui.label("New value");
            ui.horizontal(|ui| {
                for (value, label) in [("true", "On"), ("false", "Off")] {
                    if ui.radio(draft.value == value, label).clicked() {
                        draft.value = value.into();
                    }
                }
            });
        }
        Tab::Settings => {
            ui.label("New JSON value");
            ui.add(
                TextEdit::multiline(&mut draft.value)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .code_editor()
                    .hint_text("false, 42, \"text\", [\"item\"], or {\"key\": \"value\"}"),
            );
        }
        Tab::Roles => {
            ui.label("New model selector");
            ui.add(
                TextEdit::singleline(&mut draft.value)
                    .desired_width(f32::INFINITY)
                    .hint_text("provider/model, provider/model:high, or @role"),
            );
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
        Tab::Resources => {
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
            ui.label(match draft.kind.as_str() {
                "link" => "Enter a local plugin path. Links use User scope.",
                "marketplace_add" => "Enter a marketplace source or local path. Marketplaces use User scope.",
                "marketplace_remove" | "marketplace_update" => "Enter the configured marketplace name. Marketplaces use User scope.",
                _ => "Enter a package name or name@marketplace. Project scope requires name@marketplace.",
            });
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
        let remove = (existing_resource || !matches!(draft.tab, Tab::Resources | Tab::Plugins))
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

fn inventory(
    ui: &mut egui::Ui,
    data: &Value,
    tab: Tab,
    search: &str,
    project_scope: bool,
) -> Option<(Draft, bool)> {
    let edit_scope = if project_scope { "project" } else { "user" };
    let terms = search.to_lowercase();
    let mut matched = 0;
    let mut chosen = None;
    let (button, kind) = match tab {
        Tab::Settings => ("Edit by key", "setting"),
        Tab::Roles => ("Set role", "role"),
        Tab::Mcp => ("Configure MCP", "mcp"),
        Tab::Resources => ("New resource", "skill"),
        Tab::Plugins => ("Plugin or marketplace action", "install"),
    };
    if ui.button(button).clicked() {
        let scope = if matches!(tab, Tab::Settings | Tab::Roles) {
            edit_scope
        } else if tab == Tab::Plugins {
            "user"
        } else {
            "project"
        };
        chosen = Some((Draft::new(tab, scope, kind, ""), false));
    }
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
                let read = draft.tab == Tab::Resources;
                if ui
                    .small_button(if read { "Edit" } else { "Manage" })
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
        Tab::Settings => {
            let settings = &data["settings"];
            for (key, meta) in
                entries(&settings["effective"]).filter(|(key, _)| key.as_str() != "modelRoles")
            {
                let mut draft = Draft::new(tab, edit_scope, kind, key);
                draft.boolean_setting = field(meta, "type") == "boolean";
                let global = settings["user"].get(key);
                let project = settings["project"].get(key);
                let provenance = match (project_scope, project.is_some(), global.is_some()) {
                    (true, true, _) => "Project override",
                    (true, false, true) => "Inherited from global",
                    (true, false, false) => "No project override",
                    (false, true, true) => "Set globally · Overridden in this project",
                    (false, true, false) => "No global value · Set in this project",
                    (false, false, true) => "Set globally",
                    (false, false, false) => "No global value",
                };
                draft.detail = format!("{} · {provenance}", field(meta, "description"));
                // Free-form values can contain credentials. Only display typed scalar values.
                for (name, layer) in [
                    ("Global", global),
                    ("Project", project),
                    ("Effective", Some(meta)),
                ] {
                    if let Some(value) = layer
                        .filter(|v| v["redacted"] != true)
                        .and_then(|v| v.get("value"))
                        && (value.is_boolean() || value.is_number())
                    {
                        draft.detail.push_str(&format!(" · {name} {value}"));
                    }
                }
                let detail = draft.detail.clone();
                row(key, &detail, Some(draft));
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
        Tab::Resources => {
            for resource in items(&data["resources"]) {
                let scope = field(resource, "scope");
                let kind = field(resource, "kind");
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
            for skill in items(&data["skills"]["skills"]) {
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
        Tab::Plugins => {
            for plugin in items(&data["plugins"]["npm"]) {
                let name = field(plugin, "name");
                let detail = format!(
                    "User · npm · {} · {}",
                    field(plugin, "version"),
                    enabled(&plugin["enabled"])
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
    fn a_missing_global_route_explains_how_to_use_the_existing_host() {
        let (worker, requests) = api::Worker::disconnected();
        let mut window = ManagementWindow::default();
        window.send(&worker, Operation::Inspect);
        let Request::Http {
            reply: Reply::Management(id),
            ..
        } = requests.try_recv().unwrap()
        else {
            panic!("expected a management inspection");
        };
        window.apply(&worker, id, Err("Host returned HTTP 404".into()));
        assert!(
            window
                .error
                .as_deref()
                .unwrap()
                .contains("Select a checkout")
        );
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn inventory_search_draws_metadata_and_hides_credential_values() {
        let snapshot = json!({
            "settings": {"effective": {
                "fixture.option": {"type":"string","description":"Searchable fixture","value":"private-marker"},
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
                inventory(ui, &snapshot, tab, query, false);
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
        window.send(&worker, Operation::Read(draft));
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

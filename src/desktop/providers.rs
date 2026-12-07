use eframe::egui::{self, Button, RichText, ScrollArea, TextEdit, Ui};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Desktop, Selection,
    api::{Reply, Request},
    render::{self, MUTED, RED},
};

#[derive(Deserialize)]
struct Catalog {
    agent_dir: String,
    models: Vec<Model>,
    custom_provider_id: String,
    custom: Option<omp_gui::providers::CustomProviderSettings>,
}

#[derive(Deserialize)]
struct Model {
    provider: String,
    id: String,
    selector: String,
}

#[derive(Deserialize)]
struct LoginProvider {
    id: String,
    name: String,
    available: bool,
}

#[derive(Deserialize)]
struct Account {
    #[serde(rename = "credentialId")]
    id: u64,
    label: String,
    revision: Option<String>,
}

pub(super) struct ProviderWindow {
    target: Selection,
    catalog: Option<Catalog>,
    error: Option<String>,
    loading: bool,
    url: String,
    model: String,
    key: String,
    no_auth: bool,
    discover_models: bool,
    context_window: u32,
    max_tokens: u32,
    confirmed: bool,
    check_model: String,
    check_confirmed: bool,
    check_status: Option<String>,
    login_providers: Vec<LoginProvider>,
    account_provider: String,
    accounts: Vec<Account>,
    accounts_open: bool,
    account_root: Option<(String, String)>,
    account_selection: Option<u64>,
    confirm_account: bool,
    account_status: Option<String>,
}

impl ProviderWindow {
    pub(super) fn apply_accounts(&mut self, result: Result<Value, String>) {
        self.loading = false;
        self.account_selection = None;
        self.confirm_account = false;
        match result {
            Ok(value) if value["providers"].is_array() => {
                match Desktop::decode(Ok(value["providers"].clone())) {
                    Ok(providers) => self.login_providers = providers,
                    Err(error) => self.error = Some(error),
                }
            }
            Ok(value) if value["accounts"].is_array() => {
                match Desktop::decode(Ok(value["accounts"].clone())) {
                    Ok(accounts) => {
                        self.accounts = accounts;
                        if self.accounts.is_empty() {
                            self.account_status =
                                Some("OMP has no stored accounts for this provider.".into());
                        }
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Ok(value) if value["removed"] == true => {
                let mut status =
                    "OMP removed the stored credential. Refresh the account and model lists."
                        .to_owned();
                if value["disconnect_failed"] == true {
                    status.push_str(" The provider could not confirm disconnection.");
                }
                if value["still_authenticated"] == true {
                    status.push_str(" Another credential source is still available.");
                }
                self.account_status = Some(status);
            }
            Ok(_) => self.error = Some("The host returned no provider account result".into()),
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn apply(&mut self, result: Result<Value, String>) {
        self.loading = false;
        match Desktop::decode::<Catalog>(result) {
            Ok(catalog) => {
                if let Some(custom) = &catalog.custom {
                    self.model.clone_from(&custom.model_id);
                    if let Some(context_window) = custom.context_window {
                        self.context_window = context_window;
                    }
                    if let Some(max_tokens) = custom.max_tokens {
                        self.max_tokens = max_tokens;
                    }
                    self.no_auth = custom.no_auth;
                    self.discover_models = custom.discover_models;
                }
                self.catalog = Some(catalog);
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn apply_check(&mut self, result: Result<Value, String>) {
        self.loading = false;
        match result {
            Ok(value) if value["ok"] == true => {
                self.check_status = Some(format!(
                    "OMP received a response from {}",
                    value["model"].as_str().unwrap_or(&self.check_model)
                ));
            }
            Ok(_) => self.error = Some("The host returned no provider check result".into()),
            Err(error) => self.error = Some(error),
        }
    }
}

impl Desktop {
    pub(super) fn profile_provider_scope(&self, target: &Selection) -> bool {
        target.workspace.is_empty()
            && target.root.is_empty()
            && self.hello.as_ref().is_some_and(|hello| {
                hello
                    .capabilities
                    .iter()
                    .any(|cap| cap == "provider-profile")
            })
            && !self.connecting
    }

    pub(super) fn open_providers(&mut self) {
        if self.providers.as_ref().is_some_and(|item| item.loading) {
            return;
        }
        let target = self.local.view.selected.clone();
        let query = if self.profile_provider_scope(&target) {
            vec![("scope", "profile".into())]
        } else {
            vec![
                ("workspace_id", target.workspace.clone()),
                ("root_id", target.root.clone()),
            ]
        };
        let loading = self.enqueue(Request::Http {
            reply: Reply::Providers,
            path: "/v1/providers".into(),
            query,
            body: None,
        });
        self.providers = Some(ProviderWindow {
            target,
            catalog: None,
            error: None,
            loading,
            url: String::new(),
            model: String::new(),
            key: String::new(),
            no_auth: false,
            discover_models: false,
            context_window: 128_000,
            max_tokens: 8_192,
            confirmed: false,
            check_model: String::new(),
            check_confirmed: false,
            check_status: None,
            login_providers: Vec::new(),
            account_provider: String::new(),
            accounts: Vec::new(),
            accounts_open: false,
            account_root: None,
            account_selection: None,
            confirm_account: false,
            account_status: None,
        });
    }

    pub(super) fn provider_window(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.providers.take() else {
            return;
        };
        let target = self
            .workspaces
            .iter()
            .find(|workspace| workspace.id == view.target.workspace)
            .and_then(|workspace| {
                workspace
                    .roots
                    .iter()
                    .find(|root| root.id == view.target.root)
            });
        let mut open = true;
        let mut request = None;
        let mut sign_in = false;
        let profile = self.profile_provider_scope(&view.target);
        let available = target.is_some() || profile;
        let can_discover = self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|capability| capability == "provider-discovery")
        });
        let can_skip_fallback = self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|capability| capability == "provider-discovery-only")
        });
        let can_sign_in = self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|capability| capability == "provider-login-target")
        });
        let account_root = target.map(|root| (root.path.clone(), root.environment.clone()));
        if view.account_root != account_root {
            view.accounts.clear();
            view.login_providers.clear();
            view.account_selection = None;
            view.confirm_account = false;
        }
        egui::Window::new("Providers").open(&mut open).default_width(480.0)
            .collapsible(false).anchor(egui::Align2::CENTER_CENTER, [4.0, 0.0]).show(ctx, |ui| {
                if let Some(root) = target {
                    render::text(ui, &format!("{} · {}", root.environment, root.path));
                } else if profile {
                    ui.label("Windows OMP profile");
                } else {
                    ui.label("The provider root is no longer registered.");
                }
                if view.loading { ui.spinner(); }
                if let Some(error) = &view.error { ui.label(RichText::new(error).color(super::render::tint(ui, RED))); }
                if let Some(catalog) = &view.catalog {
                    render::text(ui, &catalog.agent_dir);
                    ui.label(RichText::new("Available model selectors").color(super::render::tint(ui, MUTED)));
                    ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        for model in &catalog.models {
                            if ui.selectable_label(view.check_model == model.selector, format!("{} / {}", model.provider, model.id)).clicked() {
                                view.check_model.clone_from(&model.selector);
                                view.check_confirmed = false;
                                view.check_status = None;
                            }
                        }
                    });
                }
                if let Some(status) = &view.check_status { ui.label(status); }
                if view.catalog.as_ref().is_some_and(|catalog| catalog.models.iter().any(|model| model.selector == view.check_model)) {
                    ui.add_enabled_ui(!view.loading && available, |ui| {
                        ui.checkbox(&mut view.check_confirmed, "Send a small model request, which may incur charges");
                        if ui.add_enabled(view.check_confirmed, Button::new("Check selected model")).clicked() {
                            request = Some((Reply::ProviderChecked, json!({
                                "workspace_id": view.target.workspace, "root_id": view.target.root,
                                "model": view.check_model, "confirmed": true,
                            })));
                        }
                    });
                }
                ui.separator();
                ui.add_enabled_ui(!view.loading && available, |ui| {
                    ui.toggle_value(&mut view.accounts_open, "Stored OMP accounts");
                    if view.accounts_open {
                        let mut action = None;
                        if ui.button("Discover sign-in providers").clicked() {
                            action = Some(json!({"action":"providers"}));
                        }
                        if !view.login_providers.is_empty() {
                            egui::ComboBox::from_label("Discovered provider").selected_text(&view.account_provider).show_ui(ui, |ui| {
                                for provider in &view.login_providers {
                                    if ui.selectable_value(&mut view.account_provider, provider.id.clone(), &provider.name).changed() {
                                        view.accounts.clear();
                                        view.account_selection = None;
                                    }
                                }
                            });
                        }
                        let before = view.account_provider.clone();
                        field(ui, "Provider ID", &mut view.account_provider, false);
                        if before != view.account_provider { view.accounts.clear(); view.account_selection = None; }
                        if can_sign_in && view.login_providers.iter().any(|provider| provider.available && provider.id == view.account_provider)
                            && ui.button("Sign in to selected provider").clicked() {
                            sign_in = true;
                        }
                        if ui.add_enabled(!view.account_provider.trim().is_empty(), Button::new("List stored accounts")).clicked() {
                            action = Some(json!({"action":"list","provider":view.account_provider.trim()}));
                        }
                        for account in &view.accounts {
                            if ui.selectable_value(&mut view.account_selection, Some(account.id), &account.label).changed() {
                                view.confirm_account = false;
                            }
                        }
                        if let Some(account) = view.accounts.iter().find(|account| Some(account.id) == view.account_selection)
                            && let Some(revision) = &account.revision {
                            ui.checkbox(&mut view.confirm_account, "Remove this credential and disconnect the provider where supported");
                            if ui.add_enabled(view.confirm_account, Button::new("Remove selected credential")).clicked() {
                                let mut remove = json!({"action":"remove","provider":view.account_provider.trim(),"credential_id":account.id,"revision":revision,"confirmed":true});
                                if let Some(root) = target {
                                    remove["expected_path"] = json!(root.path);
                                    remove["expected_environment"] = json!(root.environment);
                                }
                                action = Some(remove);
                            }
                        }
                        if let Some(mut body) = action {
                            body["workspace_id"] = json!(view.target.workspace);
                            body["root_id"] = json!(view.target.root);
                            view.accounts.clear();
                            view.account_selection = None;
                            view.account_status = None;
                            view.account_root = account_root.clone();
                            request = Some((Reply::ProviderAccounts, body));
                        }
                        if let Some(status) = &view.account_status { ui.label(status); }
                    }
                });
                ui.separator();
                ui.heading("Custom OpenAI-compatible provider");
                if let Some(catalog) = &view.catalog {
                    ui.label(RichText::new(&catalog.custom_provider_id).small().color(super::render::tint(ui, MUTED)));
                }
                ui.add_enabled_ui(!view.loading && available && view.catalog.is_some(), |ui| {
                    field(ui, "Base URL", &mut view.url, false);
                    field(ui, "Fallback model ID", &mut view.model, false);
                    if can_discover {
                        ui.checkbox(&mut view.discover_models, "Discover additional models from the API endpoint");
                        if ui.checkbox(&mut view.no_auth, "Endpoint requires no API key").changed() && view.no_auth {
                            view.key.clear();
                        }
                    }
                    if !view.no_auth { field(ui, "API key", &mut view.key, true); }
                    let has_fallback = !view.model.trim().is_empty();
                    let fallback_optional = can_skip_fallback && view.discover_models;
                    if has_fallback || !fallback_optional { ui.horizontal(|ui| {
                        let label = ui.label("Context window");
                        ui.add(egui::DragValue::new(&mut view.context_window).range(1..=u32::MAX)).labelled_by(label.id);
                        let label = ui.label("Max output tokens");
                        ui.add(egui::DragValue::new(&mut view.max_tokens).range(1..=u32::MAX)).labelled_by(label.id);
                    }); }
                    ui.checkbox(&mut view.confirmed, "Confirm changes to this OMP user configuration");
                    ui.horizontal(|ui| {
                        let valid = !view.url.trim().is_empty()
                            && (view.no_auth || !view.key.trim().is_empty())
                            && (has_fallback && view.max_tokens <= view.context_window || !has_fallback && fallback_optional);
                        if ui.add_enabled(view.confirmed && valid, Button::new("Save provider")).clicked() {
                            request = Some((Reply::ProviderSaved, json!({
                                "workspace_id": view.target.workspace, "root_id": view.target.root,
                                "base_url": view.url.trim(), "model_id": view.model.trim(),
                                "context_window": view.context_window, "max_tokens": view.max_tokens,
                                "api_key": std::mem::take(&mut view.key), "confirmed": true,
                                "discover_models": view.discover_models, "no_auth": view.no_auth,
                            })));
                        }
                        if ui.add_enabled(view.confirmed, Button::new("Remove custom provider")).clicked() {
                            request = Some((Reply::ProviderRemoved, json!({
                                "workspace_id": view.target.workspace, "root_id": view.target.root, "confirmed": true,
                            })));
                        }
                    });
                });
            });
        if let Some((reply, mut payload)) = request {
            if profile {
                payload["scope"] = json!("profile");
            }
            let path = match reply {
                Reply::ProviderChecked => "/v1/providers/check",
                Reply::ProviderAccounts => "/v1/providers/accounts",
                _ => "/v1/providers/custom",
            };
            view.confirmed = false;
            view.check_confirmed = false;
            view.check_status = None;
            view.error = None;
            view.loading = self.http(reply, path, None, Some(payload));
        }
        if sign_in
            && self.open_provider_terminal(
                &view.target,
                Some(&view.account_provider),
                account_root.as_ref(),
            )
        {
            open = false;
        }
        if open || view.loading {
            self.providers = Some(view);
        }
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String, secret: bool) {
    let label = ui.label(label);
    ui.add(
        TextEdit::singleline(value)
            .password(secret)
            .desired_width(390.0),
    )
    .labelled_by(label.id);
}

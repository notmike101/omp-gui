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
}

#[derive(Deserialize)]
struct Model {
    provider: String,
    id: String,
    selector: String,
}

pub(super) struct ProviderWindow {
    target: Selection,
    catalog: Option<Catalog>,
    error: Option<String>,
    loading: bool,
    url: String,
    model: String,
    key: String,
    context_window: u32,
    max_tokens: u32,
    confirmed: bool,
    check_model: String,
    check_confirmed: bool,
    check_status: Option<String>,
}

impl ProviderWindow {
    pub(super) fn apply(&mut self, result: Result<Value, String>) {
        self.loading = false;
        match Desktop::decode(result) {
            Ok(catalog) => self.catalog = Some(catalog),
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
    pub(super) fn open_providers(&mut self) {
        if self.providers.as_ref().is_some_and(|item| item.loading) {
            return;
        }
        let target = self.local.view.selected.clone();
        let loading = self.enqueue(Request::Http {
            reply: Reply::Providers,
            path: "/v1/providers".into(),
            query: vec![
                ("workspace_id", target.workspace.clone()),
                ("root_id", target.root.clone()),
            ],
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
            context_window: 128_000,
            max_tokens: 8_192,
            confirmed: false,
            check_model: String::new(),
            check_confirmed: false,
            check_status: None,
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
        egui::Window::new("Providers").open(&mut open).default_width(480.0)
            .collapsible(false).anchor(egui::Align2::CENTER_CENTER, [4.0, 0.0]).show(ctx, |ui| {
                if let Some(root) = target {
                    render::text(ui, &format!("{} · {}", root.environment, root.path));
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
                    ui.add_enabled_ui(!view.loading && target.is_some(), |ui| {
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
                ui.heading("Custom OpenAI-compatible provider");
                if let Some(catalog) = &view.catalog {
                    ui.label(RichText::new(&catalog.custom_provider_id).small().color(super::render::tint(ui, MUTED)));
                }
                ui.add_enabled_ui(!view.loading && target.is_some() && view.catalog.is_some(), |ui| {
                    field(ui, "Base URL", &mut view.url, false);
                    field(ui, "Model ID", &mut view.model, false);
                    field(ui, "API key", &mut view.key, true);
                    ui.horizontal(|ui| {
                        let label = ui.label("Context window");
                        ui.add(egui::DragValue::new(&mut view.context_window).range(1..=u32::MAX)).labelled_by(label.id);
                        let label = ui.label("Max output tokens");
                        ui.add(egui::DragValue::new(&mut view.max_tokens).range(1..=u32::MAX)).labelled_by(label.id);
                    });
                    ui.checkbox(&mut view.confirmed, "Confirm changes to this OMP user configuration");
                    ui.horizontal(|ui| {
                        let valid = !view.url.trim().is_empty() && !view.model.trim().is_empty()
                            && !view.key.trim().is_empty() && view.max_tokens <= view.context_window;
                        if ui.add_enabled(view.confirmed && valid, Button::new("Save provider")).clicked() {
                            request = Some((Reply::ProviderSaved, json!({
                                "workspace_id": view.target.workspace, "root_id": view.target.root,
                                "base_url": view.url.trim(), "model_id": view.model.trim(),
                                "context_window": view.context_window, "max_tokens": view.max_tokens,
                                "api_key": std::mem::take(&mut view.key), "confirmed": true,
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
        if let Some((reply, payload)) = request {
            let path = if matches!(reply, Reply::ProviderChecked) {
                "/v1/providers/check"
            } else {
                "/v1/providers/custom"
            };
            view.confirmed = false;
            view.check_confirmed = false;
            view.check_status = None;
            view.error = None;
            view.loading = self.http(reply, path, None, Some(payload));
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

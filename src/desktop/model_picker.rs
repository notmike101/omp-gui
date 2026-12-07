use eframe::egui::{self, Key, Modifiers, ScrollArea, TextEdit};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Desktop, transcript::field};

#[derive(Default)]
pub(super) struct Picker {
    session: String,
    query: String,
    requested: Option<String>,
    pending: Option<String>,
    results: Results,
    cursor: usize,
    effort: Option<String>,
    error: Option<String>,
    focus: bool,
}

#[derive(Default, Deserialize)]
struct Results {
    rows: Vec<Row>,
    recent: usize,
    total: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    provider: String,
    id: String,
    name: String,
    role: Option<String>,
    #[serde(default)]
    roles: Vec<Role>,
    #[serde(default)]
    thinking: Vec<String>,
    thinking_level: Option<String>,
    #[serde(default)]
    over_context: bool,
    #[serde(default)]
    current: bool,
}

#[derive(Deserialize)]
struct Role {
    label: String,
}

impl Row {
    fn selection(&self, effort: Option<&str>) -> Value {
        let mut data = json!({"provider":self.provider,"modelId":self.id});
        if let Some(role) = &self.role {
            data["role"] = json!(role);
        }
        if let Some(effort) =
            effort.or_else(|| self.role.as_ref().and(self.thinking_level.as_deref()))
        {
            data["thinkingLevel"] = json!(effort);
        }
        data
    }
}

impl Picker {
    pub(super) fn event(&mut self, session: &str, event: &Value) {
        if session != self.session
            || self.pending.as_deref() != Some(field(event, "id"))
            || event["type"] != "response"
            || event["command"] != "get_model_picker"
        {
            return;
        }
        self.pending = None;
        if self.requested.as_deref() != Some(self.query.as_str()) {
            return;
        }
        if event["success"] == true {
            match Results::deserialize(&event["data"]) {
                Ok(results) => self.results = results,
                Err(_) => self.error = Some("OMP returned an invalid model list.".into()),
            }
        } else {
            self.error = Some(field(event, "error").to_owned());
        }
    }

    pub(super) fn failed(&mut self, session: &str, id: &str, error: &str) -> bool {
        if session != self.session || self.pending.as_deref() != Some(id) {
            return false;
        }
        self.pending = None;
        if self.requested.as_deref() == Some(self.query.as_str()) {
            self.error = Some(error.to_owned());
        }
        true
    }
}

impl Desktop {
    pub(super) fn supports_model_picker(&self) -> bool {
        self.hello
            .as_ref()
            .is_some_and(|hello| hello.capabilities.iter().any(|name| name == "model-picker"))
    }

    pub(super) fn open_model_picker(&mut self, roles: bool) {
        let Some(session) = self.local.view.session.as_ref() else {
            return;
        };
        if !self.supports_model_picker()
            || self.settings.is_some()
            || self.terminals.holds(session)
            || !self
                .sessions
                .iter()
                .any(|row| &row.id == session && !row.archived)
            || !self
                .transcripts
                .get(session)
                .is_some_and(|transcript| transcript.attached)
        {
            return;
        }
        self.model_picker = Some(Picker {
            session: session.clone(),
            query: if roles { "@".into() } else { String::new() },
            focus: true,
            ..Picker::default()
        });
    }

    pub(super) fn model_picker_window(&mut self, ctx: &egui::Context) {
        let Some(mut picker) = self.model_picker.take() else {
            return;
        };
        if self.local.view.session.as_deref() != Some(picker.session.as_str()) {
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("omp-model-picker")).show(ctx, |ui| {
            ui.set_width(490.0_f32.min(ctx.content_rect().width() - 36.0));
            ui.heading("Switch model");
            let (up, down, confirm) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::ArrowUp),
                    input.consume_key(Modifiers::NONE, Key::ArrowDown),
                    input.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            let search = ui.add(
                TextEdit::singleline(&mut picker.query)
                    .char_limit(128)
                    .desired_width(f32::INFINITY)
                    .hint_text("Search models, provider/, or @role"),
            );
            if std::mem::take(&mut picker.focus) {
                search.request_focus();
            }
            if picker.requested.as_deref() != Some(picker.query.as_str())
                || picker.pending.is_some()
            {
                ui.spinner();
                return None;
            }
            if let Some(error) = &picker.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
            if up || down {
                picker.cursor = if up {
                    picker.cursor.saturating_sub(1)
                } else {
                    (picker.cursor + 1).min(picker.results.rows.len().saturating_sub(1))
                };
                picker.effort = None;
            }
            let mut selected = None;
            ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (idx, row) in picker.results.rows.iter().enumerate() {
                    if idx == 0 && picker.results.recent > 0 {
                        ui.weak("Recent");
                    }
                    if idx > 0 && idx == picker.results.recent {
                        ui.weak("Models");
                    }
                    let roles = row
                        .role
                        .as_deref()
                        .map(|role| format!("@{role}"))
                        .unwrap_or_else(|| {
                            row.roles
                                .iter()
                                .map(|role| role.label.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        });
                    let mut label = format!("{} / {}", row.provider, row.name);
                    if row.current {
                        label.push_str(" (current)");
                    }
                    if !roles.is_empty() {
                        label.push_str(&format!("  {roles}"));
                    }
                    let response = ui
                        .selectable_label(idx == picker.cursor, label)
                        .on_hover_text(format!("{}/{}", row.provider, row.id));
                    if response.clicked() && idx != picker.cursor {
                        picker.cursor = idx;
                        picker.effort = None;
                    }
                    if response.double_clicked() {
                        selected = Some(row.selection(picker.effort.as_deref()));
                    }
                    if idx == picker.cursor && (up || down) {
                        response.scroll_to_me(None);
                    }
                }
            });
            if picker.results.rows.is_empty() {
                ui.label("No matching models.");
            }
            if picker.results.total > picker.results.rows.len() {
                ui.weak("Refine your search to see more matches.");
            }
            if let Some(row) = picker.results.rows.get(picker.cursor) {
                if row.over_context {
                    ui.label("Current context exceeds this model's context window.");
                }
                if !row.thinking.is_empty() {
                    egui::ComboBox::from_id_salt("model-picker-effort")
                        .selected_text(
                            picker
                                .effort
                                .as_deref()
                                .or(row.thinking_level.as_deref())
                                .unwrap_or("Thinking effort"),
                        )
                        .show_ui(ui, |ui| {
                            for level in &row.thinking {
                                ui.selectable_value(&mut picker.effort, Some(level.clone()), level);
                            }
                        });
                }
                if ui.button("Use model").clicked() || confirm {
                    selected = Some(row.selection(picker.effort.as_deref()));
                }
            }
            selected
        });
        if let Some(selection) = modal.inner {
            if self
                .action(&picker.session, "set_model", selection)
                .is_some()
            {
                self.action(&picker.session, "get_state", json!({}));
                self.focus_composer = true;
                return;
            }
        } else if modal.should_close() {
            self.focus_composer = true;
            return;
        }
        if picker.pending.is_none() && picker.requested.as_deref() != Some(picker.query.as_str()) {
            picker.requested = Some(picker.query.clone());
            picker.cursor = 0;
            picker.effort = None;
            picker.error = None;
            picker.pending = self.action(
                &picker.session,
                "get_model_picker",
                json!({"query":picker.query,"limit":100}),
            );
            if picker.pending.is_none() {
                picker.error = Some("Could not request OMP models.".into());
            }
        }
        self.model_picker = Some(picker);
    }
}

#[cfg(test)]
#[test]
fn forwards_role_effort_and_ignores_a_stale_query() {
    let mut picker = Picker {
        session: "a".into(),
        query: "@slow".into(),
        requested: Some("@".into()),
        pending: Some("old".into()),
        ..Default::default()
    };
    picker.event(
        "a",
        &json!({"id":"old","type":"response","command":"get_model_picker","success":true,
        "data":{"rows":[{"provider":"fixture","id":"first","name":"First"}],"recent":0,"total":1}}),
    );
    assert!(picker.results.rows.is_empty());
    picker.requested = Some("@slow".into());
    picker.pending = Some("new".into());
    picker.event("a",&json!({"id":"new","type":"response","command":"get_model_picker","success":true,
        "data":{"rows":[{"provider":"fixture","id":"second","name":"Second","role":"slow","thinkingLevel":"high"}],"recent":0,"total":1}}));
    assert_eq!(
        picker.results.rows[0].selection(None),
        json!({"provider":"fixture","modelId":"second","role":"slow","thinkingLevel":"high"})
    );
}

use std::collections::HashMap;

use eframe::egui::{self, ScrollArea};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Desktop, transcript::field};

/// The `/agents` hub: every discovered agent definition with its per-agent
/// settings — the TUI's agents hub, natively. `disabled` toggles the
/// definition outright; model/prewalk/advisor persist as overrides through
/// the companion's task settings, and an empty value clears one.
#[derive(Default)]
pub(super) struct AgentsSheet {
    session: String,
    pending: Option<String>,
    agents: Vec<Agent>,
    drafts: HashMap<String, Draft>,
    error: Option<String>,
    needs_refresh: bool,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Agent {
    name: String,
    description: String,
    source: String,
    #[serde(default)]
    model: Option<Vec<String>>,
    #[serde(default)]
    prewalk: Option<String>,
    #[serde(default)]
    advisor: Option<String>,
    disabled: bool,
    #[serde(default)]
    override_model: Option<String>,
    #[serde(default)]
    prewalk_override: Option<String>,
    #[serde(default)]
    advisor_override: Option<String>,
}

/// The in-flight text of the three override fields, seeded from the last
/// fetch so an untouched field never fires a write.
#[derive(Default, Clone)]
struct Draft {
    model: String,
    prewalk: String,
    advisor: String,
}

impl AgentsSheet {
    pub(super) fn event(&mut self, session: &str, event: &Value) {
        if session != self.session || event["type"] != "response" {
            return;
        }
        match field(event, "command") {
            "get_agents" => {
                if self.pending.as_deref() != Some(field(event, "id")) {
                    return;
                }
                self.pending = None;
                self.needs_refresh = false;
                if event["success"] == true {
                    match serde_json::from_value::<Vec<Agent>>(event["data"]["agents"].clone()) {
                        Ok(agents) => {
                            self.drafts = agents
                                .iter()
                                .map(|agent| {
                                    (
                                        agent.name.clone(),
                                        Draft {
                                            model: agent.override_model.clone().unwrap_or_default(),
                                            prewalk: agent
                                                .prewalk_override
                                                .clone()
                                                .unwrap_or_default(),
                                            advisor: agent
                                                .advisor_override
                                                .clone()
                                                .unwrap_or_default(),
                                        },
                                    )
                                })
                                .collect();
                            self.agents = agents;
                            self.error = None;
                        }
                        Err(_) => self.error = Some("OMP returned an invalid agent list.".into()),
                    }
                } else {
                    self.error = Some(field(event, "error").to_owned());
                }
            }
            // set_agent responses carry their own request id; the sheet only
            // cares that a write settled, then re-fetches to stay truthful.
            "set_agent" => {
                if event["success"] != true {
                    self.error = Some(field(event, "error").to_owned());
                }
                self.needs_refresh = true;
            }
            _ => {}
        }
    }
}

impl Desktop {
    pub(super) fn open_agents(&mut self, session: &str) {
        if !self
            .transcripts
            .get(session)
            .is_some_and(|transcript| transcript.attached)
        {
            self.error = Some("Agents require an attached companion OMP engine.".into());
            return;
        }
        let Some(pending) = self.action(session, "get_agents", json!({})) else {
            return;
        };
        self.agents = Some(AgentsSheet {
            session: session.to_owned(),
            pending: Some(pending),
            ..Default::default()
        });
    }

    pub(super) fn agents_window(&mut self, ctx: &egui::Context) {
        let Some(mut sheet) = self.agents.take() else {
            return;
        };
        if self.local.view.session.as_deref() != Some(sheet.session.as_str()) {
            return;
        }
        if sheet.needs_refresh {
            sheet.needs_refresh = false;
            if let Some(pending) = self.action(&sheet.session, "get_agents", json!({})) {
                sheet.pending = Some(pending);
            }
        }
        // Writes collected during the UI pass, issued after: the closure
        // borrows the sheet, and `action` needs `self`.
        let mut writes: Vec<(String, &'static str, Value)> = Vec::new();
        let modal = egui::Modal::new(egui::Id::unique("omp-agents")).show(ctx, |ui| {
            ui.set_width(720.0_f32.min(ctx.content_rect().width() - 36.0));
            ui.heading("Agents");
            if let Some(error) = &sheet.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if sheet.pending.is_some() && sheet.agents.is_empty() {
                ui.spinner();
                return;
            }
            if sheet.agents.is_empty() {
                ui.label("No agents reported.");
                return;
            }
            ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                for agent in &sheet.agents {
                    ui.strong(&agent.name);
                    ui.label(format!("{} — {}", agent.source, agent.description));
                    let draft = sheet.drafts.entry(agent.name.clone()).or_default();
                    let model_hint = agent
                        .model
                        .as_ref()
                        .map_or(String::new(), |models| models.join(","));
                    let prewalk_hint = agent.prewalk.as_deref().unwrap_or_default();
                    let advisor_hint = agent.advisor.as_deref().unwrap_or_default();
                    ui.horizontal(|ui| {
                        let mut enabled = !agent.disabled;
                        if ui.checkbox(&mut enabled, "Enabled").changed() {
                            writes.push((agent.name.clone(), "disabled", json!(enabled)));
                        }
                        ui.add_space(16.0);
                        ui.label("Model");
                        let model = ui.add(
                            egui::TextEdit::singleline(&mut draft.model)
                                .desired_width(140.0)
                                .hint_text(model_hint.as_str()),
                        );
                        if model.lost_focus()
                            && draft.model != agent.override_model.clone().unwrap_or_default()
                        {
                            writes.push((agent.name.clone(), "model", json!(draft.model.clone())));
                        }
                        ui.label("Prewalk");
                        let prewalk = ui.add(
                            egui::TextEdit::singleline(&mut draft.prewalk)
                                .desired_width(110.0)
                                .hint_text(prewalk_hint),
                        );
                        if prewalk.lost_focus()
                            && draft.prewalk != agent.prewalk_override.clone().unwrap_or_default()
                        {
                            writes.push((
                                agent.name.clone(),
                                "prewalk",
                                json!(draft.prewalk.clone()),
                            ));
                        }
                        ui.label("Advisor");
                        let advisor = ui.add(
                            egui::TextEdit::singleline(&mut draft.advisor)
                                .desired_width(110.0)
                                .hint_text(advisor_hint),
                        );
                        if advisor.lost_focus()
                            && draft.advisor != agent.advisor_override.clone().unwrap_or_default()
                        {
                            writes.push((
                                agent.name.clone(),
                                "advisor",
                                json!(draft.advisor.clone()),
                            ));
                        }
                    });
                    ui.add_space(4.0);
                    ui.separator();
                }
            });
        });
        if modal.should_close() {
            self.focus_composer = true;
            return;
        }
        self.agents = Some(sheet);
        let Some(session) = self.agents.as_ref().map(|sheet| sheet.session.clone()) else {
            return;
        };
        for (name, property, value) in writes {
            let _ = self.action(
                &session,
                "set_agent",
                json!({"name": name, "property": property, "value": value}),
            );
        }
    }
}

#[cfg(test)]
#[test]
fn parses_agents_and_surfaces_errors() {
    let mut sheet = AgentsSheet {
        session: "a".into(),
        pending: Some("1".into()),
        ..Default::default()
    };
    sheet.event(
        "a",
        &json!({"id":"stale","type":"response","command":"get_agents","success":true,
            "data":{"agents":[{"name":"x","description":"","source":"bundled","disabled":false}]}}),
    );
    assert!(sheet.agents.is_empty());
    sheet.pending = Some("2".into());
    sheet.event(
        "a",
        &json!({"id":"2","type":"response","command":"get_agents","success":true,
            "data":{"agents":[{"name":"scout","description":"Read-only scout","source":"bundled",
                "disabled":true,"overrideModel":"m1,m2","prewalkOverride":"on"}]}}),
    );
    assert_eq!(sheet.agents.len(), 1);
    assert!(sheet.agents[0].disabled);
    assert_eq!(sheet.agents[0].override_model.as_deref(), Some("m1,m2"));
    assert_eq!(sheet.drafts["scout"].model, "m1,m2");
    assert_eq!(sheet.drafts["scout"].prewalk, "on");
    assert_eq!(sheet.drafts["scout"].advisor, "");
    sheet.event(
        "a",
        &json!({"id":"9","type":"response","command":"set_agent","success":false,"error":"nope"}),
    );
    assert_eq!(sheet.error.as_deref(), Some("nope"));
    assert!(sheet.needs_refresh);
    sheet.pending = Some("3".into());
    sheet.event(
        "a",
        &json!({"id":"3","type":"response","command":"get_agents","success":true,
            "data":{"agents":[{"name":"scout","description":"","source":"bundled","disabled":false}]}}),
    );
    assert!(!sheet.agents[0].disabled);
    assert_eq!(sheet.drafts["scout"].model, "");
    assert!(!sheet.needs_refresh);
}

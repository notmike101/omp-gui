use eframe::egui::{self, TextEdit};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Desktop;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Goal {
    pub objective: String,
    pub status: String,
    token_budget: Option<u64>,
    tokens_used: u64,
    time_used_seconds: f64,
}

impl Goal {
    pub fn from_value(value: &Value) -> Option<Self> {
        Self::deserialize(value).ok()
    }

    pub fn summary(&self) -> String {
        let status = match self.status.as_str() {
            "active" => "Active",
            "paused" => "Paused",
            "budget-limited" => "Budget reached",
            "complete" => "Complete",
            "dropped" => "Dropped",
            _ => "Unknown",
        };
        let usage = self.token_budget.map_or_else(
            || format!("{} tokens", self.tokens_used),
            |budget| format!("{} / {budget} tokens", self.tokens_used),
        );
        format!("Goal · {status} · {usage} · {:.0}s", self.time_used_seconds)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum View {
    #[default]
    Current,
    Replace,
    Budget,
    Drop,
}

pub(super) struct GoalDialog {
    session: String,
    objective: String,
    budget: String,
    view: View,
}

impl Desktop {
    pub(super) fn supports_session_goals(&self) -> bool {
        self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|name| name == "session-goals")
        })
    }

    pub(super) fn open_goal_dialog(&mut self, session: &str) {
        self.goal_dialog = Some(GoalDialog {
            session: session.into(),
            objective: String::new(),
            budget: String::new(),
            view: View::Current,
        });
        self.action(session, "goal", json!({"op":"get"}));
    }

    pub(super) fn goal_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.goal_dialog.take() else {
            return;
        };
        if self.local.view.session.as_deref() != Some(dialog.session.as_str())
            || !self
                .transcripts
                .get(&dialog.session)
                .is_some_and(|t| t.attached)
        {
            return;
        }
        let transcript = &self.transcripts[&dialog.session];
        let goal = transcript.goal.as_ref();
        let modal = egui::Modal::new(egui::Id::unique("omp-session-goal")).show(ctx, |ui| {
            ui.set_width(460.0_f32.min(ctx.content_rect().width() - 36.0));
            ui.heading("Session goal");
            if let Some(goal) = goal {
                ui.label(&goal.objective);
                ui.weak(goal.summary());
            }
            if dialog.view == View::Drop {
                ui.label("Drop this goal and stop tracking its progress?");
                return ui.horizontal(|ui| {
                    if ui.button("Keep goal").clicked() { dialog.view = View::Current; }
                    ui.button("Drop goal").clicked().then(|| json!({"op":"drop"}))
                }).inner;
            }
            let active = goal.is_some_and(|goal| matches!(goal.status.as_str(), "active" | "budget-limited"));
            let paused = goal.is_some_and(|goal| goal.status == "paused");
            if dialog.view == View::Current && (active || paused) {
                return ui.horizontal_wrapped(|ui| {
                    if ui.button("Drop…").clicked() { dialog.view = View::Drop; }
                    if active && transcript.goal_editing {
                        let current = goal.expect("active goal");
                        for (label, view) in [("Replace objective…", View::Replace), ("Edit budget…", View::Budget)] {
                            if ui.button(label).clicked() {
                                dialog.view = view;
                                dialog.objective.clone_from(&current.objective);
                                dialog.budget = current.token_budget.map_or_else(String::new, |value| value.to_string());
                            }
                        }
                    }
                    if active { ui.button("Pause goal").clicked().then(|| json!({"op":"pause"})) }
                    else { ui.button("Resume goal").clicked().then(|| json!({"op":"resume"})) }
                }).inner;
            }
            let (op, label) = match dialog.view {
                View::Budget => ("budget", "Save budget"),
                View::Replace => ("replace", "Replace goal"),
                _ => ("create", "Start goal"),
            };
            if dialog.view != View::Budget {
                ui.label("Objective");
                ui.add(TextEdit::multiline(&mut dialog.objective).char_limit(8192).desired_rows(3).desired_width(f32::INFINITY));
            }
            let can_guide = op == "create" && transcript.guided_goal;
            ui.label(if can_guide { "Token budget for direct start (optional)" } else { "Token budget (optional)" });
            ui.add(TextEdit::singleline(&mut dialog.budget).char_limit(16).hint_text("No limit"));
            let budget = dialog.budget.trim().parse::<u64>().ok().filter(|value| (1..=9_007_199_254_740_991).contains(value));
            let enabled = (dialog.view == View::Budget || !dialog.objective.trim().is_empty())
                && (dialog.budget.trim().is_empty() || budget.is_some());
            if op == "create" {
                ui.weak("Automatic continuation uses goal.continuationModes. Include rpc in OMP configuration to enable it.");
            }
            ui.horizontal(|ui| {
                if op != "create" && ui.button("Back").clicked() { dialog.view = View::Current; }
                if can_guide
                    && ui.button("Guided goal").on_hover_text("Discuss the objective in this conversation before starting.").clicked()
                {
                    return Some(json!({"op":"guide", "objective":dialog.objective.trim()}));
                }
                ui.add_enabled(enabled, egui::Button::new(label)).clicked().then(|| {
                    let mut action = json!({"op":op});
                    if op != "budget" { action["objective"] = json!(dialog.objective.trim()); }
                    if let Some(budget) = budget { action["token_budget"] = json!(budget); }
                    action
                })
            }).inner
        });
        if let Some(action) = modal.inner {
            if self.action(&dialog.session, "goal", action).is_some() {
                self.focus_composer = true;
                return;
            }
        } else if modal.should_close() {
            self.focus_composer = true;
            return;
        }
        self.goal_dialog = Some(dialog);
    }
}

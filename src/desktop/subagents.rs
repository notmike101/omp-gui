use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use eframe::egui::{self, Button, RichText, ScrollArea, TextEdit, UiBuilder};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Desktop, render,
    transcript::{Message, RowHeights, field},
    transcript_view::show_message,
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Agent {
    id: String,
    index: usize,
    agent: String,
    pub status: String,
    description: String,
    task: String,
    session_file: Option<String>,
    parent_tool_call_id: Option<String>,
    pub progress: Value,
}

impl Agent {
    fn same_run(&self, other: &Self) -> bool {
        self.parent_tool_call_id
            .as_ref()
            .zip(other.parent_tool_call_id.as_ref())
            .is_none_or(|(left, right)| left == right)
            && self
                .session_file
                .as_ref()
                .zip(other.session_file.as_ref())
                .is_none_or(|(left, right)| left == right)
    }
}

#[derive(Default)]
pub(super) struct Roster {
    pub rows: HashMap<String, Agent>,
}

impl Roster {
    fn replace(&mut self, agents: Vec<Agent>) {
        let active: std::collections::HashSet<_> =
            agents.iter().map(|agent| agent.id.as_str()).collect();
        for agent in self.rows.values_mut() {
            if matches!(agent.status.as_str(), "pending" | "running")
                && !active.contains(agent.id.as_str())
            {
                agent.status = "ended".into();
            }
        }
        for agent in agents {
            self.rows.insert(agent.id.clone(), agent);
        }
    }

    pub fn apply(&mut self, event: &Value) {
        let payload = &event["payload"];
        let Ok(mut incoming) = serde_json::from_value::<Agent>(payload.clone()) else {
            return;
        };
        let started = match field(event, "type") {
            "subagent_progress" => {
                incoming.id = field(&incoming.progress, "id").to_owned();
                incoming.status = field(&incoming.progress, "status").to_owned();
                if incoming.description.is_empty() {
                    incoming.description = field(&incoming.progress, "description").to_owned();
                }
                false
            }
            "subagent_lifecycle" => {
                let started = incoming.status == "started";
                if started {
                    incoming.status = "running".into();
                }
                started
            }
            _ => return,
        };
        if incoming.id.is_empty() || incoming.status.is_empty() {
            return;
        }
        if let Some(previous) = self.rows.get_mut(&incoming.id) {
            if previous.same_run(&incoming) {
                if field(event, "type") == "subagent_progress"
                    && previous.status != "running"
                    && previous.status != "pending"
                {
                    return;
                }
                if incoming.description.is_empty() {
                    incoming.description = std::mem::take(&mut previous.description);
                }
                if incoming.task.is_empty() {
                    incoming.task = std::mem::take(&mut previous.task);
                }
                if incoming.progress.is_null() {
                    incoming.progress = std::mem::take(&mut previous.progress);
                }
                incoming.session_file = incoming
                    .session_file
                    .or_else(|| previous.session_file.take());
                incoming.parent_tool_call_id = incoming
                    .parent_tool_call_id
                    .or_else(|| previous.parent_tool_call_id.take());
            } else if !started {
                return;
            }
        }
        self.rows.insert(incoming.id.clone(), incoming);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TranscriptPage {
    session_file: String,
    from_byte: u64,
    next_byte: u64,
    reset: bool,
    messages: Vec<Value>,
}

#[derive(Default)]
pub(super) struct Log {
    file: String,
    pub next: u64,
    pub messages: Vec<Message>,
    heights: RowHeights,
}

impl Log {
    pub fn append(&mut self, page: TranscriptPage) -> Result<(), String> {
        let expected = if page.reset { 0 } else { self.next };
        if page.from_byte != expected
            || page.next_byte < page.from_byte
            || (!page.reset && !self.file.is_empty() && self.file != page.session_file)
        {
            return Err(
                "OMP returned a different transcript or byte range. Reload the transcript.".into(),
            );
        }
        if page.reset {
            self.messages.clear();
            self.heights.invalidate_from(0);
        }
        self.file = page.session_file;
        self.next = page.next_byte;
        self.messages
            .extend(page.messages.iter().map(Message::from_wire));
        Ok(())
    }

    fn show(&mut self, ui: &mut egui::Ui, salt: &str) {
        let count = self.messages.len();
        self.heights.prepare(ui.available_width(), count);
        ScrollArea::vertical()
            .id_salt(("subagent transcript", salt))
            .max_height(380.0)
            .stick_to_bottom(true)
            .auto_shrink([false, true])
            .show_viewport(ui, |ui, viewport| {
                let heights = &mut self.heights;
                let area = ui.max_rect();
                ui.set_height(heights.top(count));
                let first = heights.row_at(viewport.min.y).saturating_sub(3);
                let last = (heights.row_at(viewport.max.y) + 4).min(count);
                for index in first..last {
                    let y = area.top() + heights.top(index);
                    let rect = egui::Rect::from_x_y_ranges(area.x_range(), y..=y);
                    let response = ui
                        .scope_builder(UiBuilder::new().id_salt(index).max_rect(rect), |ui| {
                            show_message(ui, &self.messages[index], false);
                        })
                        .response;
                    if heights.measure(
                        index,
                        (response.rect.height() + ui.spacing().item_spacing.y).max(1.0),
                    ) {
                        ui.ctx().request_repaint();
                    }
                }
            });
    }
}

enum Operation {
    Subscribe,
    Roster,
    Messages(String),
    Cancel(String),
    Steer(String, String),
}

impl Operation {
    fn command(&self) -> &'static str {
        match self {
            Self::Subscribe => "set_subagent_subscription",
            Self::Roster => "get_subagents",
            Self::Messages(_) => "get_subagent_messages",
            Self::Cancel(_) => "cancel_subagent",
            Self::Steer(..) => "steer_subagent",
        }
    }

    fn data(&self, next: u64) -> Value {
        match self {
            Self::Subscribe => json!({"level":"progress"}),
            Self::Roster => json!({}),
            Self::Messages(id) => json!({"subagentId":id,"fromByte":next}),
            Self::Cancel(id) => json!({"subagentId":id}),
            Self::Steer(id, text) => json!({"subagentId":id,"message":text}),
        }
    }

    fn mutation(&self) -> bool {
        matches!(self, Self::Cancel(_) | Self::Steer(..))
    }
}

#[derive(Default)]
pub(super) struct Panel {
    session: String,
    name: String,
    open: bool,
    roster: Roster,
    selected: String,
    steering: String,
    log: Log,
    pending: HashMap<String, (Operation, Instant)>,
    refresh: bool,
    connected: bool,
    next_read: Option<Instant>,
    log_dirty: bool,
    notice: Option<String>,
    confirm: Option<String>,
}

impl Panel {
    pub fn lost_events(&mut self, session: &str, new_engine: bool) {
        if self.session != session {
            return;
        }
        let mutation = self.pending.values().any(|(op, _)| op.mutation());
        self.pending.clear();
        self.connected = false;
        self.refresh = true;
        self.confirm = None;
        if new_engine {
            self.roster = Roster::default();
            self.log = Log::default();
            self.selected.clear();
            self.steering.clear();
        }
        self.notice = mutation.then(|| "The connection changed while an action was pending. Check the agent before retrying.".into());
    }

    pub fn http_error(&mut self, session: &str, id: &str, error: &str) -> bool {
        if self.session == session && self.pending.remove(id).is_some() {
            self.notice = Some(error.into());
            return true;
        }
        false
    }

    pub fn event(&mut self, session: &str, event: &Value) {
        if self.session != session {
            return;
        }
        match field(event, "type") {
            "subagent_progress" | "subagent_lifecycle" => {
                let payload = &event["payload"];
                let target = if event["type"] == "subagent_progress" {
                    field(&payload["progress"], "id")
                } else {
                    field(payload, "id")
                };
                self.roster.apply(event);
                if target == self.selected {
                    self.log_dirty = true;
                }
            }
            "host_engine_exit" => {
                self.lost_events(session, true);
                // Only a user refresh should reattach a stopped engine.
                self.refresh = false;
                if self.notice.is_none() {
                    self.notice =
                        Some("The parent OMP engine exited. Refresh to attach again.".into());
                }
            }
            "response" => {
                let id = field(event, "id");
                if self
                    .pending
                    .get(id)
                    .is_none_or(|(op, _)| op.command() != field(event, "command"))
                {
                    return;
                }
                let (op, _) = self.pending.remove(id).unwrap();
                if event["success"] != true {
                    self.notice = Some(field(event, "error").into());
                    return;
                }
                let data = &event["data"];
                match op {
                    Operation::Subscribe => {}
                    Operation::Roster => {
                        match serde_json::from_value::<Vec<Agent>>(data["subagents"].clone()) {
                            Ok(agents) => {
                                self.roster.replace(agents);
                                self.connected = true;
                                if self.selected.is_empty()
                                    && self.roster.rows.len() == 1
                                    && let Some(id) = self.roster.rows.keys().next()
                                {
                                    self.selected = id.clone();
                                    self.log_dirty = true;
                                }
                            }
                            Err(_) => {
                                self.notice =
                                    Some("OMP returned an invalid subagent roster.".into())
                            }
                        }
                    }
                    Operation::Messages(agent) if agent == self.selected => {
                        if let Err(error) = serde_json::from_value(data.clone())
                            .map_err(|_| "OMP returned invalid subagent messages.".to_owned())
                            .and_then(|page| self.log.append(page))
                        {
                            self.notice = Some(error);
                        }
                    }
                    Operation::Cancel(agent) => {
                        if data["cancelled"] == true {
                            self.notice = Some("OMP confirmed cancellation.".into());
                            if let Some(row) = self.roster.rows.get_mut(&agent) {
                                row.status = "aborted".into();
                            }
                            self.log_dirty |= agent == self.selected;
                        } else {
                            self.notice = Some(
                                "OMP could not cancel this agent. It may have already finished."
                                    .into(),
                            );
                            self.refresh = true;
                        }
                    }
                    Operation::Steer(agent, text) => {
                        self.notice = Some("OMP accepted the steering message.".into());
                        if agent == self.selected && self.steering == text {
                            self.steering.clear();
                        }
                        self.log_dirty |= agent == self.selected;
                    }
                    Operation::Messages(_) => {}
                }
            }
            _ => {}
        }
    }
}

impl Desktop {
    pub(super) fn open_subagents(&mut self, session: &super::api::Session) {
        if self.subagents.session != session.id {
            self.subagents = Panel {
                session: session.id.clone(),
                name: session.name.clone(),
                ..Default::default()
            };
        }
        self.subagents.open = true;
        self.subagents.refresh = true;
    }

    fn send_subagent(&mut self, operation: Operation) {
        let session = self.subagents.session.clone();
        if let Some(id) = self.action(
            &session,
            operation.command(),
            operation.data(self.subagents.log.next),
        ) {
            self.subagents
                .pending
                .insert(id, (operation, Instant::now() + Duration::from_secs(15)));
        }
    }

    pub(super) fn poll_subagents(&mut self, now: Instant) {
        if !self.subagents.open
            || self.local.view.session.as_deref() != Some(&self.subagents.session)
        {
            return;
        }
        let panel = &mut self.subagents;
        panel.pending.retain(|_, (op, deadline)| {
            if now < *deadline {
                true
            } else {
                panel.notice = Some(if op.mutation() {
                    "OMP did not confirm the action. Check the agent before retrying.".into()
                } else {
                    format!(
                        "OMP did not respond to {}. Refresh to try again.",
                        op.command()
                    )
                });
                false
            }
        });
        if panel.refresh
            && !panel
                .pending
                .values()
                .any(|(op, _)| matches!(op, Operation::Roster | Operation::Subscribe))
        {
            panel.refresh = false;
            self.send_subagent(Operation::Subscribe);
            self.send_subagent(Operation::Roster);
            return;
        }
        if panel.connected
            && panel.log_dirty
            && panel.next_read.is_none_or(|time| now >= time)
            && !panel
                .pending
                .values()
                .any(|(op, _)| matches!(op, Operation::Messages(_)))
            && panel
                .roster
                .rows
                .get(&panel.selected)
                .is_some_and(|agent| agent.session_file.is_some())
        {
            panel.log_dirty = false;
            panel.next_read = Some(now + Duration::from_millis(900));
            let target = panel.selected.clone();
            self.send_subagent(Operation::Messages(target));
        }
    }

    pub(super) fn subagent_window(&mut self, ctx: &egui::Context) {
        let attached = self
            .transcripts
            .get(&self.subagents.session)
            .is_some_and(|transcript| transcript.attached);
        let panel = &mut self.subagents;
        if self.local.view.session.as_deref() != Some(&panel.session) {
            panel.open = false;
        }
        if !panel.open {
            return;
        }
        let mut operation = None;
        let mut open = panel.open;
        egui::Window::new("Subagents")
            .open(&mut open)
            .default_width(660.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&panel.name);
                    if ui.button("Refresh agents").clicked() {
                        panel.refresh = true;
                        panel.notice = None;
                    }
                });
                if let Some(notice) = &panel.notice {
                    ui.label(notice);
                }
                let mut agents: Vec<_> = panel.roster.rows.values().collect();
                agents.sort_unstable_by(|a, b| a.index.cmp(&b.index).then(a.id.cmp(&b.id)));
                if agents.is_empty() {
                    ui.label(if panel.connected {
                        "No subagents in this session."
                    } else if !panel.pending.is_empty() || panel.refresh {
                        "Loading subagents…"
                    } else {
                        "Subagent roster unavailable."
                    });
                }
                ScrollArea::vertical()
                    .max_height(135.0)
                    .id_salt("subagent roster")
                    .show(ui, |ui| {
                        for agent in agents {
                            ui.push_id(&agent.id, |ui| {
                                let name = if agent.description.is_empty() {
                                    &agent.id
                                } else {
                                    &agent.description
                                };
                                if ui
                                    .selectable_label(
                                        panel.selected == agent.id,
                                        format!("{name} · {}", agent.status),
                                    )
                                    .clicked()
                                    && panel.selected != agent.id
                                {
                                    panel.selected.clone_from(&agent.id);
                                    panel.log = Log::default();
                                    panel.steering.clear();
                                    panel.confirm = None;
                                    panel.log_dirty = true;
                                    panel.notice = None;
                                }
                            });
                        }
                    });
                let Some(agent) = panel.roster.rows.get(&panel.selected) else {
                    return;
                };
                ui.separator();
                ui.label(RichText::new(format!("{} · {}", agent.agent, agent.id)).small());
                if !agent.task.is_empty() {
                    render::text(ui, &agent.task);
                }
                let progress = &agent.progress;
                let stage = ["stage", "lastIntent", "currentTool"]
                    .iter()
                    .map(|key| field(progress, key))
                    .find(|text| !text.is_empty())
                    .unwrap_or_default();
                if let Some(percent) = progress["completionPercent"]
                    .as_f64()
                    .filter(|p| (0.0..=100.0).contains(p))
                {
                    ui.add(
                        egui::ProgressBar::new(percent as f32 / 100.0)
                            .show_percentage()
                            .text(stage),
                    );
                } else if !stage.is_empty() {
                    ui.label(stage);
                }
                let live = attached && panel.connected && agent.status == "running";
                let steering = panel
                    .pending
                    .values()
                    .any(|(op, _)| matches!(op, Operation::Steer(id, _) if id == &agent.id));
                let cancelling = panel
                    .pending
                    .values()
                    .any(|(op, _)| matches!(op, Operation::Cancel(id) if id == &agent.id));
                ui.horizontal_wrapped(|ui| {
                    let field = ui.add_enabled(
                        live,
                        TextEdit::singleline(&mut panel.steering)
                            .hint_text("Message to this subagent")
                            .desired_width(280.0)
                            .char_limit(16_384),
                    );
                    let send = ui
                        .add_enabled(
                            live && !steering && !cancelling && !panel.steering.trim().is_empty(),
                            Button::new(if steering { "Steering…" } else { "Steer" }),
                        )
                        .clicked();
                    if send {
                        operation =
                            Some(Operation::Steer(agent.id.clone(), panel.steering.clone()));
                        if field.has_focus() {
                            field.surrender_focus();
                        }
                    }
                    if ui
                        .add_enabled(
                            live && !cancelling,
                            Button::new(if cancelling {
                                "Cancelling…"
                            } else {
                                "Cancel subagent…"
                            }),
                        )
                        .clicked()
                    {
                        panel.confirm = Some(agent.id.clone());
                    }
                });
                if live && !cancelling && panel.confirm.as_deref() == Some(agent.id.as_str()) {
                    ui.horizontal(|ui| {
                        ui.label(format!("Stop {}?", agent.id));
                        if ui.button("Confirm cancellation").clicked() {
                            operation = Some(Operation::Cancel(agent.id.clone()));
                            panel.confirm = None;
                        }
                        if ui.button("Keep running").clicked() {
                            panel.confirm = None;
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.strong("Transcript");
                    let reading = panel
                        .pending
                        .values()
                        .any(|(op, _)| matches!(op, Operation::Messages(_)));
                    if ui
                        .add_enabled(
                            panel.connected && agent.session_file.is_some() && !reading,
                            Button::new(if reading {
                                "Loading…"
                            } else {
                                "Reload transcript"
                            }),
                        )
                        .clicked()
                    {
                        panel.log = Log::default();
                        panel.log_dirty = true;
                        panel.next_read = None;
                        panel.notice = None;
                    }
                });
                if !panel.log.messages.is_empty() {
                    panel.log.show(ui, &agent.id);
                } else if agent.session_file.is_some() {
                    ui.label("No recorded messages yet.");
                } else {
                    ui.label("OMP has not reported a transcript for this agent.");
                }
            });
        panel.open = open;
        if let Some(op) = operation {
            panel.notice = None;
            self.send_subagent(op);
        }
    }
}

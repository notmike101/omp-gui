use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;

pub(super) fn empties_context(event: &Value) -> bool {
    event["type"] == "response"
        && event["success"] == true
        && matches!(field(event, "command"), "clear_context" | "new_session")
        && event["data"]["cancelled"] != true
}

#[derive(Default)]
pub(super) struct Transcript {
    pub cursor: u64,
    pub epoch: String,
    pub attached: bool,
    pub mcp_lifecycle: bool,
    pub mcp_oauth: bool,
    pub mcp_unauth: bool,
    pub mcp_auth_url: Option<String>,
    pub extension_presentation: omp_gui::extension_presentation::ExtensionPresentation,
    pub detached: bool,
    pub messages: Vec<Message>,
    pub events: VecDeque<(u64, Value)>,
    pub dialogs: VecDeque<Value>,
    pub models: Vec<Value>,
    pub commands: Vec<Value>,
    pub model: Option<Value>,
    pub context_usage: Option<(u64, u64)>,
    pub goal: Option<super::goals::Goal>,
    pub goal_editing: bool,
    pub guided_goal: bool,
    pub loop_supported: bool,
    pub plan_supported: bool,
    pub plan_enabled: bool,
    pub plan_paused: bool,
    pub vibe_supported: bool,
    pub vibe_enabled: bool,
    pub deletable_session_id: Option<String>,
    pub repeat_loop: Option<(String, Option<String>)>,
    pub effort: Option<String>,
    pub queued: [Vec<String>; 2],
    pub editor_text: Option<String>,
    pub notice: Option<String>,
    pub mcp_result: Option<String>,
    pub mcp_reauth_command: Option<String>,
    pub command_output: VecDeque<(u64, String)>,
    pub running_tools: BTreeMap<String, String>,
    pub gap: bool,
    pub snapshot_ready: bool,
    pub heights: RowHeights,
    pub generation: u64,
    live: BTreeMap<String, usize>,
}

#[derive(Default)]
pub(super) struct Message {
    pub role: String,
    pub text: String,
    pub details: Vec<(String, String)>,
    pub tool_result: Option<(String, Option<bool>)>,
    blocks: BTreeMap<u64, String>,
}

impl Transcript {
    pub fn new_epoch(&mut self) {
        self.cursor = 0;
        self.events.clear();
        self.live.clear();
        self.queued.iter_mut().for_each(Vec::clear);
        self.snapshot_ready = false;
        self.context_usage = None;
        self.goal = None;
        self.repeat_loop = None;
        self.mcp_result = None;
        self.mcp_reauth_command = None;
        self.command_output.clear();
        self.running_tools.clear();
        self.detached = false;
    }

    pub fn apply(&mut self, seq: u64, mut event: Value) {
        if seq <= self.cursor {
            return;
        }
        self.cursor = seq;
        match event["type"].as_str().unwrap_or_default() {
            kind @ ("message_start" | "message_update" | "message_end") => {
                self.message_event(kind, &event);
            }
            "response" if event["command"] != "get_messages_page" => self.response(&event),
            "available_commands_update" => self.load_commands(&event),
            "goal_updated" => self.goal = super::goals::Goal::from_value(&event["goal"]),
            "notice" if event["source"] == "plan-mode" => {
                self.notice = event["message"].as_str().map(str::to_owned);
            }
            "loop_update" => {
                self.apply_loop_state(&event);
                if let Some(message) = event["message"].as_str() {
                    self.notice = Some(message.into());
                }
            }
            "command_output"
                if let Some(text) = event["text"].as_str().filter(|text| !text.is_empty()) =>
            {
                let end = text.floor_char_boundary(16 * 1024);
                let mut preview = text[..end].to_owned();
                if end < text.len() {
                    preview.push_str("\n… Output shortened. See the event log for the full frame.");
                }
                if self.command_output.len() == 8 {
                    self.command_output.pop_front();
                }
                self.command_output.push_back((seq, preview));
            }
            "queue_update" => self.load_queue(&event),
            "tool_execution_start" if let Some(id) = event["toolCallId"].as_str() => {
                self.running_tools
                    .insert(id.into(), field(&event, "toolName").into());
            }
            "tool_execution_end" => {
                self.running_tools.remove(field(&event, "toolCallId"));
            }
            "session_settled" | "host_engine_exit" | "host_detached" => self.running_tools.clear(),
            "prompt_result" if event["status"] == "error" => {
                self.notice = Some(
                    event["error"]["message"]
                        .as_str()
                        .unwrap_or("Prompt failed")
                        .to_owned(),
                );
            }
            "extension_error" => {
                self.notice = Some(field(&event, "error").to_owned());
            }
            "extension_ui_request" => match field(&event, "method") {
                "set_editor_text" => self.editor_text = Some(field(&event, "text").to_owned()),
                "notify" => self.notice = Some(field(&event, "message").to_owned()),
                "select" | "confirm" | "input" | "editor" | "ask" | "form" => {
                    self.dialogs.push_back(event.clone());
                }
                _ => {}
            },
            _ => {}
        }
        if matches!(
            field(&event, "command"),
            "get_messages" | "get_messages_page"
        ) && let Some(data) = event["data"].as_object_mut()
            && let Some(messages) = data
                .remove("messages")
                .and_then(|messages| messages.as_array().map(Vec::len))
        {
            data.insert("messageCount".into(), messages.into());
        }
        if self.events.len() == 150 {
            self.events.pop_front();
        }
        self.events.push_back((seq, event));
    }

    fn message_event(&mut self, kind: &str, event: &Value) {
        let id = field(event, "messageId");
        let message = &event["message"];
        let update = &event["assistantMessageEvent"];
        let role = message["role"].as_str().unwrap_or("assistant");
        // Older OMP frames omit messageId and serialize one stream per role.
        let key = if id.is_empty() {
            format!("role:{role}")
        } else {
            id.to_owned()
        };
        let index = *self.live.entry(key.clone()).or_insert_with(|| {
            self.messages.push(Message::default());
            self.messages.len() - 1
        });
        let row = &mut self.messages[index];
        row.role = role.to_owned();
        let snapshot = message
            .get("content")
            .or_else(|| update["partial"].get("content"));
        let delta_index = update["contentIndex"].as_u64().unwrap_or(0);
        if role == "fileMention" {
            *row = Message::from_wire(message);
        } else if kind != "message_update"
            || snapshot.is_some_and(|content| {
                content.as_str().is_some()
                    || content.as_array().is_some_and(|blocks| !blocks.is_empty())
            })
        {
            if let Some(content) = snapshot {
                *row = Message::from_content(role, content);
                row.set_tool_result(message);
            }
        } else {
            match field(update, "type") {
                "text_delta" => {
                    row.blocks
                        .entry(delta_index)
                        .or_default()
                        .push_str(field(update, "delta"));
                }
                "text_end" => {
                    row.blocks
                        .insert(delta_index, field(update, "content").to_owned());
                }
                _ => {}
            }
            row.text = row
                .blocks
                .values()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        self.heights.invalidate(index);
        self.generation += 1;
        if kind == "message_end" {
            self.live.remove(&key);
        }
    }

    pub fn replace_messages(&mut self, rows: Vec<Message>) {
        self.live.retain(|_, index| {
            let old = &self.messages[*index];
            if let Some(new_index) = rows
                .iter()
                .rposition(|row| row.role == old.role && row.text.starts_with(&old.text))
            {
                *index = new_index;
                true
            } else {
                false
            }
        });
        // Keep measured rows if their content and order still match the live view.
        let common = self
            .messages
            .iter()
            .zip(&rows)
            .take_while(|(old, new)| {
                old.role == new.role
                    && old.text == new.text
                    && old.details == new.details
                    && old.tool_result == new.tool_result
            })
            .count();
        self.heights.invalidate_from(common);
        self.messages = rows;
        self.gap = false;
        self.snapshot_ready = true;
        self.generation += 1;
    }

    fn apply_loop_state(&mut self, data: &Value) {
        let status = match data["status"].as_str() {
            Some("waiting") => "Loop waiting for a prompt",
            Some("running") => "Loop running",
            Some("paused") => "Loop paused",
            _ => {
                self.repeat_loop = None;
                return;
            }
        };
        self.repeat_loop = Some((status.into(), data["limit"].as_str().map(str::to_owned)));
    }

    fn response(&mut self, event: &Value) {
        if event["success"] == false {
            if field(event, "command") == "get_messages" {
                self.snapshot_ready = true;
            }
            self.notice = Some(format!(
                "{}: {}",
                field(event, "command"),
                field(event, "error")
            ));
            return;
        }
        let data = &event["data"];
        match field(event, "command") {
            "clear_context" | "new_session" if empties_context(event) => {
                self.replace_messages(Vec::new());
                self.queued.iter_mut().for_each(Vec::clear);
                self.context_usage = None;
                self.command_output.clear();
                self.notice = Some(if let Some(error) = data["deletionError"].as_str() {
                    format!(
                        "New OMP session started. Could not delete the previous saved history: {error}"
                    )
                } else if data["deleted"] == true {
                    "Saved OMP session deleted. New session started.".into()
                } else if event["command"] == "new_session" {
                    "New OMP session started.".into()
                } else {
                    "Conversation cleared.".into()
                });
            }
            "mcp_reload" => {
                let count = |key: &str| data[key].as_array().map_or(0, Vec::len);
                self.mcp_result = Some(format!(
                    "MCP reload complete. Connected: {}. Connecting: {}. Failed: {}.",
                    count("connected"),
                    count("connecting"),
                    count("failed")
                ));
                self.mcp_reauth_command = None;
            }
            "mcp_reconnect" => {
                let tools = data["tools"].as_array().map_or(0, Vec::len);
                self.mcp_result = Some(format!(
                    "Reconnected to {}. Tools: {tools}.",
                    field(data, "server")
                ));
                self.mcp_reauth_command = None;
            }
            "mcp_unauth" => {
                let server = field(data, "server");
                self.mcp_result = Some(if data["removed"] == true {
                    format!("Cleared stored OAuth for {server}.")
                } else {
                    format!("No stored OAuth to clear for {server}.")
                });
                self.mcp_reauth_command = None;
                self.notice = None;
            }
            "mcp_reauth" => {
                let server = field(data, "server");
                self.mcp_result = Some(if data["connected"] == true {
                    format!("Reauthorized and reconnected to {server}.")
                } else {
                    format!("Reauthorized {server}. The server is still disconnected.")
                });
                self.mcp_reauth_command = None;
                self.notice = None;
            }
            "mcp_check" => {
                let mut summary = field(data, "message").to_owned();
                if let Some(tools) = data["tools"].as_array() {
                    for tool in tools.iter().filter_map(Value::as_str) {
                        summary.push_str("\n  • ");
                        summary.push_str(tool);
                    }
                }
                self.mcp_result = Some(summary);
                self.mcp_reauth_command = data["reauth_command"].as_str().map(str::to_owned);
            }
            "get_messages" => {
                if let Some(messages) = data["messages"].as_array().or_else(|| data.as_array()) {
                    self.replace_messages(messages.iter().map(Message::from_wire).collect());
                }
            }
            "goal" => self.goal = super::goals::Goal::from_value(&data["goal"]),
            "loop" => self.apply_loop_state(data),
            "set_plan_mode" => {
                let enable = data["enabled"] == true;
                // Toggling off an active plan pauses it; a second toggle discards.
                self.plan_paused = !enable && self.plan_enabled;
                self.plan_enabled = enable;
            }
            "set_vibe_mode" => {
                self.vibe_enabled = data["enabled"] == true;
            }
            "get_state" => {
                self.plan_enabled = data["planMode"] == true;
                self.plan_paused = data["planPaused"] == true;
                self.vibe_enabled = data["vibeMode"] == true;
                self.goal = super::goals::Goal::from_value(&data["goal"]["goal"]);
                self.apply_loop_state(&data["loop"]);
                self.model = data.get("model").filter(|value| !value.is_null()).cloned();
                self.effort = data["thinkingLevel"].as_str().map(str::to_owned);
                let usage = &data["contextUsage"];
                self.context_usage = usage["tokens"]
                    .as_u64()
                    .zip(usage["contextWindow"].as_u64());
                self.load_queue(&data["queuedMessages"]);
            }
            "remove_queued_message" if data["removed"] == false => {
                self.notice = Some("OMP already took the queued message".into());
            }
            "promote_queued_message" if data["promoted"] == false => {
                self.notice = Some("OMP already took the follow-up".into());
            }
            "set_model" => self.model = Some(data.get("model").unwrap_or(data).clone()),
            "set_thinking_level" => {
                self.effort = data["level"]
                    .as_str()
                    .or(data["thinkingLevel"].as_str())
                    .map(str::to_owned)
                    .or(self.effort.take());
            }
            "get_available_models" => {
                self.models = data["models"]
                    .as_array()
                    .or_else(|| data.as_array())
                    .cloned()
                    .unwrap_or_default();
            }
            "get_commands"
            | "get_available_commands"
            | "list_commands"
            | "available_commands_update" => {
                self.load_commands(data);
            }
            _ => {}
        }
    }

    fn load_queue(&mut self, snapshot: &Value) {
        if snapshot.is_object() {
            self.queued = ["steering", "followUp"].map(|queue| {
                snapshot[queue]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        }
    }
    fn load_commands(&mut self, data: &Value) {
        self.commands = data["commands"]
            .as_array()
            .or_else(|| data.as_array())
            .cloned()
            .unwrap_or_default();
    }
}

impl Message {
    pub fn from_wire(message: &Value) -> Self {
        let role = field(message, "role");
        if role == "fileMention" {
            let text = message["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|file| {
                    let path = file["path"].as_str()?;
                    let suffix = match file["skippedReason"].as_str() {
                        None => "",
                        Some("tooLarge") => " (contents omitted: too large)",
                        Some("binary") => " (contents omitted: binary file)",
                        Some(_) => " (contents omitted)",
                    };
                    Some(format!("{path}{suffix}"))
                })
                .collect::<Vec<_>>()
                .join("\n");
            return Self {
                role: role.into(),
                text,
                ..Self::default()
            };
        }
        let mut row = Self::from_content(role, &message["content"]);
        row.set_tool_result(message);
        row
    }

    fn set_tool_result(&mut self, message: &Value) {
        if self.role == "toolResult" {
            self.tool_result = Some((
                field(message, "toolName").into(),
                message["isError"].as_bool(),
            ));
        }
    }

    fn from_content(role: &str, content: &Value) -> Self {
        let mut message = Self {
            role: role.to_owned(),
            ..Self::default()
        };
        if let Some(text) = content.as_str() {
            message.blocks.insert(0, text.to_owned());
        }
        if let Some(blocks) = content.as_array() {
            for (index, block) in blocks.iter().enumerate() {
                match field(block, "type") {
                    "text" => {
                        message
                            .blocks
                            .insert(index as u64, field(block, "text").to_owned());
                    }
                    "thinking" => message
                        .details
                        .push(("Reasoning".into(), field(block, "thinking").into())),
                    "toolCall" => message.details.push((
                        field(block, "name").into(),
                        serde_json::to_string_pretty(&block["arguments"]).unwrap_or_default(),
                    )),
                    "image" => message
                        .details
                        .push(("Image".into(), field(block, "mimeType").into())),
                    _ => {}
                }
            }
        }
        message.text = message
            .blocks
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n");
        message
    }
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub(super) fn model_name(model: &Value) -> &str {
    model
        .as_str()
        .or(model["name"].as_str())
        .or(model["id"].as_str())
        .unwrap_or("Model")
}

/// Prefix sums allow the viewport to find rows without visiting the transcript.
#[derive(Default)]
pub(super) struct RowHeights {
    width: f32,
    measured: Vec<Option<f32>>,
    tops: Vec<f32>,
    dirty_from: Option<usize>,
}

impl RowHeights {
    const ESTIMATE: f32 = 86.0;

    pub fn prepare(&mut self, width: f32, count: usize) -> bool {
        if (width - self.width).abs() >= 1.0 {
            self.width = width;
            self.invalidate_from(0);
        }
        let before = self.measured.len();
        if count != before {
            self.measured.resize(count, None);
            self.mark_dirty(before.min(count));
        }
        if self.tops.is_empty() {
            self.tops.push(0.0);
        }
        let Some(start) = self.dirty_from.take() else {
            return false;
        };
        self.tops.truncate(start + 1);
        let mut top = self.top(start);
        for height in &self.measured[start..] {
            top += height.unwrap_or(Self::ESTIMATE);
            self.tops.push(top);
        }
        true
    }

    pub fn invalidate_from(&mut self, row: usize) {
        if row < self.measured.len() {
            self.measured.truncate(row);
            self.mark_dirty(row);
        }
    }

    pub fn invalidate(&mut self, row: usize) {
        if let Some(height) = self.measured.get_mut(row)
            && height.take().is_some()
        {
            self.mark_dirty(row);
        }
    }

    pub fn measure(&mut self, row: usize, height: f32) -> bool {
        if self.measured[row].is_none_or(|old| (old - height).abs() > 0.25) {
            self.measured[row] = Some(height);
            self.mark_dirty(row);
            return true;
        }
        false
    }

    pub fn top(&self, row: usize) -> f32 {
        self.tops
            .get(row)
            .copied()
            .unwrap_or_else(|| self.tops.last().copied().unwrap_or(0.0))
    }

    pub fn height(&self, row: usize) -> f32 {
        self.top(row + 1) - self.top(row)
    }

    pub fn is_measured(&self, row: usize) -> bool {
        self.measured[row].is_some()
    }

    pub fn row_at(&self, offset: f32) -> usize {
        self.tops
            .partition_point(|top| *top <= offset)
            .saturating_sub(1)
            .min(self.measured.len().saturating_sub(1))
    }

    fn mark_dirty(&mut self, row: usize) {
        self.dirty_from = Some(self.dirty_from.map_or(row, |dirty| dirty.min(row)));
    }
}

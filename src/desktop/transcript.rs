use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;

#[derive(Default)]
pub(super) struct Transcript {
    pub cursor: u64,
    pub epoch: String,
    pub attached: bool,
    pub messages: Vec<Message>,
    pub events: VecDeque<(u64, Value)>,
    pub dialogs: VecDeque<Value>,
    pub models: Vec<Value>,
    pub commands: Vec<Value>,
    pub model: Option<Value>,
    pub effort: Option<String>,
    pub editor_text: Option<String>,
    pub notice: Option<String>,
    pub gap: bool,
    live: BTreeMap<String, usize>,
}

#[derive(Default)]
pub(super) struct Message {
    pub role: String,
    pub text: String,
    pub details: Vec<(String, String)>,
    blocks: BTreeMap<u64, String>,
}

impl Transcript {
    pub fn new_epoch(&mut self) {
        self.cursor = 0;
        self.events.clear();
        self.live.clear();
    }

    pub fn apply(&mut self, seq: u64, event: Value) {
        if seq <= self.cursor {
            return;
        }
        self.cursor = seq;
        match event["type"].as_str().unwrap_or_default() {
            kind @ ("message_start" | "message_update" | "message_end") => {
                self.message_event(kind, &event);
            }
            "response" => self.response(&event),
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
        if kind != "message_update"
            || snapshot.is_some_and(|content| {
                content.as_str().is_some()
                    || content.as_array().is_some_and(|blocks| !blocks.is_empty())
            })
        {
            if let Some(content) = snapshot {
                *row = Message::from_content(role, content);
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
        if kind == "message_end" {
            self.live.remove(&key);
        }
    }

    fn response(&mut self, event: &Value) {
        if event["success"] == false {
            self.notice = Some(format!(
                "{}: {}",
                field(event, "command"),
                field(event, "error")
            ));
            return;
        }
        let data = &event["data"];
        match field(event, "command") {
            "get_messages" => {
                if let Some(messages) = data["messages"].as_array().or_else(|| data.as_array()) {
                    let rows = messages
                        .iter()
                        .map(|message| {
                            Message::from_content(field(message, "role"), &message["content"])
                        })
                        .collect::<Vec<_>>();
                    self.live.retain(|_, index| {
                        let old = &self.messages[*index];
                        if let Some(new_index) = rows.iter().rposition(|row| {
                            row.role == old.role && row.text.starts_with(&old.text)
                        }) {
                            *index = new_index;
                            true
                        } else {
                            false
                        }
                    });
                    self.messages = rows;
                }
            }
            "get_state" => {
                self.model = data.get("model").filter(|value| !value.is_null()).cloned();
                self.effort = data["thinkingLevel"].as_str().map(str::to_owned);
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
                self.commands = data["commands"]
                    .as_array()
                    .or_else(|| data.as_array())
                    .cloned()
                    .unwrap_or_default();
            }
            _ => {}
        }
    }
}

impl Message {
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

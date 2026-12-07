use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Deserialize, Serialize)]
pub struct ExtensionPresentation {
    pub statuses: BTreeMap<String, String>,
    pub widgets: BTreeMap<String, ExtensionWidget>,
}

#[derive(Deserialize, Serialize)]
pub struct ExtensionWidget {
    pub lines: Vec<String>,
    pub below_editor: bool,
}

impl ExtensionPresentation {
    pub(crate) fn apply(&mut self, event: &Value) {
        match event["method"].as_str() {
            Some("setStatus") => change(
                &mut self.statuses,
                &event["statusKey"],
                event["statusText"].as_str().map(display_text),
            ),
            Some("setWidget") => change(
                &mut self.widgets,
                &event["widgetKey"],
                event["widgetLines"]
                    .as_array()
                    .map(|lines| ExtensionWidget {
                        lines: lines
                            .iter()
                            .filter_map(Value::as_str)
                            .take(20)
                            .map(display_text)
                            .collect(),
                        below_editor: event["widgetPlacement"] == "belowEditor",
                    }),
            ),
            _ => {}
        }
    }
}

fn change<T>(items: &mut BTreeMap<String, T>, key: &Value, value: Option<T>) {
    let Some(key) = key
        .as_str()
        .filter(|key| !key.is_empty() && key.len() <= 128)
    else {
        return;
    };
    if let Some(value) = value {
        if items.len() < 12 || items.contains_key(key) {
            items.insert(key.to_owned(), value);
        }
    } else {
        items.remove(key);
    }
}

pub fn display_text(text: &str) -> String {
    let text = text.lines().next().unwrap_or_default();
    let text = &text[..text.floor_char_boundary(512)];
    if text.chars().any(char::is_control) {
        let mut parser = vt100::Parser::new(1, 512, 0);
        parser.process(text.as_bytes());
        parser.screen().contents()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
#[test]
fn rpc_presentation_updates_and_removes_keyed_pieces() {
    let mut presentation = ExtensionPresentation::default();
    presentation.apply(&serde_json::json!({"method":"setStatus","statusKey":"fixture","statusText":"\u{1b}[32mReady\u{1b}[0m"}));
    presentation.apply(
        &serde_json::json!({"method":"setWidget","widgetKey":"fixture","widgetLines":["Test"]}),
    );
    assert_eq!(presentation.statuses["fixture"], "Ready");
    assert!(!presentation.widgets["fixture"].below_editor);
    presentation.apply(&serde_json::json!({"method":"setWidget","widgetKey":"fixture","widgetLines":["Changed"],"widgetPlacement":"belowEditor"}));
    assert!(presentation.widgets["fixture"].below_editor);
    assert_eq!(presentation.widgets["fixture"].lines, ["Changed"]);
    presentation.apply(&serde_json::json!({"method":"setWidget","widgetKey":"fixture"}));
    presentation.apply(&serde_json::json!({"method":"setStatus","statusKey":"fixture"}));
    assert!(presentation.widgets.is_empty() && presentation.statuses.is_empty());
}

use eframe::egui::{self, ScrollArea};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Desktop, transcript::field};

/// The `/hotkeys` reference sheet: the companion's effective keybindings as
/// titled groups of rows — the TUI's `/hotkeys` markdown tables, natively.
#[derive(Default)]
pub(super) struct HotkeySheet {
    session: String,
    pending: Option<String>,
    groups: Vec<Group>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Group {
    title: String,
    rows: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    keys: Vec<Cell>,
    action: String,
}

/// One piece of a shortcut cell: key alternatives (`ctrl+r`), a typed token
/// (`#<number>`), or prose. Empty keys mean the action is unbound.
#[derive(Deserialize)]
struct Cell {
    keys: Option<Vec<String>>,
    token: Option<String>,
    text: Option<String>,
}

fn cell_label(cell: &Cell) -> String {
    if let Some(text) = &cell.text {
        return text.clone();
    }
    if let Some(token) = &cell.token {
        return token.clone();
    }
    match cell.keys.as_deref() {
        Some(keys) if !keys.is_empty() => keys.join("/"),
        _ => "Disabled".to_owned(),
    }
}

impl HotkeySheet {
    pub(super) fn event(&mut self, session: &str, event: &Value) {
        if session != self.session
            || self.pending.as_deref() != Some(field(event, "id"))
            || event["type"] != "response"
            || event["command"] != "get_keybindings"
        {
            return;
        }
        self.pending = None;
        if event["success"] == true {
            match serde_json::from_value::<Vec<Group>>(event["data"]["groups"].clone()) {
                Ok(groups) => self.groups = groups,
                Err(_) => self.error = Some("OMP returned an invalid keybinding list.".into()),
            }
        } else {
            self.error = Some(field(event, "error").to_owned());
        }
    }
}

impl Desktop {
    pub(super) fn open_hotkeys(&mut self, session: &str) {
        if !self
            .transcripts
            .get(session)
            .is_some_and(|transcript| transcript.attached)
        {
            self.error = Some("Hotkeys require an attached companion OMP engine.".into());
            return;
        }
        let Some(pending) = self.action(session, "get_keybindings", json!({})) else {
            return;
        };
        self.hotkeys = Some(HotkeySheet {
            session: session.to_owned(),
            pending: Some(pending),
            ..Default::default()
        });
    }

    pub(super) fn hotkeys_window(&mut self, ctx: &egui::Context) {
        let Some(sheet) = self.hotkeys.as_ref() else {
            return;
        };
        if self.local.view.session.as_deref() != Some(sheet.session.as_str()) {
            self.hotkeys = None;
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("omp-hotkeys")).show(ctx, |ui| {
            ui.set_width(640.0_f32.min(ctx.content_rect().width() - 36.0));
            ui.heading("Hotkeys");
            if sheet.pending.is_some() {
                ui.spinner();
                return;
            }
            if let Some(error) = &sheet.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return;
            }
            if sheet.groups.is_empty() {
                ui.label("No keybindings reported.");
                return;
            }
            ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                for group in &sheet.groups {
                    ui.strong(&group.title);
                    egui::Grid::new(egui::Id::unique((
                        "omp-hotkeys-group",
                        group.title.as_str(),
                    )))
                    .num_columns(2)
                    .spacing([18.0, 3.0])
                    .show(ui, |ui| {
                        for row in &group.rows {
                            let keys = row
                                .keys
                                .iter()
                                .map(cell_label)
                                .collect::<Vec<_>>()
                                .join("  ");
                            ui.monospace(keys);
                            ui.label(&row.action);
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                }
            });
        });
        if modal.should_close() {
            self.hotkeys = None;
            self.focus_composer = true;
        }
    }
}

#[cfg(test)]
#[test]
fn parses_groups_and_surfaces_errors() {
    let mut sheet = HotkeySheet {
        session: "a".into(),
        pending: Some("1".into()),
        ..Default::default()
    };
    sheet.event(
        "a",
        &json!({"id":"stale","type":"response","command":"get_keybindings","success":true,
            "data":{"groups":[{"title":"Navigation","rows":[]}]}}),
    );
    assert!(sheet.groups.is_empty());
    sheet.pending = Some("2".into());
    sheet.event(
        "a",
        &json!({"id":"2","type":"response","command":"get_keybindings","success":true,
            "data":{"groups":[{"title":"Navigation","rows":[{"keys":[{"keys":["ctrl+r","f5"]},{"text":"or "},{"token":"#3"}],"action":"Reload"}]}]}}),
    );
    assert_eq!(cell_label(&sheet.groups[0].rows[0].keys[0]), "ctrl+r/f5");
    assert_eq!(cell_label(&sheet.groups[0].rows[0].keys[2]), "#3");
    assert_eq!(sheet.groups[0].rows[0].action, "Reload");
    sheet.pending = Some("3".into());
    sheet.event(
        "a",
        &json!({"id":"3","type":"response","command":"get_keybindings","success":false,"error":"nope"}),
    );
    assert_eq!(sheet.error.as_deref(), Some("nope"));
    let unbound = Cell {
        keys: Some(vec![]),
        token: None,
        text: None,
    };
    assert_eq!(cell_label(&unbound), "Disabled");
}

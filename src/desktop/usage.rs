use eframe::egui::{self, Grid, ScrollArea, Ui};
use serde_json::{Value, json};

use super::Desktop;

pub(super) struct SessionUsage {
    session: String,
    request: String,
    result: Option<Result<Value, String>>,
    show_diagnostics: bool,
}

impl SessionUsage {
    pub(super) fn event(&mut self, session: &str, event: &Value) {
        if self.session != session
            || event["id"] != self.request
            || event["type"] != "response"
            || event["command"] != "get_session_stats"
        {
            return;
        }
        self.result = Some(if event["success"] == true && event["data"].is_object() {
            Ok(event["data"].clone())
        } else {
            Err(event["error"]
                .as_str()
                .unwrap_or("OMP did not return session statistics.")
                .into())
        });
    }

    pub(super) fn failed(&mut self, session: &str, id: &str, error: &str) -> bool {
        if self.session != session || self.request != id {
            return false;
        }
        self.result = Some(Err(error.into()));
        true
    }

    pub(super) fn lost_events(&mut self, session: &str) {
        if self.session == session && self.result.is_none() {
            self.result = Some(Err(
                "The OMP event stream changed. Refresh to request current usage.".into(),
            ));
        }
    }
}

impl Desktop {
    pub(super) fn open_session_usage(&mut self, session: &str) -> Option<String> {
        let request = self.action(session, "get_session_stats", json!({}))?;
        let show_diagnostics = self
            .session_usage
            .as_ref()
            .is_some_and(|usage| usage.session == session && usage.show_diagnostics);
        self.session_usage = Some(SessionUsage {
            session: session.into(),
            request: request.clone(),
            result: None,
            show_diagnostics,
        });
        Some(request)
    }

    pub(super) fn session_usage_window(&mut self, ctx: &egui::Context) {
        let Some(usage) = &mut self.session_usage else {
            return;
        };
        if self.local.view.session.as_deref() != Some(usage.session.as_str()) {
            self.session_usage = None;
            return;
        }
        let modal = egui::Modal::new(egui::Id::unique("session-usage")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 32.0).clamp(160.0, 490.0));
            ui.heading("Session usage");
            let diagnostics = usage
                .result
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .and_then(|stats| stats["diagnostics"].as_array());
            if diagnostics.is_some() {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut usage.show_diagnostics, false, "Usage");
                    ui.selectable_value(&mut usage.show_diagnostics, true, "Diagnostics");
                });
            }
            let height = (ctx.content_rect().height() - 188.0).max(60.0);
            ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| match &usage.result {
                    Some(Ok(stats)) => {
                        if let Some(sections) = diagnostics.filter(|_| usage.show_diagnostics) {
                            draw_diagnostics(ui, sections);
                        } else {
                            draw_stats(ui, stats);
                        }
                    }
                    Some(Err(error)) => {
                        ui.label(error);
                    }
                    None => {
                        ui.weak("Loading usage…");
                    }
                });
            ui.horizontal(|ui| {
                let close = ui.button("Close").clicked();
                let refresh = ui
                    .add_enabled(usage.result.is_some(), egui::Button::new("Refresh"))
                    .clicked();
                (close, refresh)
            })
            .inner
        });
        if modal.inner.0 || modal.should_close() {
            self.session_usage = None;
            self.focus_composer = true;
        } else if modal.inner.1 {
            let session = usage.session.clone();
            self.open_session_usage(&session);
        }
    }
}

fn draw_diagnostics(ui: &mut Ui, sections: &[Value]) {
    for section in sections {
        let (Some(title), Some(rows)) = (section["title"].as_str(), section["rows"].as_array())
        else {
            continue;
        };
        draw_rows(
            ui,
            title,
            rows.iter().filter_map(|row| {
                Some((row["label"].as_str()?, row["value"].as_str()?.to_owned()))
            }),
        );
    }
}

fn draw_stats(ui: &mut Ui, stats: &Value) {
    section(
        ui,
        "Session",
        stats,
        &[("ID", "sessionId"), ("File", "sessionFile")],
    );
    section(
        ui,
        "Messages",
        stats,
        &[
            ("User", "userMessages"),
            ("Assistant", "assistantMessages"),
            ("Tool calls", "toolCalls"),
            ("Tool results", "toolResults"),
            ("Total", "totalMessages"),
        ],
    );
    section(
        ui,
        "Tokens",
        &stats["tokens"],
        &[
            ("Input", "input"),
            ("Output", "output"),
            ("Reasoning", "reasoning"),
            ("Cache read", "cacheRead"),
            ("Cache write", "cacheWrite"),
            ("Total", "total"),
        ],
    );
    section(
        ui,
        "Context",
        &stats["contextUsage"],
        &[("Used", "tokens"), ("Window", "contextWindow")],
    );
    let aiu = &stats["aiu"];
    let credits = &stats["credits"];
    let cost = json!({
        "total": stats["cost"].as_f64().filter(|&n| n > 0.0).map(|n| format!("{n:.4}")),
        "premium": stats["premiumRequests"].as_f64().filter(|&n| n > 0.0),
        "aiu": aiu["nano"].as_f64().map(|n| format!("{:.4}", n / 1_000_000_000.0)),
        "unknown": aiu["unknownCalls"].as_u64().filter(|&n| n > 0),
        "credits": credits["cost"],
        "committed": credits["committedCost"],
        "acu": credits["acuCost"],
    });
    section(
        ui,
        "Cost",
        &cost,
        &[
            ("Total", "total"),
            ("Premium requests", "premium"),
            ("AI credits reported", "aiu"),
            ("Calls without billing", "unknown"),
            ("Credits", "credits"),
            ("Committed credits", "committed"),
            ("Committed ACU", "acu"),
        ],
    );
    for (title, key) in [
        ("Served models", "routedModels"),
        ("Edit rejections", "editRejections"),
    ] {
        if let Some(values) = stats[key].as_object() {
            let mut rows: Vec<_> = values
                .keys()
                .map(|name| (name.as_str(), name.as_str()))
                .collect();
            rows.sort_by(|&(_, left), &(_, right)| {
                values[right]
                    .as_u64()
                    .cmp(&values[left].as_u64())
                    .then(left.cmp(right))
            });
            section(ui, title, &stats[key], &rows);
        }
    }
}

fn section(ui: &mut Ui, title: &str, data: &Value, fields: &[(&str, &str)]) {
    let rows = fields.iter().filter_map(|&(label, key)| {
        let value = &data[key];
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => return None,
        };
        Some((label, text))
    });
    draw_rows(ui, title, rows);
}

fn draw_rows<'a>(ui: &mut Ui, title: &str, rows: impl Iterator<Item = (&'a str, String)>) {
    let mut rows = rows.peekable();
    if rows.peek().is_some() {
        ui.add_space(5.0);
        ui.strong(title);
        Grid::new(title).num_columns(2).show(ui, |ui| {
            for (label, text) in rows {
                ui.weak(label);
                ui.add(egui::Label::new(text).wrap().selectable(true));
                ui.end_row();
            }
        });
    }
}

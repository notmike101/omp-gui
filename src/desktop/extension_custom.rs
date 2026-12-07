use eframe::egui::{self, Event, ScrollArea};
use serde_json::{Value, json};

use super::{Desktop, terminal::terminal_bytes};

#[derive(Default)]
pub(super) struct CustomDialog {
    id: String,
    preedit: String,
    size: Option<(u16, u16)>,
}

impl Desktop {
    pub(super) fn active_custom_dialog(&self) -> Option<&Value> {
        let session = self.local.view.session.as_ref()?;
        self.transcripts
            .get(session)?
            .dialogs
            .front()
            .filter(|frame| frame["method"] == "custom")
    }

    pub(super) fn custom_input_active(&self, ctx: &egui::Context) -> bool {
        self.active_custom_dialog().is_some_and(|frame| {
            frame["overlay"] != false
                || (self.settings.is_none()
                    && !self.tool_fills_window()
                    && !(self.local.view.side_open
                        && self.local.view.side_tab == super::SideTab::Terminal
                        && self.terminals.input_focused(ctx)))
        })
    }

    pub(super) fn prepare_custom_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(frame) = self.active_custom_dialog().cloned() else {
            self.focus_composer |= !self.custom_dialog.id.is_empty();
            self.custom_dialog = CustomDialog::default();
            return false;
        };
        let session = self
            .local
            .view
            .session
            .clone()
            .expect("active custom dialog has a session");
        let id = frame["id"].as_str().unwrap_or_default();
        if self.custom_dialog.id != id {
            self.custom_dialog = CustomDialog {
                id: id.to_owned(),
                ..Default::default()
            };
        }
        if self.custom_input_active(ctx) {
            let events: Vec<_> = ctx.input_mut(|input| {
                input
                    .events
                    .extract_if(.., |event| {
                        matches!(
                            event,
                            Event::Key { .. }
                                | Event::Text(_)
                                | Event::Paste(_)
                                | Event::Ime(_)
                                | Event::Copy
                        )
                    })
                    .collect()
            });
            let bytes = terminal_bytes(&events, &mut self.custom_dialog.preedit, false, true);
            if let Ok(input) = String::from_utf8(bytes)
                && !input.is_empty()
            {
                let end = input.floor_char_boundary(8192);
                self.action(
                    &session,
                    "extension_ui_response",
                    json!({"id":id,"data":{"input":&input[..end]}}),
                );
            }
        }
        if frame["overlay"] == false {
            return false;
        }
        let rect = ctx.content_rect();
        let fullscreen = frame["fullscreen"] == true;
        let width = (rect.width() - 64.0)
            .min(if fullscreen { f32::INFINITY } else { 720.0 })
            .max(160.0);
        let height = (rect.height() - 120.0)
            .min(if fullscreen { f32::INFINITY } else { 480.0 })
            .max(80.0);
        let modal = egui::Modal::new(egui::Id::unique(("omp-custom", id))).show(ctx, |ui| {
            ui.set_width(width);
            ui.heading("OMP extension");
            self.draw_custom_view(ui, &frame, height)
        });
        self.update_custom_view(&session, id, modal.inner);
        true
    }

    pub(super) fn inline_custom_view(&mut self, ui: &mut egui::Ui, session: &str) -> bool {
        let Some(frame) = self
            .active_custom_dialog()
            .filter(|frame| frame["overlay"] == false)
            .cloned()
        else {
            return false;
        };
        let id = frame["id"].as_str().unwrap_or_default();
        let height = (ui.ctx().content_rect().height() * 0.4).clamp(80.0, 320.0);
        let result = ui
            .push_id(("inline-custom", id), |ui| {
                ui.set_min_width(ui.available_width());
                ui.weak("OMP extension");
                self.draw_custom_view(ui, &frame, height)
            })
            .inner;
        self.update_custom_view(session, id, result);
        true
    }

    fn draw_custom_view(
        &self,
        ui: &mut egui::Ui,
        frame: &Value,
        height: f32,
    ) -> (bool, (u16, u16)) {
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let cell = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(1.0);
        let size = (
            ((ui.available_width() / cell) as u16).clamp(20, 240),
            ((height / row_height) as u16).clamp(4, 80),
        );
        ScrollArea::both()
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| {
                for line in frame["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(omp_gui::extension_presentation::display_text(
                                line,
                            ))
                            .monospace(),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                }
            });
        if !self.custom_dialog.preedit.is_empty() {
            ui.weak(&self.custom_dialog.preedit);
        }
        (ui.button("Cancel").clicked(), size)
    }

    fn update_custom_view(&mut self, session: &str, id: &str, (cancel, size): (bool, (u16, u16))) {
        if cancel {
            self.action(
                session,
                "extension_ui_response",
                json!({"id":id,"cancelled":true}),
            );
        } else if self.custom_dialog.size != Some(size)
            && self
                .action(
                    session,
                    "extension_ui_response",
                    json!({"id":id,"data":{"columns":size.0,"rows":size.1}}),
                )
                .is_some()
        {
            self.custom_dialog.size = Some(size);
        }
    }
}

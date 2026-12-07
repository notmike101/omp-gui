use eframe::egui::{
    self, Event, ScrollArea,
    scroll_area::{DragScroll, ScrollSource},
};
use serde_json::{Value, json};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};

use super::{
    Desktop,
    terminal::{MouseReports, terminal_bytes},
};

#[derive(Default)]
pub(super) struct CustomDialog {
    id: String,
    preedit: String,
    size: Option<(u16, u16)>,
    mouse: MouseReports,
    pointer_inside: bool,
}

struct ViewInput {
    cancel: bool,
    size: (u16, u16),
    pointer: Vec<u8>,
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
        self.update_custom_view(&session, &frame, modal.inner);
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
        self.update_custom_view(session, &frame, result);
        true
    }

    fn draw_custom_view(&mut self, ui: &mut egui::Ui, frame: &Value, height: f32) -> ViewInput {
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let cell = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(1.0);
        let size = (
            ((ui.available_width() / cell) as u16).clamp(20, 240),
            ((height / row_height) as u16).clamp(4, 80),
        );
        let mouse_mode = match frame["mouse"].as_str().filter(|_| frame["paint"].is_u64()) {
            Some("click") => MouseProtocolMode::PressRelease,
            Some("drag") => MouseProtocolMode::ButtonMotion,
            Some("any") => MouseProtocolMode::AnyMotion,
            _ => MouseProtocolMode::None,
        };
        let mouse_enabled = mouse_mode != MouseProtocolMode::None;
        let columns = frame["columns"]
            .as_u64()
            .unwrap_or(u64::from(size.0))
            .clamp(20, 240) as u16;
        let row_size = egui::vec2(cell * f32::from(columns), row_height);
        let mut pointer = Vec::new();
        ScrollArea::both()
            .max_height(height)
            .min_scrolled_height(height)
            .scroll_source(if mouse_enabled {
                ScrollSource {
                    mouse_wheel: false,
                    drag: DragScroll::Never,
                    ..ScrollSource::default()
                }
            } else {
                ScrollSource::default()
            })
            .show(ui, |ui| {
                let start = ui.next_widget_position();
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut rows = 0_u16;
                for line in frame["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(80)
                {
                    ui.allocate_ui_with_layout(
                        row_size,
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        omp_gui::extension_presentation::display_text(line),
                                    )
                                    .monospace(),
                                )
                                .selectable(!mouse_enabled)
                                .wrap_mode(egui::TextWrapMode::Extend),
                            )
                        },
                    );
                    rows += 1;
                }
                let grid = egui::Rect::from_min_size(
                    start,
                    egui::vec2(row_size.x, row_height * f32::from(rows)),
                );
                let visible = grid.intersect(ui.clip_rect());
                let inside = mouse_enabled && rows > 0 && ui.rect_contains_pointer(visible);
                let local = ui
                    .ctx()
                    .layer_transform_from_global(ui.layer_id())
                    .unwrap_or_default();
                ui.input(|input| {
                    self.custom_dialog.mouse.collect(
                        mouse_mode,
                        MouseProtocolEncoding::Sgr,
                        input,
                        inside,
                        |pos, captured| {
                            let pos = local * pos;
                            if rows == 0 || !(captured || visible.contains(pos)) {
                                return None;
                            }
                            let offset = pos - start;
                            Some((
                                ((offset.x / cell) as u16).min(columns - 1) + 1,
                                ((offset.y / row_height) as u16).min(rows - 1) + 1,
                            ))
                        },
                        &mut pointer,
                    )
                });
                if mouse_enabled && !inside && self.custom_dialog.pointer_inside {
                    pointer.extend_from_slice(b"\x1b[O");
                }
                self.custom_dialog.pointer_inside = inside;
            });
        if !self.custom_dialog.preedit.is_empty() {
            ui.weak(&self.custom_dialog.preedit);
        }
        ViewInput {
            cancel: ui.button("Cancel").clicked(),
            size,
            pointer,
        }
    }

    fn update_custom_view(&mut self, session: &str, frame: &Value, input: ViewInput) {
        let id = frame["id"].as_str().unwrap_or_default();
        let ViewInput {
            cancel,
            size,
            pointer,
        } = input;
        if cancel {
            self.action(
                session,
                "extension_ui_response",
                json!({"id":id,"cancelled":true}),
            );
            return;
        }
        if let Ok(pointer) = String::from_utf8(pointer)
            && !pointer.is_empty()
        {
            let end = pointer.len().min(8192);
            self.action(
                session,
                "extension_ui_response",
                json!({"id":id,"data":{"input":&pointer[..end],"paint":frame["paint"]}}),
            );
        }
        if self.custom_dialog.size != Some(size)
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

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::{
    self, Event, ScrollArea,
    scroll_area::{DragScroll, ScrollSource},
};
use serde_json::{Value, json};
use vt100::{Color, MouseProtocolEncoding, MouseProtocolMode};

use super::{
    Desktop, render,
    terminal::{MouseReports, TerminalQueries, palette, terminal_bytes, terminal_parser},
};

#[derive(Default)]
pub(super) struct CustomDialog {
    id: String,
    preedit: String,
    size: Option<(u16, u16)>,
    mouse: MouseReports,
    pointer_inside: bool,
    terminal: Option<ExtensionTerminal>,
}

struct ExtensionTerminal {
    id: String,
    cursor: u64,
    parser: vt100::Parser<TerminalQueries>,
}

impl ExtensionTerminal {
    fn receive(slot: &mut Option<Self>, frame: &Value) {
        let data = &frame["terminal"];
        let Some(id) = data["id"].as_str() else {
            *slot = None;
            return;
        };
        let (Some(offset), Some(encoded)) = (data["offset"].as_u64(), data["data"].as_str()) else {
            return;
        };
        let cols = frame["columns"].as_u64().unwrap_or(80).clamp(20, 240) as u16;
        let rows = frame["rows"].as_u64().unwrap_or(24).clamp(4, 80) as u16;
        if slot
            .as_ref()
            .is_none_or(|terminal| terminal.id != id || terminal.cursor < offset)
        {
            *slot = Some(Self {
                id: id.into(),
                cursor: offset,
                parser: terminal_parser(rows, cols),
            });
        }
        let Some(terminal) = slot else { return };
        if terminal.parser.screen().size() != (rows, cols) {
            terminal.parser.screen_mut().set_size(rows, cols);
        }
        if encoded.len() <= 90_000
            && let Ok(bytes) = STANDARD.decode(encoded)
            && let Ok(skip) = usize::try_from(terminal.cursor.saturating_sub(offset))
            && let Some(new_bytes) = bytes.get(skip..)
        {
            terminal.parser.process(new_bytes);
            terminal.cursor = offset.saturating_add(bytes.len() as u64);
        }
    }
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

    pub(super) fn custom_fullscreen(&self) -> bool {
        self.active_custom_dialog()
            .is_some_and(|frame| frame["overlay"] != false && frame["fullscreen"] == true)
    }

    pub(super) fn prepare_custom_dialog(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx().clone();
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
        ExtensionTerminal::receive(&mut self.custom_dialog.terminal, &frame);
        if self.custom_input_active(&ctx) {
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
            let mut bytes = Vec::new();
            let mut application_cursor = false;
            let mut bracketed_paste = true;
            let terminal_id = self.custom_dialog.terminal.as_mut().map(|terminal| {
                application_cursor = terminal.parser.screen().application_cursor();
                bracketed_paste = terminal.parser.screen().bracketed_paste();
                bytes = std::mem::take(&mut terminal.parser.callbacks_mut().0);
                terminal.id.clone()
            });
            bytes.extend(terminal_bytes(
                &events,
                &mut self.custom_dialog.preedit,
                application_cursor,
                bracketed_paste,
            ));
            if let Ok(input) = String::from_utf8(bytes)
                && !input.is_empty()
            {
                let end = input.floor_char_boundary(8192);
                let mut data = json!({"input":&input[..end]});
                if let Some(id) = terminal_id {
                    data["terminalId"] = json!(id);
                }
                self.action(
                    &session,
                    "extension_ui_response",
                    json!({"id":id,"data":data}),
                );
            }
        }
        if frame["overlay"] == false {
            return false;
        }
        if self.custom_fullscreen() {
            let input = egui::CentralPanel::default()
                .frame(render::frame(ui, render::BASE, 0))
                .show(ui, |ui| {
                    let mut footer = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                    if !self.custom_dialog.preedit.is_empty() {
                        footer += ui.text_style_height(&egui::TextStyle::Body)
                            + ui.spacing().item_spacing.y;
                    }
                    let height = (ui.available_height() - footer).max(1.0);
                    self.draw_custom_view(ui, &frame, height, true)
                })
                .inner;
            self.update_custom_view(&session, &frame, input);
            return true;
        }
        let rect = ctx.content_rect();
        let width = (rect.width() - 64.0).clamp(160.0, 720.0);
        let height = (rect.height() - 120.0).clamp(80.0, 480.0);
        let modal = egui::Modal::new(egui::Id::unique(("omp-custom", id))).show(&ctx, |ui| {
            ui.set_width(width);
            ui.heading("OMP extension");
            self.draw_custom_view(ui, &frame, height, false)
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
                self.draw_custom_view(ui, &frame, height, false)
            })
            .inner;
        self.update_custom_view(session, &frame, result);
        true
    }

    fn draw_custom_view(
        &mut self,
        ui: &mut egui::Ui,
        frame: &Value,
        height: f32,
        fullscreen: bool,
    ) -> ViewInput {
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let cell = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(1.0);
        let size = (
            ((ui.available_width() / cell) as u16).clamp(20, 240),
            ((height / row_height) as u16).clamp(4, 80),
        );
        let screen = self
            .custom_dialog
            .terminal
            .as_ref()
            .map(|terminal| terminal.parser.screen());
        let mouse_mode = if let Some(screen) = screen {
            screen.mouse_protocol_mode()
        } else {
            match frame["mouse"].as_str().filter(|_| frame["paint"].is_u64()) {
                Some("click") => MouseProtocolMode::PressRelease,
                Some("drag") => MouseProtocolMode::ButtonMotion,
                Some("any") => MouseProtocolMode::AnyMotion,
                _ => MouseProtocolMode::None,
            }
        };
        let encoding = screen.map_or(
            MouseProtocolEncoding::Sgr,
            vt100::Screen::mouse_protocol_encoding,
        );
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
            .auto_shrink([!fullscreen, !fullscreen])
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
                let lines: Vec<_> = frame["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(80)
                    .collect();
                let rows = screen.map_or(lines.len() as u16, |screen| screen.size().0);
                for row in 0..rows {
                    ui.allocate_ui_with_layout(
                        row_size,
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let text = if let Some(screen) = screen {
                                terminal_row(ui, screen, row, &font, row_size)
                            } else {
                                extension_row(ui, lines[usize::from(row)], &font, columns, row_size)
                            };
                            ui.add(
                                egui::Label::new(text)
                                    .selectable(!mouse_enabled)
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            )
                        },
                    );
                }
                if let Some(screen) = screen
                    && !screen.hide_cursor()
                {
                    let (row, col) = screen.cursor_position();
                    let at = start + egui::vec2(f32::from(col) * cell, f32::from(row) * row_height);
                    ui.painter().vline(
                        at.x,
                        at.y..=at.y + row_height,
                        egui::Stroke::new(1.0, render::tint(ui, render::ACCENT)),
                    );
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
                        encoding,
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
                if screen.is_none() && mouse_enabled && !inside && self.custom_dialog.pointer_inside
                {
                    pointer.extend_from_slice(b"\x1b[O");
                }
                self.custom_dialog.pointer_inside = inside;
            });
        if !self.custom_dialog.preedit.is_empty() {
            ui.weak(&self.custom_dialog.preedit);
        }
        ViewInput {
            cancel: ui
                .button(if fullscreen {
                    "Cancel extension"
                } else {
                    "Cancel"
                })
                .clicked(),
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
            let data = if let Some(terminal) = &self.custom_dialog.terminal {
                json!({"input":&pointer[..end],"terminalId":terminal.id})
            } else {
                json!({"input":&pointer[..end],"paint":frame["paint"]})
            };
            self.action(
                session,
                "extension_ui_response",
                json!({"id":id,"data":data}),
            );
        }
        if self.custom_dialog.size != Some(size) {
            let mut data = json!({"columns":size.0,"rows":size.1});
            if self.hello.as_ref().is_some_and(|hello| {
                hello
                    .capabilities
                    .iter()
                    .any(|name| name == "extension-terminal")
            }) {
                data["terminalSupported"] = json!(true);
            }
            if self
                .action(
                    session,
                    "extension_ui_response",
                    json!({"id":id,"data":data}),
                )
                .is_some()
            {
                self.custom_dialog.size = Some(size);
            }
        }
    }
}

fn extension_row(
    ui: &egui::Ui,
    line: &str,
    font: &egui::FontId,
    columns: u16,
    size: egui::Vec2,
) -> egui::WidgetText {
    let line = line.lines().next().unwrap_or_default();
    if line.is_ascii() && !line.chars().any(char::is_control) {
        return egui::RichText::new(line).monospace().into();
    }
    let mut parser = vt100::Parser::new(1, columns, 0);
    parser.process(&line.as_bytes()[..line.floor_char_boundary(2048)]);
    terminal_row(ui, parser.screen(), 0, font, size)
}

fn terminal_row(
    ui: &egui::Ui,
    screen: &vt100::Screen,
    row: u16,
    font: &egui::FontId,
    size: egui::Vec2,
) -> egui::WidgetText {
    let (_, columns) = screen.size();
    let theme_fg = render::tint(ui, render::TEXT);
    let theme_bg = render::tint(ui, render::BASE);
    let contrast = render::high_contrast(ui.ctx());
    let bold = ui
        .ctx()
        .data_mut(|data| data.get_temp(egui::Id::unique("monospace-bold")))
        .unwrap_or(false);
    let end = (0..columns)
        .rfind(|col| {
            screen.cell(row, *col).is_some_and(|cell| {
                cell.has_contents()
                    || cell.is_wide_continuation()
                    || cell.inverse()
                    || cell.bgcolor() != Color::Default
            })
        })
        .map_or(0, |col| col + 1);
    let mut job = egui::text::LayoutJob::default();
    let mut advance = 0.0;
    for col in 0..end {
        let Some(cell) = screen
            .cell(row, col)
            .filter(|cell| !cell.is_wide_continuation())
        else {
            continue;
        };
        let (mut color, mut background) = if contrast {
            (theme_fg, theme_bg)
        } else {
            (
                palette(cell.fgcolor(), theme_fg),
                palette(cell.bgcolor(), theme_bg),
            )
        };
        if cell.inverse() {
            std::mem::swap(&mut color, &mut background);
        }
        if cell.dim() && !contrast {
            color = background.lerp_to_gamma(color, 0.65);
        }
        let mut font_id = font.clone();
        if cell.bold() && bold {
            font_id.family = egui::FontFamily::Name("Consolas Bold".into());
        }
        let text = if cell.has_contents() {
            cell.contents()
        } else {
            " "
        };
        let x = f32::from(col) * (size.x / f32::from(columns));
        let width = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), font_id.clone(), color)
                .size()
                .x
        });
        job.append(
            text,
            x - advance,
            egui::TextFormat {
                font_id,
                color,
                background: if cell.inverse() || (!contrast && cell.bgcolor() != Color::Default) {
                    background
                } else {
                    egui::Color32::TRANSPARENT
                },
                expand_bg: 0.0,
                line_height: Some(size.y),
                italics: cell.italic(),
                underline: if cell.underline() {
                    egui::Stroke::new(1.0, color)
                } else {
                    egui::Stroke::NONE
                },
                ..Default::default()
            },
        );
        advance = x + width;
    }
    job.into()
}

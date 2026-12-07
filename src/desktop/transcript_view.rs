use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

use eframe::egui::text_selection::LabelSelectionState;
use eframe::egui::{self, Key, RichText, ScrollArea, Ui, UiBuilder};

use super::{
    Desktop,
    render::{self, ACCENT, AccessibleDisclosure, MUTED},
    state::Position,
    transcript::{self, Message},
};

#[derive(Default)]
pub(super) struct TranscriptView {
    pub search: Option<Find>,
    restored: HashSet<(String, bool)>,
    selections: HashMap<String, Range<usize>>,
}

impl TranscriptView {
    pub fn reset_scroll(&mut self) {
        self.restored.clear();
        self.selections.clear();
    }
}

#[derive(Default)]
pub(super) struct Find {
    query: String,
    matches: Vec<usize>,
    current: Option<usize>,
    generation: Option<u64>,
    focus: bool,
    jump: Option<usize>,
}

impl Find {
    pub fn open() -> Self {
        Self {
            focus: true,
            ..Self::default()
        }
    }

    fn update(&mut self, transcript: &transcript::Transcript) {
        self.generation = Some(transcript.generation);
        let needle = self.query.trim().to_lowercase();
        self.matches.clear();
        if !needle.is_empty() {
            self.matches
                .extend(
                    transcript
                        .messages
                        .iter()
                        .enumerate()
                        .filter_map(|(index, message)| {
                            (message.text.to_lowercase().contains(&needle)
                                || message.details.iter().any(|(title, text)| {
                                    title.to_lowercase().contains(&needle)
                                        || text.to_lowercase().contains(&needle)
                                }))
                            .then_some(index)
                        }),
                );
        }
        self.current = self.current.filter(|index| *index < self.matches.len());
    }

    fn advance(&mut self, reverse: bool) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let next = match (self.current, reverse) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(index), false) => (index + 1) % count,
            (Some(index), true) => (index + count - 1) % count,
        };
        self.current = Some(next);
        self.jump = Some(self.matches[next]);
    }
}

impl Desktop {
    pub(super) fn show_transcript(&mut self, ui: &mut Ui, session: &str) {
        if self
            .transcripts
            .get(session)
            .is_some_and(|t| t.plan_enabled)
        {
            ui.label("Plan mode");
        }
        let plan_paused = self.transcripts.get(session).is_some_and(|t| t.plan_paused);
        if plan_paused {
            ui.horizontal(|ui| {
                ui.label("Plan paused");
                if ui.small_button("Discard").clicked() {
                    self.action(
                        session,
                        "set_plan_mode",
                        serde_json::json!({"enabled": false}),
                    );
                }
            });
        }
        if self
            .transcripts
            .get(session)
            .is_some_and(|t| t.vibe_enabled)
        {
            ui.label("Vibe mode");
        }
        if let Some((status, limit)) = self
            .transcripts
            .get(session)
            .filter(|t| t.loop_supported)
            .and_then(|t| t.repeat_loop.clone())
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(status);
                if let Some(limit) = limit {
                    ui.weak(limit);
                }
                if ui.button("Pause loop").clicked() {
                    self.action(session, "loop", serde_json::json!({"op":"pause"}));
                }
                if ui.button("End loop").clicked() {
                    self.action(session, "loop", serde_json::json!({"op":"disable"}));
                }
            });
        }
        let Some(transcript) = self.transcripts.get_mut(session) else {
            return;
        };
        if transcript.gap {
            ui.label(
                RichText::new("Some events expired. Recovering history from OMP.")
                    .small()
                    .color(render::tint(ui, MUTED)),
            );
        }
        if let Some(goal) = &transcript.goal {
            ui.horizontal_wrapped(|ui| {
                ui.label(goal.summary()).on_hover_text(&goal.objective);
            });
        }
        if let Some(notice) = &transcript.notice {
            ui.label(RichText::new(notice).color(render::tint(ui, ACCENT)));
        }
        if transcript.attached && !transcript.running_tools.is_empty() {
            let names: Vec<_> = transcript
                .running_tools
                .values()
                .map(String::as_str)
                .take(8)
                .collect();
            let extra = transcript.running_tools.len() - names.len();
            let suffix = if extra > 0 {
                format!(" and {extra} more")
            } else {
                String::new()
            };
            ui.label(format!("Running tools · {}{suffix}", names.join(", ")));
        }
        if let Some(url) = transcript.mcp_auth_url.as_deref()
            && let Ok(parsed) = url::Url::parse(url)
            && let Some(host) = parsed.host_str()
        {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("MCP authorization at {host}"));
                if ui.button("Open authorization in browser").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            });
        }
        if let Some(result) = &transcript.mcp_result {
            egui::CollapsingHeader::new("MCP connection result")
                .id_salt((session, "mcp-check"))
                .default_open(true)
                .show_accessible(ui, |ui| {
                    ScrollArea::vertical()
                        .id_salt("mcp-tools")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(result).selectable(true));
                        });
                    if let Some(command) = &transcript.mcp_reauth_command
                        && ui.button("Copy OAuth reauthorization command").clicked()
                    {
                        ui.ctx().copy_text(command.clone());
                    }
                });
        }
        if !transcript.command_output.is_empty() {
            egui::CollapsingHeader::new("OMP command output")
                .id_salt((session, "command-output"))
                .default_open(true)
                .show_accessible(ui, |ui| {
                    ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for (index, (_, output)) in
                            transcript.command_output.iter().rev().enumerate()
                        {
                            if index > 0 {
                                ui.separator();
                            }
                            ui.add(egui::Label::new(output).selectable(true));
                        }
                    });
                });
        }
        let event_log = self.local.view.event_log;
        let mut area = ScrollArea::vertical()
            .id_salt((session, event_log))
            .auto_shrink([false, false]);
        if event_log {
            let prior = self.local.view.event_scroll.get(session).copied();
            if !transcript.events.is_empty()
                && self.transcript_view.restored.insert((session.into(), true))
                && let Some(offset) = prior
            {
                area = area.vertical_scroll_offset(offset);
            }
            let output = area.stick_to_bottom(prior.is_none()).show(ui, |ui| {
                for (seq, event) in &transcript.events {
                    let title = format!("{seq}  {}", transcript::field(event, "type"));
                    egui::CollapsingHeader::new(title)
                        .id_salt(seq)
                        .show_accessible(ui, |ui| {
                            ScrollArea::horizontal().show(ui, |ui| {
                                render::code(
                                    ui,
                                    &serde_json::to_string_pretty(event).unwrap_or_default(),
                                    false,
                                )
                            });
                        });
                }
            });
            if !transcript.events.is_empty() {
                let offset = output.state.clamped_offset().y;
                save_position(
                    &mut self.local.view.event_scroll,
                    session,
                    (!at_end(&output)).then_some(offset),
                );
            }
            return;
        }

        let mut jump = None;
        let mut close = false;
        if let Some(find) = &mut self.transcript_view.search {
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut find.query)
                        .hint_text("Find in transcript")
                        .desired_width(175.0),
                );
                if std::mem::take(&mut find.focus) {
                    field.request_focus();
                }
                if field.changed() || find.generation != Some(transcript.generation) {
                    if field.changed() {
                        find.current = None;
                    }
                    find.update(transcript);
                    if field.changed() {
                        find.advance(false);
                    }
                }
                let enter = (field.has_focus() || field.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter));
                let previous = ui
                    .add_enabled(!find.matches.is_empty(), egui::Button::new("Previous"))
                    .clicked();
                let next = ui
                    .add_enabled(!find.matches.is_empty(), egui::Button::new("Next"))
                    .clicked();
                if previous || next || enter {
                    find.advance(previous || (enter && ui.input(|i| i.modifiers.shift)));
                    if enter {
                        field.request_focus();
                    }
                }
                ui.label(format!(
                    "{} / {}",
                    find.current.map_or(0, |index| index + 1),
                    find.matches.len()
                ));
                close = ui.small_button("Close").clicked()
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
            });
            jump = find.jump.take();
        }
        if close {
            self.transcript_view.search = None;
        }
        if transcript.messages.is_empty() {
            if transcript.snapshot_ready {
                ui.add_space((ui.available_height() * 0.20).min(96.0));
                ui.vertical_centered(|ui| {
                    ui.label(render::heading(ui, "Start a conversation", 22.0));
                    ui.label(
                        RichText::new(
                            "Ask about the checkout, describe a change, or attach an image.",
                        )
                        .color(render::tint(ui, MUTED)),
                    );
                    if ui.button("Write a message").clicked() {
                        self.focus_composer = true;
                        ui.ctx().request_repaint();
                    }
                });
            } else {
                ui.label(RichText::new("Loading transcript…").color(render::tint(ui, MUTED)));
            }
            return;
        }

        self.transcript_view.show_rows(
            ui,
            area,
            session,
            transcript,
            &mut self.local.view.scroll,
            jump,
        );
    }
}

impl TranscriptView {
    pub(super) fn show_rows(
        &mut self,
        ui: &mut Ui,
        mut area: ScrollArea,
        session: &str,
        transcript: &mut transcript::Transcript,
        positions: &mut HashMap<String, Position>,
        jump: Option<usize>,
    ) -> egui::scroll_area::ScrollAreaOutput<()> {
        let active = self
            .search
            .as_ref()
            .and_then(|find| find.current.map(|index| find.matches[index]));
        let count = transcript.messages.len();
        let changed = transcript.heights.prepare(ui.available_width(), count);
        let heights = &mut transcript.heights;
        let prior = positions.get(session).copied().map(|position| Position {
            row: position.row.min(count - 1),
            ..position
        });
        // A replay can temporarily contain fewer rows than the canonical snapshot.
        let first = transcript.snapshot_ready && self.restored.insert((session.into(), false));
        let mut measuring_anchor = false;
        if let Some(row) = jump {
            area = area.vertical_scroll_offset(heights.top(row));
        } else if (first || (changed && self.restored.contains(&(session.into(), false))))
            && let Some(position) = prior
        {
            // Keep the saved offset while this pass measures the row at its current width.
            measuring_anchor = !heights.is_measured(position.row);
            area = area.vertical_scroll_offset(
                heights.top(position.row) + position.within.min(heights.height(position.row) - 1.0),
            );
        }

        let selection = self.selections.entry(session.into()).or_default();
        let selecting = ui
            .ctx()
            .plugin::<LabelSelectionState>()
            .lock()
            .has_selection();
        let (pressed, down) = ui.input(|i| (i.pointer.any_pressed(), i.pointer.any_down()));
        let output = area
            .stick_to_bottom(prior.is_none() && jump.is_none())
            .show_viewport(ui, |ui, viewport| {
                let visible = heights.row_at(viewport.min.y).saturating_sub(4)
                    ..(heights.row_at(viewport.max.y) + 5).min(count);
                if !selecting && !down || pressed && !ui.input(|i| i.modifiers.shift) {
                    *selection = visible.clone();
                } else if down {
                    *selection = selection.start.min(visible.start)..selection.end.max(visible.end);
                }
                let mut ranges = [
                    visible,
                    if selecting {
                        selection.start.min(count)..selection.end.min(count)
                    } else {
                        0..0
                    },
                ];
                ranges.sort_by_key(|range| range.start);
                if !ranges[0].is_empty() && ranges[0].end >= ranges[1].start {
                    ranges[1] = ranges[0].start..ranges[0].end.max(ranges[1].end);
                    ranges[0] = 0..0;
                }
                let bounds = ui.max_rect();
                ui.set_height(heights.top(count));
                let mut measured = false;
                for row in ranges.into_iter().flatten() {
                    let top = bounds.top() + heights.top(row);
                    let rect = egui::Rect::from_x_y_ranges(bounds.x_range(), top..=top);
                    let response = ui
                        .scope_builder(UiBuilder::new().id_salt(row).max_rect(rect), |ui| {
                            show_message(ui, &transcript.messages[row], active == Some(row));
                        })
                        .response;
                    measured |= heights.measure(
                        row,
                        (response.rect.height() + ui.spacing().item_spacing.y).max(1.0),
                    );
                }
                if measured {
                    ui.ctx().request_repaint();
                }
            });
        if transcript.snapshot_ready && !measuring_anchor {
            let offset = output.state.clamped_offset().y;
            let row = heights.row_at(offset);
            let anchor = Position {
                row,
                within: (offset - heights.top(row)).max(0.0),
            };
            save_position(positions, session, (!at_end(&output)).then_some(anchor));
        }
        output
    }
}

fn at_end<T>(output: &egui::scroll_area::ScrollAreaOutput<T>) -> bool {
    output.content_size.y - output.inner_rect.height() - output.state.clamped_offset().y <= 1.0
}

fn save_position<T>(positions: &mut HashMap<String, T>, session: &str, position: Option<T>) {
    if let Some(position) = position {
        positions.insert(session.into(), position);
    } else {
        positions.remove(session);
    }
}

pub(super) fn show_message(ui: &mut Ui, message: &Message, found: bool) {
    if message.text.is_empty() && message.details.is_empty() && message.tool_result.is_none() {
        return;
    }
    if message.role == "user" {
        ui.scope_builder(
            UiBuilder::new()
                .layout(egui::Layout::top_down(egui::Align::Max))
                .accessibility_label("Your message"),
            |ui| {
                if found {
                    ui.label(
                        RichText::new("Search result")
                            .small()
                            .color(render::tint(ui, ACCENT)),
                    );
                }
                render::frame(ui, render::CARD, 0)
                    .inner_margin(egui::Margin::symmetric(12, 7))
                    .corner_radius(12)
                    .show(ui, |ui| {
                        let wrap = (ui.available_width() * 0.92).min(render::PROSE_WIDTH);
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        let galley = ui.painter().layout(
                            message.text.clone(),
                            font,
                            ui.visuals().text_color(),
                            wrap,
                        );
                        ui.set_width(galley.size().x.ceil());
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            render::text(ui, &message.text);
                        });
                    });
            },
        );
    } else if message.role == "assistant" {
        ui.scope_builder(UiBuilder::new().accessibility_label("OMP response"), |ui| {
            if found {
                ui.label(
                    RichText::new("Search result")
                        .small()
                        .color(render::tint(ui, ACCENT)),
                );
            }
            render::markdown(ui, &message.text);
        });
    } else {
        let role = match message.role.as_str() {
            "toolResult" => "Tool result",
            "fileMention" => "Referenced files",
            "" => "Message",
            other => other,
        };
        ui.horizontal(|ui| {
            ui.label(render::heading(ui, role, 12.0).color(render::tint(ui, MUTED)));
            if let Some((name, failed)) = &message.tool_result {
                if !name.is_empty() {
                    ui.label(RichText::new(name).small());
                }
                if let Some(failed) = failed {
                    ui.label(RichText::new(if *failed { "Failed" } else { "Completed" }).small());
                }
            }
            if found {
                ui.label(
                    RichText::new("Search result")
                        .small()
                        .color(render::tint(ui, ACCENT)),
                );
            }
        });
        if message.role == "toolResult" {
            if !message.text.is_empty() {
                detail(ui, "Output", &message.text);
            }
        } else if message.role == "fileMention" {
            render::text(ui, &message.text);
        } else {
            render::markdown(ui, &message.text);
        }
    }
    for (index, (title, content)) in message.details.iter().enumerate() {
        ui.push_id(index, |ui| detail(ui, title, content));
    }
    ui.add_space(8.0);
}

fn detail(ui: &mut Ui, title: &str, content: &str) {
    egui::CollapsingHeader::new(title).show_accessible(ui, |ui| {
        ScrollArea::horizontal().show(ui, |ui| render::code(ui, content, false));
    });
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn short_replies_sit_on_opposite_edges_of_the_reading_column() {
        for width in [280.0, 800.0] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(width);
                for role in ["user", "assistant"] {
                    let mut message = Message::default();
                    message.role = role.into();
                    message.text = format!("Short {role} reply");
                    show_message(ui, &message, false);
                }
            });
            output.textures_delta.clear();
            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
            for author in ["Your message", "OMP response"] {
                assert!(
                    tree.nodes
                        .iter()
                        .any(|(_, node)| node.label() == Some(author))
                );
            }
            let x = |body: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(text) if text.galley.text() == body => Some(text.pos.x),
                        _ => None,
                    })
                    .unwrap()
            };
            assert!(
                x("Short user reply") > width * 0.5,
                "user at {} on {width}",
                x("Short user reply")
            );
            assert!(x("Short assistant reply") < 25.0);
        }
    }
}

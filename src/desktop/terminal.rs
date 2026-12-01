use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, Event, FontId, Key, RichText, Sense, Ui};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vt100::{Color, Parser};

use super::{
    Desktop, SideTab,
    api::{self, Reply},
    render::{ACCENT, BASE, MUTED, TEXT},
};

#[derive(Deserialize)]
pub(super) struct Terminal {
    id: String,
    workspace_id: String,
    root_id: String,
    cwd: String,
    #[serde(default)]
    environment: Option<String>,
    shell: String,
    session_id: Option<String>,
}

#[derive(Deserialize)]
struct Output {
    bytes: Vec<u8>,
    cursor: u64,
    gap: bool,
    exit_code: Option<i64>,
    closed: bool,
}

struct Screen {
    parser: Parser<TerminalQueries>,
    preedit: String,
    cursor: u64,
    gap: bool,
    ended: bool,
    stop_requested: bool,
    exit: Option<i64>,
    polling: bool,
    resize: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            parser: terminal_parser(24, 80),
            preedit: String::new(),
            cursor: 0,
            gap: false,
            ended: false,
            stop_requested: false,
            exit: None,
            polling: false,
            resize: false,
        }
    }
}

#[derive(Default)]
struct TerminalQueries(Vec<u8>);

impl vt100::Callbacks for TerminalQueries {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        i2: Option<u8>,
        parameters: &[&[u16]],
        command: char,
    ) {
        if command == 'n' && i1.is_none() && i2.is_none() && parameters == [&[6][..]] {
            let (row, column) = screen.cursor_position();
            self.0
                .extend_from_slice(format!("\x1b[{};{}R", row + 1, column + 1).as_bytes());
        }
    }
}

fn terminal_parser(rows: u16, cols: u16) -> Parser<TerminalQueries> {
    Parser::new_with_callbacks(rows, cols, 1000, TerminalQueries::default())
}

#[derive(Default)]
pub(super) struct Terminals {
    entries: Vec<Terminal>,
    screens: HashMap<String, Screen>,
    selected: Option<String>,
    starting: bool,
    resuming: Option<String>,
    closing: bool,
    confirm_stop: Option<String>,
    screen_text: Option<ScreenText>,
    screen_text_return: Option<(egui::Id, egui::LayerId)>,
    pub expanded: bool,
    next_poll: Option<Instant>,
    next_resize: Option<Instant>,
}

struct ScreenText {
    contents: String,
    opener: egui::Id,
    focus: bool,
}

impl Terminals {
    pub fn holds(&self, session: &str) -> bool {
        self.resuming.as_deref() == Some(session)
            || self
                .entries
                .iter()
                .any(|terminal| terminal.session_id.as_deref() == Some(session))
    }

    pub(super) fn show_screen_text(&mut self, ctx: &egui::Context) {
        let Some(snapshot) = self.screen_text.as_mut() else {
            if let Some((opener, layer)) = self.screen_text_return.take() {
                match ctx.memory(|memory| memory.top_modal_layer()) {
                    None => {
                        ctx.memory_mut(|memory| memory.request_focus(opener));
                        ctx.request_repaint();
                    }
                    Some(previous) if previous == layer => {
                        self.screen_text_return = Some((opener, layer));
                        ctx.request_repaint();
                    }
                    Some(_) => {}
                }
            }
            return;
        };
        let modal =
            egui::Modal::new(egui::Id::unique("omp-terminal-screen-text")).show(ctx, |ui| {
                let viewport = ctx.content_rect();
                ui.set_width((viewport.width() - 64.0).clamp(300.0, 640.0));
                let title = ui.heading("Terminal screen text");
                egui::ScrollArea::vertical()
                    .max_height(viewport.height() * 0.6)
                    .show(ui, |ui| {
                        let mut text = snapshot.contents.as_str();
                        let response = ui
                            .add(
                                egui::TextEdit::multiline(&mut text)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(10)
                                    .lock_focus(false),
                            )
                            .labelled_by(title.id);
                        if std::mem::take(&mut snapshot.focus) {
                            response.request_focus();
                        }
                    });
                ui.button("Close").clicked()
            });
        if modal.inner || modal.should_close() {
            // The opener is excluded from the accessibility tree while the modal layer is active.
            self.screen_text_return = Some((snapshot.opener, modal.response.layer_id));
            self.screen_text = None;
            ctx.request_repaint();
        }
    }
}

pub(super) fn can_resume(session: &api::Session, attached: Option<bool>, held: bool) -> bool {
    !session.archived
        && !held
        && attached == Some(false)
        && session
            .omp_file
            .as_deref()
            .is_some_and(|path| !path.is_empty())
}

impl Desktop {
    pub(super) fn can_resume_terminal(&self, session: &api::Session) -> bool {
        self.hello.is_some()
            && !self.connecting
            && !self.terminals.starting
            && can_resume(
                session,
                self.transcripts
                    .get(&session.id)
                    .filter(|transcript| !transcript.epoch.is_empty())
                    .map(|transcript| transcript.attached),
                self.terminals.holds(&session.id),
            )
    }

    pub(super) fn resume_terminal(&mut self, session: &api::Session) {
        if self.can_resume_terminal(session)
            && self.http(
                Reply::TerminalCreated,
                "/v1/terminals/resume",
                None,
                Some(
                    json!({"id": Uuid::new_v4(), "session_id": session.id, "cols": 80, "rows": 24}),
                ),
            )
        {
            self.terminals.starting = true;
            self.terminals.resuming = Some(session.id.clone());
        }
    }

    pub(super) fn provider_login(&mut self) {
        let selected = &self.local.view.selected;
        if self.hello.is_some()
            && !self.connecting
            && !self.terminals.starting
            && !selected.root.is_empty()
        {
            self.terminals.starting = self.http(
                Reply::TerminalCreated, "/v1/terminals/provider-login", None,
                Some(json!({"id": Uuid::new_v4(), "workspace_id": selected.workspace, "root_id": selected.root,
                    "cols": 80, "rows": 24})),
            );
        }
    }

    pub(super) fn selected_root(&self) -> Option<&api::Root> {
        let selected = &self.local.view.selected;
        self.workspaces
            .iter()
            .find(|workspace| workspace.id == selected.workspace)?
            .roots
            .iter()
            .find(|root| root.id == selected.root)
    }

    pub(super) fn terminal_poll(&mut self, now: Instant) {
        if self.local.view.side_tab != SideTab::Terminal
            || !self.local.view.side_open
            || self.terminals.next_poll.is_some_and(|next| now < next)
        {
            return;
        }
        self.terminals.next_poll = Some(now + Duration::from_millis(85));
        let Some(id) = self.terminals.selected.clone() else {
            return;
        };
        let screen = self.terminals.screens.entry(id.clone()).or_default();
        if screen.polling || (screen.ended && screen.exit.is_some()) {
            return;
        }
        screen.polling = true;
        let after = screen.cursor.to_string();
        self.http(
            Reply::TerminalEvents(id.clone()),
            terminal_route(&id, ""),
            Some(("after", after)),
            None,
        );
    }

    pub(super) fn terminal_reply(
        &mut self,
        reply: Reply,
        result: Result<Value, String>,
    ) -> Result<(), String> {
        match reply {
            Reply::Terminals => {
                self.terminals.entries = Self::decode(result)?;
                self.terminals
                    .screens
                    .retain(|id, _| self.terminals.entries.iter().any(|entry| &entry.id == id));
                if self
                    .terminals
                    .selected
                    .as_ref()
                    .is_some_and(|id| !self.terminals.screens.contains_key(id))
                {
                    self.terminals.selected = None;
                }
            }
            Reply::TerminalCreated => {
                self.terminals.starting = false;
                let resuming = self.terminals.resuming.take();
                let terminal: Terminal = match Self::decode(result) {
                    Ok(terminal) => terminal,
                    Err(error) => {
                        if resuming.is_some() {
                            self.http(Reply::Terminals, "/v1/terminals", None, None);
                        }
                        return Err(error);
                    }
                };
                if (terminal.session_id.is_some() || terminal.shell == "omp-login")
                    && terminal.workspace_id == self.local.view.selected.workspace
                    && terminal.root_id == self.local.view.selected.root
                {
                    self.local.view.side_tab = SideTab::Terminal;
                    self.local.view.side_open = true;
                    self.review_error = None;
                    self.loading_side = false;
                    self.request_number += 1;
                    self.terminals.next_poll = None;
                }
                self.terminals.selected = Some(terminal.id.clone());
                self.terminals
                    .screens
                    .entry(terminal.id.clone())
                    .or_default();
                self.terminals
                    .entries
                    .retain(|entry| entry.id != terminal.id);
                self.terminals.entries.push(terminal);
            }
            Reply::TerminalEvents(id) => {
                let Some(screen) = self.terminals.screens.get_mut(&id) else {
                    return Ok(());
                };
                screen.polling = false;
                let output: Output = Self::decode(result)?;
                if output.gap {
                    let (rows, cols) = screen.parser.screen().size();
                    screen.parser = terminal_parser(rows, cols);
                }
                screen.parser.process(&output.bytes);
                let response = std::mem::take(&mut screen.parser.callbacks_mut().0);
                // A replay already includes the output produced after an earlier cursor reply.
                let answer = !output.closed
                    && !response.is_empty()
                    && (screen.cursor != 0 && !output.gap || output.bytes.ends_with(b"\x1b[6n"));
                screen.cursor = output.cursor;
                screen.gap |= output.gap;
                screen.ended = output.closed;
                screen.exit = output.exit_code;
                if answer {
                    self.http(
                        Reply::TerminalInput,
                        terminal_route(&id, "/input"),
                        None,
                        Some(json!({"bytes": response})),
                    );
                }
            }
            Reply::TerminalResized(id, cols, rows) => {
                if let Some(screen) = self.terminals.screens.get_mut(&id) {
                    screen.resize = false;
                    result?;
                    screen.parser.screen_mut().set_size(rows, cols);
                }
            }
            Reply::TerminalClosed(id) => {
                self.terminals.closing = false;
                result?;
                self.terminals.entries.retain(|entry| entry.id != id);
                self.terminals.screens.remove(&id);
                if self.terminals.selected.as_deref() == Some(&id) {
                    self.terminals.selected = None;
                }
            }
            Reply::TerminalStopped(id) => {
                if let Err(error) = result {
                    if let Some(screen) = self.terminals.screens.get_mut(&id) {
                        screen.stop_requested = false;
                    }
                    return Err(error);
                }
            }
            Reply::TerminalInput => {
                result?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn terminal_ui(&mut self, ui: &mut Ui) {
        let target = self
            .selected_root()
            .map(|root| (root.environment.clone(), root.path.clone()));
        let is_wsl = target
            .as_ref()
            .is_some_and(|(env, _)| env.starts_with("wsl:"));
        if let Some((environment, path)) = &target {
            ui.label(format!("Start in {environment} · {path}"));
        }
        let selected_root = &self.local.view.selected;
        let entries = &self.terminals.entries;
        let selected = &mut self.terminals.selected;
        if !entries.iter().any(|entry| {
            Some(&entry.id) == selected.as_ref()
                && entry.workspace_id == selected_root.workspace
                && entry.root_id == selected_root.root
        }) {
            *selected = entries
                .iter()
                .find(|entry| {
                    entry.workspace_id == selected_root.workspace
                        && entry.root_id == selected_root.root
                })
                .map(|entry| entry.id.clone());
        }
        let mut start = None;
        let mut refresh = false;
        ui.horizontal_wrapped(|ui| {
            let can_start =
                self.hello.is_some() && !self.terminals.starting && !selected_root.root.is_empty();
            if ui
                .add_enabled(
                    can_start,
                    egui::Button::new(if is_wsl {
                        "+ WSL shell"
                    } else {
                        "+ PowerShell"
                    }),
                )
                .clicked()
            {
                start = Some(if is_wsl { "wsl" } else { "powershell" });
            }
            if ui
                .add_enabled(can_start, egui::Button::new("+ OMP CLI"))
                .on_hover_text("Separate OMP session for /login and model catalog")
                .clicked()
            {
                start = Some("omp");
            }
            if ui
                .button(if self.terminals.expanded {
                    "Dock"
                } else {
                    "Expand"
                })
                .clicked()
            {
                self.terminals.expanded = !self.terminals.expanded;
            }
            refresh = ui.small_button("Refresh").clicked();
        });
        ui.horizontal_wrapped(|ui| {
            for entry in entries.iter().filter(|entry| {
                entry.workspace_id == selected_root.workspace && entry.root_id == selected_root.root
            }) {
                let name = if entry.session_id.is_some() {
                    "OMP · same saved history"
                } else if entry.shell == "omp-login" {
                    "Provider sign-in"
                } else if entry.shell == "omp" {
                    "OMP CLI"
                } else if entry.shell == "wsl" || is_wsl {
                    "WSL shell"
                } else {
                    "PowerShell"
                };
                ui.selectable_value(
                    selected,
                    Some(entry.id.clone()),
                    format!("{name} · {}", &entry.id[..entry.id.len().min(4)]),
                )
                .on_hover_text(&entry.cwd);
            }
        });
        if refresh {
            self.http(Reply::Terminals, "/v1/terminals", None, None);
        }
        if let Some(shell) = start {
            self.terminals.starting = self.http(Reply::TerminalCreated, "/v1/terminals", None, Some(json!({
                "id": Uuid::new_v4(), "workspace_id": self.local.view.selected.workspace, "root_id": self.local.view.selected.root,
                "shell": shell, "cols": 80, "rows": 24,
            })));
        }
        let Some(id) = self.terminals.selected.clone() else {
            ui.label(
                RichText::new("Open a shell for this workspace root.")
                    .color(super::render::tint(ui, MUTED)),
            );
            return;
        };
        if let Some(entry) = self
            .terminals
            .entries
            .iter()
            .find(|terminal| terminal.id == id)
        {
            let environment = entry
                .environment
                .as_deref()
                .or_else(|| target.as_ref().map(|(env, _)| env.as_str()));
            ui.label(format!(
                "Terminal · {} · {}",
                environment.unwrap_or("Environment unavailable"),
                entry.cwd
            ));
            if entry.session_id.is_some() {
                ui.label("Same saved history. Exit OMP and remove this terminal before reattaching in the workbench.");
            } else if entry.shell == "omp-login" {
                ui.label("OMP loads provider extensions for this environment and may open the workstation browser.");
            }
        }
        let screen = self.terminals.screens.entry(id.clone()).or_default();
        let can_stop = self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|feature| feature == "terminal-terminate")
        });
        let mut close = false;
        let mut interrupt = false;
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Copy screen").clicked() {
                ui.ctx().copy_text(screen.parser.screen().contents());
            }
            let read = ui.small_button("Read screen");
            if read.clicked() {
                self.terminals.screen_text = Some(ScreenText {
                    contents: screen.parser.screen().contents(),
                    opener: read.id,
                    focus: true,
                });
            }
            if screen.ended {
                let status = screen
                    .exit
                    .map_or_else(|| "Closing…".into(), |code| format!("Exited ({code})"));
                ui.label(RichText::new(status).color(super::render::tint(ui, MUTED)));
                close = ui
                    .add_enabled(
                        screen.exit.is_some() && !self.terminals.closing,
                        egui::Button::new("Remove"),
                    )
                    .clicked();
            } else if screen.stop_requested {
                ui.label("Stopping…");
            } else {
                interrupt = ui.small_button("Ctrl+C").clicked();
                if can_stop && ui.small_button("Stop terminal").clicked() {
                    self.terminals.confirm_stop = Some(id.clone());
                }
                ui.label(
                    RichText::new("Click screen to type")
                        .small()
                        .color(super::render::tint(ui, MUTED)),
                );
            }
        });
        if screen.gap {
            ui.label(
                RichText::new("Older terminal output expired.")
                    .small()
                    .color(super::render::tint(ui, MUTED)),
            );
        }
        let (mut bytes, size) = draw_screen(ui, &id, screen);
        if interrupt {
            bytes.push(3);
        }
        let next_resize = &mut self.terminals.next_resize;
        let (rows, cols) = screen.parser.screen().size();
        let now = Instant::now();
        let resizing = !screen.ended
            && !screen.stop_requested
            && !screen.resize
            && size != (cols, rows)
            && next_resize.is_none_or(|next| now >= next);
        if resizing {
            screen.resize = true;
            *next_resize = Some(now + Duration::from_millis(220));
        }
        if !screen.ended && !screen.stop_requested && !bytes.is_empty() {
            for chunk in bytes.chunks(16_384) {
                self.http(
                    Reply::TerminalInput,
                    terminal_route(&id, "/input"),
                    None,
                    Some(json!({"bytes": chunk})),
                );
            }
        }
        if resizing {
            self.http(
                Reply::TerminalResized(id.clone(), size.0, size.1),
                terminal_route(&id, "/resize"),
                None,
                Some(json!({"cols": size.0, "rows": size.1})),
            );
        }
        if close {
            self.terminals.closing = self.http(
                Reply::TerminalClosed(id.clone()),
                terminal_route(&id, ""),
                None,
                None,
            );
        }
    }

    pub(super) fn terminal_stop_confirmation(&mut self, ctx: &egui::Context) {
        let Some(id) = self.terminals.confirm_stop.clone() else {
            return;
        };
        let Some(terminal) = self
            .terminals
            .entries
            .iter()
            .find(|terminal| terminal.id == id)
        else {
            self.terminals.confirm_stop = None;
            return;
        };
        let modal = egui::Modal::new(egui::Id::unique("omp-stop-terminal")).show(ctx, |ui| {
            ui.heading("Stop this terminal?");
            ui.label(format!("Terminal {}", &id[..id.len().min(4)]));
            ui.label(format!("{} · {}", terminal.environment.as_deref().unwrap_or("Environment unavailable"), terminal.cwd));
            ui.label("Stopping ends the interactive process. Terminal output stays available until you remove it.");
            ui.horizontal(|ui| {
                let cancel = ui.button("Cancel").clicked();
                let stop = ui.button("Stop process").clicked();
                (cancel, stop)
            }).inner
        });
        if modal.inner.1 {
            self.terminals.confirm_stop = None;
            if self.http(
                Reply::TerminalStopped(id.clone()),
                terminal_route(&id, "/terminate"),
                None,
                Some(json!({"confirmed":true})),
            ) && let Some(screen) = self.terminals.screens.get_mut(&id)
            {
                screen.stop_requested = true;
            }
        } else if modal.inner.0 || modal.should_close() {
            self.terminals.confirm_stop = None;
        }
    }
}

fn terminal_route(id: &str, suffix: &str) -> String {
    format!("/v1/terminals/{}{suffix}", api::segment(id))
}

fn draw_screen(ui: &mut Ui, id: &str, state: &mut Screen) -> (Vec<u8>, (u16, u16)) {
    let font = FontId::monospace(13.0);
    let size = ui.fonts_mut(|fonts| {
        egui::vec2(
            fonts.glyph_width(&font, 'M').ceil(),
            fonts.row_height(&font).ceil() + 1.0,
        )
    });
    let view = ui.available_size().max(egui::vec2(80.0, 65.0));
    let (rect, response) = ui.allocate_exact_size(view, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Pane, !state.ended, "Terminal screen")
    });
    let response = response.on_hover_cursor(egui::CursorIcon::Text);
    if response.clicked() && !state.ended {
        response.request_focus();
    }
    let origin = rect.min + egui::vec2(6.0, 5.0);
    let (cols, rows) = (
        ((view.x - 12.0) / size.x) as u16,
        ((view.y - 10.0) / size.y) as u16,
    );
    let desired = (cols.clamp(12, 300), rows.clamp(4, 120));
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll != 0.0 {
            let screen = state.parser.screen_mut();
            let lines = ((scroll / size.y).abs().ceil() as usize).max(1);
            let offset = if scroll > 0.0 {
                screen.scrollback().saturating_add(lines)
            } else {
                screen.scrollback().saturating_sub(lines)
            };
            screen.set_scrollback(offset);
        }
    }
    let screen = state.parser.screen();
    let focused = response.has_focus() && ui.input(|input| input.focused);
    if response.gained_focus() || !focused || state.ended {
        state.preedit.clear();
    }
    let (cursor_row, cursor_col) = screen.cursor_position();
    let cursor = origin
        + egui::vec2(
            f32::from(cursor_col) * size.x,
            f32::from(cursor_row) * size.y,
        );
    if focused && !state.ended {
        let to_global = ui
            .ctx()
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default();
        ui.output_mut(|output| {
            output.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: to_global * rect,
                cursor_rect: to_global * egui::Rect::from_min_size(cursor, egui::vec2(1.0, size.y)),
                should_interrupt_composition: false,
            })
        });
    }
    let bytes = if focused && !state.ended {
        ui.input(|input| {
            terminal_bytes(
                &input.events,
                &mut state.preedit,
                screen.application_cursor(),
                screen.bracketed_paste(),
            )
        })
    } else {
        Vec::new()
    };
    let painter = ui.painter().with_clip_rect(rect);
    let contrast = super::render::high_contrast(ui.ctx());
    let system = super::render::system_contrast(ui.ctx());
    let (base, text, accent) = if let Some(system) = system {
        (
            system.background,
            system.foreground,
            super::render::tint(ui, ACCENT),
        )
    } else if contrast {
        (
            super::render::contrast(true, BASE),
            super::render::contrast(true, TEXT),
            super::render::contrast(true, ACCENT),
        )
    } else {
        (BASE, TEXT, ACCENT)
    };
    painter.rect_filled(rect, 5.0, base);
    if focused && contrast {
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(2.0, accent),
            egui::StrokeKind::Inside,
        );
    }
    let (rows, cols) = screen.size();
    for row in 0..rows.min(desired.1) {
        for col in 0..cols.min(desired.0) {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let pos = origin + egui::vec2(f32::from(col) * size.x, f32::from(row) * size.y);
            let width = if cell.is_wide() { size.x * 2.0 } else { size.x };
            let (mut bg, mut fg) = if system.is_some() {
                (base, text)
            } else {
                (palette(cell.bgcolor(), base), palette(cell.fgcolor(), text))
            };
            if cell.inverse() {
                std::mem::swap(&mut bg, &mut fg);
            }
            if bg != base {
                painter.rect_filled(
                    egui::Rect::from_min_size(pos, egui::vec2(width, size.y)),
                    0.0,
                    bg,
                );
            }
            if cell.has_contents() {
                painter.text(
                    pos,
                    egui::Align2::LEFT_TOP,
                    cell.contents(),
                    font.clone(),
                    fg,
                );
                if cell.underline() {
                    let y = pos.y + size.y - 2.0;
                    painter.hline(pos.x..=pos.x + width, y, egui::Stroke::new(1.0, fg));
                }
            }
        }
    }
    if focused && !state.preedit.is_empty() && screen.scrollback() == 0 {
        let galley = painter.layout_no_wrap(state.preedit.clone(), font, text);
        let x = cursor
            .x
            .min(rect.right() - galley.size().x)
            .max(rect.left());
        let preview = egui::Rect::from_min_size(egui::pos2(x, cursor.y), galley.size());
        painter.rect_filled(preview, 0.0, base);
        painter.galley(preview.min, galley, text);
        painter.hline(
            preview.x_range(),
            preview.bottom(),
            egui::Stroke::new(1.0, accent),
        );
    } else if !state.ended && !screen.hide_cursor() && screen.scrollback() == 0 {
        painter.vline(
            cursor.x,
            cursor.y..=cursor.y + size.y,
            egui::Stroke::new(if focused { 2.0 } else { 1.0 }, accent),
        );
    }
    if !bytes.is_empty() {
        state.parser.screen_mut().set_scrollback(0);
    }
    response.on_hover_text(format!("Terminal {}", &id[..id.len().min(8)]));
    (bytes, desired)
}

fn palette(color: Color, default: Color32) -> Color32 {
    const ANSI: [(u8, u8, u8); 16] = [
        (17, 17, 21),
        (220, 104, 117),
        (125, 204, 158),
        (227, 194, 118),
        (130, 165, 242),
        (192, 142, 230),
        (115, 198, 205),
        (219, 218, 227),
        (125, 123, 139),
        (249, 145, 154),
        (154, 226, 177),
        (248, 222, 162),
        (164, 190, 255),
        (220, 174, 253),
        (152, 224, 228),
        (245, 244, 250),
    ];
    let (r, g, b) = match color {
        Color::Default => return default,
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Idx(index @ 0..=15) => ANSI[usize::from(index)],
        Color::Idx(index @ 16..=231) => {
            let n = index - 16;
            let rgb = [0, 95, 135, 175, 215, 255];
            (
                rgb[usize::from(n / 36)],
                rgb[usize::from(n / 6 % 6)],
                rgb[usize::from(n % 6)],
            )
        }
        Color::Idx(index) => {
            let x = 8 + 10 * (index - 232);
            (x, x, x)
        }
    };
    Color32::from_rgb(r, g, b)
}

fn terminal_bytes(
    events: &[Event],
    preedit: &mut String,
    application_cursor: bool,
    bracketed_paste: bool,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    for event in events {
        match event {
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => preedit.clone_from(text),
            Event::Ime(egui::ImeEvent::Commit(text)) => {
                preedit.clear();
                bytes.extend_from_slice(text.as_bytes());
            }
            Event::Text(text) => {
                preedit.clear();
                bytes.extend_from_slice(text.as_bytes());
            }
            Event::Key {
                key: Key::Escape,
                pressed: true,
                ..
            } if !preedit.is_empty() => preedit.clear(),
            _ if !preedit.is_empty() => {}
            Event::Paste(text) => {
                if bracketed_paste {
                    bytes.extend_from_slice(b"\x1b[200~");
                }
                bytes.extend_from_slice(text.as_bytes());
                if bracketed_paste {
                    bytes.extend_from_slice(b"\x1b[201~");
                }
            }
            Event::Copy => bytes.push(3),
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let cursor = match key {
                    Key::ArrowUp => Some(b'A'),
                    Key::ArrowDown => Some(b'B'),
                    Key::ArrowRight => Some(b'C'),
                    Key::ArrowLeft => Some(b'D'),
                    Key::Home => Some(b'H'),
                    Key::End => Some(b'F'),
                    _ => None,
                };
                if let Some(final_byte) = cursor {
                    bytes.extend_from_slice(if application_cursor {
                        b"\x1bO"
                    } else {
                        b"\x1b["
                    });
                    bytes.push(final_byte);
                    continue;
                }
                let sequence: &[u8] = match key {
                    Key::Enter => b"\r",
                    Key::Backspace => b"\x7f",
                    Key::Escape => b"\x1b",
                    Key::Tab if modifiers.shift => b"\x1b[Z",
                    Key::Tab => b"\t",
                    Key::Delete => b"\x1b[3~",
                    Key::Insert => b"\x1b[2~",
                    Key::PageUp => b"\x1b[5~",
                    Key::PageDown => b"\x1b[6~",
                    Key::F1 => b"\x1bOP",
                    Key::F2 => b"\x1bOQ",
                    Key::F3 => b"\x1bOR",
                    Key::F4 => b"\x1bOS",
                    Key::F5 => b"\x1b[15~",
                    Key::F6 => b"\x1b[17~",
                    Key::F7 => b"\x1b[18~",
                    Key::F8 => b"\x1b[19~",
                    Key::F9 => b"\x1b[20~",
                    Key::F10 => b"\x1b[21~",
                    Key::F11 => b"\x1b[23~",
                    Key::F12 => b"\x1b[24~",
                    Key::V if modifiers.ctrl => b"",
                    key if modifiers.ctrl && !modifiers.alt => {
                        if let [letter @ b'A'..=b'Z'] = key.name().as_bytes() {
                            bytes.push(*letter - b'A' + 1);
                        }
                        b""
                    }
                    _ => b"",
                };
                bytes.extend_from_slice(sequence);
            }
            _ => {}
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismissing_terminal_snapshot_restores_the_read_screen_button() {
        let ctx = egui::Context::default();
        let mut terminals = Terminals::default();
        let mut opener = None;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            opener = Some(ui.button("Read screen").id);
        })
        .textures_delta
        .clear();
        let opener = opener.unwrap();
        terminals.screen_text = Some(ScreenText {
            contents: "The silver lantern is ready.".into(),
            opener,
            focus: true,
        });
        let mut show = |input| {
            ctx.run_ui(input, |ui| {
                let _ = ui.button("Read screen");
                terminals.show_screen_text(ui.ctx());
            })
            .textures_delta
            .clear()
        };
        show(egui::RawInput::default());
        assert_ne!(ctx.memory(|memory| memory.focused()), Some(opener));
        show(egui::RawInput {
            events: vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        });
        show(egui::RawInput::default());
        show(egui::RawInput::default());
        assert!(terminals.screen_text.is_none());
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(opener));
    }

    #[test]
    fn terminal_keeps_ime_preedit_local_until_commit_or_cancel() {
        let mut preedit = String::new();
        let enter = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let draft = |text: &str| {
            Event::Ime(egui::ImeEvent::Preedit {
                text: text.into(),
                active_range_chars: None,
            })
        };
        let mut send = |events: &[Event]| terminal_bytes(events, &mut preedit, false, false);
        assert!(send(&[draft("にほんご"), enter.clone()]).is_empty());
        assert_eq!(
            send(&[Event::Ime(egui::ImeEvent::Commit("日本語".into()))]),
            "日本語".as_bytes()
        );
        assert_eq!(send(std::slice::from_ref(&enter)), b"\r");
        assert!(send(&[draft("にほんご"), draft("")]).is_empty());
        assert_eq!(send(std::slice::from_ref(&enter)), b"\r");
        assert_eq!(send(&[draft("にほんご"), Event::Text("a".into())]), b"a");
        assert!(preedit.is_empty());
    }

    #[test]
    fn terminal_draws_preedit_without_adding_it_to_the_screen_buffer() {
        let ctx = egui::Context::default();
        let mut screen = Screen::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![Event::Ime(egui::ImeEvent::Preedit {
                    text: "にほんご".into(),
                    active_range_chars: None,
                })],
                ..Default::default()
            },
            |ui| {
                let id = ui.next_auto_id();
                ui.memory_mut(|memory| memory.request_focus(id));
                let (sent, _) = draw_screen(ui, "fixture", &mut screen);
                assert!(sent.is_empty());
            },
        );
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "にほんご")
        }));
        assert!(!screen.parser.screen().contents().contains("にほんご"));
    }

    #[test]
    fn terminal_applies_cursor_movement_across_output_chunks() {
        let mut terminal = Screen::default();
        terminal.parser.process(b"alpha\r\x1b[");
        terminal.parser.process(b"2K\x1b[32mbeta");
        assert_eq!(terminal.parser.screen().contents(), "beta");
        assert_eq!(
            terminal.parser.screen().cell(0, 0).unwrap().fgcolor(),
            Color::Idx(2)
        );
    }

    #[test]
    fn terminal_answers_the_conpty_cursor_query() {
        let mut parser = terminal_parser(24, 80);
        parser.process(b"123\x1b[");
        parser.process(b"6n");
        assert_eq!(parser.callbacks().0, b"\x1b[1;4R");
    }
}

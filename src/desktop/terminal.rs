use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, Event, FontId, Key, RichText, Sense, Ui};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use vt100::{Color, MouseProtocolEncoding, MouseProtocolMode, Parser};

use super::{
    Desktop, Selection, SideTab,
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
    model: Option<String>,
    provider: Option<String>,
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
    mouse: MouseReports,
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
            mouse: MouseReports::default(),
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
pub(super) struct TerminalQueries(pub(super) Vec<u8>);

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

pub(super) fn terminal_parser(rows: u16, cols: u16) -> Parser<TerminalQueries> {
    Parser::new_with_callbacks(rows, cols, 1000, TerminalQueries::default())
}

#[derive(Default)]
pub(super) struct Terminals {
    entries: Vec<Terminal>,
    screens: HashMap<String, Screen>,
    input_widget: Option<egui::Id>,
    selected: Option<String>,
    starting: bool,
    resuming: Option<String>,
    closing: bool,
    confirm_stop: Option<String>,
    screen_text: Option<ScreenText>,
    screen_text_return: Option<(egui::Id, egui::LayerId)>,
    next_poll: Option<Instant>,
    next_resize: Option<Instant>,
}

struct ScreenText {
    contents: String,
    opener: egui::Id,
    focus: bool,
}

impl Terminals {
    pub(super) fn input_focused(&self, ctx: &egui::Context) -> bool {
        self.input_widget
            .is_some_and(|id| ctx.memory(|m| m.has_focus(id)))
    }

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
        && session.execution_block_message().is_none()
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
        self.open_provider_terminal(&self.local.view.selected.clone(), None, None);
    }

    pub(super) fn open_provider_terminal(
        &mut self,
        selected: &Selection,
        provider: Option<&str>,
        expected_root: Option<&(String, String)>,
    ) -> bool {
        let profile = self.profile_provider_scope(selected);
        if self.hello.is_some()
            && !self.connecting
            && !self.terminals.starting
            && (profile || !selected.root.is_empty())
        {
            let mut payload = json!({"id": Uuid::new_v4(), "workspace_id": selected.workspace, "root_id": selected.root,
                "cols": 80, "rows": 24});
            if profile {
                payload["scope"] = json!("profile");
            }
            if let Some(provider) = provider {
                payload["provider"] = json!(provider);
            }
            if let Some((path, environment)) = expected_root {
                payload["expected_environment"] = json!(environment);
                payload["expected_path"] = json!(path);
            }
            self.terminals.starting = self.http(
                Reply::TerminalCreated,
                "/v1/terminals/provider-login",
                None,
                Some(payload),
            );
            return self.terminals.starting;
        }
        false
    }

    pub(super) fn selected_root(&self) -> Option<&api::Root> {
        if self.sessions.iter().any(|session| {
            self.local.view.session.as_ref() == Some(&session.id)
                && session.execution_block == Some(api::ExecutionBlock::RootRelocated)
        }) {
            return None;
        }
        let selected = &self.local.view.selected;
        self.workspaces
            .iter()
            .find(|workspace| workspace.id == selected.workspace)?
            .roots
            .iter()
            .find(|root| root.id == selected.root && root.environment == "windows")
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
                    if terminal.shell == "omp-login" {
                        self.settings = None;
                    }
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

    fn terminal_model(&self) -> Option<String> {
        if !self
            .hello
            .as_ref()?
            .capabilities
            .iter()
            .any(|item| item == "terminal-model")
        {
            return None;
        }
        let id = self.local.view.session.as_deref()?;
        let root = &self.local.view.selected;
        let session = self.sessions.iter().find(|session| {
            session.id == id
                && session.workspace_id == root.workspace
                && session.root_id == root.root
                && !session.archived
                && session.execution_block_message().is_none()
        })?;
        let model = self
            .transcripts
            .get(id)
            .and_then(|item| item.model.as_ref())
            .or(session.model.as_ref())?;
        if let Some(selector) = model.as_str().filter(|selector| selector.contains('/')) {
            return Some(selector.into());
        }
        let provider = model["provider"].as_str()?;
        let id = model["id"].as_str()?;
        Some(format!("{provider}/{id}"))
    }

    pub(super) fn terminal_ui(&mut self, ui: &mut Ui) {
        self.terminals.input_widget = None;
        let model = self.terminal_model();
        let target = self
            .selected_root()
            .map(|root| (root.environment.clone(), root.path.clone()));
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
        let can_start = self.hello.is_some() && !self.terminals.starting && target.is_some();
        let location = target
            .as_ref()
            .map_or_else(String::new, |(env, path)| format!("{env} · {path}"));
        let omp_hint = format!(
            "Start a separate OMP session in {location}\nModel: {}",
            model.as_deref().unwrap_or("default")
        );
        let mut start = None;
        let mut refresh = false;
        let mut close = false;
        let mut interrupt = false;
        ui.horizontal_wrapped(|ui| {
            ui.visuals_mut().button_frame = false;
            let shell_name = |entry: &Terminal| {
                let name = match (entry.session_id.is_some(), entry.shell.as_str()) {
                    (true, _) => "OMP · same saved history",
                    (_, "omp-login") => "Provider sign-in",
                    (_, "omp") => "OMP CLI",
                    _ => "PowerShell",
                };
                format!("{name} · {}", entry.id.chars().take(4).collect::<String>())
            };
            let current = entries
                .iter()
                .find(|entry| Some(&entry.id) == selected.as_ref());
            if let Some(entry) = current {
                egui::ComboBox::from_id_salt("terminal-selector")
                    .selected_text(shell_name(entry))
                    .width(132.0)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for entry in entries.iter().filter(|entry| {
                            entry.workspace_id == selected_root.workspace
                                && entry.root_id == selected_root.root
                        }) {
                            if ui
                                .selectable_value(
                                    selected,
                                    Some(entry.id.clone()),
                                    shell_name(entry),
                                )
                                .on_hover_text(&entry.cwd)
                                .clicked()
                            {
                                ui.close();
                            }
                        }
                    })
                    .response
                    .on_hover_text(format!("Switch terminal · {}", entry.cwd));
                ui.add_enabled_ui(can_start, |ui| {
                    ui.menu_button("+ New", |ui| {
                        if ui.button("PowerShell").on_hover_text(&location).clicked() {
                            start = Some("powershell");
                            ui.close();
                        }
                        if ui.button("OMP CLI").on_hover_text(&omp_hint).clicked() {
                            start = Some("omp");
                            ui.close();
                        }
                    })
                    .response
                    .accessible_name("Create terminal");
                });
            } else if ui
                .add_enabled(can_start, egui::Button::new("+ PowerShell"))
                .on_hover_text(&location)
                .clicked()
            {
                start = Some("powershell");
            }
            let active = selected
                .as_ref()
                .map(|id| self.terminals.screens.entry(id.clone()).or_default());
            if let Some(screen) = &active {
                let read = ui.small_button("Read screen");
                if read.clicked() {
                    self.terminals.screen_text = Some(ScreenText {
                        contents: screen.parser.screen().contents(),
                        opener: read.id,
                        focus: true,
                    });
                }
            }
            ui.menu_button("More", |ui| {
                if let Some(screen) = active {
                    if ui.button("Copy screen").clicked() {
                        ui.ctx().copy_text(screen.parser.screen().contents());
                        ui.close();
                    }
                    if screen.ended {
                        close = ui
                            .add_enabled(
                                screen.exit.is_some() && !self.terminals.closing,
                                egui::Button::new("Remove"),
                            )
                            .clicked();
                    } else if !screen.stop_requested {
                        interrupt = ui.button("Ctrl+C").clicked();
                        if self.hello.as_ref().is_some_and(|hello| {
                            hello
                                .capabilities
                                .iter()
                                .any(|cap| cap == "terminal-terminate")
                        }) && ui.button("Stop terminal").clicked()
                        {
                            self.terminals.confirm_stop = selected.clone();
                            ui.close();
                        }
                    }
                } else if ui
                    .add_enabled(can_start, egui::Button::new("OMP CLI"))
                    .on_hover_text(&omp_hint)
                    .clicked()
                {
                    start = Some("omp");
                    ui.close();
                }
                refresh = ui.button("Refresh").clicked();
                if close || interrupt || refresh {
                    ui.close();
                }
            })
            .response
            .accessible_name("More terminal actions");
        });
        if refresh {
            self.http(Reply::Terminals, "/v1/terminals", None, None);
        }
        if let Some(shell) = start {
            self.terminals.starting = self.http(Reply::TerminalCreated, "/v1/terminals", None, Some(json!({
                "id": Uuid::new_v4(), "workspace_id": self.local.view.selected.workspace, "root_id": self.local.view.selected.root,
                "shell": shell, "cols": 80, "rows": 24, "model": if shell == "omp" { model } else { None },
            })));
        }
        let Some(id) = self.terminals.selected.clone() else {
            ui.label(
                RichText::new(target.as_ref().map_or_else(
                    || "Select a workspace to open a shell.".into(),
                    |(environment, path)| format!("{environment} · {path}"),
                ))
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
            if entry.shell == "omp-login" && entry.root_id.is_empty() {
                ui.small("Windows OMP profile");
            } else {
                ui.small(format!(
                    "{} · {}",
                    environment.unwrap_or("Environment unavailable"),
                    entry.cwd
                ));
            }
            if entry.session_id.is_some() {
                ui.label("Same saved history. Exit OMP and remove this terminal before reattaching in the workbench.");
            } else if entry.shell == "omp-login" {
                if let Some(provider) = &entry.provider {
                    ui.small(format!("Provider · {provider}"));
                }
                ui.label("OMP loads provider extensions for this environment and may open the workstation browser.");
            } else if let Some(model) = &entry.model {
                ui.small(format!("Requested model · {model}"));
            }
        }
        let screen = self.terminals.screens.entry(id.clone()).or_default();
        if screen.ended {
            let status = screen
                .exit
                .map_or_else(|| "Closing…".into(), |code| format!("Exited ({code})"));
            ui.small(status);
        } else if screen.stop_requested {
            ui.small("Stopping…");
        }
        if screen.gap {
            ui.label(
                RichText::new("Older terminal output expired.")
                    .small()
                    .color(super::render::tint(ui, MUTED)),
            );
        }
        if !screen.ended {
            self.terminals.input_widget = Some(ui.next_auto_id());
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
    let response = response
        .on_hover_cursor(egui::CursorIcon::Text)
        .on_hover_text("Click screen to type");
    if response.clicked() && !state.ended {
        response.request_focus();
    }
    let origin = rect.min + egui::vec2(6.0, 5.0);
    let (cols, rows) = (
        ((view.x - 12.0) / size.x) as u16,
        ((view.y - 10.0) / size.y) as u16,
    );
    let desired = (cols.clamp(12, 300), rows.clamp(4, 120));
    let mouse_mode = state.parser.screen().mouse_protocol_mode();
    if response.hovered()
        && (mouse_mode == MouseProtocolMode::None || state.ended || ui.input(|i| i.modifiers.shift))
    {
        let scroll = ui.input(|input| {
            let delta = input.smooth_scroll_delta;
            if input.modifiers.shift {
                delta.x + delta.y
            } else {
                delta.y
            }
        });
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
    let mut bytes = if focused && !state.ended {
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
    let (rows, cols) = screen.size();
    let grid =
        egui::Rect::from_min_size(origin, size * egui::vec2(f32::from(cols), f32::from(rows)))
            .intersect(rect);
    let local = ui
        .ctx()
        .layer_transform_from_global(ui.layer_id())
        .unwrap_or_default();
    ui.input(|input| {
        state.mouse.collect(
            if !state.ended && !state.stop_requested {
                screen.mouse_protocol_mode()
            } else {
                MouseProtocolMode::None
            },
            screen.mouse_protocol_encoding(),
            input,
            response.hovered(),
            |pos, captured| {
                let pos = local * pos;
                if !(captured || grid.contains(pos)) {
                    return None;
                }
                let relative = (pos - origin) / size;
                Some((
                    (relative.x as u16).min(cols - 1) + 1,
                    (relative.y as u16).min(rows - 1) + 1,
                ))
            },
            &mut bytes,
        );
    });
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

#[derive(Default)]
pub(super) struct MouseReports {
    mode: MouseProtocolMode,
    buttons: [bool; 3],
    last_motion: Option<(u16, u16, u8)>,
    cell: Option<(u16, u16)>,
}

impl MouseReports {
    pub(super) fn collect(
        &mut self,
        mode: MouseProtocolMode,
        encoding: MouseProtocolEncoding,
        input: &egui::InputState,
        hovered: bool,
        locate: impl Fn(egui::Pos2, bool) -> Option<(u16, u16)>,
        bytes: &mut Vec<u8>,
    ) {
        if self.mode != mode {
            *self = Self {
                mode,
                ..Self::default()
            };
        }
        if mode == MouseProtocolMode::None {
            return;
        }
        for event in &input.events {
            let mut report = |button, mods, cell, released| {
                self.cell = Some(cell);
                write_mouse_report(bytes, encoding, button, mods, cell, released);
            };
            match *event {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let button = match button {
                        egui::PointerButton::Primary => 0,
                        egui::PointerButton::Middle => 1,
                        egui::PointerButton::Secondary => 2,
                        _ => continue,
                    };
                    let captured = self.buttons[button];
                    if (pressed && hovered || !pressed && captured)
                        && let Some(cell) = locate(pos, captured)
                    {
                        if mode != MouseProtocolMode::Press || pressed {
                            report(
                                button as u8,
                                mouse_modifiers(mode, modifiers),
                                cell,
                                !pressed,
                            );
                        }
                        self.buttons[button] = pressed && mode != MouseProtocolMode::Press;
                        let held = self.buttons.iter().position(|pressed| *pressed);
                        let motion =
                            32 | held.unwrap_or(3) as u8 | mouse_modifiers(mode, modifiers);
                        self.last_motion = Some((cell.0, cell.1, motion));
                    }
                }
                Event::PointerMoved(pos) => {
                    let button = self.buttons.iter().position(|pressed| *pressed);
                    if (hovered || button.is_some())
                        && (mode == MouseProtocolMode::AnyMotion
                            || mode == MouseProtocolMode::ButtonMotion && button.is_some())
                        && let Some(cell) = locate(pos, button.is_some())
                    {
                        let code =
                            32 | button.unwrap_or(3) as u8 | mouse_modifiers(mode, input.modifiers);
                        if self.last_motion != Some((cell.0, cell.1, code)) {
                            report(code, 0, cell, false);
                            self.last_motion = Some((cell.0, cell.1, code));
                        }
                    }
                }
                Event::MouseWheel {
                    delta, modifiers, ..
                } if hovered
                    && !modifiers.shift
                    && mode != MouseProtocolMode::Press
                    && let Some(cell) =
                        input.pointer.hover_pos().and_then(|pos| locate(pos, false)) =>
                {
                    let button = if delta.y > 0.0 {
                        64
                    } else if delta.y < 0.0 {
                        65
                    } else if delta.x > 0.0 {
                        66
                    } else if delta.x < 0.0 {
                        67
                    } else {
                        continue;
                    };
                    report(button, mouse_modifiers(mode, modifiers), cell, false);
                }
                Event::PointerGone | Event::WindowFocused(false) => {
                    let cell = self.cell;
                    for (button, pressed) in self.buttons.iter_mut().enumerate() {
                        if std::mem::take(pressed)
                            && let Some(cell) = cell
                        {
                            write_mouse_report(bytes, encoding, button as u8, 0, cell, true);
                        }
                    }
                    self.last_motion = None;
                }
                _ => {}
            }
        }
    }
}

fn mouse_modifiers(mode: MouseProtocolMode, mods: egui::Modifiers) -> u8 {
    if mode == MouseProtocolMode::Press {
        return 0;
    }
    (u8::from(mods.shift) << 2) | (u8::from(mods.alt) << 3) | (u8::from(mods.ctrl) << 4)
}

fn write_mouse_report(
    bytes: &mut Vec<u8>,
    encoding: MouseProtocolEncoding,
    button: u8,
    modifiers: u8,
    (column, row): (u16, u16),
    released: bool,
) {
    if encoding == MouseProtocolEncoding::Sgr {
        let code = button | modifiers;
        let end = if released { 'm' } else { 'M' };
        bytes.extend_from_slice(format!("\x1b[<{code};{column};{row}{end}").as_bytes());
        return;
    }
    let code = (if released { 3 } else { button }) | modifiers;
    let fields = [u16::from(code) + 32, column + 32, row + 32];
    if encoding == MouseProtocolEncoding::Default {
        if fields.iter().all(|value| *value <= 255) {
            bytes.extend_from_slice(b"\x1b[M");
            bytes.extend(fields.map(|value| value as u8));
        }
    } else {
        bytes.extend_from_slice(b"\x1b[M");
        for value in fields {
            let mut encoded = [0; 4];
            let value = char::from_u32(u32::from(value)).expect("bounded mouse coordinate");
            bytes.extend_from_slice(value.encode_utf8(&mut encoded).as_bytes());
        }
    }
}

pub(super) fn palette(color: Color, default: Color32) -> Color32 {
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

pub(super) fn terminal_bytes(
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
    fn terminal_selector_switches_only_between_shells_in_the_selected_root() {
        let ctx = egui::Context::default();
        let (worker, requests) = api::Worker::disconnected();
        let mut app = Desktop::with_state(
            ctx.clone(),
            worker,
            Default::default(),
            None,
            Default::default(),
        );
        app.local.view.selected = Selection {
            workspace: "workspace".into(),
            root: "root".into(),
        };
        app.hello = Some(
            serde_json::from_value(json!({"version":1,"engine":{},"capabilities":[]})).unwrap(),
        );
        app.workspaces = serde_json::from_value(
            json!([{"id":"workspace","project":"test","name":"Test","revision":"1",
            "roots":[{"id":"root","path":"C:/one","environment":"windows"}]}]),
        )
        .unwrap();
        let draw = |app: &mut Desktop, events| {
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.terminal_ui(ui),
            );
            frame.textures_delta.clear();
            frame
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    let egui::Shape::Text(text) = shape.shape else {
                        return None;
                    };
                    let pos = text.pos + text.galley.size() * 0.5;
                    shape
                        .clip_rect
                        .contains(pos)
                        .then(|| (text.galley.text().to_owned(), pos))
                })
                .collect::<HashMap<_, _>>()
        };
        let click = |app: &mut Desktop, pos| {
            for pressed in [true, false] {
                draw(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            pressed,
                            button: egui::PointerButton::Primary,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        assert!(draw(&mut app, vec![]).contains_key("+ PowerShell"));
        app.terminals.entries = serde_json::from_value(json!([
            {"id":"aaaa", "workspace_id":"workspace","root_id":"root","shell":"powershell","cwd":"C:/one"},
            {"id":"bbbb", "workspace_id":"workspace","root_id":"root","shell":"omp","cwd":"C:/two"},
            {"id":"cccc", "workspace_id":"workspace","root_id":"other","shell":"omp","cwd":"C:/other"}
        ])).unwrap();
        let row = draw(&mut app, vec![]);
        for label in ["+ New", "More", "Read screen"] {
            assert!(row.contains_key(label), "{label}");
        }
        assert!(!row.contains_key("Copy screen"));
        click(&mut app, row["PowerShell · aaaa"]);
        let shells = draw(&mut app, vec![]);
        assert!(!shells.contains_key("OMP CLI · cccc"));
        click(&mut app, shells["OMP CLI · bbbb"]);
        assert_eq!(app.terminals.selected.as_deref(), Some("bbbb"));
        let row = draw(&mut app, vec![]);
        assert!(row.contains_key("windows · C:/two"));
        click(&mut app, row["+ New"]);
        let create = draw(&mut app, vec![]);
        assert!(create.contains_key("PowerShell"));
        click(&mut app, create["OMP CLI"]);
        assert!(requests.try_iter().any(|request| matches!(request, api::Request::Http {
            reply: Reply::TerminalCreated, body: Some(body), ..
        } if body["shell"] == "omp" && body["workspace_id"] == "workspace" && body["root_id"] == "root")));
        let row = draw(&mut app, vec![]);
        click(&mut app, row["More"]);
        assert!(draw(&mut app, vec![]).contains_key("Copy screen"));
    }

    #[test]
    fn terminal_reports_tracked_mouse_cells_and_retains_shift_wheel() {
        let context = egui::Context::default();
        let mut mouse = MouseReports::default();
        let mut parser = terminal_parser(24, 80);
        let pos = egui::pos2(12.0, 24.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let wheel = |modifiers| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers,
        };
        let mut run = |screen: &vt100::Screen, events, hovered| {
            let mut bytes = Vec::new();
            let mut output = context.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.input(|input| {
                        mouse.collect(
                            screen.mouse_protocol_mode(),
                            screen.mouse_protocol_encoding(),
                            input,
                            hovered,
                            |pos, captured| {
                                if pos.x < 80.0 || captured {
                                    Some(((pos.x as u16 / 10 + 1).min(8), pos.y as u16 / 10 + 1))
                                } else {
                                    None
                                }
                            },
                            &mut bytes,
                        );
                    });
                },
            );
            output.textures_delta.clear();
            bytes
        };
        assert!(run(parser.screen(), vec![button(pos, true)], true).is_empty());
        parser.process(b"\x1b[?1002h\x1b[?1006h");
        let frames = run(
            parser.screen(),
            vec![
                button(pos, true),
                Event::PointerMoved(egui::pos2(13.0, 26.0)),
                Event::PointerMoved(egui::pos2(32.0, 24.0)),
                Event::PointerMoved(egui::pos2(35.0, 25.0)),
                wheel(egui::Modifiers::SHIFT),
                wheel(egui::Modifiers::NONE),
            ],
            true,
        );
        assert_eq!(frames, b"\x1b[<0;2;3M\x1b[<32;4;3M\x1b[<64;4;3M");
        assert_eq!(
            run(
                parser.screen(),
                vec![button(egui::pos2(101.0, 24.0), false)],
                false
            ),
            b"\x1b[<0;8;3m"
        );
        assert!(run(parser.screen(), vec![Event::PointerMoved(pos)], true).is_empty());
    }

    #[test]
    fn terminal_mouse_encodes_classic_and_utf8_coordinates() {
        let mut bytes = Vec::new();
        write_mouse_report(
            &mut bytes,
            MouseProtocolEncoding::Default,
            0,
            4,
            (223, 2),
            true,
        );
        write_mouse_report(
            &mut bytes,
            MouseProtocolEncoding::Default,
            0,
            0,
            (224, 2),
            false,
        );
        write_mouse_report(
            &mut bytes,
            MouseProtocolEncoding::Utf8,
            2,
            0,
            (300, 4),
            false,
        );
        assert_eq!(bytes, b"\x1b[M'\xff\x22\x1b[M\x22\xc5\x8c$");
    }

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

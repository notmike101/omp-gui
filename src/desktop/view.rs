use std::path::Path;

use eframe::egui::{
    self, Align, Button, Key, Label, Layout, Panel, RichText, ScrollArea, TextEdit, Ui,
};
use serde_json::{Value, json};

use super::{
    Desktop, Form, Selection, SideTab,
    api::{self, Files, Reply},
    render::{self, ACCENT, AccessibleDisclosure, BASE, CARD, GREEN, MUTED, RED, SIDEBAR},
    transcript::{field, model_name},
};

impl Desktop {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        self.palette_shortcuts(ui.ctx());
        let compact = ui.available_width() < 980.0;
        let navigator_visible =
            self.local.view.navigator_open && !(compact && self.local.view.side_open);
        Panel::top("app-bar")
            .exact_size(48.0)
            .frame(render::frame(ui, SIDEBAR, 10))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if ui.selectable_label(navigator_visible, "Projects").clicked() {
                        self.local.view.navigator_open = !navigator_visible;
                        if compact && self.local.view.navigator_open {
                            self.local.view.side_open = false;
                        }
                        ui.ctx().request_repaint();
                    }
                    ui.label(RichText::new("OMP GUI").strong().size(16.0));
                    if ui.button("Palette").on_hover_text("Ctrl+K").clicked() {
                        self.open_palette();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .selectable_label(self.local.view.side_open, "Side pane")
                            .clicked()
                        {
                            self.local.view.side_open = !self.local.view.side_open;
                            if compact && self.local.view.side_open {
                                self.local.view.navigator_open = false;
                            }
                            ui.ctx().request_repaint();
                            self.refresh_side();
                        }
                        ui.menu_button("Host", |ui| {
                            if ui.button("Reconnect").clicked() {
                                self.connect();
                                ui.close();
                            }
                            if ui
                                .add_enabled(self.hello.is_some(), Button::new("Pair a device"))
                                .clicked()
                            {
                                self.pairing.open = true;
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    self.hello.is_some()
                                        && !self.local.view.selected.root.is_empty(),
                                    Button::new("Providers"),
                                )
                                .clicked()
                            {
                                self.open_providers();
                                ui.close();
                            }
                            if let Some(root) = self.selected_root() {
                                let details = format!(
                                    "{} · {}\nOMP loads this environment’s provider extensions and may open the workstation browser.",
                                    root.environment, root.path
                                );
                                if ui.add_enabled(self.hello.is_some() && !self.connecting, Button::new("Provider sign-in…"))
                                    .on_hover_text(details).clicked()
                                {
                                    self.provider_login();
                                    ui.close();
                                }
                            }
                            if ui
                                .add_enabled(
                                    self.hello.is_some()
                                        && !self.local.view.selected.root.is_empty(),
                                    Button::new("OMP configuration…"),
                                )
                                .clicked()
                            {
                                self.open_management();
                                ui.close();
                            }
                            if ui
                                .add_enabled(self.hello.is_some(), Button::new("Manage OMP"))
                                .clicked()
                            {
                                self.open_engine();
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    !self.local.view.selected.root.is_empty(),
                                    Button::new("Worktrees"),
                                )
                                .clicked()
                            {
                                self.open_worktrees();
                                ui.close();
                            }
                            if ui
                                .add_enabled(self.hello.is_some(), Button::new("Shut down host…"))
                                .clicked()
                            {
                                self.http(
                                    Reply::ShutdownPreview,
                                    "/v1/shutdown",
                                    None,
                                    Some(json!({"confirmed": false})),
                                );
                                ui.close();
                            }
                        });
                        ui.menu_button("Theme", |ui| {
                            for (label, theme) in [
                                ("System", super::state::Theme::System),
                                ("Light", super::state::Theme::Light),
                                ("Dark", super::state::Theme::Dark),
                            ] {
                                if ui
                                    .selectable_label(self.local.view.theme == theme, label)
                                    .clicked()
                                {
                                    self.local.view.theme = theme;
                                    ui.ctx().set_theme(theme.preference());
                                    ui.close();
                                }
                            }
                            ui.separator();
                            let system = self.system_accessibility;
                            let preference = &mut self.local.view.accessibility;
                            let system_contrast = system.contrast.is_some();
                            let mut contrast = preference.high_contrast || system_contrast;
                            let mut motion = preference.reduced_motion || system.reduced_motion;
                            let contrast_changed = ui.add_enabled(
                                !system_contrast,
                                egui::Checkbox::new(&mut contrast, if system_contrast { "High contrast (Windows)" } else { "High contrast" }),
                            ).changed();
                            let motion_changed = ui.add_enabled(
                                !system.reduced_motion,
                                egui::Checkbox::new(&mut motion, if system.reduced_motion { "Reduce motion (Windows)" } else { "Reduce motion" }),
                            ).changed();
                            if contrast_changed {
                                preference.high_contrast = contrast;
                            }
                            if motion_changed {
                                preference.reduced_motion = motion;
                            }
                            if contrast_changed || motion_changed {
                                render::apply_accessibility(ui.ctx(), *preference, system);
                            }
                        });
                        if let Some(hello) = &self.hello {
                            let healthy = hello.engine.error.is_none();
                            let caption = if healthy {
                                hello.engine.version.as_deref().unwrap_or("Host connected")
                            } else {
                                "OMP unavailable"
                            };
                            ui.label(
                                RichText::new(caption)
                                    .small()
                                    .color(render::tint(ui, if healthy { GREEN } else { RED })),
                            )
                            .on_hover_text(
                                format!(
                                    "{}\n{}\n{}",
                                    hello.engine.path.as_deref().unwrap_or_default(),
                                    hello.engine.error.as_deref().unwrap_or_default(),
                                    hello.capabilities.join(", ")
                                )
                                .trim(),
                            );
                        } else {
                            ui.label(
                                RichText::new(if self.connecting {
                                    "Connecting…"
                                } else {
                                    "Disconnected"
                                })
                                .small()
                                .color(super::render::tint(ui, MUTED)),
                            );
                        }
                    });
                });
            });
        if let Some(error) = &self.error {
            let mut dismiss = false;
            Panel::top("host-error")
                .frame(render::frame(ui, CARD, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        dismiss = ui.small_button("Dismiss").clicked();
                        ui.label(RichText::new(error).color(super::render::tint(ui, RED)));
                    });
                });
            if dismiss {
                self.error = None;
            }
        }
        if let Some(path) = &self.export_saved {
            let mut close = false;
            Panel::top("export-saved")
                .frame(render::frame(ui, CARD, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        close = ui.small_button("Dismiss").clicked();
                        ui.label(format!("Export saved to {}", path.display()));
                    });
                });
            if close {
                self.export_saved = None;
            }
        }
        let terminal_expanded = self.local.view.side_open
            && self.local.view.side_tab == SideTab::Terminal
            && self.terminals.expanded;
        if self.local.view.navigator_open && !(compact && self.local.view.side_open) {
            Panel::left("navigator")
                .default_size(230.0)
                .size_range(175.0..=295.0)
                .resizable(true)
                .frame(render::frame(ui, SIDEBAR, 12))
                .show(ui, |ui| self.navigator(ui));
        }
        if self.local.view.side_open && !terminal_expanded {
            Panel::right("side-pane")
                .default_size(370.0)
                .size_range(260.0..=(ui.available_width() - 400.0).clamp(260.0, 510.0))
                .resizable(true)
                .frame(render::frame(ui, SIDEBAR, 12))
                .show(ui, |ui| self.side(ui));
        }
        egui::CentralPanel::default()
            .frame(render::frame(ui, BASE, 0))
            .show(ui, |ui| {
                if terminal_expanded {
                    render::frame(ui, SIDEBAR, 12).show(ui, |ui| self.terminal_ui(ui));
                } else {
                    self.conversation(ui);
                }
            });
        self.forms(ui.ctx());
        self.host_windows(ui.ctx());
        self.provider_window(ui.ctx());
        self.terminal_stop_confirmation(ui.ctx());
        self.terminals.show_screen_text(ui.ctx());
    }

    fn navigator(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Workspaces").strong().size(15.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(self.hello.is_some(), Button::new("+ Add"))
                    .clicked()
                {
                    self.open_form(Form::Workspace {
                        project: String::new(),
                        name: String::new(),
                        paths: String::new(),
                        environment: "windows".to_owned(),
                    });
                    self.http(Reply::Environments, "/v1/environments", None, None);
                }
            });
        });
        if ui
            .add_enabled(
                self.hello.is_some() && !self.local.view.selected.root.is_empty(),
                Button::new(RichText::new("+ New session").color(super::render::tint(ui, ACCENT)))
                    .min_size(egui::vec2(ui.available_width(), 32.0)),
            )
            .clicked()
        {
            self.open_form(Form::Session {
                name: String::new(),
                resume: String::new(),
                model: String::new(),
                context: Default::default(),
            });
        }
        if ui
            .add_enabled(
                self.hello.is_some() && !self.local.view.selected.root.is_empty(),
                Button::new("Import history…"),
            )
            .clicked()
        {
            self.browse_history();
        }
        ui.add_space(5.0);
        let mut root_selection = None;
        let mut session_selection = None;
        let mut edit_workspace = None;
        let mut area = ScrollArea::vertical();
        if !self.workspaces.is_empty() && !self.navigator_restored {
            self.navigator_restored = true;
            area = area.vertical_scroll_offset(self.local.view.navigator_scroll);
        }
        let navigation = area.show(ui, |ui| {
            if self.workspaces.is_empty() {
                ui.label(
                    RichText::new("Add a workspace to get started.")
                        .color(super::render::tint(ui, MUTED)),
                );
            }
            for workspace in &self.workspaces {
                ui.push_id(&workspace.id, |ui| {
                    egui::CollapsingHeader::new(RichText::new(&workspace.name).strong().size(14.0))
                        .default_open(true)
                        .show_accessible(ui, |ui| {
                            if workspace.project != workspace.name {
                                ui.label(
                                    RichText::new(&workspace.project)
                                        .small()
                                        .color(super::render::tint(ui, MUTED)),
                                );
                            }
                            if ui.small_button("Edit workspace").clicked() {
                                edit_workspace = Some(workspace.clone());
                            }
                            for root in &workspace.roots {
                                ui.push_id(&root.id, |ui| {
                                    let label = Path::new(&root.path)
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .unwrap_or(&root.path);
                                    let selected = self.local.view.selected.workspace
                                        == workspace.id
                                        && self.local.view.selected.root == root.id;
                                    if row(ui, selected, &format!("▱  {label}"))
                                        .on_hover_text(format!(
                                            "{} · {}",
                                            root.environment, root.path
                                        ))
                                        .clicked()
                                    {
                                        root_selection = Some(Selection {
                                            workspace: workspace.id.clone(),
                                            root: root.id.clone(),
                                        });
                                    }
                                    ui.indent("sessions", |ui| {
                                        for session in self.sessions.iter().filter(|session| {
                                            session.workspace_id == workspace.id
                                                && session.root_id == root.id
                                        }) {
                                            let selected = self.local.view.session.as_deref()
                                                == Some(session.id.as_str());
                                            let label = format!(
                                                "{}  {}{}",
                                                if session.pinned {
                                                    "★"
                                                } else if busy(&session.status) {
                                                    "●"
                                                } else {
                                                    "·"
                                                },
                                                session.name,
                                                if session.archived { " (archived)" } else { "" }
                                            );
                                            if row(ui, selected, &label)
                                                .on_hover_text(&session.cwd)
                                                .clicked()
                                            {
                                                session_selection = Some(session.clone());
                                            }
                                        }
                                    });
                                });
                            }
                        });
                });
                ui.add_space(6.0);
            }
        });
        if !self.workspaces.is_empty() {
            self.local.view.navigator_scroll = navigation.state.clamped_offset().y;
        }
        if let Some(root) = root_selection {
            self.auto_select = false;
            self.choose_root(root);
        }
        if let Some(session) = session_selection {
            self.choose_session(&session);
        }
        if let Some(workspace) = edit_workspace {
            self.open_form(Form::EditWorkspace(workspace));
        }
    }

    fn conversation(&mut self, ui: &mut Ui) {
        let session = self
            .local
            .view
            .session
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
            .cloned();
        let Some(session) = session else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(if self.connecting {
                        "Connecting to OMP host…"
                    } else if self.local.view.selected.root.is_empty() {
                        "Choose a workspace"
                    } else {
                        "Choose a session or start a new one"
                    })
                    .size(19.0)
                    .color(super::render::tint(ui, MUTED)),
                );
            });
            return;
        };
        let transcript = self.transcripts.get(&session.id);
        let attached = transcript.is_some_and(|item| item.attached);
        let held = self.terminals.holds(&session.id);
        let blocked = session.execution_block_message();
        let registered = blocked.is_none();
        let detached = transcript.is_some_and(|item| item.detached);
        let has_messages = transcript.is_some_and(|item| !item.messages.is_empty());
        let sharing_checkout = self.sessions.iter().any(|other| {
            other.id != session.id && other.uses_directory(&session.environment, &session.cwd)
        });
        let session_route = format!("/v1/sessions/{}", api::segment(&session.id));
        Panel::top("session-header")
            .exact_size(70.0)
            .frame(render::frame(ui, BASE, 14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let available = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2((available - 145.0).max(80.0), 45.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.add(
                                Label::new(RichText::new(&session.name).size(20.0).strong())
                                    .truncate(),
                            );
                            ui.add(
                                Label::new(
                                    RichText::new(format!("{} · {}", session.environment, session.cwd))
                                        .small()
                                        .color(super::render::tint(ui, MUTED)),
                                )
                                .truncate(),
                            );
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.menu_button("Session", |ui| {
                            if ui.button("Rename session…").clicked() {
                                self.open_form(Form::Rename {
                                    session: session.id.clone(),
                                    name: session.name.clone(),
                                });
                                ui.close();
                            }
                            if ui
                                .button(if session.pinned {
                                    "Unpin session"
                                } else {
                                    "Pin session"
                                })
                                .clicked()
                            {
                                self.http(
                                    Reply::SessionRenamed,
                                    &session_route,
                                    None,
                                    Some(json!({"pinned":!session.pinned})),
                                );
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    !attached && !held,
                                    Button::new(if session.archived {
                                        "Restore session"
                                    } else {
                                        "Archive session"
                                    }),
                                )
                                .clicked()
                            {
                                self.http(
                                    Reply::SessionRenamed,
                                    &session_route,
                                    None,
                                    Some(json!({"archived":!session.archived})),
                                );
                                ui.close();
                            }
                            if ui.add_enabled(registered && !session.archived && !held,
                                Button::new(if detached { "Reattach in workbench" } else { "Refresh transcript" }),
                            ).clicked() {
                                self.hydrate(&session.id);
                                ui.close();
                            }
                            if !attached && !held && session.omp_file.is_some()
                                && self.hello.as_ref().is_some_and(|hello| hello.capabilities.iter().any(|item| item == "saved-history"))
                                && ui.button("Browse saved transcript…").clicked()
                            {
                                self.open_saved_history(session.clone());
                                ui.close();
                            }
                            if !session.archived
                                && ui.add_enabled(
                                    self.can_resume_terminal(&session),
                                    Button::new("Open same saved history in OMP TUI…"),
                                ).on_disabled_hover_text(
                                    "Save a turn and detach the engine before opening its history in the TUI."
                                ).clicked()
                            {
                                self.resume_terminal(&session);
                                ui.close();
                            }
                            if registered && !session.archived && !held {
                                if ui
                                    .add_enabled(
                                        !busy(&session.status),
                                        Button::new("Resume / retry"),
                                    )
                                    .clicked()
                                {
                                    self.action(&session.id, "resume", json!({}));
                                    ui.close();
                                }
                                if ui.button("Subagents…").clicked() {
                                    self.open_subagents(&session);
                                    ui.close();
                                }
                                if self.hello.as_ref().is_some_and(|hello| hello.capabilities.iter().any(|item| item == "mcp-check"))
                                    && ui.add_enabled(attached && !busy(&session.status), Button::new("Test MCP connection…")).clicked()
                                {
                                    self.open_form(Form::McpCheck { session: session.id.clone(), server: String::new() });
                                    ui.close();
                                }
                                if ui.button("Session tree…").clicked() {
                                    self.open_entries(&session, true);
                                    ui.close();
                                }
                                if ui.button("Session entries…").clicked() {
                                    self.open_entries(&session, false);
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        !busy(&session.status),
                                        Button::new("Fork session"),
                                    )
                                    .clicked()
                                {
                                    self.fork_session(&session.id, None);
                                    ui.close();
                                }
                            }
                            if ui
                                .add_enabled(registered && !busy(&session.status), Button::new("Export HTML…"))
                                .clicked()
                            {
                                self.export_session(&session.id);
                                ui.close();
                            }
                            if ui.add_enabled(attached && !held, Button::new("Compact context")).clicked() {
                                self.action(&session.id, "compact", json!({}));
                                ui.close();
                            }
                            if ui
                                .add_enabled(
                                    attached && !busy(&session.status),
                                    Button::new("Detach engine"),
                                )
                                .clicked()
                            {
                                self.http(
                                    Reply::Detach(session.id.clone()),
                                    format!("/v1/sessions/{}/detach", api::segment(&session.id)),
                                    None,
                                    Some(json!({})),
                                );
                                ui.close();
                            }
                        });
                        if ui.small_button("Find").on_hover_text("Ctrl+F").clicked() {
                            self.open_find();
                        }
                        if ui
                            .selectable_label(self.local.view.event_log, "Events")
                            .clicked()
                        {
                            self.local.view.event_log = !self.local.view.event_log;
                        }
                    });
                });
            });
        if let Some(message) = blocked {
            render::frame(ui, BASE, 18).show(ui, |ui| {
                ui.label(message);
                if session.omp_file.is_some() && ui.button("Browse saved transcript…").clicked() {
                    self.open_saved_history(session.clone());
                }
                if session.execution_block == Some(api::ExecutionBlock::RootRelocated)
                    && ui.button("Open registered checkout").clicked()
                {
                    self.set_session(None);
                    self.files = None;
                    self.file_path.clear();
                    self.review = None;
                    self.review_path.clear();
                    self.file_review = None;
                    self.review_file_path = None;
                    self.refresh_side();
                }
                if has_messages {
                    self.show_transcript(ui, &session.id);
                }
            });
            return;
        }
        if session.archived {
            render::frame(ui, BASE, 18).show(ui, |ui| {
                ui.label("This session is archived. Restore it from the Session menu to continue.");
            });
            return;
        }
        if held || detached {
            Panel::bottom("terminal-handoff").frame(render::frame(ui, BASE, 14)).show(ui, |ui| {
                ui.label(if held {
                    "This history is open in the OMP TUI. Exit OMP, then remove its terminal to reattach."
                } else {
                    "Engine detached. Use Session to reattach or open the same saved history in the OMP TUI."
                });
            });
            render::frame(ui, BASE, 18).show(ui, |ui| {
                if has_messages {
                    self.show_transcript(ui, &session.id);
                }
            });
            return;
        }
        Panel::bottom("composer")
            .frame(render::frame(ui, BASE, 14))
            .show(ui, |ui| {
                if sharing_checkout {
                    ui.label(RichText::new("Other sessions use this working directory").small());
                }
                self.composer(
                    ui,
                    &session.id,
                    &session.status,
                    session.status_label(),
                    session.model.as_ref(),
                    attached,
                );
            });
        render::frame(ui, BASE, 18).show(ui, |ui| self.show_transcript(ui, &session.id));
        self.extension_dialog(ui.ctx(), &session.id);
    }

    fn composer(
        &mut self,
        ui: &mut Ui,
        session: &str,
        status: &str,
        status_label: &str,
        model: Option<&Value>,
        attached: bool,
    ) {
        self.shared_draft_ui(ui, session);
        let mut submit = false;
        let mut attachment = None;
        let mut abort = false;
        let mut action = None;
        let pending = self.pending.values().any(|(id, _)| id == session);
        let connected = self.hello.is_some() && !self.connecting;
        let transcript = self.transcripts.get(session);
        let selected_model = transcript
            .and_then(|item| item.model.as_ref())
            .or(model)
            .map(model_name)
            .unwrap_or("Model");
        render::card(ui, CARD, 12).show(ui, |ui| {
            if let Some(transcript) =
                transcript.filter(|item| item.queued.iter().any(|queue| !queue.is_empty()))
            {
                egui::CollapsingHeader::new("Queued messages")
                    .id_salt((session, "queue"))
                    .show_accessible(ui, |ui| {
                        ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                            for (queue_index, queue) in transcript.queued.iter().enumerate() {
                                let (kind, label) =
                                    [("steering", "Steering"), ("followUp", "Follow-up")]
                                        [queue_index];
                                for (index, message) in queue.iter().enumerate() {
                                    ui.push_id((kind, index), |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(format!(
                                                "{label} · {}",
                                                message.chars().take(180).collect::<String>()
                                            ))
                                            .on_hover_text(message);
                                            if ui
                                                .add_enabled(
                                                    connected && attached,
                                                    Button::new("Remove"),
                                                )
                                                .clicked()
                                            {
                                                action = Some((
                                                    "remove_queued_message",
                                                    json!({"queue": kind, "message": message}),
                                                ));
                                            }
                                            if queue_index == 1
                                                && ui
                                                    .add_enabled(
                                                        connected && attached,
                                                        Button::new("Steer now"),
                                                    )
                                                    .clicked()
                                            {
                                                action = Some((
                                                    "promote_queued_message",
                                                    json!({"message": message}),
                                                ));
                                            }
                                        });
                                    });
                                }
                            }
                        });
                        if ui
                            .add_enabled(
                                connected && attached && busy(status),
                                Button::new("Stop and deliver queue"),
                            )
                            .clicked()
                        {
                            action = Some(("abort_and_deliver_queue", json!({})));
                        }
                    });
            }
            let draft = self.local.drafts.entry(session.to_owned()).or_default();
            let response = ScrollArea::vertical()
                .id_salt((session, "composer-scroll"))
                .max_height(130.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut draft.text)
                            .id_salt((session, "composer"))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .frame(egui::Frame::NONE)
                            .hint_text("Ask OMP about this workspace…"),
                    )
                })
                .inner;
            if std::mem::take(&mut self.focus_composer) {
                response.request_focus();
            }
            if response.has_focus() && render::high_contrast(ui.ctx()) {
                ui.painter().rect_stroke(
                    response.rect.expand(2.0),
                    4,
                    ui.visuals().selection.stroke,
                    egui::StrokeKind::Outside,
                );
            }
            self.drafts_dirty |= response.changed();
            if response.has_focus()
                && !self.native.busy()
                && ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::V)
                })
            {
                attachment = Some(true);
            }
            let mut remove = None;
            if !draft.images.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for (index, image) in draft.images.iter().enumerate() {
                        if ui
                            .small_button(format!("{} ×", image.name))
                            .on_hover_text("Remove attachment")
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    }
                });
            }
            if let Some(index) = remove {
                draft.images.remove(index);
                self.drafts_dirty = true;
            }
            let keyboard = response.has_focus()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, Key::Enter));
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!self.native.busy(), |ui| {
                    ui.menu_button("Attach image", |ui| {
                        if ui.button("Choose image…").clicked() {
                            attachment = Some(false);
                            ui.close();
                        }
                        if ui
                            .button("Paste image from clipboard")
                            .on_hover_text("Ctrl+Shift+V in the composer")
                            .clicked()
                        {
                            attachment = Some(true);
                            ui.close();
                        }
                    });
                });
                egui::ComboBox::from_id_salt("send mode")
                    .selected_text(mode_name(self.mode))
                    .show_ui(ui, |ui| {
                        for mode in ["prompt", "steer", "follow_up"] {
                            ui.selectable_value(&mut self.mode, mode, mode_name(mode));
                        }
                    });
                ui.menu_button(selected_model, |ui| {
                    if ui.button("Fetch models").clicked() {
                        action = Some(("get_available_models", json!({})));
                        ui.close();
                    }
                    if let Some(transcript) = transcript {
                        ScrollArea::vertical().max_height(250.0).show(ui, |ui| {
                            for model in &transcript.models {
                                let provider = field(model, "provider");
                                let id = field(model, "id");
                                if !provider.is_empty()
                                    && !id.is_empty()
                                    && ui
                                        .button(format!("{provider} / {}", model_name(model)))
                                        .clicked()
                                {
                                    action = Some((
                                        "set_model",
                                        json!({"provider": provider, "modelId": id}),
                                    ));
                                    ui.close();
                                }
                            }
                        });
                    }
                });
                let effort = transcript
                    .and_then(|item| item.effort.as_deref())
                    .unwrap_or("Thinking");
                ui.menu_button(effort, |ui| {
                    for level in [
                        "inherit", "off", "minimal", "low", "medium", "high", "xhigh", "max",
                        "auto",
                    ] {
                        if ui.button(level).clicked() {
                            action = Some(("set_thinking_level", json!({"level": level})));
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Commands", |ui| {
                    if ui.button("Fetch commands").clicked() {
                        action = Some(("get_commands", json!({})));
                        ui.close();
                    }
                    if let Some(transcript) = transcript {
                        ScrollArea::vertical().max_height(250.0).show(ui, |ui| {
                            for command in &transcript.commands {
                                let name = field(command, "name");
                                if !name.is_empty()
                                    && ui
                                        .button(format!("/{}", name.trim_start_matches('/')))
                                        .on_hover_text(field(command, "description"))
                                        .clicked()
                                {
                                    draft
                                        .text
                                        .push_str(&format!("/{} ", name.trim_start_matches('/')));
                                    self.drafts_dirty = true;
                                    ui.close();
                                }
                            }
                        });
                    }
                });
                if attached {
                    abort = ui.add_enabled(busy(status), Button::new("Stop")).clicked();
                }
                ui.label(RichText::new(status_label).small().color(if busy(status) {
                    GREEN
                } else {
                    MUTED
                }));
                if let Some((tokens, window)) =
                    transcript.and_then(|transcript| transcript.context_usage)
                {
                    ui.label(RichText::new(format!("Context {tokens} / {window}")).small());
                }
                let enabled = connected && !pending && !draft.is_empty();
                let send = Button::new(
                    RichText::new(if pending { "Sending…" } else { "Send" })
                        .strong()
                        .color(super::render::tint(ui, BASE)),
                )
                .fill(render::tint(ui, ACCENT));
                submit = ui
                    .add_enabled(enabled, send)
                    .on_hover_text("Ctrl+Enter")
                    .clicked()
                    || (enabled && keyboard);
            });
        });
        if let Some(clipboard) = attachment {
            self.attach_image(ui.ctx(), session.to_owned(), clipboard);
        }
        if submit {
            self.submit_message(session);
        }
        if abort {
            self.action(session, "abort", json!({}));
        }
        if let Some((name, data)) = action {
            self.action(session, name, data);
            if name == "set_thinking_level" {
                self.action(session, "get_state", json!({}));
            }
        }
    }

    fn side(&mut self, ui: &mut Ui) {
        if !self.workspaces.is_empty()
            && !self.local.view.selected.root.is_empty()
            && self.selected_root().is_none()
        {
            ui.label("Select a registered root in Projects to open its files, review or terminal.");
            return;
        }
        let mut requested = self.local.view.side_tab;
        let mut refresh = false;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut requested, SideTab::Review, "Review");
            ui.selectable_value(&mut requested, SideTab::Files, "Files");
            ui.selectable_value(&mut requested, SideTab::Terminal, "Terminal");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                refresh = ui
                    .add_enabled(
                        !self.local.view.selected.root.is_empty() && !self.loading_side,
                        Button::new("Refresh"),
                    )
                    .clicked();
            });
        });
        if refresh || requested != self.local.view.side_tab {
            self.local.view.side_tab = requested;
            self.refresh_side();
        }
        ui.separator();
        if let Some(error) = &self.review_error {
            ui.label(RichText::new(error).color(super::render::tint(ui, RED)));
        }
        if self.loading_side {
            ui.label(
                RichText::new("Loading…")
                    .small()
                    .color(super::render::tint(ui, MUTED)),
            );
        }
        if self.local.view.selected.root.is_empty() {
            ui.label(
                RichText::new("Select a root to inspect its files and changes.")
                    .color(super::render::tint(ui, MUTED)),
            );
            return;
        }
        let mut index_change = None;
        let mut review_selection = None;
        match self.local.view.side_tab {
            SideTab::Review => {
                if let Some(review) = &self.review {
                    ui.label(
                        RichText::new(
                            review
                                .branch
                                .as_deref()
                                .filter(|branch| !branch.is_empty())
                                .unwrap_or("Detached HEAD"),
                        )
                        .strong()
                        .size(16.0),
                    );
                    if !review.status.trim().is_empty() {
                        render::card(ui, CARD, 8).show(ui, |ui| {
                            ScrollArea::both()
                                .id_salt("git-status")
                                .max_height(95.0)
                                .show(ui, |ui| render::code(ui, &review.status, false));
                        });
                    }
                    if !review.files.is_empty() {
                        egui::ComboBox::from_id_salt("review-file")
                            .selected_text(
                                self.review_file_path
                                    .as_deref()
                                    .unwrap_or("All changed files"),
                            )
                            .truncate()
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        self.review_file_path.is_none(),
                                        "All changed files",
                                    )
                                    .clicked()
                                {
                                    review_selection = Some(None);
                                }
                                for file in &review.files {
                                    let label =
                                        format!("{}{}  {}", file.index, file.worktree, file.path);
                                    if ui
                                        .selectable_label(
                                            self.review_file_path.as_deref() == Some(&file.path),
                                            label,
                                        )
                                        .on_hover_text(
                                            file.old_path.as_deref().unwrap_or(&file.path),
                                        )
                                        .clicked()
                                    {
                                        review_selection = Some(Some(file.path.clone()));
                                    }
                                }
                            });
                    }
                    if review.truncated && self.review_file_path.is_none() {
                        ui.label("Combined diff limited. Select a file for its complete diff.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.local.view.staged, false, "Unstaged");
                        ui.selectable_value(&mut self.local.view.staged, true, "Staged");
                        let diff =
                            review_diff(review, self.file_review.as_ref(), self.local.view.staged);
                        if ui
                            .selectable_label(self.local.view.split_diff, "Split")
                            .clicked()
                        {
                            self.local.view.split_diff = !self.local.view.split_diff;
                        }
                        if ui.small_button("Copy diff").clicked() {
                            ui.ctx().copy_text(diff.to_owned());
                        }
                    });
                    egui::CollapsingHeader::new("Stage or unstage a file").show_accessible(
                        ui,
                        |ui| {
                            let label = ui.label("Repository-relative path");
                            ui.add(
                                TextEdit::singleline(&mut self.review_path)
                                    .desired_width(ui.available_width()),
                            )
                            .labelled_by(label.id);
                            let enabled = !self.loading_side
                                && !self.review_path.trim().is_empty()
                                && !review.token.is_empty();
                            ui.horizontal(|ui| {
                                for (kind, label) in
                                    [("stage", "Stage file"), ("unstage", "Unstage file")]
                                {
                                    if ui.add_enabled(enabled, Button::new(label)).clicked() {
                                        index_change = Some(json!({
                                            "id": uuid::Uuid::new_v4(), "kind": kind,
                                            "path": self.review_path, "token": review.token,
                                        }));
                                    }
                                }
                            });
                        },
                    );
                    if let Some(file) = &self.file_review {
                        if file.file.binary {
                            ui.label("Binary file");
                        }
                        for hunk in file.hunks.iter().filter(|hunk| {
                            hunk.side
                                == if self.local.view.staged {
                                    "index"
                                } else {
                                    "worktree"
                                }
                        }) {
                            ui.horizontal(|ui| {
                                let (kind, label) = if self.local.view.staged { ("unstage", "Unstage hunk") } else { ("stage", "Stage hunk") };
                                if ui.add_enabled(!self.loading_side, Button::new(label)).clicked() {
                                    index_change = Some(json!({"kind":kind,"path":file.file.path,"token":file.token,"hunk":hunk.id}));
                                }
                                ui.add(Label::new(&hunk.header).truncate());
                            });
                        }
                    }
                    let diff =
                        review_diff(review, self.file_review.as_ref(), self.local.view.staged);
                    if diff.trim().is_empty() {
                        ui.label(
                            RichText::new("No changes in this view.")
                                .color(super::render::tint(ui, MUTED)),
                        );
                    } else {
                        let area = if self.local.view.split_diff {
                            ScrollArea::vertical()
                        } else {
                            ScrollArea::both()
                        };
                        area.id_salt((
                            "git-diff",
                            &self.local.view.selected.root,
                            self.local.view.staged,
                            self.local.view.split_diff,
                        ))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.local.view.split_diff {
                                render::split_diff(ui, &render::split_rows(diff));
                            } else {
                                render::code(ui, diff, true);
                            }
                        });
                    }
                }
            }
            SideTab::Files => self.files(ui),
            SideTab::Terminal => self.terminal_ui(ui),
        }
        if let Some(path) = review_selection {
            self.load_review_file(path);
        }
        if let Some(payload) = index_change {
            self.request_number += 1;
            self.review_error = None;
            self.loading_side = self.http(
                Reply::Review(self.request_number),
                format!(
                    "/v1/workspaces/{}/roots/{}/review",
                    api::segment(&self.local.view.selected.workspace),
                    api::segment(&self.local.view.selected.root),
                ),
                None,
                Some(payload),
            );
        }
    }

    fn files(&mut self, ui: &mut Ui) {
        let search_pick = self.file_search(ui);
        let mut next_path = search_pick.as_ref().map(|(path, _)| path.clone());
        let mut editor_path = None;
        let mut reference = None;
        ui.horizontal(|ui| {
            if !self.file_path.is_empty() && ui.button("Up").clicked() {
                next_path = Some(
                    self.file_path
                        .rsplit_once(['/', '\\'])
                        .map(|(parent, _)| parent)
                        .unwrap_or("")
                        .to_owned(),
                );
            }
            ui.add(
                Label::new(
                    RichText::new(if self.file_path.is_empty() {
                        "Root"
                    } else {
                        &self.file_path
                    })
                    .small()
                    .color(super::render::tint(ui, MUTED)),
                )
                .truncate(),
            );
        });
        match &self.files {
            Some(Files::Directory { entries }) => {
                ScrollArea::vertical().show(ui, |ui| {
                    for entry in entries {
                        if row(
                            ui,
                            false,
                            &format!(
                                "{}{}",
                                if entry.directory { "▱  " } else { "    " },
                                entry.name
                            ),
                        )
                        .clicked()
                        {
                            next_path = Some(entry.path.clone());
                        }
                    }
                });
            }
            Some(Files::Text {
                text,
                path,
                omp_mention,
            }) => {
                if ui.small_button("Copy file").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
                if ui.small_button("Select for review").clicked() {
                    self.review_path = path.clone();
                }
                if let Some(root) = self
                    .workspaces
                    .iter()
                    .find(|item| item.id == self.local.view.selected.workspace)
                    .and_then(|item| {
                        item.roots
                            .iter()
                            .find(|root| root.id == self.local.view.selected.root)
                    })
                    && ui.small_button("Copy qualified path").clicked()
                {
                    let qualified = if root.environment == "windows" {
                        Path::new(&root.path)
                            .join(path)
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        format!(
                            "{}:{}/{}",
                            root.environment,
                            root.path.trim_end_matches('/'),
                            path.replace('\\', "/")
                        )
                    };
                    ui.ctx().copy_text(qualified);
                }
                if let Some(mention) = omp_mention
                    && let Some(session) = self.sessions.iter().find(|session| {
                        self.local.view.session.as_deref() == Some(&session.id)
                            && !session.archived
                            && self.selected_root().is_some_and(|root| root.environment == session.environment)
                    })
                    && ui.small_button("Reference in prompt")
                        .on_hover_text("Add an OMP file reference to the draft. OMP reads the file when you send.")
                        .clicked()
                {
                    reference = Some((session.id.clone(), mention.clone()));
                }
                ui.horizontal(|ui| {
                    ui.label("Line");
                    ui.add(egui::DragValue::new(&mut self.editor_line).range(1..=u32::MAX));
                    if ui.small_button("Open in editor").clicked() {
                        editor_path = Some(path.clone());
                    }
                });
                if path.to_ascii_lowercase().ends_with(".md") {
                    ScrollArea::vertical()
                        .id_salt(path)
                        .show(ui, |ui| render::markdown(ui, text));
                } else {
                    ScrollArea::both()
                        .id_salt(path)
                        .show(ui, |ui| render::code(ui, text, false));
                }
            }
            None => {}
        }
        if let Some(path) = next_path {
            self.file_path = path;
            self.editor_line = search_pick.map_or(1, |(_, line)| line);
            self.files = None;
            self.refresh_side();
        }
        if let Some((session, mention)) = reference {
            let draft = self.local.drafts.entry(session).or_default();
            if !draft.text.is_empty() && !draft.text.ends_with(char::is_whitespace) {
                draft.text.push('\n');
            }
            draft.text.push_str(&mention);
            self.drafts_dirty = true;
            self.focus_composer = true;
        }
        if let Some(path) = editor_path {
            self.http(
                Reply::EditorOpened,
                format!(
                    "/v1/workspaces/{}/roots/{}/editor",
                    api::segment(&self.local.view.selected.workspace),
                    api::segment(&self.local.view.selected.root)
                ),
                None,
                Some(json!({"path":path,"line":self.editor_line})),
            );
        }
    }

    pub(super) fn open_form(&mut self, form: Form) {
        self.form = Some(form);
        self.form_focus = true;
    }

    fn forms(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        let mut open = true;
        let mut submission = None;
        let mut rename = None;
        let mut mcp_check = None;
        let mut edit = None;
        let title = match form {
            Form::Workspace { .. } => "Add workspace",
            Form::Session { .. } => "New session",
            Form::Rename { .. } => "Rename session",
            Form::McpCheck { .. } => "Test MCP connection",
            Form::EditWorkspace(_) => "Edit workspace",
        };
        egui::Window::new(title).open(&mut open).collapsible(false).resizable(false)
            .default_width(420.0).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                let focus_first = |response: egui::Response| {
                    if !self.form_pending && self.form_focus {
                        response.request_focus();
                    }
                };
                ui.add_enabled_ui(!self.form_pending, |ui| match &mut form {
                    Form::Workspace { project, name, paths, environment } => {
                        focus_first(input(ui, "Project", project));
                        input(ui, "Workspace name", name);
                        egui::ComboBox::from_label("Environment")
                            .selected_text(if environment == "windows" { "Windows" } else { environment.as_str() })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(environment, "windows".to_owned(), "Windows");
                                if let Some(list) = self.environments.as_ref().and_then(|value| value["wsl"].as_array()) {
                                    for distro in list {
                                        let distro_name = field(distro, "name");
                                        let label = format!("WSL · {distro_name}");
                                        ui.selectable_value(environment, format!("wsl:{distro_name}"), label);
                                    }
                                }
                            });
                        if let Some(error) = self.environments.as_ref().and_then(|value| value["wsl_error"].as_str()) {
                            ui.label(RichText::new(error).color(super::render::tint(ui, MUTED)).small());
                        }
                        let label = ui.label("Absolute root paths, one per line");
                        ui.add(TextEdit::multiline(paths).desired_rows(3).desired_width(380.0)).labelled_by(label.id);
                        let paths: Vec<&str> = paths.lines().map(str::trim).filter(|path| !path.is_empty()).collect();
                        if ui.add_enabled(!project.trim().is_empty() && !name.trim().is_empty() && !paths.is_empty(), Button::new("Add workspace")).clicked() {
                            let mut data = json!({"project": project.trim(), "name": name.trim()});
                            if environment == "windows" {
                                data["paths"] = json!(paths);
                            } else {
                                data["roots"] = Value::Array(paths.iter().map(|path| json!({"path": path, "environment": environment})).collect());
                            }
                            submission = Some((Reply::WorkspaceCreated, "/v1/workspaces", data));
                        }
                    }
                    Form::Session { name, resume, model, context } => {
                        let selected = self.selected_root();
                        if let Some(root) = selected {
                            ui.label(format!("{} · {}", root.environment, root.path));
                            if self.sessions.iter().any(|session| session.uses_directory(&root.environment, &root.path)) {
                                ui.label("Other sessions use this working directory. Use Host → Worktrees to isolate a Git checkout.");
                            }
                            ui.label("Starting OMP can load executable extensions, hooks, and project configuration. Use a root you trust.");
                        }
                        focus_first(input(ui, "Session name", name));
                        input(ui, "OMP session path to resume (optional)", resume);
                        input(ui, "Model selector (optional, provider/id)", model);
                        if let Some(root) = selected
                            && let Some(ws) = self.workspaces.iter().find(|ws| ws.id == self.local.view.selected.workspace)
                        {
                            let compatible = |other: &&api::Root| other.id != root.id && other.environment == root.environment;
                            context.retain(|id| ws.roots.iter().filter(compatible).any(|other| &other.id == id));
                            for root in ws.roots.iter().filter(compatible) {
                                let mut include = context.contains(&root.id);
                                if ui.checkbox(&mut include, &root.path).changed() {
                                    if include { context.insert(root.id.clone()); } else { context.remove(&root.id); }
                                }
                            }
                        }
                        if ui.add_enabled(!name.trim().is_empty() && selected.is_some(), Button::new("Create session")).clicked() {
                            let mut data = json!({
                                "workspace_id": self.local.view.selected.workspace, "root_id": self.local.view.selected.root,
                                "name": name.trim(), "context_root_ids": context,
                            });
                            if !resume.trim().is_empty() { data["resume"] = json!(resume.trim()); }
                            if !model.trim().is_empty() { data["model"] = json!(model.trim()); }
                            submission = Some((Reply::SessionCreated, "/v1/sessions", data));
                        }
                    }
                    Form::Rename { session, name } => {
                        focus_first(input(ui, "Session name", name));
                        if ui.add_enabled(!name.trim().is_empty(), Button::new("Rename session")).clicked() {
                            rename = Some((session.clone(), name.trim().to_owned()));
                        }
                    }
                    Form::McpCheck { session, server } => {
                        if let Some(row) = self.sessions.iter().find(|row| row.id == *session) {
                            ui.label(format!("{} · {} · {}", row.name, row.environment, row.cwd));
                        }
                        ui.label("OMP opens a temporary connection and lists the available tools.");
                        focus_first(input(ui, "Configured MCP server name", server));
                        if ui.add_enabled(!server.trim().is_empty(), Button::new("Test connection")).clicked() {
                            mcp_check = Some((session.clone(), server.trim().to_owned()));
                        }
                    }
                    Form::EditWorkspace(workspace) => {
                        focus_first(input(ui, "Project name (renames the collection)", &mut workspace.project));
                        input(ui, "Workspace name", &mut workspace.name);
                        ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                            let mut shift = None;
                            let count = workspace.roots.len();
                            for (index, root) in workspace.roots.iter_mut().enumerate() {
                                ui.push_id(index, |ui| {
                                    input(ui, "Absolute root path", &mut root.path);
                                    input(ui, "Environment (windows or wsl:Distro)", &mut root.environment);
                                    ui.horizontal(|ui| {
                                        if ui.add_enabled(index > 0, Button::new("Move up")).clicked() {
                                            shift = Some((index, Some(index - 1)));
                                        }
                                        if ui.add_enabled(index + 1 < count, Button::new("Move down")).clicked() {
                                            shift = Some((index, Some(index + 1)));
                                        }
                                        if ui.button("Remove reference").clicked() {
                                            shift = Some((index, None));
                                        }
                                    });
                                    ui.separator();
                                });
                            }
                            if let Some((from, to)) = shift {
                                if let Some(to) = to { workspace.roots.swap(from,to); }
                                else { workspace.roots.remove(from); }
                            }
                        });
                        if ui.add_enabled(workspace.roots.len() < 32, Button::new("Add root")).clicked() {
                            workspace.roots.push(api::Root { id:String::new(), path:String::new(), environment:"windows".into() });
                        }
                        if ui.button("Save workspace").clicked() {
                            edit = Some((workspace.id.clone(), json!({
                                "expected":workspace.revision, "project":workspace.project,
                                "name":workspace.name, "roots":workspace.roots
                            })));
                        }
                    }
                });
                self.form_focus = false;
                if self.form_pending { ui.label("Waiting for host…"); }
            });
        if let Some((reply, route, data)) = submission {
            self.form_pending = self.http(reply, route, None, Some(data));
        }
        if let Some((workspace, data)) = edit {
            self.form_pending = self.http(
                Reply::WorkspaceEdited,
                format!("/v1/workspaces/{}", api::segment(&workspace)),
                None,
                Some(data),
            );
        }
        if let Some((session, name)) = rename {
            self.form_pending = self.http(
                Reply::SessionRenamed,
                format!("/v1/sessions/{}", api::segment(&session)),
                None,
                Some(json!({"name": name})),
            );
        }
        if let Some((session, server)) = mcp_check
            && self
                .action(&session, "mcp_check", json!({"server":server}))
                .is_some()
        {
            open = false;
        }
        if open || self.form_pending {
            self.form = Some(form);
        }
    }

    fn extension_dialog(&mut self, ctx: &egui::Context, session: &str) {
        let Some(request) = self
            .transcripts
            .get(session)
            .and_then(|item| item.dialogs.front())
            .cloned()
        else {
            return;
        };
        let id = field(&request, "id");
        let kind = field(&request, "method");
        let structured = matches!(kind, "form" | "ask");
        if structured {
            self.dialog_form.prepare(&request);
        }
        if self.dialog_value.0 != id {
            self.dialog_value = (id.to_owned(), field(&request, "prefill").to_owned());
        }
        let title = request["title"].as_str().unwrap_or("OMP extension");
        let mut response = None;
        egui::Window::new(title)
            .id(egui::Id::unique(("omp-extension", id)))
            .collapsible(false)
            .default_width(360.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                render::text(ui, field(&request, "message"));
                match kind {
                    "form" | "ask" => response = self.dialog_form.render(ui),
                    "confirm" => {
                        ui.horizontal(|ui| {
                            if ui.button("Confirm").clicked() {
                                response = Some(json!({"confirmed": true}));
                            }
                            if ui.button("Decline").clicked() {
                                response = Some(json!({"confirmed": false}));
                            }
                        });
                    }
                    "select" => {
                        if let Some(options) = request["options"].as_array() {
                            ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                                for option in options.iter().filter_map(Value::as_str) {
                                    if ui.button(option).clicked() {
                                        response = Some(json!({"value": option}));
                                    }
                                }
                            });
                        }
                    }
                    "input" | "editor" => {
                        if kind == "input" {
                            ui.add(
                                TextEdit::singleline(&mut self.dialog_value.1)
                                    .password(request["secret"] == true)
                                    .hint_text(field(&request, "placeholder")),
                            );
                        } else {
                            ui.add(TextEdit::multiline(&mut self.dialog_value.1).desired_rows(5));
                        }
                        if ui.button("Submit").clicked() {
                            response = Some(json!({"value": self.dialog_value.1}));
                        }
                    }
                    _ => {
                        ui.label("This extension request can be cancelled here.");
                    }
                }
                if !structured && ui.button("Cancel").clicked() {
                    response = Some(json!({"cancelled": true}));
                }
            });
        if let Some(mut response) = response {
            response["id"] = json!(id);
            self.action(session, "extension_ui_response", response);
            self.dialog_value.1.clear();
        }
    }

    fn host_windows(&mut self, ctx: &egui::Context) {
        if let Some(preview) = &self.shutdown {
            let mut confirm = false;
            let mut refresh = false;
            let mut open = true;
            egui::Window::new("Shut down OMP host?")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if preview.affected.is_empty() && preview.terminals.is_empty() {
                        ui.label("The host reports no affected sessions or terminals.");
                    }
                    for session in &preview.affected {
                        ui.label(format!("{} · {}", session.name, session.status));
                    }
                    for terminal in &preview.terminals {
                        ui.label(format!(
                            "{} terminal · {} · {}",
                            terminal.shell,
                            terminal
                                .environment
                                .as_deref()
                                .unwrap_or("Environment unavailable"),
                            terminal.cwd
                        ));
                    }
                    if let Some(change) = &preview.engine_change {
                        ui.label(format!(
                            "{} · {} · Running",
                            engine_operation_label(&change.operation),
                            change.environment
                        ));
                        ui.label("Wait for the OMP change to finish, then refresh the preview.");
                        refresh = ui.button("Refresh preview").clicked();
                    } else {
                        confirm = ui
                            .button(RichText::new("Shut down").color(super::render::tint(ui, RED)))
                            .clicked();
                    }
                });
            if confirm {
                let sessions: Vec<&str> = preview
                    .affected
                    .iter()
                    .map(|session| session.id.as_str())
                    .collect();
                let terminals: Vec<&str> = preview
                    .terminals
                    .iter()
                    .map(|terminal| terminal.id.as_str())
                    .collect();
                self.http(
                    Reply::ShutdownConfirm,
                    "/v1/shutdown",
                    None,
                    Some(json!({"confirmed": true, "sessions": sessions, "terminals": terminals})),
                );
                self.shutdown = None;
            } else if refresh {
                self.http(
                    Reply::ShutdownPreview,
                    "/v1/shutdown",
                    None,
                    Some(json!({})),
                );
            } else if !open {
                self.shutdown = None;
            }
        }
        if let Some(data) = &self.engine {
            let mut open = true;
            let mut check_release = false;
            egui::Window::new("Manage OMP")
                .open(&mut open)
                .collapsible(false)
                .default_width(440.0)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.strong(&self.engine_environment);
                    let progress = &self.engine_progress;
                    if self.engine_progress_offline {
                        ui.label("Engine change status unavailable. Reconnecting…");
                    }
                    let host_changing = progress["state"] == "running";
                    let changing = host_changing
                        || self.engine_request.is_some()
                        || self.engine_confirm.is_some();
                    if host_changing || progress["environment"] == self.engine_environment {
                        let operation = engine_operation_label(field(progress, "operation"));
                        ui.label(format!(
                            "{operation} · {} · {}",
                            field(progress, "environment"),
                            field(progress, "state")
                        ));
                        if let Some(error) = progress["error"].as_str() {
                            render::text(ui, error);
                        }
                    }
                    if let Some(error) = data["release_probe_error"].as_str() {
                        ui.label(RichText::new(error).color(render::tint(ui, RED)));
                    }
                    let info = &data["engine"];
                    for key in ["version", "path", "error"] {
                        if let Some(value) = info[key].as_str() {
                            render::text(ui, value);
                        }
                    }
                    for (name, key) in [("Pinned", "pinned"), ("Previous", "previous")] {
                        if !data[key].is_null() {
                            ui.label(
                                RichText::new(name)
                                    .small()
                                    .color(super::render::tint(ui, MUTED)),
                            );
                            render::text(ui, &data[key].to_string());
                        }
                    }
                    let checking = self
                        .release_check
                        .as_ref()
                        .is_some_and(|(_, result)| result.is_none());
                    check_release = ui
                        .add_enabled(
                            !checking,
                            Button::new(if checking {
                                "Checking upstream…"
                            } else {
                                "Check OMP version and releases"
                            }),
                        )
                        .clicked();
                    if let Some((_, Some(result))) = &self.release_check {
                        match result {
                            Err(error) => {
                                ui.label(error);
                            }
                            Ok(release) => {
                                let environment = field(release, "environment");
                                let installed =
                                    release["installed"].as_str().unwrap_or("unavailable");
                                ui.label(format!(
                                    "{environment} · Installed {installed} · Pinned {}",
                                    field(release, "pinned")
                                ));
                                for key in ["probe_error", "release_error"] {
                                    if let Some(error) = release[key].as_str() {
                                        ui.label(error);
                                    }
                                }
                                let available = &release["available"];
                                if let Some(version) = available["version"].as_str() {
                                    let support = if available["compatible"] == true {
                                        "compatible"
                                    } else {
                                        "incompatible with this app version"
                                    };
                                    ui.label(format!("Latest upstream {version} · {support}"));
                                    if let Some(url) = available["url"]
                                        .as_str()
                                        .filter(|url| url.starts_with("https://github.com/"))
                                    {
                                        ui.hyperlink_to("Upstream release notes", url);
                                    }
                                }
                                if let Some(path) = release["path"].as_str() {
                                    render::text(ui, &format!("Selected executable · {path}"));
                                }
                                let external = &release["external_installation"];
                                if external.is_object() {
                                    if let Some(path) = external["launcher_path"].as_str()
                                        && Some(path) != release["path"].as_str()
                                        && Some(path) != external["resolved_path"].as_str()
                                    {
                                        render::text(ui, &format!("Launcher · {path}"));
                                    }
                                    if let Some(path) = external["resolved_path"].as_str()
                                        && Some(path) != release["path"].as_str()
                                    {
                                        render::text(ui, &format!("Resolved executable · {path}"));
                                    }
                                    let owner = external["owner"].as_str().unwrap_or("Unconfirmed");
                                    ui.label(format!("Installation owner · {owner}"));
                                    if let Some(path) = external["manager_path"].as_str() {
                                        render::text(ui, &format!("Manager executable · {path}"));
                                    }
                                    if let Some(remediation) = external["remediation"].as_str() {
                                        ui.label(remediation);
                                    }
                                }
                                let bun = &release["bun_update"];
                                if bun.is_object()
                                    && ui
                                        .add_enabled(!changing, Button::new("Update through Bun…"))
                                        .clicked()
                                {
                                    self.engine_confirm = Some(("bun-update", bun.clone()));
                                }
                            }
                        }
                    }
                    let windows = self.engine_environment == "windows";
                    input(
                        ui,
                        if windows {
                            "Absolute OMP executable path"
                        } else {
                            "Absolute Linux OMP executable path"
                        },
                        &mut self.engine_path,
                    );
                    let path = self.engine_path.trim();
                    let valid_path = if windows {
                        Path::new(path).is_absolute()
                    } else {
                        path.starts_with('/') && path != "/"
                    };
                    let rollback = data["rollback_available"].as_bool().unwrap_or_else(|| {
                        !data["previous"].is_null() || data["rollback_to_existing"] == true
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!changing, Button::new("Install or repair pinned…"))
                            .clicked()
                        {
                            self.engine_confirm = Some(("install", json!({"confirmed": true})));
                        }
                        if ui
                            .add_enabled(!changing && rollback, Button::new("Roll back…"))
                            .clicked()
                        {
                            self.engine_confirm = Some(("rollback", json!({"confirmed": true})));
                        }
                        if ui
                            .add_enabled(!changing && valid_path, Button::new("Set path…"))
                            .clicked()
                        {
                            self.engine_confirm = Some((
                                "path",
                                json!({"confirmed": true, "path": self.engine_path.trim()}),
                            ));
                        }
                    });
                });
            if !open {
                self.engine = None;
                self.release_check = None;
                self.engine_confirm = None;
                if self.engine_request.is_none() {
                    self.engine_scope = None;
                }
            } else if check_release {
                let id = uuid::Uuid::new_v4().to_string();
                let query = self.engine_query();
                if self.enqueue(api::Request::Http {
                    reply: Reply::EngineRelease(id.clone()),
                    path: "/v1/engine/releases".into(),
                    query,
                    body: None,
                }) {
                    self.release_check = Some((id, None));
                }
            }
        }
        if let Some((operation, mut data)) = self.engine_confirm.take() {
            let mut open = true;
            let mut confirm = false;
            egui::Window::new("Confirm OMP change")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.strong(&self.engine_environment);
                    ui.label(match operation {
                        "install" => "Install or repair the pinned OMP release?",
                        "rollback" => "Restore the previous OMP release?",
                        "bun-update" => "Update the selected Bun-managed OMP installation?",
                        _ => "Use this OMP executable?",
                    });
                    if operation == "path" {
                        render::text(ui, field(&data, "path"));
                    }
                    if operation == "bun-update" {
                        ui.label(format!("OMP {} to {}", field(&data, "installed"), field(&data, "target")));
                        ui.label(format!("Bun {}", field(&data, "manager_version")));
                        for key in ["launcher", "manager", "packages_dir", "registry"] {
                            render::text(ui, field(&data, key));
                        }
                        if let Some(packages) = data["packages"].as_array() {
                            for package in packages.iter().filter_map(Value::as_str) {
                                render::text(ui, package);
                            }
                        }
                        ui.label("This changes the shared Bun installation. Close OMP in other clients before confirming.");
                    }
                    confirm = ui.button("Confirm").clicked();
                });
            if confirm {
                if operation == "bun-update" {
                    data = json!({"confirmed": true, "confirmation": data["confirmation"]});
                    self.release_check = None;
                }
                if let Some(scope) = &self.engine_scope {
                    data["workspace_id"] = json!(scope.workspace);
                    data["root_id"] = json!(scope.root);
                }
                let id = uuid::Uuid::new_v4();
                data["request_id"] = json!(id);
                if self.http(
                    Reply::EngineChanged(id),
                    format!("/v1/engine/{operation}"),
                    None,
                    Some(data),
                ) {
                    self.engine_request = Some(id);
                }
            } else if open {
                self.engine_confirm = Some((operation, data));
            }
        }
    }
}

fn engine_operation_label(operation: &str) -> &str {
    match operation {
        "install" => "Install or repair",
        "rollback" => "Rollback",
        "path" => "Select executable",
        "bun-update" => "Bun update",
        _ => "OMP change",
    }
}

fn review_diff<'a>(
    review: &'a api::Review,
    file: Option<&'a api::FileReview>,
    staged: bool,
) -> &'a str {
    match (file, staged) {
        (Some(file), true) => &file.staged,
        (Some(file), false) => &file.diff,
        (None, true) => &review.staged,
        (None, false) => &review.diff,
    }
}

fn input(ui: &mut Ui, label: &str, value: &mut String) -> egui::Response {
    let label = ui.label(label);
    ui.add(TextEdit::singleline(value).desired_width(380.0))
        .labelled_by(label.id)
}

fn row(ui: &mut Ui, selected: bool, label: &str) -> egui::Response {
    ui.add(
        Button::selectable(selected, label)
            .min_size(egui::vec2(ui.available_width(), 26.0))
            .truncate(),
    )
}

pub(super) fn busy(status: &str) -> bool {
    matches!(
        status,
        "busy"
            | "running"
            | "streaming"
            | "starting"
            | "working"
            | "compacting"
            | "settling"
            | "waiting"
            | "stopping"
    )
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "steer" => "Steer",
        "follow_up" => "Follow up",
        _ => "Prompt",
    }
}

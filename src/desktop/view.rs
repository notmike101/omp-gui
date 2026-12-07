use std::path::Path;

use eframe::egui::{
    self, Align, Button, Key, Label, Layout, Panel, RichText, ScrollArea, TextBuffer as _,
    TextEdit, Ui,
};
use regress::Regex;
use serde_json::{Value, json};

use super::{
    Desktop, Form, Selection, SideTab,
    api::{self, Files, Reply},
    render::{self, ACCENT, AccessibleDisclosure, BASE, CARD, GREEN, MUTED, RED, SIDEBAR},
    transcript::{field, model_name},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    Omp,
    Appearance,
    Host,
}

impl Desktop {
    pub(super) fn draw(&mut self, ui: &mut Ui) {
        self.validate_management_target();
        let extension_overlay = self.prepare_custom_dialog(ui);
        if extension_overlay && self.custom_fullscreen() {
            return;
        }
        if let Some(page) = self.settings {
            self.settings_area(ui, page);
        } else {
            self.workbench(ui);
        }
        if extension_overlay {
            return;
        }
        if let Some(id) = self.local.view.session.clone() {
            self.extension_dialog(ui.ctx(), &id);
        }
        self.forms(ui.ctx());
        self.host_windows(ui.ctx());
        self.provider_window(ui.ctx());
        self.goal_window(ui.ctx());
        self.session_usage_window(ui.ctx());
        self.model_picker_window(ui.ctx());
        self.hotkeys_window(ui.ctx());
        self.agents_window(ui.ctx());
        self.terminal_stop_confirmation(ui.ctx());
        self.terminals.show_screen_text(ui.ctx());
    }

    fn settings_button(&mut self, ui: &mut Ui) {
        if ui
            .add(
                Button::new((glyph_atom(render::WorkbenchIcon::Sliders), "Settings"))
                    .frame_when_inactive(false),
            )
            .clicked()
        {
            self.settings = Some(SettingsPage::Omp);
        }
    }

    fn settings_area(&mut self, ui: &mut Ui, page: SettingsPage) {
        Panel::left("settings-navigation")
            .exact_size(180.0)
            .resizable(false)
            .frame(render::frame(ui, SIDEBAR, 12))
            .show(ui, |ui| {
                if ui
                    .add(Button::new("Back to workbench").frame_when_inactive(false))
                    .clicked()
                {
                    self.settings = None;
                    self.focus_composer = true;
                }
                ui.add_space(20.0);
                ui.label(render::heading(ui, "Settings", 20.0));
                ui.add_space(10.0);
                self.settings_navigation(ui);
                ui.separator();
                for (section, name) in [
                    (SettingsPage::Appearance, "Appearance"),
                    (SettingsPage::Host, "Host"),
                ] {
                    if flat_row(ui, page == section, name).clicked() {
                        self.settings = Some(section);
                    }
                }
            });
        let Some(page) = self.settings else { return };
        egui::CentralPanel::default()
            .frame(render::frame(ui, BASE, 20))
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                if let Some(error) = &self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    if ui.small_button("Dismiss").clicked() {
                        self.error = None;
                    }
                }
                let title = match page {
                    SettingsPage::Omp => self.management_title(),
                    SettingsPage::Appearance => "Appearance",
                    SettingsPage::Host => "Host",
                };
                ui.label(render::heading(ui, title, 24.0));
                ui.add_space(12.0);
                match page {
                    SettingsPage::Omp => self.management_page(ui),
                    SettingsPage::Appearance => {
                        self.appearance_menu(ui);
                    }
                    SettingsPage::Host => {
                        egui::ScrollArea::vertical().show(ui, |ui| self.host_menu(ui));
                    }
                }
            });
    }

    fn workbench(&mut self, ui: &mut Ui) {
        self.palette_shortcuts(ui.ctx());
        let compact = ui.available_width() < 980.0;
        let navigator_visible = self.local.view.navigator_open && !self.tool_fills_window();
        if navigator_visible {
            let pane = Panel::left("navigator")
                .default_size(self.local.view.navigator_width)
                .size_range(175.0..=320.0)
                .resizable(true)
                .show_separator_line(false)
                .frame(render::frame(ui, SIDEBAR, 12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.navigator(ui);
                });
            self.local.view.navigator_width = pane.response.rect.width();
        }
        Panel::top("app-bar")
            .exact_size(44.0)
            .show_separator_line(false)
            .frame(render::frame(ui, BASE, 6))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    use render::WorkbenchIcon as Icon;
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let projects = ui.add(icon_button(Icon::Sidebar));
                    projects.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            true,
                            navigator_visible,
                            "Projects",
                        )
                    });
                    if icon_tip(projects, "Projects").clicked() {
                        if self.tool_fills_window() {
                            self.close_tool();
                        }
                        self.local.view.navigator_open = !navigator_visible;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !navigator_visible {
                            let commands =
                                named_icon(ui.add(icon_button(Icon::Search)), "Commands… Ctrl+K");
                            if commands.clicked() {
                                self.open_palette();
                            }
                            self.settings_button(ui);
                        }
                        for (tab, label, icon) in [
                            (SideTab::Terminal, "Terminal", Icon::Terminal),
                            (SideTab::Files, "Files", Icon::File),
                            (SideTab::Review, "Review", Icon::Review),
                        ] {
                            let active =
                                self.local.view.side_open && self.local.view.side_tab == tab;
                            let button = Button::new((glyph_atom(icon), label))
                                .min_size(egui::vec2(0.0, 30.0));
                            let response = inline_tab(ui, button, label, active);
                            if response.clicked() {
                                if active {
                                    self.close_tool();
                                } else {
                                    self.local.view.side_open = true;
                                    self.local.view.side_tab = tab;
                                    self.refresh_side();
                                }
                            }
                        }
                        let session = self
                            .sessions
                            .iter()
                            .find(|s| Some(&s.id) == self.local.view.session.as_ref())
                            .cloned();
                        let target = session
                            .as_ref()
                            .map(|s| (&s.cwd, &s.environment))
                            .or_else(|| self.selected_root().map(|r| (&r.path, &r.environment)));
                        if let Some((path, environment)) = target {
                            let checkout = checkout_name(path);
                            let checkout = if environment == "windows" {
                                checkout.to_owned()
                            } else {
                                format!("{checkout} ({environment})")
                            };
                            let mut title = egui::text::LayoutJob::default();
                            RichText::new(checkout)
                                .color(render::tint(ui, MUTED))
                                .append_to(
                                    &mut title,
                                    ui.style(),
                                    Default::default(),
                                    Align::Center,
                                );
                            if let Some(session) = &session {
                                RichText::new("  /  ")
                                    .color(render::tint(ui, MUTED))
                                    .append_to(
                                        &mut title,
                                        ui.style(),
                                        Default::default(),
                                        Align::Center,
                                    );
                                render::heading(ui, &session.name, 15.0).append_to(
                                    &mut title,
                                    ui.style(),
                                    Default::default(),
                                    Align::Center,
                                );
                            }
                            let details = format!("{environment} · {path}");
                            let path = path.clone();
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let title_width = (ui.available_width()
                                    - if session.is_some() { 34.0 } else { 0.0 })
                                .max(0.0);
                                let response = ui
                                    .scope(|ui| {
                                        ui.set_max_width(title_width);
                                        ui.add(
                                            Button::new(title)
                                                .frame_when_inactive(false)
                                                .truncate(),
                                        )
                                    })
                                    .inner
                                    .on_hover_text(format!("{details}\nCopy checkout path"));
                                if response.clicked() {
                                    ui.ctx().copy_text(path.clone());
                                }
                                if response.has_focus() {
                                    response.show_tooltip_text(&details);
                                }
                                if let Some(session) = &session {
                                    icon_menu(ui, Icon::Chevron, "Session", |ui| {
                                        self.session_menu(ui, session)
                                    });
                                }
                            });
                        }
                    });
                });
            });
        if self.hello.is_none() {
            Panel::top("connection-status")
                .frame(render::frame(ui, CARD, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(if self.connecting {
                            "Connecting…"
                        } else {
                            "Disconnected"
                        });
                        if ui
                            .add_enabled(!self.connecting, Button::new("Reconnect"))
                            .clicked()
                        {
                            self.connect();
                        }
                    });
                });
        }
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
        let expanded = self.tool_fills_window();
        if self.local.view.side_open && !expanded {
            let max = (ui.available_width() - 360.0).max(280.0);
            let preferred = self.local.view.side_width;
            let id = ui.scope_id().with("side-pane");
            if let Some(state) = egui::containers::panel::PanelState::load(ui.ctx(), id)
                && (state.size().x - preferred.min(max)).abs() > 1.0
            {
                ui.data_mut(|data| data.remove::<egui::containers::panel::PanelState>(id));
            }
            let pane = Panel::right("side-pane")
                .default_size(preferred)
                .size_range(280.0..=max)
                .resizable(true)
                .frame(render::frame(ui, SIDEBAR, 12))
                .show(ui, |ui| {
                    // Short loading and empty states must keep the user's divider position.
                    ui.set_min_width(ui.available_width());
                    self.side(ui, false, compact);
                });
            let width = pane.response.rect.width();
            if preferred <= max || width < max - 1.0 {
                self.local.view.side_width = width;
            }
        }
        egui::CentralPanel::default()
            .frame(render::frame(ui, BASE, 0))
            .show(ui, |ui| {
                if expanded {
                    render::frame(ui, BASE, 12).show(ui, |ui| {
                        if let Some(id) = self.local.view.session.clone() {
                            self.shared_draft_ui(ui, &id);
                        }
                        self.side(ui, true, compact);
                    });
                } else {
                    self.conversation(ui);
                }
            });
    }

    fn appearance_menu(&mut self, ui: &mut Ui) {
        ui.label(render::heading(ui, "Theme", 16.0));
        ui.horizontal_wrapped(|ui| {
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
                }
            }
        });
        ui.add_space(12.0);
        ui.label(render::heading(ui, "Zoom", 16.0));
        ui.horizontal_wrapped(egui::gui_zoom::zoom_menu_buttons);
        ui.add_space(12.0);
        ui.label(render::heading(ui, "Accessibility", 16.0));
        let system = self.system_accessibility;
        let preference = &mut self.local.view.accessibility;
        let system_contrast = system.contrast.is_some();
        let mut contrast = preference.high_contrast || system_contrast;
        let mut motion = preference.reduced_motion || system.reduced_motion;
        let contrast_changed = ui
            .add_enabled(
                !system_contrast,
                egui::Checkbox::new(
                    &mut contrast,
                    if system_contrast {
                        "High contrast (Windows)"
                    } else {
                        "High contrast"
                    },
                ),
            )
            .changed();
        let motion_changed = ui
            .add_enabled(
                !system.reduced_motion,
                egui::Checkbox::new(
                    &mut motion,
                    if system.reduced_motion {
                        "Reduce motion (Windows)"
                    } else {
                        "Reduce motion"
                    },
                ),
            )
            .changed();
        if contrast_changed {
            preference.high_contrast = contrast;
        }
        if motion_changed {
            preference.reduced_motion = motion;
        }
        if contrast_changed || motion_changed {
            render::apply_accessibility(ui.ctx(), *preference, system);
        }
    }

    fn host_menu(&mut self, ui: &mut Ui) {
        if ui.button("Reconnect").clicked() {
            self.connect();
        }
        if ui
            .add_enabled(self.hello.is_some(), Button::new("Pair a device"))
            .clicked()
        {
            self.pairing.open = true;
        }
        if ui
            .add_enabled(self.hello.is_some(), Button::new("OMP installation…"))
            .clicked()
        {
            self.open_engine();
        }
        if ui
            .add_enabled(
                !self.local.view.selected.root.is_empty(),
                Button::new("Worktrees"),
            )
            .clicked()
        {
            self.open_worktrees();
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
        }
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
    }

    pub(super) fn tool_fills_window(&self) -> bool {
        let view = &self.local.view;
        let width = self.context.content_rect().width();
        let dock_width = (width
            - if view.navigator_open {
                view.navigator_width
            } else {
                0.0
            }
            - 360.0)
            .min(view.side_width);
        view.side_open
            && (view.side_expanded
                || width < 980.0
                || (view.side_tab == SideTab::Review && view.split_diff && dock_width < 720.0))
    }

    fn close_tool(&mut self) {
        self.local.view.side_open = false;
        self.focus_composer = true;
    }

    fn session_menu(&mut self, ui: &mut Ui, session: &api::Session) {
        let transcript = self.transcripts.get(&session.id);
        let attached = transcript.is_some_and(|t| t.attached);
        let detached = transcript.is_some_and(|t| t.detached);
        let held = self.terminals.holds(&session.id);
        let registered = session.execution_block_message().is_none();
        if ui.button("Find… Ctrl+F").clicked() {
            self.open_find();
            ui.close();
        }
        if ui
            .selectable_label(self.local.view.event_log, "Events")
            .clicked()
        {
            self.local.view.event_log = !self.local.view.event_log;
            if self.tool_fills_window() {
                self.close_tool();
            }
            ui.close();
        }
        ui.separator();
        if ui
            .add_enabled(
                registered && !session.archived && !held,
                Button::new(if detached {
                    "Reattach in workbench"
                } else {
                    "Refresh transcript"
                }),
            )
            .clicked()
        {
            self.hydrate(&session.id);
            ui.close();
        }
        if !attached
            && !held
            && session.omp_file.is_some()
            && self.hello.as_ref().is_some_and(|hello| {
                hello
                    .capabilities
                    .iter()
                    .any(|item| item == "saved-history")
            })
            && ui.button("Browse saved transcript…").clicked()
        {
            self.open_saved_history(session.clone());
            ui.close();
        }
        if !session.archived
            && ui
                .add_enabled(
                    self.can_resume_terminal(session),
                    Button::new("Open same saved history in OMP TUI…"),
                )
                .on_disabled_hover_text(
                    "Save a turn and detach the engine before opening its history in the TUI.",
                )
                .clicked()
        {
            self.resume_terminal(session);
            ui.close();
        }
        if registered && !session.archived && !held {
            if ui
                .add_enabled(!busy(&session.status), Button::new("Resume / retry"))
                .clicked()
            {
                self.action(&session.id, "resume", json!({}));
                ui.close();
            }
            if attached && self.supports_session_goals() && ui.button("Goal...").clicked() {
                self.open_goal_dialog(&session.id);
                ui.close();
            }
            if attached && ui.button("Session usage…").clicked() {
                self.open_session_usage(&session.id);
                ui.close();
            }
            if ui.button("Subagents…").clicked() {
                self.open_subagents(session);
                ui.close();
            }
            ui.menu_button("MCP connections", |ui| {
                let enabled = attached && !busy(&session.status);
                if ui
                    .add_enabled(enabled, Button::new("List configured servers"))
                    .clicked()
                {
                    self.action(&session.id, "prompt", json!({"message":"/mcp list"}));
                    ui.close();
                }
                let supports_check = self
                    .hello
                    .as_ref()
                    .is_some_and(|hello| hello.capabilities.iter().any(|item| item == "mcp-check"));
                let lifecycle = self
                    .transcripts
                    .get(&session.id)
                    .is_some_and(|t| t.mcp_lifecycle);
                let unauth = self
                    .transcripts
                    .get(&session.id)
                    .is_some_and(|t| t.mcp_unauth);
                if lifecycle
                    && ui
                        .add_enabled(enabled, Button::new("Reload MCP configuration"))
                        .clicked()
                {
                    self.action(&session.id, "mcp_reload", json!({}));
                    ui.close();
                }
                for (label, operation, available) in [
                    ("Test connection...", "mcp_check", enabled && supports_check),
                    ("Reauthorize in browser...", "reauthorize", enabled),
                    ("Reconnect server...", "mcp_reconnect", enabled && lifecycle),
                    ("Clear stored OAuth...", "mcp_unauth", enabled && unauth),
                ] {
                    if (operation == "mcp_reconnect" && !lifecycle)
                        || (operation == "mcp_unauth" && !unauth)
                    {
                        continue;
                    }
                    if ui.add_enabled(available, Button::new(label)).clicked() {
                        self.open_form(Form::McpConnection {
                            session: session.id.clone(),
                            server: String::new(),
                            operation,
                        });
                        ui.close();
                    }
                }
            });
            if ui.button("Session tree…").clicked() {
                self.open_entries(session, true);
                ui.close();
            }
            if ui.button("Session entries…").clicked() {
                self.open_entries(session, false);
                ui.close();
            }
            if ui
                .add_enabled(!busy(&session.status), Button::new("Fork session"))
                .clicked()
            {
                self.fork_session(&session.id, None);
                ui.close();
            }
        }
        if ui
            .add_enabled(
                registered && !busy(&session.status),
                Button::new("Export HTML…"),
            )
            .clicked()
        {
            self.export_session(&session.id);
            ui.close();
        }
        if self.hello.as_ref().is_some_and(|hello| {
            hello
                .capabilities
                .iter()
                .any(|item| item == "clear-context")
        }) && ui
            .add_enabled(
                attached && !held && !busy(&session.status),
                Button::new("Clear conversation..."),
            )
            .clicked()
        {
            self.open_form(Form::ClearContext {
                session: session.id.clone(),
            });
            ui.close();
        }
        if ui
            .add_enabled(attached && !held, Button::new("Compact context"))
            .clicked()
        {
            self.action(&session.id, "compact", json!({}));
            ui.close();
        }
        if self
            .transcripts
            .get(&session.id)
            .is_some_and(|transcript| transcript.deletable_session_id.is_some())
            && ui
                .add_enabled(
                    attached && !held && !busy(&session.status),
                    Button::new("Delete saved session…"),
                )
                .clicked()
        {
            self.open_delete_session(&session.id, None);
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
    }

    fn navigator(&mut self, ui: &mut Ui) {
        use render::WorkbenchIcon as Icon;
        Panel::bottom("navigator-footer")
            .show_separator_line(false)
            .exact_size(72.0)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(2, 4)))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let row = |ui: &mut Ui, icon, label: &'static str| {
                    ui.add(
                        Button::new((glyph_atom(icon), label, egui::Atom::grow()))
                            .frame_when_inactive(false)
                            .min_size(egui::vec2(ui.available_width(), 30.0)),
                    )
                };
                if row(ui, Icon::Sliders, "Settings").clicked() {
                    self.settings = Some(SettingsPage::Omp);
                }
                let commands = row(ui, Icon::Search, "Commands");
                if named_icon(commands, "Commands… Ctrl+K").clicked() {
                    self.open_palette();
                }
            });
        let create = Button::new((
            glyph_atom(Icon::Plus),
            render::heading(ui, "New session", 14.0),
            egui::Atom::grow(),
        ))
        .min_size(egui::vec2(ui.available_width(), 32.0))
        .frame_when_inactive(false);
        if ui
            .add_enabled(
                self.hello.is_some() && !self.local.view.selected.root.is_empty(),
                create,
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
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(render::heading(ui, "Projects", 14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                icon_menu(ui, Icon::More, "Project actions", |ui| {
                    if ui
                        .add_enabled(self.hello.is_some(), Button::new("Add workspace…"))
                        .clicked()
                    {
                        self.open_form(Form::Workspace {
                            project: String::new(),
                            name: String::new(),
                            paths: String::new(),
                        });
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.hello.is_some() && !self.local.view.selected.root.is_empty(),
                            Button::new("Import history…"),
                        )
                        .clicked()
                    {
                        self.browse_history();
                        ui.close();
                    }
                });
            });
        });
        ui.add_space(5.0);
        let mut root_selection = None;
        let mut session_selection = None;
        let mut edit_workspace = None;
        let mut rename_session = None;
        let mut update_session = None;
        let mut area = ScrollArea::vertical().auto_shrink([false, false]);
        if !self.workspaces.is_empty() && !self.navigator_restored {
            self.navigator_restored = true;
            area = area.vertical_scroll_offset(self.local.view.navigator_scroll);
        }
        let navigation = area.show(ui, |ui| {
            ui.spacing_mut().indent = 12.0;
            for workspace in &self.workspaces {
                ui.push_id(&workspace.id, |ui| {
                    let sole_root = workspace.roots.first().filter(|root| {
                        workspace.roots.len() == 1
                            && checkout_name(&root.path).eq_ignore_ascii_case(&workspace.name)
                    });
                    let top = ui.cursor().min;
                    let heading =
                        egui::CollapsingHeader::new(render::heading(ui, &workspace.name, 14.0))
                            .default_open(true)
                            .show_accessible(ui, |ui| {
                                for root in &workspace.roots {
                                    ui.push_id(&root.id, |ui| {
                                        let label = checkout_name(&root.path);
                                        let selected = self.local.view.selected.workspace
                                            == workspace.id
                                            && self.local.view.selected.root == root.id;
                                        let status = if root.environment == "windows" {
                                            ""
                                        } else {
                                            " (unavailable)"
                                        };
                                        let root_name = if selected {
                                            RichText::new(format!("{label}{status}")).strong()
                                        } else {
                                            RichText::new(format!("{label}{status}"))
                                        };
                                        if sole_root.is_none()
                                            && flat_row(ui, selected, root_name)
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
                                        ui.vertical(|ui| {
                                            for session in self.sessions.iter().filter(|session| {
                                                session.workspace_id == workspace.id
                                                    && session.root_id == root.id
                                            }) {
                                                let selected = self.local.view.session.as_deref()
                                                    == Some(session.id.as_str());
                                                let transcript = self.transcripts.get(&session.id);
                                                let waiting = session.status == "waiting"
                                                    || transcript
                                                        .is_some_and(|t| !t.dialogs.is_empty());
                                                let status = if waiting {
                                                    " · Waiting"
                                                } else if session.archived {
                                                    " · Archived"
                                                } else if busy(&session.status) {
                                                    " · Running"
                                                } else {
                                                    ""
                                                };
                                                let title = format!("{}{status}", session.name);
                                                let label = if session.pinned {
                                                    format!("★ {title}")
                                                } else {
                                                    title.clone()
                                                };
                                                ui.push_id(&session.id, |ui| {
                                            let (rect, _) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width(), 27.0),
                                                egui::Sense::hover(),
                                            );
                                            let mut line = ui.new_child(
                                                egui::UiBuilder::new()
                                                    .id_salt("thread")
                                                    .max_rect(rect),
                                            );
                                            let menu_rect = egui::Rect::from_min_max(
                                                egui::pos2(rect.right() - 26.0, rect.top()),
                                                rect.max,
                                            );
                                            let mut more = ui.new_child(
                                                egui::UiBuilder::new()
                                                    .id_salt("thread-actions")
                                                    .max_rect(menu_rect),
                                            );
                                            let show_actions = ui.rect_contains_pointer(rect)
                                                || ui.memory(|m| {
                                                    m.has_focus(line.next_auto_id())
                                                        || m.has_focus(more.next_auto_id())
                                                })
                                                || ui
                                                    .ctx()
                                                    .read_response(more.next_auto_id())
                                                    .is_some_and(|r| {
                                                        egui::Popup::menu(&r).is_open()
                                                    });
                                            if show_actions {
                                                line.set_max_width((rect.width() - 28.0).max(0.0));
                                            }
                                            let display_title = if session.pinned {
                                                format!("{title}  ★")
                                            } else {
                                                title
                                            };
                                            let response =
                                                flat_row(&mut line, selected, display_title);
                                            response.widget_info(|| {
                                                egui::WidgetInfo::selected(
                                                    egui::Role::Button,
                                                    true,
                                                    selected,
                                                    &label,
                                                )
                                            });
                                            let response = response.on_hover_text(format!(
                                                "{label}\\n{}",
                                                session.cwd
                                            ));
                                            if response.clicked() {
                                                session_selection = Some(session.clone());
                                            }
                                            let mut actions = |ui: &mut Ui| {
                                                if ui.button("Rename session…").clicked() {
                                                    rename_session = Some(Form::Rename {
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
                                                    update_session = Some((
                                                        session.id.clone(),
                                                        json!({"pinned": !session.pinned}),
                                                    ));
                                                    ui.close();
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !transcript.is_some_and(|t| t.attached)
                                                            && !self.terminals.holds(&session.id),
                                                        Button::new(if session.archived {
                                                            "Restore session"
                                                        } else {
                                                            "Archive session"
                                                        }),
                                                    )
                                                    .clicked()
                                                {
                                                    update_session = Some((
                                                        session.id.clone(),
                                                        json!({"archived": !session.archived}),
                                                    ));
                                                    ui.close();
                                                }
                                            };
                                            response.context_menu(&mut actions);
                                            if show_actions || response.has_focus() {
                                                icon_menu(
                                                    &mut more,
                                                    Icon::More,
                                                    &format!(
                                                        "Session actions for {}",
                                                        session.name
                                                    ),
                                                    actions,
                                                );
                                            }
                                        });
                                            }
                                        });
                                    });
                                }
                            });
                    if heading.header_response.clicked()
                        && let Some(root) = sole_root
                    {
                        root_selection = Some(Selection {
                            workspace: workspace.id.clone(),
                            root: root.id.clone(),
                        });
                    }
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(ui.max_rect().right() - 24.0, top.y),
                        egui::pos2(ui.max_rect().right(), heading.header_response.rect.bottom()),
                    );
                    if !workspace.project.is_empty() && workspace.project != workspace.name {
                        heading
                            .header_response
                            .on_hover_text(format!("Project: {}", workspace.project));
                    }
                    let mut actions = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("workspace-actions")
                            .max_rect(rect),
                    );
                    icon_menu(
                        &mut actions,
                        Icon::More,
                        &format!("Workspace actions for {}", workspace.name),
                        |ui| {
                            if ui.button("Edit workspace").clicked() {
                                edit_workspace = Some(workspace.clone());
                                ui.close();
                            }
                        },
                    );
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
        if let Some(form) = rename_session {
            self.open_form(form);
        }
        if let Some((id, data)) = update_session {
            self.http(
                Reply::SessionRenamed,
                format!("/v1/sessions/{}", api::segment(&id)),
                None,
                Some(data),
            );
        }
        if let Some(workspace) = edit_workspace {
            self.open_form(Form::EditWorkspace(workspace));
        }
    }

    fn conversation(&mut self, ui: &mut Ui) {
        let bounds = ui.available_rect_before_wrap();
        let gutter = if bounds.width() < 560.0 { 8.0 } else { 20.0 };
        let width = (bounds.width() - 2.0 * gutter).clamp(1.0, 800.0);
        let rect =
            egui::Rect::from_center_size(bounds.center(), egui::vec2(width, bounds.height()));
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let session = self
            .local
            .view
            .session
            .as_ref()
            .and_then(|id| self.sessions.iter().find(|session| &session.id == id))
            .cloned();
        let Some(session) = session else {
            ui.add_space((ui.available_height() * 0.24).min(144.0));
            ui.vertical_centered(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                render::glyph(
                    ui,
                    rect,
                    render::WorkbenchIcon::Terminal,
                    render::tint(ui, ACCENT),
                );
                ui.add_space(8.0);
                if self.connecting {
                    ui.label(render::heading(ui, "Connecting to OMP…", 22.0));
                } else if self.hello.is_none() {
                    ui.label(render::heading(ui, "Connect to your OMP host", 22.0));
                    if ui.button("Reconnect").clicked() {
                        self.connect();
                    }
                } else if self.local.view.selected.root.is_empty() {
                    ui.label(render::heading(ui, "Choose a workspace", 22.0));
                    ui.label("Select a checkout in Projects or add a workspace to start.");
                    if ui.button("Add workspace…").clicked() {
                        self.open_form(Form::Workspace {
                            project: String::new(),
                            name: String::new(),
                            paths: String::new(),
                        });
                    }
                } else {
                    ui.label(render::heading(ui, "Work in this checkout", 22.0));
                    ui.label("Continue a session from Projects or start a fresh conversation.");
                    if ui.button("New session").clicked() {
                        self.open_form(Form::Session {
                            name: String::new(),
                            resume: String::new(),
                            model: String::new(),
                            context: Default::default(),
                        });
                    }
                    if ui.button("Import history…").clicked() {
                        self.browse_history();
                    }
                }
            });
            return;
        };
        let transcript = self.transcripts.get(&session.id);
        let attached = transcript.is_some_and(|item| item.attached);
        let held = self.terminals.holds(&session.id);
        let blocked = session.execution_block_message();
        let detached = transcript.is_some_and(|item| item.detached);
        let has_messages = transcript.is_some_and(|item| !item.messages.is_empty());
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
                    self.discard_change = None;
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
                ui.label("This session is archived. Restore it from its row menu in Projects to continue.");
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
            .show_separator_line(false)
            .frame(render::frame(ui, BASE, 0).inner_margin(egui::Margin::symmetric(0, 5)))
            .show(ui, |ui| {
                if !self.inline_custom_view(ui, &session.id) {
                    self.composer(ui, &session, attached);
                }
            });
        render::frame(ui, BASE, 0)
            .inner_margin(egui::Margin::symmetric(0, 8))
            .show(ui, |ui| self.show_transcript(ui, &session.id));
    }

    fn composer(&mut self, ui: &mut Ui, active_session: &api::Session, attached: bool) {
        let session = active_session.id.as_str();
        let status = active_session.status.as_str();
        let status_label = active_session.status_label();
        let model = active_session.model.as_ref();
        self.shared_draft_ui(ui, session);
        let mut submit = false;
        let mut attachment = None;
        let mut abort = false;
        let mut action = None;
        let mut switch_model = false;
        let native_model_picker = self.supports_model_picker();
        let pending = self.pending.values().any(|(id, _)| id == session);
        let connected = self.hello.is_some() && !self.connecting;
        let transcript = self.transcripts.get(session);
        if let Some(transcript) = transcript.filter(|_| connected && attached) {
            extension_widgets(ui, transcript, false);
        }
        let selected_model = transcript
            .and_then(|item| item.model.as_ref())
            .or(model)
            .map(model_name)
            .unwrap_or("Model");
        let mut editor_focused = false;
        let tray = render::frame(ui, CARD, 0)
            .corner_radius(14)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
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
                let editor = ScrollArea::vertical()
                    .id_salt((session, "composer-scroll"))
                    .max_height(130.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut draft.text)
                                .id_salt((session, "composer"))
                                .desired_rows(1)
                                .desired_width(f32::INFINITY)
                                .frame(egui::Frame::NONE)
                                .hint_text("Ask OMP about this workspace…"),
                        )
                    });
                let response = editor.inner.accessible_name("Message");
                if std::mem::take(&mut self.focus_composer) {
                    response.request_focus();
                }
                editor_focused = response.has_focus();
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
                if !matches!(status, "" | "idle" | "ready") {
                    ui.label(
                        RichText::new(status_label)
                            .small()
                            .color(render::tint(ui, MUTED)),
                    );
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let enabled = connected && !pending && !draft.is_empty();
                        ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.spacing_mut().interact_size = egui::vec2(24.0, 24.0);
                        let fill = if render::high_contrast(ui.ctx()) {
                            ACCENT
                        } else {
                            render::TEXT
                        };
                        let send = ui
                            .add_enabled(
                                enabled,
                                Button::new("")
                                    .min_size(egui::Vec2::splat(26.0))
                                    .corner_radius(13)
                                    .stroke(egui::Stroke::NONE)
                                    .fill(render::tint(ui, fill)),
                            )
                            .accessible_name("Send");
                        let send = icon_tip(send, "Send message (Ctrl+Enter)");
                        render::glyph(
                            ui,
                            send.rect.shrink(6.0),
                            render::WorkbenchIcon::Send,
                            render::tint(ui, BASE),
                        );
                        if send.has_focus() {
                            ui.painter().circle_stroke(
                                send.rect.center(),
                                send.rect.width() * 0.5 + 2.0,
                                ui.visuals().selection.stroke,
                            );
                        }
                        submit = send.clicked() || (enabled && keyboard);
                        let model_width = (ui.available_width() - 34.0).clamp(30.0, 160.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(model_width, 24.0),
                            egui::Layout::right_to_left(Align::Center),
                            |ui| {
                                let inactive = &mut ui.visuals_mut().widgets.inactive;
                                inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                                inactive.bg_stroke = egui::Stroke::NONE;
                                egui::ComboBox::from_id_salt("composer-options")
                            .icon(|ui, rect, visuals, _| {
                                render::glyph(
                                    ui,
                                    rect,
                                    render::WorkbenchIcon::Chevron,
                                    visuals.fg_stroke.color,
                                )
                            })
                            .selected_text(selected_model)
                            .width(0.0)
                            .truncate()
                            .show_ui(ui, |ui| {
                                if self.sessions.iter().any(|other| other.id != session && other.uses_directory(&active_session.environment, &active_session.cwd)) {
                                    ui.small("Other sessions use this working directory");
                                }
                                ui.menu_button(
                                    format!("Delivery · {}", mode_name(self.mode)),
                                    |ui| {
                                        for mode in ["prompt", "steer", "follow_up"] {
                                            if ui
                                                .selectable_value(
                                                    &mut self.mode,
                                                    mode,
                                                    mode_name(mode),
                                                )
                                                .clicked()
                                            {
                                                ui.close();
                                            }
                                        }
                                    },
                                );
                                let effort = transcript
                                    .and_then(|item| item.effort.as_deref())
                                    .unwrap_or("inherit");
                                ui.menu_button(format!("Thinking · {effort}"), |ui| {
                                    for level in [
                                        "inherit", "off", "minimal", "low", "medium", "high",
                                        "xhigh", "max", "auto",
                                    ] {
                                        if ui.selectable_label(level == effort, level).clicked() {
                                            action = Some((
                                                "set_thinking_level",
                                                json!({"level": level}),
                                            ));
                                            ui.close();
                                        }
                                    }
                                });
                                if let Some((tokens, window)) =
                                    transcript.and_then(|item| item.context_usage)
                                {
                                    ui.small(format!("Context {tokens} / {window}"));
                                }
                                ui.separator();
                                if native_model_picker {
                                    if ui.button("Switch model...").clicked() {
                                        switch_model = true;
                                        ui.close();
                                    }
                                } else {
                                if ui.button("Fetch models").clicked() {
                                    action = Some(("get_available_models", json!({})));
                                    ui.close();
                                }
                                if let Some(transcript) = transcript {
                                    for model in &transcript.models {
                                        let provider = field(model, "provider");
                                        let id = field(model, "id");
                                        if !provider.is_empty()
                                            && !id.is_empty()
                                            && ui
                                                .button(format!(
                                                    "{provider} / {}",
                                                    model_name(model)
                                                ))
                                                .clicked()
                                        {
                                            action = Some((
                                                "set_model",
                                                json!({"provider": provider, "modelId": id}),
                                            ));
                                            ui.close();
                                        }
                                    }
                                }
                                }
                            })
                            .response
                            .on_hover_text(format!(
                                "{selected_model} · Model and delivery options"
                            ));
                            },
                        );
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add_enabled_ui(!self.native.busy(), |ui| {
                                icon_menu(ui, render::WorkbenchIcon::Attach, "Attach", |ui| {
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
                            if pending {
                                ui.small("Sending…");
                            }
                            if self.mode != "prompt" {
                                ui.label(mode_name(self.mode));
                            }
                            if attached && busy(status) {
                                abort = ui.button("Stop").clicked();
                            }
                        });
                    },
                );
            });
        if let Some(transcript) = self
            .transcripts
            .get(session)
            .filter(|_| connected && attached)
        {
            extension_widgets(ui, transcript, true);
            if !transcript.extension_presentation.statuses.is_empty() {
                ScrollArea::vertical()
                    .id_salt("extension-statuses")
                    .max_height(40.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for status in transcript.extension_presentation.statuses.values() {
                                ui.weak(status);
                            }
                        });
                    });
            }
        }
        if editor_focused {
            ui.painter().rect_stroke(
                tray.response.rect,
                14,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        if let Some(clipboard) = attachment {
            self.attach_image(ui.ctx(), session.to_owned(), clipboard);
        }
        if submit {
            self.submit_message(session);
        }
        if abort {
            self.action(session, "abort", json!({}));
        }
        if switch_model {
            self.open_model_picker(false);
        }
        if let Some((name, data)) = action {
            self.action(session, name, data);
            if name == "set_thinking_level" {
                self.action(session, "get_state", json!({}));
            }
        }
    }

    fn side(&mut self, ui: &mut Ui, expanded: bool, compact: bool) {
        // Keep widget identities when the tool moves between the dock and the main area.
        ui.scope_builder(
            egui::UiBuilder::new().scope_id(egui::Id::unique("desktop-tool")),
            |ui| {
                self.tool_contents(ui, expanded, compact);
            },
        );
    }

    fn tool_contents(&mut self, ui: &mut Ui, expanded: bool, compact: bool) {
        use render::WorkbenchIcon as Icon;
        let tab = self.local.view.side_tab;
        ui.horizontal_wrapped(|ui| {
            if tab != SideTab::Terminal {
                let title = if tab == SideTab::Files {
                    "Files"
                } else {
                    "Changes"
                };
                ui.label(render::heading(ui, title, 15.0));
                if tab == SideTab::Review
                    && let Some(review) = &self.review
                    && (!review.files.is_empty() || !review.token.is_empty())
                {
                    ui.label(
                        RichText::new(review.files.len().to_string())
                            .color(render::tint(ui, MUTED)),
                    );
                }
                ui.add_space(6.0);
            }
            if expanded
                && ui
                    .add(Button::new("Back to conversation").frame_when_inactive(false))
                    .clicked()
            {
                self.close_tool();
            }
            if !compact
                && ui
                    .add(
                        Button::new(if expanded { "Dock" } else { "Expand" })
                            .frame_when_inactive(false),
                    )
                    .clicked()
            {
                self.local.view.side_expanded = !expanded;
                if expanded && tab == SideTab::Review && self.tool_fills_window() {
                    self.local.view.split_diff = false;
                }
            }
            if tab != SideTab::Terminal
                && ui
                    .add_enabled(
                        !self.local.view.selected.root.is_empty() && !self.loading_side,
                        Button::new("Refresh").frame_when_inactive(false),
                    )
                    .clicked()
            {
                self.refresh_side();
            }
            if tab == SideTab::Review
                && let Some(review) = &self.review
            {
                let branch = review
                    .branch
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Detached HEAD");
                let muted = render::tint(ui, MUTED);
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                render::glyph(ui, rect, Icon::Branch, muted);
                ui.add(Label::new(RichText::new(branch).small().color(muted)).truncate())
                    .on_hover_text(branch);
            }
        });
        if !self.workspaces.is_empty()
            && !self.local.view.selected.root.is_empty()
            && self.selected_root().is_none()
        {
            ui.label("Select a registered root in Projects to open its files, review or terminal.");
            return;
        }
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
        if self.local.view.selected.root.is_empty() && tab != SideTab::Terminal {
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
                    if let Some(file) = &self.file_review {
                        let staged = self.local.view.staged;
                        let code = if staged {
                            file.file.index
                        } else {
                            file.file.worktree
                        };
                        let has_change = if staged {
                            !matches!(code, ' ' | '?')
                        } else {
                            code != ' '
                        };
                        let enabled = has_change && !self.loading_side && !file.token.is_empty();
                        let kind = if staged { "unstage" } else { "stage" };
                        let discardable = !staged && matches!(code, 'M' | 'D' | 'T');
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add_enabled(enabled, Button::new(if staged { "Unstage file" } else { "Stage file" }).frame_when_inactive(false)).clicked() {
                                index_change = Some(json!({"kind":kind,"path":file.file.path,"token":file.token}));
                            }
                            if discardable {
                                icon_menu(ui, Icon::More, "File actions", |ui| {
                                    if ui.add_enabled(enabled, Button::new("Discard file changes…")).clicked() {
                                        self.discard_change = Some(json!({"kind":"discard","path":file.file.path,"token":file.token}));
                                        ui.close();
                                    }
                                });
                            }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let picker = Button::new((glyph_atom(Icon::Chevron), render::heading(ui, &file.file.path, 14.0)))
                                        .truncate().frame_when_inactive(false);
                                    let (response, _) = egui::containers::menu::MenuButton::from_button(picker).ui(ui, |ui| {
                                if ui.button("All changed files").clicked() {
                                    review_selection = Some(None);
                                    ui.close();
                                }
                                for entry in &review.files {
                                    if ui.selectable_label(entry.path == file.file.path, &entry.path).clicked() {
                                        review_selection = Some(Some(entry.path.clone()));
                                        ui.close();
                                    }
                                }
                            });
                                    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, true, &file.file.path));
                                    response.on_hover_text(format!("Choose changed file · {}", file.file.path));
                                });
                            });
                        });
                        if file.file.binary {
                            ui.label("Binary file");
                        }
                    } else if !review.files.is_empty() {
                        ScrollArea::vertical()
                            .id_salt(("changed-files", &self.local.view.selected.root))
                            .max_height(144.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if flat_row(
                                    ui,
                                    self.review_file_path.is_none(),
                                    "All changed files",
                                )
                                .clicked()
                                {
                                    review_selection = Some(None);
                                }
                                for file in &review.files {
                                    let selected =
                                        self.review_file_path.as_ref() == Some(&file.path);
                                    let mut label = egui::text::LayoutJob::default();
                                    RichText::new(format!("{}{}  ", file.index, file.worktree))
                                        .monospace()
                                        .color(render::tint(ui, MUTED))
                                        .append_to(
                                            &mut label,
                                            ui.style(),
                                            Default::default(),
                                            Align::Center,
                                        );
                                    RichText::new(&file.path).append_to(
                                        &mut label,
                                        ui.style(),
                                        Default::default(),
                                        Align::Center,
                                    );
                                    let response = flat_row(ui, selected, label);
                                    response.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::Role::Button,
                                            true,
                                            selected,
                                            &file.path,
                                        )
                                    });
                                    if response
                                        .on_hover_text(
                                            file.old_path.as_deref().unwrap_or(&file.path),
                                        )
                                        .clicked()
                                    {
                                        review_selection = Some(Some(file.path.clone()));
                                    }
                                }
                            });
                    } else if !review.status.trim().is_empty() && review.token.is_empty() {
                        // Older hosts may return status without structured file entries.
                        render::code(ui, &review.status, false);
                    }
                    if review.truncated && self.review_file_path.is_none() {
                        ui.label("Combined diff limited. Select a file for its complete diff.");
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (value, label) in [(false, "Unstaged"), (true, "Staged")] {
                            if inline_tab(
                                ui,
                                Button::new(label),
                                label,
                                self.local.view.staged == value,
                            )
                            .clicked()
                            {
                                self.local.view.staged = value;
                            }
                        }
                        let diff =
                            review_diff(review, self.file_review.as_ref(), self.local.view.staged);
                        ui.add_space(3.0);
                        for (value, label) in [(false, "Unified"), (true, "Split")] {
                            if inline_tab(
                                ui,
                                Button::new(label),
                                label,
                                self.local.view.split_diff == value,
                            )
                            .clicked()
                            {
                                self.local.view.split_diff = value;
                            }
                        }
                        let copy = ui.add_enabled(!diff.trim().is_empty(), icon_button(Icon::Copy));
                        if named_icon(copy, "Copy diff").clicked() {
                            ui.ctx().copy_text(diff.to_owned());
                        }
                    });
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
                            let file = self.file_review.as_ref();
                            let staged = self.local.view.staged;
                            let side = if staged { "index" } else { "worktree" };
                            let hunks: Vec<_> = file.into_iter().flat_map(|f| &f.hunks).filter(|h| h.side == side).collect();
                            let display = if file.is_some() && !self.local.view.split_diff {
                                unified_file_body(diff)
                            } else {
                                diff
                            };
                            // Match the complete ordered header list before attaching any action to a patch range.
                            let inline = file.is_some() && !self.local.view.split_diff && !hunks.is_empty()
                                && !display.contains("\ndiff --git ")
                                && display.starts_with("@@ ")
                                && display.lines().filter(|line| line.starts_with("@@ ")).eq(hunks.iter().map(|h| h.header.as_str()));
                            let mut body = display;
                            if let Some(file) = file {
                                for hunk in hunks {
                                    ui.push_id(&hunk.id, |ui| {
                                        ui.horizontal(|ui| {
                                            let (kind, label) = if staged { ("unstage", "Unstage hunk") } else { ("stage", "Stage hunk") };
                                            if ui.add_enabled(!self.loading_side, Button::new(label).frame_when_inactive(false)).clicked() {
                                                index_change = Some(json!({"kind":kind,"path":file.file.path,"token":file.token,"hunk":hunk.id}));
                                            }
                                            if !staged && matches!(file.file.worktree, 'M' | 'D' | 'T') {
                                                icon_menu(ui, Icon::More, "Hunk actions", |ui| {
                                                    if ui.add_enabled(!self.loading_side && !file.token.is_empty(), Button::new("Discard hunk…")).clicked() {
                                                        self.discard_change = Some(json!({"kind":"discard","path":file.file.path,"token":file.token,"hunk":hunk.id}));
                                                        ui.close();
                                                    }
                                                });
                                            }
                                            ui.add(Label::new(RichText::new(&hunk.header).monospace().small()).truncate()).on_hover_text(&hunk.header);
                                        });
                                    });
                                    if inline {
                                        let lines = body.split_once('\n').map_or("", |(_, rest)| rest);
                                        let next = lines.find("\n@@ ").map_or(lines.len(), |i| i + 1);
                                        render::code(ui, lines[..next].trim_end_matches(['\r', '\n']), true);
                                        body = &lines[next..];
                                    }
                                }
                            }
                            if self.local.view.split_diff {
                                render::split_diff(ui, &render::split_rows(diff));
                            } else if !inline {
                                render::code(ui, display, true);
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
        if let Some(change) = &self.discard_change {
            let modal =
                egui::Modal::new(egui::Id::unique("discard-review-change")).show(ui.ctx(), |ui| {
                    ui.heading("Discard working-tree changes?");
                    let target = if change["hunk"].is_string() {
                        "the selected hunk in"
                    } else {
                        "all unstaged changes in"
                    };
                    ui.label(format!(
                        "Permanently discard {target} {}?",
                        field(change, "path")
                    ));
                    ui.horizontal(|ui| {
                        (
                            ui.button("Cancel").clicked(),
                            ui.button("Discard").clicked(),
                        )
                    })
                    .inner
                });
            if modal.inner.1 {
                index_change = self.discard_change.take().map(|mut change| {
                    change["confirmed"] = json!(true);
                    change
                });
            } else if modal.inner.0 || modal.should_close() {
                self.discard_change = None;
            }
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
        let mut review_file = None;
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
                        self.selected_root()
                            .map_or("Root", |root| checkout_name(&root.path))
                    } else {
                        &self.file_path
                    })
                    .small()
                    .color(super::render::tint(ui, MUTED)),
                )
                .truncate(),
            );
        });
        let root = self
            .workspaces
            .iter()
            .find(|item| item.id == self.local.view.selected.workspace)
            .and_then(|item| {
                item.roots
                    .iter()
                    .find(|root| root.id == self.local.view.selected.root)
            });
        match &self.files {
            Some(Files::Directory { entries }) => {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for entry in entries {
                        let icon = if entry.directory {
                            render::WorkbenchIcon::Folder
                        } else {
                            render::WorkbenchIcon::File
                        };
                        let button =
                            Button::new((glyph_atom(icon), &entry.name, egui::Atom::grow()))
                                .frame_when_inactive(false)
                                .min_size(egui::vec2(ui.available_width(), 28.0))
                                .truncate();
                        if ui.add(button).on_hover_text(&entry.path).clicked() {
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
                ui.horizontal(|ui| {
                    ui.label("Line");
                    ui.add(egui::DragValue::new(&mut self.editor_line).range(1..=u32::MAX));
                    if ui.small_button("Open in editor").clicked() {
                        editor_path = Some(path.clone());
                    }
                    ui.menu_button("File actions", |ui| {
                        if ui.button("Copy file").clicked() {
                            ui.ctx().copy_text(text.clone());
                            ui.close();
                        }
                        if ui.button("Select for review").clicked() {
                            review_file = Some(path.clone());
                            ui.close();
                        }
                        if let Some(root) = root && ui.button("Copy qualified path").clicked()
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
                            ui.close();
                        }
                        if let Some(mention) = omp_mention
                            && let Some(session) = self.sessions.iter().find(|session| {
                                self.local.view.session.as_deref() == Some(&session.id)
                                    && !session.archived
                                    && root.is_some_and(|root| root.environment == session.environment)
                            })
                            && ui.button("Reference in prompt")
                                .on_hover_text("Add an OMP file reference to the draft. OMP reads the file when you send.")
                                .clicked()
                        {
                            reference = Some((session.id.clone(), mention.clone()));
                            ui.close();
                        }
                    });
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
        if let Some(path) = review_file {
            self.local.view.side_tab = SideTab::Review;
            self.review_file_path = Some(path);
            self.file_review = None;
            self.refresh_side();
        }
        if let Some((session, mention)) = reference {
            if self.tool_fills_window() {
                self.close_tool();
            }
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

    pub(super) fn open_delete_session(
        &mut self,
        session: &str,
        submitted: Option<super::state::Draft>,
    ) {
        if let Some(session_id) = self
            .transcripts
            .get(session)
            .and_then(|transcript| transcript.deletable_session_id.clone())
        {
            self.open_form(Form::DeleteSession {
                session: session.into(),
                session_id,
                submitted,
            });
        } else {
            self.error = Some(
                "Open a saved session with the companion OMP engine before deleting it.".into(),
            );
        }
    }

    fn forms(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        let mut open = true;
        let mut submission = None;
        let mut rename = None;
        let mut mcp_connection = None;
        let mut clear_context = None;
        let mut delete_session = None;
        let mut edit = None;
        let title = match form {
            Form::Workspace { .. } => "Add workspace",
            Form::Session { .. } => "New session",
            Form::Rename { .. } => "Rename session",
            Form::ClearContext { .. } => "Clear conversation",
            Form::DeleteSession { .. } => "Delete saved session",
            Form::McpConnection {
                operation: "reauthorize",
                ..
            } => "Reauthorize MCP server",
            Form::McpConnection {
                operation: "mcp_reconnect",
                ..
            } => "Reconnect MCP server",
            Form::McpConnection {
                operation: "mcp_unauth",
                ..
            } => "Clear stored MCP OAuth",
            Form::McpConnection { .. } => "Test MCP connection",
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
                    Form::Workspace { project, name, paths } => {
                        focus_first(input(ui, "Project", project));
                        input(ui, "Workspace name", name);
                        let label = ui.label("Absolute Windows root paths, one per line");
                        ui.add(TextEdit::multiline(paths).desired_rows(3).desired_width(380.0)).labelled_by(label.id);
                        let paths: Vec<&str> = paths.lines().map(str::trim).filter(|path| !path.is_empty()).collect();
                        if ui.add_enabled(!project.trim().is_empty() && !name.trim().is_empty() && !paths.is_empty(), Button::new("Add workspace")).clicked() {
                            let data = json!({"project": project.trim(), "name": name.trim(), "paths": paths});
                            submission = Some((Reply::WorkspaceCreated, "/v1/workspaces", data));
                        }
                    }
                    Form::Session { name, resume, model, context } => {
                        let selected = self.selected_root();
                        if let Some(root) = selected {
                            ui.label(format!("{} · {}", root.environment, root.path));
                            if self.sessions.iter().any(|session| session.uses_directory(&root.environment, &root.path)) {
                                ui.label("Other sessions use this working directory. Use Settings → Host → Worktrees to isolate a Git checkout.");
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
                    Form::ClearContext { session } => {
                        if let Some(row) = self.sessions.iter().find(|row| row.id == *session) {
                            ui.strong(&row.name);
                        }
                        ui.label("Start with empty context in this session. Earlier messages remain in saved history.");
                        if ui.button("Clear conversation").clicked() {
                            clear_context = Some(session.clone());
                        }
                    }
                    Form::DeleteSession { session, session_id, submitted } => {
                        if let Some(row) = self.sessions.iter().find(|row| row.id == *session) {
                            ui.strong(&row.name);
                        }
                        ui.label("Delete this saved OMP conversation and start a new one in the current chat.");
                        ui.monospace(session_id.as_str());
                        if ui.button("Delete history").clicked() {
                            delete_session = Some((session.clone(), session_id.clone(), submitted.clone()));
                        }
                    }
                    Form::McpConnection { session, server, operation } => {
                        if let Some(row) = self.sessions.iter().find(|row| row.id == *session) {
                            ui.label(format!("{} · {} · {}", row.name, row.environment, row.cwd));
                        }
                        let label = match *operation {
                            "reauthorize" => {
                                ui.label("Authorize this MCP server in the workstation browser.");
                                "Start authorization"
                            }
                            "mcp_reconnect" => "Reconnect",
                            "mcp_unauth" => {
                                ui.label("Remove the selected server's stored OAuth credentials from this OMP profile.");
                                "Clear stored OAuth"
                            }
                            _ => {
                                ui.label("OMP opens a temporary connection and lists the available tools.");
                                "Test connection"
                            }
                        };
                        focus_first(input(ui, "Configured MCP server name", server));
                        if ui.add_enabled(omp_gui::valid_mcp_server_name(server.trim())
                            && (*operation != "mcp_check" || !server.trim().contains(' ')), Button::new(label)).clicked() {
                            mcp_connection = Some((session.clone(), server.trim().to_owned(), *operation));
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
                                    if root.environment == "windows" {
                                        input(ui, "Absolute Windows root path", &mut root.path);
                                    } else {
                                        ui.label(format!("{} · {} (unavailable)", root.environment, root.path));
                                    }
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
        if let Some(session) = clear_context {
            open &= self.action(&session, "clear_context", json!({})).is_none();
        }
        if let Some((session, session_id, submitted)) = delete_session
            && let Some(id) = self.action(
                &session,
                "delete_session",
                json!({"sessionId":session_id, "confirmed":true}),
            )
        {
            if let Some(draft) = submitted {
                self.pending.insert(id, (session, draft));
            }
            open = false;
        }
        if let Some((session, server, operation)) = mcp_connection {
            let sent = if operation == "reauthorize"
                && self
                    .transcripts
                    .get(&session)
                    .is_some_and(|transcript| transcript.mcp_oauth)
            {
                self.action(&session, "mcp_reauth", json!({"server":server}))
            } else if operation == "reauthorize" {
                self.action(
                    &session,
                    "prompt",
                    json!({"message":format!("/mcp reauth {server}")}),
                )
            } else {
                self.action(&session, operation, json!({"server":server}))
            };
            open &= sent.is_none();
        }
        if open || self.form_pending {
            self.form = Some(form);
        }
    }

    fn tier_label(tier: &Value) -> &str {
        tier["name"]
            .as_str()
            .or_else(|| tier["model"].as_str())
            .unwrap_or("?")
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
        if kind == "custom" {
            return;
        }
        let structured = matches!(kind, "form" | "ask");
        if structured {
            self.dialog_form.prepare(&request);
        }
        if self.dialog_value.0 != id {
            let prefill = if request["planReview"] == true {
                field(&request["planOptions"], "feedback")
            } else {
                field(&request, "prefill")
            };
            self.dialog_value = (id.to_owned(), prefill.to_owned());
        }
        let title = request["title"].as_str().unwrap_or("OMP extension");
        let mut response = None;
        egui::Window::new(title)
            .id(egui::Id::unique(("omp-extension", id)))
            .collapsible(false)
            .default_width(360.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                let message = field(&request, "message");
                let editable_plan = kind == "confirm" && request["planOptions"].is_object();
                if !editable_plan {
                    if kind == "confirm" && (message.len() > 240 || message.lines().count() > 4) {
                        ScrollArea::vertical()
                            .max_height(250.0)
                            .show(ui, |ui| render::text(ui, message));
                    } else {
                        render::text(ui, message);
                    }
                }
                match kind {
                    "form" | "ask" => response = self.dialog_form.render(ui),
                    "confirm" if request["planOptions"].is_object() => {
                        let options = &request["planOptions"];
                        if let Some(notice) = options["notice"].as_str() {
                            ui.label(notice);
                        }
                        let save_path = field(options, "savePath");
                        if self.plan_text.0 != id {
                            // A refine lands as a new dialog for the same plan: keep the
                            // retained notes and re-anchor them against the refined text
                            // (the TUI review's #restore). Section removals do not survive
                            // the review (the TUI's annotation state excludes them).
                            let reanchor =
                                self.plan_notes.0 == save_path && !self.plan_notes.1.is_empty();
                            self.plan_text = (id.to_owned(), message.to_owned(), message.to_owned());
                            if reanchor {
                                reanchor_plan_notes(&mut self.plan_notes.1, &self.plan_text.2);
                                self.plan_deleted.clear();
                            }
                        }
                        if self.plan_notes.0 != save_path {
                            self.plan_notes = (save_path.to_owned(), Vec::new());
                            self.plan_note_draft = String::new();
                            self.plan_target = None;
                            self.plan_deleted.clear();
                        }
                        let tiers = options["tiers"].as_array();
                        let tier_count = tiers.map_or(0, Vec::len);
                        if self.plan_tier.0 != id {
                            let start = options["tierIndex"].as_u64().unwrap_or(0) as usize;
                            self.plan_tier = (id.to_owned(), start.min(tier_count.saturating_sub(1)));
                        }
                        if ui.button("Copy plan").clicked() {
                            ui.ctx().copy_text(self.plan_text.2.clone());
                        }
                        let mut selected_tier = self.plan_tier.1;
                        if tier_count > 1 {
                            ui.horizontal(|ui| {
                                ui.label("Execution model:");
                                egui::ComboBox::from_id_salt("omp-plan-tier")
                                    .selected_text(
                                        tiers.and_then(|list| list.get(selected_tier)).map_or("", Self::tier_label),
                                    )
                                    .show_ui(ui, |ui| {
                                        for (index, tier) in tiers.into_iter().flatten().enumerate() {
                                            ui.selectable_value(&mut selected_tier, index, Self::tier_label(tier));
                                        }
                                    });
                            });
                        }
                        self.plan_tier.1 = selected_tier;
                        let selected_role = tiers
                            .and_then(|list| list.get(selected_tier))
                            .and_then(|tier| tier["role"].as_str())
                            .map(str::to_owned);
                        // TUI keep-context gate: unavailable above 95% of the selected tier's window.
                        let usage = &options["contextUsage"];
                        let window = tiers
                            .and_then(|list| list.get(selected_tier))
                            .and_then(|tier| tier["contextWindow"].as_u64())
                            .or_else(|| usage["contextWindow"].as_u64());
                        let over_context = usage["tokens"]
                            .as_u64()
                            .zip(window)
                            .is_some_and(|(tokens, window)| {
                                window > 0 && tokens.saturating_mul(100) > window.saturating_mul(95)
                            });
                        let plan_out = ScrollArea::vertical()
                            .max_height(240.0)
                            .show(ui, |ui| {
                                TextEdit::multiline(&mut self.plan_text.2)
                                    .desired_rows(8)
                                    .hint_text("Plan (editable)")
                                    .show(ui)
                            });
                        // The editor reports its cursor range only while focused; keep the
                        // last anchor so the note controls survive the click onto them.
                        // A collapsed cursor anchors a note to its line, the TUI review's
                        // line annotations.
                        if let Some(range) = plan_out.inner.cursor_range {
                            let chars = range.as_sorted_char_range();
                            if chars.start < chars.end {
                                self.plan_target = Some(PlanNoteTarget::Quote(
                                    self.plan_text.2.char_range(chars).to_owned(),
                                ));
                            } else {
                                let text = self.plan_text.2.as_str();
                                let byte = text
                                    .char_indices()
                                    .nth(chars.start.0.min(text.chars().count()))
                                    .map_or(text.len(), |(offset, _)| offset);
                                self.plan_target = Some(PlanNoteTarget::Line(
                                    line_at(text, byte).trim_end().to_owned(),
                                ));
                            }
                        }
                        // The TUI review deletes sections outright; the desktop marks them
                        // for removal and the refine feedback names them.
                        let sections = plan_sections(&self.plan_text.2);
                        if sections.iter().any(|section| !section.title.is_empty()) {
                            ui.collapsing("Remove sections", |ui| {
                                for section in &sections {
                                    if section.title.is_empty() {
                                        continue;
                                    }
                                    let mut checked = self.plan_deleted.contains(&section.title);
                                    if ui.checkbox(&mut checked, section.title.as_str()).changed() {
                                        if checked {
                                            self.plan_deleted.push(section.title.clone());
                                        } else {
                                            self.plan_deleted.retain(|title| title != &section.title);
                                        }
                                    }
                                }
                            });
                        }
                        // Plan notes (the TUI review's annotations): select plan text or
                        // park the cursor on a line, type a note, attach it; Refine merges
                        // notes into feedback.
                        if let Some(target) = self.plan_target.clone() {
                            ui.horizontal(|ui| {
                                let anchor = target_anchor(&target);
                                let preview: String = anchor.chars().take(40).collect();
                                let ellipsis = if anchor.chars().count() > 40 { "\u{2026}" } else { "" };
                                ui.add(
                                    TextEdit::singleline(&mut self.plan_note_draft)
                                        .hint_text(format!("Note on \u{201C}{preview}{ellipsis}\u{201D}"))
                                        .char_limit(512),
                                );
                                if ui
                                    .add_enabled(!self.plan_note_draft.trim().is_empty(), Button::new("Add note"))
                                    .clicked()
                                {
                                    self.plan_notes.1
                                        .push((target, self.plan_note_draft.trim().to_owned()));
                                    self.plan_note_draft.clear();
                                    self.plan_target = None;
                                }
                            });
                        }
                        if !self.plan_notes.1.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for (target, note) in &self.plan_notes.1 {
                                    let anchor = target_anchor(target);
                                    let preview: String = anchor.chars().take(32).collect();
                                    let ellipsis = if anchor.chars().count() > 32 { "\u{2026}" } else { "" };
                                    ui.label(
                                        RichText::new(format!("\u{201C}{preview}{ellipsis}\u{201D} \u{2014} {note}"))
                                            .small()
                                            .color(MUTED),
                                    );
                                }
                                if ui.small_button("Clear notes").clicked() {
                                    self.plan_notes.1.clear();
                                    self.plan_target = None;
                                }
                            });
                        }
                        let edited = (self.plan_text.2 != self.plan_text.1).then(|| self.plan_text.2.clone());
                        let decision = |action: &str| {
                            let mut data = json!({"action": action});
                            if let Some(role) = &selected_role {
                                data["role"] = json!(role);
                            }
                            if let Some(content) = &edited {
                                data["content"] = json!(content);
                            }
                            json!({"data": data})
                        };
                        ui.add(
                            TextEdit::multiline(&mut self.dialog_value.1)
                                .desired_rows(2)
                                .hint_text("Refinement feedback")
                                .char_limit(2048),
                        );
                        // The TUI review carries annotations as structured feedback; merge
                        // plan notes and section removals into the same format. Without
                        // either, the plain free-text box stays the feedback.
                        let refine_feedback =
                            if self.plan_notes.1.is_empty() && self.plan_deleted.is_empty() {
                                self.dialog_value.1.clone()
                            } else {
                                build_refinement_feedback(
                                    &self.plan_text.2,
                                    &self.plan_deleted,
                                    &self.plan_notes.1,
                                    &self.dialog_value.1,
                                )
                            };
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(!over_context, egui::Button::new("Approve and keep context"))
                                .clicked()
                            {
                                response = Some(decision("approve"));
                                self.clear_plan_annotations();
                            }
                            if options["contextChoices"] == true {
                                if ui.button("Approve and execute").clicked() {
                                    response = Some(decision("execute"));
                                    self.clear_plan_annotations();
                                }
                                if ui.button("Approve and compact context").clicked() {
                                    response = Some(decision("compact"));
                                    self.clear_plan_annotations();
                                }
                            }
                            if ui
                                .add_enabled(
                                    !self.dialog_value.1.trim().is_empty()
                                        || !self.plan_notes.1.is_empty()
                                        || !self.plan_deleted.is_empty(),
                                    egui::Button::new("Refine plan"),
                                )
                                .clicked()
                            {
                                let mut refine =
                                    json!({"action":"refine","feedback":refine_feedback.clone()});
                                if let Some(content) = &edited {
                                    refine["content"] = json!(content);
                                }
                                response = Some(json!({"data": refine}));
                            }
                            if ui.button("Decline").clicked() {
                                response = Some(json!({"confirmed":false}));
                            }
                        });
                        ui.collapsing("Save plan", |ui| {
                            let key = ui.scope_id().with(id);
                            let mut path: String = ui.data(|data| data.get_temp(key))
                                .unwrap_or_else(|| field(options, "savePath").to_owned());
                            ui.add(TextEdit::singleline(&mut path).hint_text("Save path").char_limit(512));
                            if ui.add_enabled(!path.trim().is_empty(), egui::Button::new("Save")).clicked() {
                                let mut save =
                                    json!({"action":"save","path":path,"feedback":refine_feedback.clone()});
                                if let Some(content) = &edited {
                                    save["content"] = json!(content);
                                }
                                response = Some(json!({"data": save}));
                            }
                            ui.data_mut(|data| data.insert_temp(key, path));
                        });
                    }
                    "confirm" => {
                        ui.horizontal(|ui| {
                            let accept = if request["planReview"] == true {
                                "Approve and keep context"
                            } else {
                                "Confirm"
                            };
                            if ui.button(accept).clicked() {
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
                if !structured && request["planReview"] != true && ui.button("Cancel").clicked() {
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
            egui::Window::new("OMP installation")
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

// Only elide ordinary file headers. Mode changes, renames and binary patches carry extra information.
fn unified_file_body(diff: &str) -> &str {
    let Some((header, body)) = diff.split_once("\n@@ ") else {
        return diff;
    };
    let mut lines = header.lines();
    if !lines
        .next()
        .is_some_and(|line| line.starts_with("diff --git "))
    {
        return diff;
    }
    let mut old = lines.next();
    if old.is_some_and(|line| line.starts_with("index ")) {
        old = lines.next();
    }
    if old.is_some_and(|line| line.starts_with("--- "))
        && lines.next().is_some_and(|line| line.starts_with("+++ "))
        && lines.next().is_none()
        && !body.contains("\ndiff --git ")
    {
        &diff[header.len() + 1..]
    } else {
        diff
    }
}

#[cfg(test)]
#[test]
fn compact_review_only_elides_an_ordinary_single_file_preamble() {
    let header = "diff --git a/file b/file\nindex 123..456 100644\n--- a/file\n+++ b/file\n";
    let body = "@@ -1 +1 @@\n-old\n+new\n@@ -4 +4 @@\n-x\n+y\n";
    let patch = format!("{header}{body}");
    assert_eq!(unified_file_body(&patch), body);
    for metadata in ["new mode 100755\n", "rename from old\nrename to file\n"] {
        let special = patch.replace("index ", &format!("{metadata}index "));
        assert_eq!(unified_file_body(&special), special);
    }
    let multiple = patch.repeat(2);
    assert_eq!(unified_file_body(&multiple), multiple);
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

fn checkout_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn glyph_atom(icon: render::WorkbenchIcon) -> egui::Atom<'static> {
    egui::Atom::paint(egui::Vec2::splat(16.0), move |ui, args| {
        render::glyph(ui, args.rect, icon, args.fallback_text_color);
    })
}

pub(super) fn inline_tab(
    ui: &mut Ui,
    button: Button<'_>,
    label: &str,
    selected: bool,
) -> egui::Response {
    let response = ui.add(button.frame_when_inactive(false));
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, response.enabled(), selected, label)
    });
    if selected {
        let rect = response.rect.shrink2(egui::vec2(5.0, 0.0));
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            egui::Stroke::new(2.0, render::tint(ui, ACCENT)),
        );
    }
    response
}

fn icon_button(icon: render::WorkbenchIcon) -> Button<'static> {
    Button::new(glyph_atom(icon))
        .frame_when_inactive(false)
        .min_size(egui::Vec2::splat(24.0))
}

fn icon_tip(response: egui::Response, name: &str) -> egui::Response {
    if response.has_focus() && !response.hovered() && !egui::Popup::is_any_open(&response.ctx) {
        egui::Tooltip::for_widget(&response).show(|ui| {
            ui.label(name);
        });
    }
    response.on_hover_text(name)
}

fn named_icon(response: egui::Response, name: &str) -> egui::Response {
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), name));
    icon_tip(response, name)
}

fn icon_menu(ui: &mut Ui, icon: render::WorkbenchIcon, name: &str, contents: impl FnOnce(&mut Ui)) {
    let (response, _) =
        egui::containers::menu::MenuButton::from_button(icon_button(icon)).ui(ui, contents);
    named_icon(response, name);
}

pub(super) fn flat_row(
    ui: &mut Ui,
    selected: bool,
    label: impl Into<egui::WidgetText>,
) -> egui::Response {
    let button = Button::new((label.into(), egui::Atom::grow()))
        .selected(selected)
        .frame_when_inactive(selected)
        .min_size(egui::vec2(ui.available_width(), 26.0))
        .truncate();
    let button = if selected {
        button
            .fill(render::tint(ui, CARD))
            .stroke(egui::Stroke::NONE)
    } else {
        button
    };
    ui.add(button)
}

fn extension_widgets(ui: &mut Ui, transcript: &super::transcript::Transcript, below: bool) {
    let widgets = || {
        transcript
            .extension_presentation
            .widgets
            .values()
            .filter(|widget| widget.below_editor == below)
    };
    if widgets().next().is_some() {
        ScrollArea::vertical()
            .id_salt(("extension-widgets", below))
            .max_height(80.0)
            .show(ui, |ui| {
                for widget in widgets() {
                    for line in &widget.lines {
                        ui.monospace(line);
                    }
                }
            });
    }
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

/// Whitespace-normalized one-line quote, rendered the way the TUI's `quoteLine` does.
fn quote_line(quote: &str) -> String {
    quote.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A plan note's anchor: selected text (a quote), or the line under a
/// collapsed cursor (the TUI review's line annotations).
#[derive(Clone)]
pub(super) enum PlanNoteTarget {
    Quote(String),
    Line(String),
}

/// The one-line anchor shown beside a note: the normalized quote, or the
/// line text the collapsed cursor anchored the note to.
fn target_anchor(target: &PlanNoteTarget) -> String {
    match target {
        PlanNoteTarget::Quote(quote) => quote_line(quote),
        PlanNoteTarget::Line(context) => context.clone(),
    }
}

/// The text of the line containing `byte`.
fn line_at(text: &str, byte: usize) -> &str {
    let start = text[..byte].rfind('\n').map_or(0, |index| index + 1);
    let end = text[byte..]
        .find('\n')
        .map_or(text.len(), |index| byte + index);
    &text[start..end]
}

/// Re-anchor retained notes against a refined plan (the TUI review's
/// `#restore`): a quote survives when the refined plan still contains it and
/// a line note when a line still matches its context (equality or either
/// containing the other); the rest are dropped.
fn reanchor_plan_notes(notes: &mut Vec<(PlanNoteTarget, String)>, plan: &str) {
    notes.retain(|(target, _)| match target {
        PlanNoteTarget::Quote(quote) => plan.contains(quote.as_str()),
        PlanNoteTarget::Line(context) => {
            let want = quote_line(context);
            !want.is_empty()
                && plan.lines().any(|line| {
                    let text = quote_line(line);
                    !text.is_empty()
                        && (text == want || text.contains(&want) || want.contains(&text))
                })
        }
    });
}

impl Desktop {
    /// Annotations are consumed when an approve/execute/compact decision
    /// leaves the dialog; Refine re-anchors them against the refined plan
    /// instead (the TUI review's `#restore`).
    fn clear_plan_annotations(&mut self) {
        self.plan_notes.1.clear();
        self.plan_target = None;
        self.plan_deleted.clear();
    }
}

/// One section of a plan's markdown: its title with inline markdown
/// stripped, and its source range in the plan text.
struct PlanSectionInfo {
    title: String,
    start: usize,
    end: usize,
}

/// Split `text` into sections the way the TUI's `parsePlanSections` does: the
/// preamble before the first heading, then one section per ATX heading that is
/// not inside a code fence.
fn plan_sections(text: &str) -> Vec<PlanSectionInfo> {
    let heading_re = Regex::new(r"^(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$").expect("static pattern");
    let fence_re = Regex::new(r"^ {0,3}(`{3,}|~{3,})(.*)$").expect("static pattern");
    let mut heads: Vec<(usize, String)> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut offset = 0usize;
    for line in text.split('\n') {
        let start = offset;
        offset += line.len() + 1;
        let run = fence_re.find(line);
        if let Some((fchar, flen)) = fence {
            if let Some(m) = run {
                let marker = &line[m.group(1).unwrap()];
                let rest = &line[m.group(2).unwrap()];
                if marker.starts_with(fchar)
                    && marker.chars().count() >= flen
                    && rest.trim().is_empty()
                {
                    fence = None;
                }
            }
            continue;
        }
        if let Some(m) = run {
            let marker = &line[m.group(1).unwrap()];
            fence = Some((
                marker.chars().next().expect("non-empty marker"),
                marker.chars().count(),
            ));
            continue;
        }
        if let Some(m) = heading_re.find(line) {
            let title = &line[m.group(2).unwrap()];
            heads.push((start, strip_inline_markdown(title)));
        }
    }
    let mut sections = Vec::new();
    let first = heads.first().map_or(text.len(), |(start, _)| *start);
    if first > 0 {
        sections.push(PlanSectionInfo {
            title: String::new(),
            start: 0,
            end: first,
        });
    }
    for (index, (start, title)) in heads.iter().enumerate() {
        let end = heads.get(index + 1).map_or(text.len(), |(next, _)| *next);
        sections.push(PlanSectionInfo {
            title: title.clone(),
            start: *start,
            end,
        });
    }
    sections
}

/// Collapse inline markdown emphasis, links and code syntax into readable
/// text: a port of the TUI's `stripInlineMarkdown` with default options.
fn strip_inline_markdown(text: &str) -> String {
    let mut out = text.to_owned();
    // Images first, so the link pass below cannot eat their `(url)` part.
    for (pattern, replacement) in [
        (r"!\[([^\]]*)\]\([^)]*\)", "$1"),
        (r"\[([^\]]*)\]\([^)]*\)", "$1"),
        (r"\[([^\]]*)\]\[[^\]]*\]", "$1"),
        (r"<([^>\s]+)>", "$1"),
        (r"`([^`]+)`", "$1"),
        (r"(\*\*|__)(.+?)\1", "$2"),
        (r"(\*|_)(.+?)\2", "$2"),
        (r"~~(.+?)~~", "$1"),
    ] {
        out = Regex::new(pattern)
            .expect("static pattern")
            .replace_all(&out, replacement);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Merge plan notes and section removals into refinement feedback in the
/// TUI's review format: a header, removed-section titles, then each annotated
/// section's heading with its quoted target and note. Unanchored free-form
/// feedback rides along as a preamble bullet.
fn build_refinement_feedback(
    plan: &str,
    deleted: &[String],
    notes: &[(PlanNoteTarget, String)],
    feedback: &str,
) -> String {
    let mut out = String::from("Refinement feedback on the plan:\n");
    if !feedback.trim().is_empty() {
        out.push_str(&format!("- {}\n", feedback.trim()));
    }
    if !deleted.is_empty() {
        out.push_str("\nRemove these sections:\n");
        for title in deleted {
            out.push_str(&format!("- {title}\n"));
        }
    }
    if notes.is_empty() {
        return out;
    }
    let sections = plan_sections(plan);
    // Attribute each note to the section containing its anchor (plan order);
    // an anchor no longer found in the plan falls back to the first section.
    let mut attributed: Vec<Vec<&(PlanNoteTarget, String)>> = vec![Vec::new(); sections.len()];
    for note in notes {
        let anchor = match &note.0 {
            PlanNoteTarget::Quote(quote) => quote.as_str(),
            PlanNoteTarget::Line(context) => context.as_str(),
        };
        let at = plan.find(anchor).unwrap_or(0);
        let index = sections
            .iter()
            .position(|s| s.start <= at && at < s.end)
            .unwrap_or(0);
        attributed[index].push(note);
    }
    for (group, section) in attributed.into_iter().zip(&sections) {
        if group.is_empty() {
            continue;
        }
        let title = if section.title.is_empty() {
            "Plan preamble"
        } else {
            section.title.as_str()
        };
        out.push_str(&format!("\n## {title}\n"));
        for (target, note) in group {
            match target {
                PlanNoteTarget::Quote(quote) => {
                    out.push_str(&format!("> \"{}\"\n", quote_line(quote)));
                }
                PlanNoteTarget::Line(context) => {
                    out.push_str(&format!("> Line: {context}\n"));
                }
            }
            if !note.contains('\n') {
                out.push_str(&format!("- {note}\n"));
            } else {
                let mut fence = String::from("```");
                while note.contains(&fence) {
                    fence.push('`');
                }
                out.push_str(&format!("{fence}md\n{note}\n{fence}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refinement_feedback_merges_notes_in_tui_format() {
        let plan = "# Goal\nDo the thing.\n\n## Steps\n1. First\n";
        let notes = vec![
            (
                PlanNoteTarget::Quote("Do the thing.".to_owned()),
                "Be explicit".to_owned(),
            ),
            (
                PlanNoteTarget::Quote("Steps".to_owned()),
                "Add a rollback".to_owned(),
            ),
        ];
        assert_eq!(
            build_refinement_feedback(plan, &[], &notes, "tighten wording"),
            "Refinement feedback on the plan:\n- tighten wording\n\n## Goal\n> \"Do the thing.\"\n- Be explicit\n\n## Steps\n> \"Steps\"\n- Add a rollback\n",
        );
    }

    #[test]
    fn notes_without_free_text_and_unfound_quote() {
        assert_eq!(
            build_refinement_feedback(
                "preamble text\n",
                &[],
                &[(
                    PlanNoteTarget::Quote("missing".to_owned()),
                    "note".to_owned()
                )],
                "",
            ),
            "Refinement feedback on the plan:\n\n## Plan preamble\n> \"missing\"\n- note\n",
        );
    }

    #[test]
    fn deleted_sections_line_targets_and_fenced_notes() {
        let plan = "# Goal\nDo the thing.\n\n## Steps\n1. First\n";
        let notes = vec![(
            PlanNoteTarget::Line("Do the thing.".to_owned()),
            "Reorder\nwith fences".to_owned(),
        )];
        assert_eq!(
            build_refinement_feedback(plan, &["Steps".to_owned()], &notes, ""),
            "Refinement feedback on the plan:\n\nRemove these sections:\n- Steps\n\n## Goal\n> Line: Do the thing.\n```md\nReorder\nwith fences\n```\n",
        );
    }

    #[test]
    fn line_at_extracts_the_containing_line() {
        let text = "alpha\nbeta\ngamma";
        assert_eq!(line_at(text, 0), "alpha");
        assert_eq!(line_at(text, text.find('\n').unwrap() + 1), "beta");
        assert_eq!(line_at(text, text.len()), "gamma");
    }

    #[test]
    fn reanchor_keeps_surviving_targets_and_drops_stale_ones() {
        let mut notes = vec![
            (
                PlanNoteTarget::Quote("Do the thing.".to_owned()),
                "keep me".to_owned(),
            ),
            (
                PlanNoteTarget::Quote("gone now".to_owned()),
                "drop me".to_owned(),
            ),
            (
                PlanNoteTarget::Line("1. First".to_owned()),
                "line keep".to_owned(),
            ),
            (
                PlanNoteTarget::Line("old line".to_owned()),
                "line drop".to_owned(),
            ),
        ];
        reanchor_plan_notes(
            &mut notes,
            "# Goal\nDo the thing.\n\n## Steps\n1. First, then\n",
        );
        let kept: Vec<(String, String)> = notes
            .iter()
            .map(|(target, note)| (target_anchor(target), note.clone()))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("Do the thing.".to_owned(), "keep me".to_owned()),
                ("1. First".to_owned(), "line keep".to_owned())
            ],
        );
    }

    #[test]
    fn fenced_headings_do_not_split_sections() {
        let sections = plan_sections("# A\n```md\n## B\n```\nafter\n");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "A");
    }

    #[test]
    fn strip_inline_markdown_matches_tui_defaults() {
        assert_eq!(
            strip_inline_markdown("**Bold** and `code`"),
            "Bold and code"
        );
        assert_eq!(strip_inline_markdown("[link](https://x)"), "link");
        assert_eq!(strip_inline_markdown("  multi   space  "), "multi space");
    }
}

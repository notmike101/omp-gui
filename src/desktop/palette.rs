use eframe::egui::{self, Key, Modifiers, ScrollArea, TextEdit};

use super::{
    Desktop, Form, Selection, SideTab, api::Session, transcript::field, transcript_view::Find,
};

#[derive(Default)]
pub(super) struct Palette {
    open: bool,
    focus: bool,
    query: String,
    current: usize,
}

enum Command {
    Session(Session),
    Root(Selection),
    Slash(String),
    NewSession,
    Find,
    SearchFiles,
    History,
    ForeignHistory(&'static str),
    Review,
    Usage(String),
}

impl Desktop {
    pub(super) fn open_palette(&mut self) {
        self.palette = Palette {
            open: true,
            focus: true,
            ..Palette::default()
        };
        if let Some(session) = self.local.view.session.clone()
            && !self.terminals.holds(&session)
            && !self
                .transcripts
                .get(&session)
                .is_some_and(|transcript| transcript.detached)
            && self
                .sessions
                .iter()
                .any(|record| record.id == session && !record.archived)
        {
            self.action(&session, "get_commands", serde_json::json!({}));
        }
    }

    pub(super) fn open_find(&mut self) {
        if self.local.view.session.is_some() {
            self.local.view.event_log = false;
            if self.tool_fills_window() {
                self.local.view.side_open = false;
            }
            self.transcript_view.search = Some(Find::open());
        }
    }

    pub(super) fn palette_shortcuts(&mut self, ctx: &egui::Context) {
        if self.custom_input_active(ctx)
            || self.session_usage.is_some()
            || self.form.is_some()
            || self.shutdown.is_some()
            || self.engine_confirm.is_some()
            || self.discard_change.is_some()
            || (self.local.view.side_open
                && self.local.view.side_tab == SideTab::Terminal
                && self.terminals.input_focused(ctx))
        {
            return;
        }
        if self.model_picker.is_some() {
            return;
        }
        if self.supports_model_picker()
            && self.settings.is_none()
            && ctx.input_mut(|input| input.consume_key(Modifiers::ALT, Key::P))
        {
            self.open_model_picker(false);
            return;
        }
        if self.supports_model_picker()
            && self.settings.is_none()
            && ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::P))
        {
            self.open_model_picker(true);
            return;
        }
        if ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::K)) {
            if self.palette.open {
                self.palette.open = false;
            } else {
                self.open_palette();
            }
        }
        if !self.palette.open && ctx.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::F)) {
            self.open_find();
        }
    }

    pub(super) fn palette_window(&mut self, ctx: &egui::Context) {
        if !self.palette.open {
            return;
        }
        let mut all = Vec::new();
        if !self.local.view.selected.root.is_empty() {
            all.push(("New session".to_owned(), String::new(), Command::NewSession));
            all.push((
                "Import OMP history".to_owned(),
                String::new(),
                Command::History,
            ));
            for (source, label) in [("claude", "Claude Code"), ("codex", "Codex")] {
                all.push((
                    format!("Import {label} history"),
                    format!("/resume @{source}"),
                    Command::ForeignHistory(source),
                ));
            }
            all.push((
                "Search workspace files".to_owned(),
                String::new(),
                Command::SearchFiles,
            ));
            all.push(("Open Git review".to_owned(), String::new(), Command::Review));
        }
        if self.local.view.session.is_some() {
            all.push((
                "Find in transcript".to_owned(),
                String::new(),
                Command::Find,
            ));
        }
        if let Some(session) = &self.local.view.session
            && self.transcripts.get(session).is_some_and(|t| t.attached)
        {
            for (name, description) in [
                ("new", "Start a new OMP conversation in this chat"),
                (
                    "clear",
                    "Clear the active context and keep the saved history",
                ),
                ("resume", "Find a saved OMP session in this checkout"),
            ] {
                all.push((
                    format!("/{name}"),
                    description.into(),
                    Command::Slash(name.into()),
                ));
            }
            all.push((
                "Session usage".into(),
                "OMP session statistics".into(),
                Command::Usage(session.clone()),
            ));
            if self.transcripts[session].loop_supported {
                all.push((
                    "Repeat prompt (/loop)".into(),
                    "Optional count, duration, or --while / --until condition".into(),
                    Command::Slash("loop".into()),
                ));
            }
            if self.transcripts[session].plan_supported {
                all.push((
                    "Plan mode (/plan)".into(),
                    "Toggle protected planning and review".into(),
                    Command::Slash("plan".into()),
                ));
            }
            if self.transcripts[session].vibe_supported {
                all.push((
                    "Vibe mode (/vibe)".into(),
                    "Toggle worker-director mode".into(),
                    Command::Slash("vibe".into()),
                ));
            }
            if self.transcripts[session].deletable_session_id.is_some() {
                all.push((
                    "/delete".into(),
                    "Delete the saved OMP conversation and start a new one".into(),
                    Command::Slash("delete".into()),
                ));
            }
        }

        for workspace in &self.workspaces {
            for root in &workspace.roots {
                let selection = Selection {
                    workspace: workspace.id.clone(),
                    root: root.id.clone(),
                };
                all.push((
                    format!("{} · {}", workspace.name, root.path),
                    "Workspace root".into(),
                    Command::Root(selection),
                ));
            }
        }
        all.extend(self.sessions.iter().map(|session| {
            (
                session.name.clone(),
                session.cwd.clone(),
                Command::Session(session.clone()),
            )
        }));
        if let Some(id) = &self.local.view.session
            && let Some(transcript) = self.transcripts.get(id)
        {
            for command in &transcript.commands {
                let name = field(command, "name").trim_start_matches('/');
                if !name.is_empty() && !matches!(name, "new" | "clear" | "resume") {
                    all.push((
                        format!("/{name}"),
                        field(command, "description").into(),
                        Command::Slash(name.into()),
                    ));
                }
            }
        }
        let modal = egui::Modal::new(egui::Id::unique("desktop-command-palette")).show(ctx, |ui| {
            ui.set_width(510.0_f32.min(ui.ctx().content_rect().width() - 40.0));
            let response = ui.add(
                TextEdit::singleline(&mut self.palette.query)
                    .desired_width(f32::INFINITY)
                    .hint_text("Find a command, workspace or session"),
            );
            if std::mem::take(&mut self.palette.focus) {
                response.request_focus();
            }
            if response.changed() {
                self.palette.current = 0;
            }
            let query = self.palette.query.trim().to_lowercase();
            all.retain(|(name, detail, _)| {
                let words = format!("{} {}", name.to_lowercase(), detail.to_lowercase());
                query.split_whitespace().all(|word| words.contains(word))
            });
            let (up, down, enter) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::ArrowUp),
                    input.consume_key(Modifiers::NONE, Key::ArrowDown),
                    input.consume_key(Modifiers::NONE, Key::Enter),
                )
            });
            self.palette.current = self.palette.current.min(all.len().saturating_sub(1));
            if up {
                self.palette.current = self.palette.current.saturating_sub(1);
            }
            if down {
                self.palette.current = (self.palette.current + 1).min(all.len().saturating_sub(1));
            }
            let mut chosen = None;
            ScrollArea::vertical()
                .max_height(315.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if all.is_empty() {
                        ui.label("No matching commands or destinations.");
                    }
                    for (index, (title, detail, _)) in all.iter().enumerate() {
                        let active = self.palette.current == index;
                        let row = ui.selectable_label(active, title).on_hover_text(detail);
                        if row.clicked() || (active && enter) {
                            chosen = Some(index);
                        }
                        if active && (up || down || response.changed()) {
                            row.scroll_to_me(None);
                        }
                    }
                });
            chosen.map(|index| all.swap_remove(index).2)
        });
        if let Some(command) = modal.inner {
            self.palette.open = false;
            match command {
                Command::Session(session) => self.choose_session(&session),
                Command::Root(root) => {
                    self.auto_select = false;
                    self.choose_root(root);
                }
                Command::Slash(name) => {
                    if let Some(session) = &self.local.view.session {
                        let draft = self.local.drafts.entry(session.clone()).or_default();
                        if !draft.text.is_empty() && !draft.text.ends_with(char::is_whitespace) {
                            draft.text.push(' ');
                        }
                        draft.text.push_str(&format!("/{name} "));
                        self.drafts_dirty = true;
                        if self.tool_fills_window() {
                            self.local.view.side_open = false;
                        }
                        self.focus_composer = true;
                        ctx.request_repaint();
                    }
                }
                Command::NewSession => {
                    self.open_form(Form::Session {
                        name: String::new(),
                        resume: String::new(),
                        model: String::new(),
                        context: Default::default(),
                    });
                }
                Command::Find => self.open_find(),
                Command::Usage(session) => {
                    self.open_session_usage(&session);
                }
                Command::SearchFiles => {
                    self.local.view.side_tab = SideTab::Files;
                    self.local.view.side_open = true;
                    self.file_search.focus = true;
                    self.refresh_side();
                }
                Command::History => self.browse_history(),
                Command::ForeignHistory(source) => {
                    self.browse_foreign_history(source);
                }
                Command::Review => {
                    self.local.view.side_tab = SideTab::Review;
                    self.local.view.side_open = true;
                    self.refresh_side();
                }
            }
        } else if modal.should_close() {
            self.palette.open = false;
        }
    }
}

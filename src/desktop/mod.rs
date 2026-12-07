mod agents;
mod api;
mod dialogs;
mod extension_custom;
mod file_search;
mod goals;
mod history;
mod hotkeys;
mod management;
mod model_picker;
mod native;
mod pairing;
mod palette;
mod providers;
mod render;
mod shared_draft;
mod state;
mod subagents;
mod terminal;
mod transcript;
mod transcript_view;
mod usage;
mod view;
mod worktrees;

#[cfg(test)]
mod tests;

#[cfg(all(test, windows))]
mod visual_fixture;

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use api::{Files, Hello, Reply, Request, Review, Session, Workspace};
use eframe::egui;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use state::{ClientState, Draft, RootView, StateStore, ViewState};
use transcript::Transcript;
use uuid::Uuid;

pub fn run() -> eframe::Result {
    eframe::run_native(
        "OMP GUI",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1380.0, 860.0])
                .with_min_inner_size([720.0, 520.0]),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(|cc| {
            render::install(&cc.egui_ctx);
            Ok(Box::new(Desktop::new(cc.egui_ctx.clone())))
        }),
    )
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Selection {
    pub workspace: String,
    pub root: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum SideTab {
    #[default]
    Review,
    Files,
    Terminal,
}

enum Form {
    Workspace {
        project: String,
        name: String,
        paths: String,
    },
    Session {
        name: String,
        resume: String,
        model: String,
        context: HashSet<String>,
    },
    Rename {
        session: String,
        name: String,
    },
    ClearContext {
        session: String,
    },
    DeleteSession {
        session: String,
        session_id: String,
        submitted: Option<state::Draft>,
    },
    McpConnection {
        session: String,
        server: String,
        operation: &'static str,
    },
    EditWorkspace(api::Workspace),
}

struct Desktop {
    worker: api::Worker,
    context: egui::Context,
    native: native::NativeDialogs,
    export_saved: Option<std::path::PathBuf>,
    hello: Option<Hello>,
    connecting: bool,
    error: Option<String>,
    workspaces: Vec<Workspace>,
    sessions: Vec<Session>,
    auto_select: bool,
    navigator_restored: bool,
    transcripts: HashMap<String, Transcript>,
    initialized: HashSet<String>,
    fetching: HashSet<String>,
    next_poll: Instant,
    next_refresh: Instant,
    local: ClientState,
    store: Option<StateStore>,
    saved_view: ViewState,
    system_accessibility: native::SystemAccessibility,
    next_accessibility_check: Instant,
    drafts_dirty: bool,
    shared_drafts: shared_draft::SharedDrafts,
    next_save: Instant,
    transcript_view: transcript_view::TranscriptView,
    subagents: subagents::Panel,
    palette: palette::Palette,
    model_picker: Option<model_picker::Picker>,
    hotkeys: Option<hotkeys::HotkeySheet>,
    agents: Option<agents::AgentsSheet>,
    focus_composer: bool,
    history: history::History,
    pending: HashMap<String, (String, Draft)>,
    mode: &'static str,
    terminals: terminal::Terminals,
    request_number: u64,
    review: Option<Review>,
    file_review: Option<api::FileReview>,
    review_file_path: Option<String>,
    file_search: file_search::FileSearch,
    discard_change: Option<Value>,
    files: Option<Files>,
    file_path: String,
    editor_line: u32,
    review_error: Option<String>,
    loading_side: bool,
    form: Option<Form>,
    form_focus: bool,
    form_pending: bool,
    shutdown: Option<api::ShutdownPreview>,
    engine: Option<Value>,
    engine_scope: Option<Selection>,
    engine_environment: String,
    engine_request: Option<Uuid>,
    engine_progress: Value,
    engine_progress_pending: bool,
    engine_progress_offline: bool,
    next_engine_progress: Instant,
    release_check: Option<(String, Option<Result<Value, String>>)>,
    engine_path: String,
    engine_confirm: Option<(&'static str, Value)>,
    providers: Option<providers::ProviderWindow>,
    pairing: pairing::PairingPanel,
    worktrees: Option<worktrees::WorktreeWindow>,
    settings: Option<view::SettingsPage>,
    management: management::ManagementWindow,
    dialog_value: (String, String),
    /// Plan review extras: selected tier index per dialog, and the editable
    /// plan text (id, original message, current text).
    plan_tier: (String, usize),
    plan_text: (String, String, String),
    /// Plan review notes (the TUI review's annotations): (dialog id, list of
    /// (anchor, note)) — the anchor is selected plan text or a line under a
    /// collapsed cursor — the note draft being typed, the last anchored
    /// selection, and the sections marked for removal (TUI section deletes).
    plan_notes: (String, Vec<(view::PlanNoteTarget, String)>),
    plan_note_draft: String,
    plan_target: Option<view::PlanNoteTarget>,
    plan_deleted: Vec<String>,
    dialog_form: dialogs::DialogForm,
    custom_dialog: extension_custom::CustomDialog,
    goal_dialog: Option<goals::GoalDialog>,
    session_usage: Option<usage::SessionUsage>,
}

impl Desktop {
    fn new(ctx: egui::Context) -> Self {
        let (store, local, state_error) = match state::data_dir()
            .ok_or_else(|| "Desktop data directory is unavailable".to_owned())
            .and_then(|dir| StateStore::open(&dir))
            .and_then(|store| Ok((store.load()?, store)))
        {
            Ok((local, store)) => (Some(store), local.unwrap_or_default(), None),
            Err(error) => (
                None,
                ClientState::default(),
                Some(format!("Desktop state: {error}")),
            ),
        };
        let worker = api::Worker::start(ctx.clone());
        let mut app = Self::with_state(ctx, worker, local, store, native::system_accessibility());
        app.connect();
        app.error = state_error;
        app
    }

    fn with_state(
        ctx: egui::Context,
        worker: api::Worker,
        local: ClientState,
        store: Option<StateStore>,
        system_accessibility: native::SystemAccessibility,
    ) -> Self {
        ctx.set_theme(local.view.theme.preference());
        render::apply_accessibility(&ctx, local.view.accessibility, system_accessibility);
        let root_view = local
            .view
            .root_views
            .get(&local.view.selected.root)
            .cloned()
            .unwrap_or_default();
        Self {
            worker,
            context: ctx,
            native: Default::default(),
            export_saved: None,
            auto_select: local.view.session.is_none() && local.view.selected.root.is_empty(),
            navigator_restored: false,
            saved_view: local.view.clone(),
            system_accessibility,
            next_accessibility_check: Instant::now() + Duration::from_secs(2),
            local,
            store,
            drafts_dirty: false,
            shared_drafts: Default::default(),
            next_save: Instant::now(),
            transcript_view: Default::default(),
            subagents: Default::default(),
            palette: Default::default(),
            model_picker: None,
            hotkeys: None,
            agents: None,
            focus_composer: false,
            history: Default::default(),
            hello: None,
            connecting: false,
            error: None,
            workspaces: Vec::new(),
            sessions: Vec::new(),
            transcripts: HashMap::new(),
            initialized: HashSet::new(),
            fetching: HashSet::new(),
            next_poll: Instant::now(),
            next_refresh: Instant::now(),
            pending: HashMap::new(),
            mode: "prompt",
            terminals: terminal::Terminals::default(),
            request_number: 0,
            review: None,
            file_review: None,
            review_file_path: root_view.review_file,
            file_search: Default::default(),
            discard_change: None,
            files: None,
            file_path: root_view.file_path,
            editor_line: root_view.editor_line.max(1),
            review_error: None,
            loading_side: false,
            form: None,
            form_focus: false,
            form_pending: false,
            shutdown: None,
            engine: None,
            engine_scope: None,
            engine_environment: "windows".into(),
            engine_request: None,
            engine_progress: Value::Null,
            engine_progress_pending: false,
            engine_progress_offline: false,
            next_engine_progress: Instant::now(),
            release_check: None,
            engine_path: String::new(),
            engine_confirm: None,
            providers: None,
            pairing: pairing::PairingPanel::default(),
            worktrees: None,
            settings: None,
            management: Default::default(),
            dialog_value: (String::new(), String::new()),
            plan_tier: (String::new(), 0),
            plan_text: (String::new(), String::new(), String::new()),
            plan_notes: (String::new(), Vec::new()),
            plan_note_draft: String::new(),
            plan_target: None,
            plan_deleted: Vec::new(),
            dialog_form: dialogs::DialogForm::default(),
            custom_dialog: Default::default(),
            goal_dialog: None,
            session_usage: None,
        }
    }

    fn save_local(&mut self, force: bool) {
        self.remember_root();
        if !self.drafts_dirty && self.local.view == self.saved_view {
            return;
        }
        let now = Instant::now();
        if !force && !self.drafts_dirty && now < self.next_save {
            self.context.request_repaint_after(self.next_save - now);
            return;
        }
        self.next_save = now + Duration::from_millis(350);
        if let Some(store) = &mut self.store {
            match store.save(&self.local) {
                Ok(()) => {
                    self.saved_view = self.local.view.clone();
                    self.drafts_dirty = false;
                }
                Err(error) => self.error = Some(format!("Saving desktop state: {error}")),
            }
        }
    }

    fn enqueue(&mut self, request: Request) -> bool {
        if self.worker.send.send(request).is_err() {
            self.error = Some("The host connection worker stopped".into());
            return false;
        }
        true
    }

    fn connect(&mut self) {
        self.error = None;
        self.connecting = self.enqueue(Request::Connect);
    }

    fn http(
        &mut self,
        reply: Reply,
        path: impl Into<String>,
        query: Option<(&'static str, String)>,
        body: Option<Value>,
    ) -> bool {
        self.enqueue(Request::Http {
            reply,
            path: path.into(),
            query: query.into_iter().collect(),
            body,
        })
    }

    fn refresh(&mut self) {
        self.http(Reply::Workspaces, "/v1/workspaces", None, None);
        self.http(Reply::Terminals, "/v1/terminals", None, None);
        self.http(Reply::Sessions, "/v1/sessions", None, None);
        self.next_refresh = Instant::now() + Duration::from_secs(15);
    }

    fn engine_query(&self) -> Vec<(&'static str, String)> {
        self.engine_scope.as_ref().map_or_else(Vec::new, |scope| {
            vec![
                ("workspace_id", scope.workspace.clone()),
                ("root_id", scope.root.clone()),
            ]
        })
    }

    fn open_engine(&mut self) {
        if self.engine_request.is_some() {
            return;
        }
        self.engine_environment = self
            .selected_root()
            .map_or("windows", |root| &root.environment)
            .into();
        self.engine_scope = self
            .selected_root()
            .map(|_| self.local.view.selected.clone());
        self.engine_path.clear();
        self.release_check = None;
        self.fetch_engine();
    }

    fn fetch_engine(&mut self) {
        let id = Uuid::new_v4();
        if self.enqueue(Request::Http {
            reply: Reply::Engine(id),
            path: "/v1/engine".into(),
            query: self.engine_query(),
            body: None,
        }) {
            self.engine_request = Some(id);
        }
    }

    fn refresh_side(&mut self) {
        self.request_number += 1;
        self.review_error = None;
        self.loading_side = false;
        if self.local.view.selected.root.is_empty()
            || self.hello.is_none()
            || !self.local.view.side_open
            || self.sessions.iter().any(|session| {
                self.local.view.session.as_ref() == Some(&session.id)
                    && (session.root_registered == Some(false)
                        || session.execution_block == Some(api::ExecutionBlock::RootRelocated))
            })
        {
            return;
        }
        let base = format!(
            "/v1/workspaces/{}/roots/{}",
            api::segment(&self.local.view.selected.workspace),
            api::segment(&self.local.view.selected.root)
        );
        self.loading_side = match self.local.view.side_tab {
            SideTab::Review => self.http(
                Reply::Review(self.request_number),
                format!("{base}/review"),
                None,
                None,
            ),
            SideTab::Files => self.http(
                Reply::Files(self.request_number),
                format!("{base}/files"),
                Some(("path", self.file_path.clone())),
                None,
            ),
            SideTab::Terminal => {
                self.http(Reply::Terminals, "/v1/terminals", None, None);
                false
            }
        };
    }

    fn load_review_file(&mut self, path: Option<String>) {
        self.request_number += 1;
        self.review_error = None;
        self.file_review = None;
        self.review_file_path = path.clone();
        self.loading_side = if let Some(path) = path {
            self.http(
                Reply::ReviewFile(self.request_number),
                self.root_route("review/file"),
                Some(("path", path)),
                None,
            )
        } else {
            false
        };
    }

    fn remember_root(&mut self) {
        let view = &mut self.local.view;
        if !view.selected.root.is_empty() {
            view.root_views.insert(
                view.selected.root.clone(),
                RootView {
                    session: view.session.clone(),
                    side_tab: view.side_tab,
                    event_log: view.event_log,
                    staged: view.staged,
                    split_diff: view.split_diff,
                    file_path: self.file_path.clone(),
                    editor_line: self.editor_line,
                    review_file: self.review_file_path.clone(),
                },
            );
        }
    }

    fn choose_root(&mut self, selection: Selection) {
        if self.local.view.selected == selection {
            return;
        }
        self.remember_root();
        self.engine_scope = None;
        self.engine_request = None;
        self.engine_confirm = None;
        self.engine = None;
        self.release_check = None;
        let saved = self
            .local
            .view
            .root_views
            .get(&selection.root)
            .cloned()
            .unwrap_or_default();
        let session = saved.session.filter(|id| {
            self.sessions.iter().any(|session| {
                session.id == *id
                    && session.root_id == selection.root
                    && session.workspace_id == selection.workspace
            })
        });
        self.local.view.selected = selection;
        self.set_session(session);
        self.local.view.side_tab = saved.side_tab;
        self.local.view.event_log = saved.event_log;
        self.local.view.staged = saved.staged;
        self.local.view.split_diff = saved.split_diff;
        self.file_path = saved.file_path;
        self.editor_line = saved.editor_line.max(1);
        self.discard_change = None;
        self.review = None;
        self.file_review = None;
        self.review_file_path = saved.review_file;
        self.file_search = Default::default();
        self.files = None;
        self.refresh_side();
    }

    fn set_session(&mut self, session: Option<String>) {
        if self.local.view.session != session {
            self.local.view.session = session;
            self.next_poll = Instant::now();
            self.transcript_view.search = None;
            self.mode = "prompt";
        }
    }

    fn choose_session(&mut self, session: &Session) {
        self.choose_root(Selection {
            workspace: session.workspace_id.clone(),
            root: session.root_id.clone(),
        });
        self.set_session(Some(session.id.clone()));
    }

    fn action(&mut self, session: &str, action: &str, data: Value) -> Option<String> {
        if let Some(message) = self
            .sessions
            .iter()
            .find(|item| item.id == session)
            .and_then(Session::execution_block_message)
        {
            self.error = Some(message.into());
            return None;
        }
        if self.terminals.holds(session) {
            self.error =
                Some("Exit OMP and remove its terminal before reattaching this session.".into());
            return None;
        }
        let id = Uuid::new_v4().to_string();
        self.http(
            Reply::Action {
                session: session.to_owned(),
                id: id.clone(),
            },
            format!("/v1/sessions/{}/actions", api::segment(session)),
            None,
            Some(json!({"id": id, "action": action, "data": data})),
        )
        .then_some(id)
    }

    fn submit_message(&mut self, session: &str) {
        if self.pending.values().any(|(sid, _)| sid == session) {
            return;
        }
        let Some(draft) = self
            .local
            .drafts
            .get(session)
            .filter(|draft| !draft.is_empty())
            .cloned()
        else {
            return;
        };
        let images: Vec<_> = draft
            .images
            .iter()
            .map(|image| json!({"type":"image","data":image.data,"mimeType":image.mime}))
            .collect();
        let text = draft.text.trim();
        if omp_gui::host::is_session_delete_command(text) {
            if images.is_empty() {
                self.open_delete_session(session, Some(draft));
            } else {
                self.error = Some("Remove attachments before running this session command.".into());
            }
            return;
        }
        let command = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let args = command.1.trim();
        if images.is_empty() && self.open_management_command(command.0, args) {
            self.local.drafts.remove(session);
            self.drafts_dirty = true;
            return;
        }
        if matches!(command.0, "/new" | "/clear" | "/fresh" | "/resume") && !images.is_empty() {
            self.error = Some("Remove attachments before running this session command.".into());
            return;
        }
        if matches!(command.0, "/new" | "/clear" | "/fresh") && !args.is_empty() {
            self.error = Some(format!("Usage: {}", command.0));
            return;
        }
        if command.0 == "/session" && matches!(args, "" | "info") && images.is_empty() {
            if let Some(id) = self.open_session_usage(session) {
                self.pending.insert(id, (session.to_owned(), draft));
            }
            return;
        }
        if command.0 == "/hotkeys" {
            if !args.is_empty() || !images.is_empty() {
                self.error = Some("Run /hotkeys on its own.".into());
                return;
            }
            self.open_hotkeys(session);
            self.local.drafts.remove(session);
            self.drafts_dirty = true;
            return;
        }
        if command.0 == "/agents" {
            if !args.is_empty() || !images.is_empty() {
                self.error = Some("Run /agents on its own.".into());
                return;
            }
            self.open_agents(session);
            self.local.drafts.remove(session);
            self.drafts_dirty = true;
            return;
        }
        if command.0 == "/resume" {
            let opened = match args {
                "@claude" => self.browse_foreign_history("claude"),
                "@codex" => self.browse_foreign_history("codex"),
                _ => self.browse_history_matching(args),
            };
            if opened {
                self.local.drafts.remove(session);
                self.drafts_dirty = true;
            }
            return;
        }
        let (action, mut payload) = match command.0 {
            "/plan" => {
                if !args.is_empty() || !images.is_empty() {
                    self.error =
                        Some("Run /plan on its own, then send your planning request.".into());
                    return;
                }
                let Some(transcript) = self.transcripts.get(session).filter(|t| t.plan_supported)
                else {
                    self.error =
                        Some("Plan mode requires an attached companion OMP engine.".into());
                    return;
                };
                (
                    "set_plan_mode",
                    json!({"enabled": !transcript.plan_enabled}),
                )
            }
            "/vibe" => {
                if !args.is_empty() || !images.is_empty() {
                    self.error =
                        Some("Run /vibe on its own to toggle worker-director mode.".into());
                    return;
                }
                let Some(transcript) = self.transcripts.get(session).filter(|t| t.vibe_supported)
                else {
                    self.error =
                        Some("Vibe mode requires an attached companion OMP engine.".into());
                    return;
                };
                (
                    "set_vibe_mode",
                    json!({"enabled": !transcript.vibe_enabled}),
                )
            }
            "/loop" => ("loop", json!({"op":"toggle","args":args})),
            "/new" => ("new_session", json!({})),
            "/clear" => ("clear_context", json!({})),
            "/fresh" => ("prompt", json!({"message":"/fresh"})),
            _ => (self.mode, json!({"message":draft.text})),
        };
        if !images.is_empty() {
            payload["images"] = json!(images);
        }
        if payload.to_string().len() > 1024 * 1024 - 256 {
            self.error = Some("The prompt and attachments exceed the host request limit".into());
            return;
        }
        if let Some(id) = self.action(session, action, payload) {
            self.pending.insert(id, (session.to_owned(), draft));
        }
    }

    fn hydrate(&mut self, session: &str) {
        self.action(session, "get_state", json!({}));
        self.begin_history(session);
    }

    fn decode<T: DeserializeOwned>(value: Result<Value, String>) -> Result<T, String> {
        value.and_then(|value| {
            serde_json::from_value(value).map_err(|error| format!("Invalid host response: {error}"))
        })
    }

    fn apply_reply(&mut self, reply: Reply, result: Result<Value, String>) -> Result<(), String> {
        match reply {
            Reply::Disconnected => self.hello = None,
            Reply::Connect => {
                self.connecting = false;
                self.hello = None;
                self.hello = Some(Self::decode(result)?);
                self.transcripts.clear();
                self.transcript_view.reset_scroll();
                self.history.drains.clear();
                self.history.waiting.clear();
                self.subagents = Default::default();
                self.initialized.clear();
                self.fetching.clear();
                self.shared_drafts = Default::default();
                self.history.drains.clear();
                self.terminals = terminal::Terminals::default();
                self.next_poll = Instant::now();
                self.refresh();
                self.refresh_side();
            }
            Reply::Workspaces => {
                self.workspaces = Self::decode(result)?;
                if self.local.view.session.is_none()
                    && !self.workspaces.iter().any(|workspace| {
                        workspace.id == self.local.view.selected.workspace
                            && workspace
                                .roots
                                .iter()
                                .any(|root| root.id == self.local.view.selected.root)
                    })
                    && let Some(selection) = self.workspaces.iter().find_map(|workspace| {
                        workspace.roots.first().map(|root| Selection {
                            workspace: workspace.id.clone(),
                            root: root.id.clone(),
                        })
                    })
                {
                    self.choose_root(selection);
                }
            }
            Reply::HistoryList(id) => self.history_listing(id, result),
            Reply::SavedHistory { request, page } => {
                self.saved_history_reply(request, page, result)
            }
            Reply::SharedDraftRead(id) => self.shared_draft_reply(id, false, result),
            Reply::SharedDraftWrite(id) => self.shared_draft_reply(id, true, result),
            Reply::HistoryExport => {
                let export: history::Export = Self::decode(result)?;
                self.save_export(export);
            }
            Reply::Sessions => {
                self.sessions = Self::decode(result)?;
                if self.local.view.session.as_ref().is_some_and(|id| {
                    !self.sessions.iter().any(|session| {
                        &session.id == id
                            && session.root_id == self.local.view.selected.root
                            && session.workspace_id == self.local.view.selected.workspace
                    })
                }) {
                    self.set_session(None);
                }
                if self.auto_select
                    && self.local.view.session.is_none()
                    && let Some(session) = self.sessions.first().cloned()
                {
                    self.choose_session(&session);
                    self.auto_select = false;
                }
            }
            Reply::WorkspaceCreated | Reply::WorkspaceEdited => {
                self.form_pending = false;
                let workspace: Workspace = Self::decode(result)?;
                self.form = None;
                self.auto_select = false;
                let retain = workspace.id == self.local.view.selected.workspace
                    && (self.local.view.session.is_some()
                        || workspace
                            .roots
                            .iter()
                            .any(|root| root.id == self.local.view.selected.root));
                if !retain {
                    self.choose_root(Selection {
                        workspace: workspace.id.clone(),
                        root: workspace
                            .roots
                            .first()
                            .map(|root| root.id.clone())
                            .unwrap_or_default(),
                    });
                }
                self.workspaces.retain(|item| item.id != workspace.id);
                self.workspaces.push(workspace);
                self.refresh_side();
            }
            Reply::SessionCreated => {
                self.form_pending = false;
                let session: Session = Self::decode(result)?;
                self.form = None;
                if !session.archived {
                    self.initialized.remove(&session.id);
                }
                self.choose_session(&session);
                self.sessions.retain(|item| item.id != session.id);
                self.sessions.push(session);
            }
            Reply::SessionRenamed => {
                self.form_pending = false;
                let session: Session = Self::decode(result)?;
                self.form = None;
                if let Some(existing) = self.sessions.iter_mut().find(|item| item.id == session.id)
                {
                    *existing = session;
                }
            }
            Reply::Events(session) => {
                self.fetching.remove(&session);
                let page: api::EventPage = match Self::decode(result) {
                    Ok(page) => page,
                    Err(error) => {
                        self.subagents.lost_events(&session, false);
                        return Err(error);
                    }
                };
                let transcript = self.transcripts.entry(session.clone()).or_default();
                let epoch_changed = !transcript.epoch.is_empty() && transcript.epoch != page.epoch;
                if epoch_changed {
                    transcript.new_epoch();
                }
                if epoch_changed || page.gap {
                    self.subagents.lost_events(&session, epoch_changed);
                }
                if page.gap || !page.attached {
                    transcript.running_tools.clear();
                }
                transcript.epoch = page.epoch;
                transcript.attached = page.attached;
                transcript.mcp_lifecycle = page.mcp_lifecycle;
                transcript.mcp_oauth = page.mcp_oauth;
                transcript.goal_editing = page.goal_editing;
                transcript.guided_goal = page.guided_goal;
                transcript.loop_supported = page.loop_supported;
                transcript.plan_supported = page.plan_supported;
                transcript.vibe_supported = page.vibe_supported;
                transcript.deletable_session_id = page.deletable_session_id;
                if !page.attached {
                    transcript.repeat_loop = None;
                    transcript.plan_enabled = false;
                    transcript.plan_paused = false;
                    transcript.vibe_enabled = false;
                }
                transcript.mcp_unauth = page.mcp_unauth;
                transcript.mcp_auth_url = page.mcp_auth_url;
                transcript.extension_presentation = page.extension_presentation.unwrap_or_default();
                transcript.detached =
                    !page.attached && (transcript.detached || page.status == "detached");
                let recover = page.gap;
                transcript.gap |= page.gap;
                let mut history_events = Vec::new();
                let mut settled = false;
                for event in page.events {
                    if event.seq > transcript.cursor {
                        self.subagents.event(&session, &event.event);
                        if let Some(picker) = &mut self.model_picker {
                            picker.event(&session, &event.event);
                        }
                        if let Some(sheet) = &mut self.hotkeys {
                            sheet.event(&session, &event.event);
                        }
                        if let Some(sheet) = &mut self.agents {
                            sheet.event(&session, &event.event);
                        }
                        if let Some(usage) = &mut self.session_usage {
                            usage.event(&session, &event.event);
                        }
                        settled |= event.event["type"] == "session_settled";
                        transcript.detached |=
                            !page.attached && event.event["type"] == "host_detached";
                    }
                    if transcript::empties_context(&event.event) && event.seq > transcript.cursor {
                        history_events
                            .retain(|previous: &Value| previous["command"] != "get_messages_page");
                    }
                    if matches!(
                        transcript::field(&event.event, "type"),
                        "response" | "host_session_forked" | "host_fork_error" | "host_engine_exit"
                    ) && event.seq > transcript.cursor
                    {
                        history_events.push(event.event.clone());
                    }
                    transcript.apply(event.seq, event.event);
                }
                if (page.gap || epoch_changed || !page.attached)
                    && let Some(usage) = &mut self.session_usage
                {
                    usage.lost_events(&session);
                }
                let detached = transcript.detached
                    || page.root_registered == Some(false)
                    || page.execution_block.is_some()
                    || self.terminals.holds(&session);
                transcript.cursor = transcript.cursor.max(page.cursor);
                transcript.dialogs = page.pending.into();
                if let Some(editor_text) = transcript.editor_text.take() {
                    let draft = self.local.drafts.entry(session.clone()).or_default();
                    if draft.is_empty() {
                        draft.text = editor_text;
                        self.drafts_dirty = true;
                    }
                }
                if let Some(record) = self.sessions.iter_mut().find(|item| item.id == session) {
                    record.status = page.status;
                    record.interruption_reason = page.interruption_reason;
                    record.root_registered = page.root_registered.or(record.root_registered);
                    record.execution_block = page.execution_block;
                }
                for event in &history_events {
                    self.history_event(&session, event);
                }
                if self.initialized.insert(session.clone()) {
                    if !detached {
                        self.hydrate(&session);
                    }
                } else if recover && !detached {
                    self.begin_history(&session);
                } else if settled && page.attached && self.history.waiting.contains(&session) {
                    self.hydrate(&session);
                } else if settled
                    && page.attached
                    && self.local.view.session.as_deref() == Some(&session)
                {
                    self.action(&session, "get_state", json!({}));
                }
            }
            Reply::Action { session, id } => {
                let pending = self.pending.remove(&id);
                let response = match result {
                    Ok(response) => response,
                    Err(error)
                        if self.history_http_error(&session, &id, &error)
                            || self.subagents.http_error(&session, &id, &error)
                            || self
                                .session_usage
                                .as_mut()
                                .is_some_and(|usage| usage.failed(&session, &id, &error))
                            || self
                                .model_picker
                                .as_mut()
                                .is_some_and(|p| p.failed(&session, &id, &error)) =>
                    {
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                };
                if response["accepted"] != true {
                    return Err("Host did not accept the action".into());
                }
                if let Some((_, sent)) = pending
                    && let Some(draft) = self.local.drafts.get_mut(&session)
                    && *draft == sent
                {
                    self.local.drafts.remove(&session);
                    self.drafts_dirty = true;
                }
            }
            Reply::Detach(session) => {
                result?;
                if let Some(transcript) = self.transcripts.get_mut(&session) {
                    transcript.attached = false;
                    transcript.detached = true;
                }
                self.refresh();
                self.next_poll = Instant::now();
            }
            Reply::ShutdownPreview => {
                self.shutdown = Some(Self::decode(result)?);
            }
            Reply::ShutdownConfirm => {
                let response = result?;
                if response["stopping"] != true {
                    self.shutdown = Some(Self::decode(Ok(response))?);
                    return Ok(());
                }
                self.shutdown = None;
                self.hello = None;
                self.error = Some("Host stopped".into());
            }
            Reply::Engine(id) if self.engine_request == Some(id) => {
                self.engine_request = None;
                let status = result?;
                if self.engine_environment == "windows"
                    && let Some(hello) = &mut self.hello
                {
                    hello.engine = Self::decode(Ok(status["engine"].clone()))?;
                }
                self.engine = Some(status);
            }
            Reply::EngineRelease(id) => {
                if let Some((_, status)) = self
                    .release_check
                    .as_mut()
                    .filter(|(request, _)| *request == id)
                {
                    if let Ok(release) = &result
                        && release["environment"] == self.engine_environment
                        && release["engine"].is_object()
                    {
                        if let Some(view) = &mut self.engine {
                            view["engine"] = release["engine"].clone();
                        }
                        if self.engine_environment == "windows"
                            && let Some(hello) = &mut self.hello
                        {
                            hello.engine = Self::decode(Ok(release["engine"].clone()))?;
                        }
                    }
                    *status = Some(result);
                }
            }
            Reply::EngineChanged(id) if self.engine_request == Some(id) => {
                self.engine_request = None;
                let engine = result?;
                if self.engine_environment == "windows"
                    && let Some(hello) = &mut self.hello
                {
                    hello.engine = Self::decode(Ok(engine["engine"].clone()))?;
                }
                self.fetch_engine();
            }
            Reply::EngineProgress => {
                self.engine_progress_pending = false;
                self.engine_progress_offline = result.is_err();
                if let Ok(value) = result {
                    let progress = &value["change"];
                    let refresh = !progress.is_null()
                        && progress != &self.engine_progress
                        && progress["state"] != "running"
                        && progress["environment"] == self.engine_environment;
                    self.engine_progress = progress.clone();
                    if refresh && self.engine.is_some() && self.engine_request.is_none() {
                        self.fetch_engine();
                    }
                }
            }
            Reply::Providers | Reply::ProviderSaved | Reply::ProviderRemoved => {
                if let Some(providers) = &mut self.providers {
                    providers.apply(result);
                }
            }
            Reply::ProviderChecked => {
                if let Some(providers) = &mut self.providers {
                    providers.apply_check(result);
                }
            }
            Reply::ProviderAccounts => {
                if let Some(providers) = &mut self.providers {
                    providers.apply_accounts(result);
                }
            }
            Reply::Remote { .. } => self.pairing.on_reply(result),
            Reply::Worktrees(operation) => self.apply_worktrees(operation, result),
            Reply::Management(id) => self.apply_management(id, result),
            reply @ (Reply::Terminals
            | Reply::TerminalCreated
            | Reply::TerminalEvents(_)
            | Reply::TerminalResized(..)
            | Reply::TerminalInput
            | Reply::TerminalStopped(_)
            | Reply::TerminalClosed(_)) => self.terminal_reply(reply, result)?,
            Reply::Review(number) if number == self.request_number => {
                self.loading_side = false;
                match Self::decode::<Review>(result) {
                    Ok(review) => {
                        if !review
                            .files
                            .iter()
                            .any(|file| Some(&file.path) == self.review_file_path.as_ref())
                        {
                            self.review_file_path = None;
                            self.file_review = None;
                        }
                        self.review = Some(review);
                        if let Some(path) = self.review_file_path.clone() {
                            self.load_review_file(Some(path));
                        }
                    }
                    Err(error) => self.review_error = Some(error),
                }
            }
            Reply::FileSearch(id) => self.apply_file_search(id, result),
            Reply::ReviewFile(number) if number == self.request_number => {
                self.loading_side = false;
                match Self::decode(result) {
                    Ok(file) => self.file_review = Some(file),
                    Err(error) => self.review_error = Some(error),
                }
            }
            Reply::Files(number) if number == self.request_number => {
                self.loading_side = false;
                match Self::decode(result) {
                    Ok(files) => self.files = Some(files),
                    Err(error) => self.review_error = Some(error),
                }
            }
            Reply::EditorOpened => {
                result?;
            }
            _ => {}
        }
        Ok(())
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        if now >= self.next_accessibility_check {
            let settings = native::system_accessibility();
            if settings != self.system_accessibility {
                self.system_accessibility = settings;
                render::apply_accessibility(ctx, self.local.view.accessibility, settings);
            }
            self.next_accessibility_check = now + Duration::from_secs(2);
        }
        ctx.request_repaint_after(self.next_accessibility_check.saturating_duration_since(now));
        self.native_reply();
        while let Ok((reply, result)) = self.worker.receive.try_recv() {
            if let Err(error) = self.apply_reply(reply, result) {
                self.error = Some(error);
            }
        }
        if self.hello.is_none() || self.connecting {
            return;
        }
        let now = Instant::now();
        self.terminal_poll(now);
        self.poll_shared_draft(now);
        self.poll_subagents(now);
        if self.engine.is_some()
            && !self.engine_progress_pending
            && now >= self.next_engine_progress
            && self.hello.as_ref().is_some_and(|hello| {
                hello
                    .capabilities
                    .iter()
                    .any(|item| item == "engine-change-status")
            })
        {
            self.next_engine_progress = now + Duration::from_secs(2);
            self.engine_progress_pending = self.enqueue(Request::Http {
                reply: Reply::EngineProgress,
                path: "/v1/engine/change".into(),
                query: vec![],
                body: None,
            });
        }
        if now >= self.next_refresh {
            self.refresh();
        }
        let history_loading = !self.history.drains.is_empty();
        let poll_interval = Duration::from_millis(if history_loading { 85 } else { 450 });
        if now >= self.next_poll
            || (history_loading && self.next_poll.saturating_duration_since(now) > poll_interval)
        {
            let mut sessions: HashSet<_> = self.history.forks.values().cloned().collect();
            sessions.extend(self.local.view.session.iter().cloned());
            sessions.extend(self.history.drains.keys().cloned());
            for id in sessions {
                if self.fetching.contains(&id)
                    || !self
                        .sessions
                        .iter()
                        .any(|row| row.id == id && !row.archived)
                {
                    continue;
                }
                let mut query = vec![(
                    "after",
                    self.transcripts
                        .get(&id)
                        .map_or(0, |item| item.cursor)
                        .to_string(),
                )];
                if let Some(transcript) = self
                    .transcripts
                    .get(&id)
                    .filter(|item| !item.epoch.is_empty())
                {
                    query.push(("epoch", transcript.epoch.clone()));
                }
                if self.enqueue(Request::Http {
                    reply: Reply::Events(id.clone()),
                    path: format!("/v1/sessions/{}/events", api::segment(&id)),
                    query,
                    body: None,
                }) {
                    self.fetching.insert(id);
                }
            }
            self.next_poll = now + poll_interval;
        }
        let refresh_interval =
            if self.local.view.side_open && self.local.view.side_tab == SideTab::Terminal {
                Duration::from_millis(85)
            } else {
                poll_interval
            };
        ctx.request_repaint_after(refresh_interval);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        if self.custom_input_active(ui.ctx()) {
            self.save_local(false);
            return;
        }
        self.pairing.show(ui.ctx(), &self.worker);
        self.worktree_window(ui.ctx());
        self.history_windows(ui.ctx());
        self.subagent_window(ui.ctx());
        self.palette_window(ui.ctx());
        self.save_local(false);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_local(true);
    }
}

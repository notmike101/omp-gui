mod api;
mod dialogs;
mod pairing;
mod providers;
mod render;
mod terminal;
mod transcript;
mod view;
mod worktrees;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use api::{Files, Hello, Reply, Request, Review, Session, Workspace};
use eframe::egui;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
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

#[derive(Clone, Default, PartialEq, Eq)]
struct Selection {
    workspace: String,
    root: String,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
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
        environment: String,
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
    EditWorkspace(api::Workspace),
}

struct Desktop {
    worker: api::Worker,
    hello: Option<Hello>,
    connecting: bool,
    error: Option<String>,
    workspaces: Vec<Workspace>,
    environments: Option<Value>,
    sessions: Vec<Session>,
    selected: Selection,
    session: Option<String>,
    auto_select: bool,
    transcripts: HashMap<String, Transcript>,
    initialized: HashSet<String>,
    fetching: HashSet<String>,
    next_poll: Instant,
    next_refresh: Instant,
    drafts: HashMap<String, String>,
    pending: HashMap<String, (String, String)>,
    mode: &'static str,
    navigator_open: bool,
    side_open: bool,
    side_tab: SideTab,
    terminals: terminal::Terminals,
    request_number: u64,
    review: Option<Review>,
    staged: bool,
    review_path: String,
    files: Option<Files>,
    file_path: String,
    editor_line: u32,
    review_error: Option<String>,
    loading_side: bool,
    event_log: bool,
    form: Option<Form>,
    form_pending: bool,
    shutdown: Option<api::ShutdownPreview>,
    engine: Option<Value>,
    engine_path: String,
    engine_confirm: Option<(&'static str, Value)>,
    providers: Option<providers::ProviderWindow>,
    pairing: pairing::PairingPanel,
    worktrees: Option<worktrees::WorktreeWindow>,
    dialog_value: (String, String),
    dialog_form: dialogs::DialogForm,
}

impl Desktop {
    fn new(ctx: egui::Context) -> Self {
        let mut app = Self {
            worker: api::Worker::start(ctx),
            hello: None,
            connecting: false,
            error: None,
            workspaces: Vec::new(),
            environments: None,
            sessions: Vec::new(),
            selected: Selection::default(),
            session: None,
            auto_select: true,
            transcripts: HashMap::new(),
            initialized: HashSet::new(),
            fetching: HashSet::new(),
            next_poll: Instant::now(),
            next_refresh: Instant::now(),
            drafts: HashMap::new(),
            pending: HashMap::new(),
            mode: "prompt",
            navigator_open: true,
            side_open: true,
            side_tab: SideTab::Review,
            terminals: terminal::Terminals::default(),
            request_number: 0,
            review: None,
            staged: false,
            review_path: String::new(),
            files: None,
            file_path: String::new(),
            editor_line: 1,
            review_error: None,
            loading_side: false,
            event_log: false,
            form: None,
            form_pending: false,
            shutdown: None,
            engine: None,
            engine_path: String::new(),
            engine_confirm: None,
            providers: None,
            pairing: pairing::PairingPanel::default(),
            worktrees: None,
            dialog_value: (String::new(), String::new()),
            dialog_form: dialogs::DialogForm::default(),
        };
        app.connect();
        app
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
        self.http(Reply::Sessions, "/v1/sessions", None, None);
        self.next_refresh = Instant::now() + Duration::from_secs(15);
    }

    fn refresh_side(&mut self) {
        self.request_number += 1;
        self.review_error = None;
        self.loading_side = false;
        if self.selected.root.is_empty() || self.hello.is_none() || !self.side_open {
            return;
        }
        let base = format!(
            "/v1/workspaces/{}/roots/{}",
            api::segment(&self.selected.workspace),
            api::segment(&self.selected.root)
        );
        self.loading_side = match self.side_tab {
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

    fn choose_root(&mut self, selection: Selection) {
        if self.selected != selection {
            self.selected = selection;
            self.file_path.clear();
            self.editor_line = 1;
            self.review_path.clear();
            self.review = None;
            self.files = None;
            self.refresh_side();
        }
    }

    fn choose_session(&mut self, session: &Session) {
        self.choose_root(Selection {
            workspace: session.workspace_id.clone(),
            root: session.root_id.clone(),
        });
        if self.session.as_deref() != Some(&session.id) {
            self.session = Some(session.id.clone());
            self.next_poll = Instant::now();
            self.mode = "prompt";
        }
    }

    fn action(&mut self, session: &str, action: &str, data: Value) -> Option<String> {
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
            .drafts
            .get(session)
            .filter(|draft| !draft.trim().is_empty())
            .cloned()
        else {
            return;
        };
        if let Some(id) = self.action(session, self.mode, json!({"message": draft})) {
            self.pending.insert(id, (session.to_owned(), draft));
        }
    }

    fn hydrate(&mut self, session: &str) {
        self.action(session, "get_state", json!({}));
        self.action(session, "get_messages", json!({}));
    }

    fn decode<T: DeserializeOwned>(value: Result<Value, String>) -> Result<T, String> {
        value.and_then(|value| {
            serde_json::from_value(value).map_err(|error| format!("Invalid host response: {error}"))
        })
    }

    fn apply_reply(&mut self, reply: Reply, result: Result<Value, String>) -> Result<(), String> {
        match reply {
            Reply::Connect => {
                self.connecting = false;
                self.hello = Some(Self::decode(result)?);
                self.transcripts.clear();
                self.initialized.clear();
                self.fetching.clear();
                self.terminals = terminal::Terminals::default();
                self.next_poll = Instant::now();
                self.refresh();
                self.refresh_side();
            }
            Reply::Workspaces => {
                self.workspaces = Self::decode(result)?;
                if self.selected.root.is_empty()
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
            Reply::Environments => {
                self.environments = result.ok();
            }
            Reply::Sessions => {
                self.sessions = Self::decode(result)?;
                if self
                    .session
                    .as_ref()
                    .is_some_and(|id| !self.sessions.iter().any(|session| &session.id == id))
                {
                    self.session = None;
                }
                if self.auto_select
                    && self.session.is_none()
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
                let retain = workspace.id == self.selected.workspace
                    && workspace
                        .roots
                        .iter()
                        .any(|root| root.id == self.selected.root);
                if !retain {
                    self.session = None;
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
                let page: api::EventPage = Self::decode(result)?;
                let transcript = self.transcripts.entry(session.clone()).or_default();
                if !transcript.epoch.is_empty() && transcript.epoch != page.epoch {
                    transcript.new_epoch();
                }
                transcript.epoch = page.epoch;
                transcript.attached = page.attached;
                let recover = page.gap;
                transcript.gap |= page.gap;
                for event in page.events {
                    transcript.apply(event.seq, event.event);
                }
                transcript.cursor = transcript.cursor.max(page.cursor);
                transcript.dialogs = page.pending.into();
                if let Some(editor_text) = transcript.editor_text.take() {
                    let draft = self.drafts.entry(session.clone()).or_default();
                    if draft.is_empty() {
                        *draft = editor_text;
                    }
                }
                if let Some(record) = self.sessions.iter_mut().find(|item| item.id == session) {
                    record.status = page.status;
                }
                if self.initialized.insert(session.clone()) {
                    self.hydrate(&session);
                } else if recover {
                    self.action(&session, "get_messages", json!({}));
                }
            }
            Reply::Action { session, id } => {
                let pending = self.pending.remove(&id);
                let response = result?;
                if response["accepted"] != true {
                    return Err("Host did not accept the action".into());
                }
                if let Some((_, sent)) = pending
                    && let Some(draft) = self.drafts.get_mut(&session)
                    && *draft == sent
                {
                    draft.clear();
                }
            }
            Reply::Detach(session) => {
                result?;
                if let Some(transcript) = self.transcripts.get_mut(&session) {
                    transcript.attached = false;
                }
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
            Reply::Engine => {
                self.engine = Some(result?);
            }
            Reply::EngineChanged => {
                let engine = result?;
                if let Some(hello) = &mut self.hello {
                    hello.engine = Self::decode(Ok(engine["engine"].clone()))?;
                }
                self.http(Reply::Engine, "/v1/engine", None, None);
            }
            Reply::Providers | Reply::ProviderSaved | Reply::ProviderRemoved => {
                if let Some(providers) = &mut self.providers {
                    providers.apply(result);
                }
            }
            Reply::Remote { .. } => self.pairing.on_reply(result),
            Reply::Worktrees(operation) => self.apply_worktrees(operation, result),
            reply @ (Reply::Terminals
            | Reply::TerminalCreated
            | Reply::TerminalEvents(_)
            | Reply::TerminalResized(..)
            | Reply::TerminalInput
            | Reply::TerminalClosed(_)) => self.terminal_reply(reply, result)?,
            Reply::Review(number) if number == self.request_number => {
                self.loading_side = false;
                match Self::decode(result) {
                    Ok(review) => self.review = Some(review),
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
        if now >= self.next_refresh {
            self.refresh();
        }
        if now >= self.next_poll
            && let Some(id) = self.session.clone()
            && !self.fetching.contains(&id)
            && !self
                .sessions
                .iter()
                .any(|session| session.id == id && session.archived)
        {
            let cursor = self.transcripts.get(&id).map_or(0, |item| item.cursor);
            let mut query = vec![("after", cursor.to_string())];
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
            self.next_poll = now + Duration::from_millis(450);
        }
        let interval = if self.side_open && self.side_tab == SideTab::Terminal {
            85
        } else {
            450
        };
        ctx.request_repaint_after(Duration::from_millis(interval));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        self.pairing.show(ui.ctx(), &self.worker);
        self.worktree_window(ui.ctx());
    }
}

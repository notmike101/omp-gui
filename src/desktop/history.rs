use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Button, ScrollArea};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Desktop, Selection,
    api::{self, Reply, Session},
    transcript::{Message, field},
    view::busy,
};

#[derive(Default)]
pub(super) struct History {
    pub drains: HashMap<String, PageDrain>,
    pub waiting: HashSet<String>,
    pub forks: HashMap<String, String>,
    pending: HashMap<String, (String, &'static str)>,
    listing: Option<Listing>,
    entries: Option<Entries>,
    saved: Option<SavedHistory>,
}

struct SavedHistory {
    session: Session,
    request: Option<Uuid>,
    page: usize,
    cursors: Vec<Option<String>>,
    messages: Vec<Message>,
    total: usize,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedPage {
    messages: Vec<Value>,
    total_messages: usize,
    next_cursor: Option<String>,
}

pub(super) struct PageDrain {
    expected: String,
    total: Option<usize>,
    messages: Vec<Message>,
    cursors: HashSet<String>,
    restarted: bool,
}

pub(super) enum PageStep {
    Next(String),
    Complete(Vec<Message>),
    Restart,
    Wait,
    Fallback,
    Failed(String),
}

impl PageDrain {
    pub fn new(expected: String) -> Self {
        Self {
            expected,
            total: None,
            messages: Vec::new(),
            cursors: HashSet::new(),
            restarted: false,
        }
    }

    pub fn expect(&mut self, id: String) {
        self.expected = id;
    }

    pub fn matches(&self, id: &str) -> bool {
        self.expected == id
    }

    pub fn receive(&mut self, event: &Value) -> Option<PageStep> {
        if !self.matches(field(event, "id")) {
            return None;
        }
        if event["success"] != true {
            return Some(match field(event, "code") {
                "stale_cursor" if !self.restarted => {
                    self.restarted = true;
                    self.total = None;
                    self.messages.clear();
                    self.cursors.clear();
                    PageStep::Restart
                }
                "session_busy" => PageStep::Wait,
                "unknown_command" => PageStep::Fallback,
                _ => PageStep::Failed(format!("Loading transcript: {}", field(event, "error"))),
            });
        }
        let invalid = || {
            Some(PageStep::Failed(
                "OMP returned an inconsistent transcript snapshot".into(),
            ))
        };
        let data = &event["data"];
        let Some((total, messages)) = data["totalMessages"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .zip(data["messages"].as_array())
        else {
            return invalid();
        };
        if self.total.is_some_and(|previous| previous != total)
            || self.messages.len().saturating_add(messages.len()) > total
        {
            return invalid();
        }
        self.total = Some(total);
        self.messages
            .extend(messages.iter().map(Message::from_wire));
        let cursor = field(data, "nextCursor");
        if !cursor.is_empty() {
            if messages.is_empty()
                || self.messages.len() >= total
                || !self.cursors.insert(cursor.into())
            {
                return invalid();
            }
            Some(PageStep::Next(cursor.into()))
        } else if self.messages.len() == total {
            Some(PageStep::Complete(std::mem::take(&mut self.messages)))
        } else {
            invalid()
        }
    }
}

#[derive(Deserialize)]
pub(super) struct ListingResult {
    sessions: Vec<Candidate>,
    truncated: bool,
}

#[derive(Clone, Deserialize)]
struct Candidate {
    id: String,
    path: String,
    name: String,
    imported_id: Option<String>,
    cwd: Option<String>,
}

struct Listing {
    target: Selection,
    request: String,
    query: String,
    source: Option<&'static str>,
    result: Option<Result<ListingResult, String>>,
}

struct Entries {
    session: String,
    name: String,
    show_tree: bool,
    data: Option<Value>,
    error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Export {
    pub filename: String,
    pub html: String,
}

impl Desktop {
    pub(super) fn root_route(&self, endpoint: &str) -> String {
        format!(
            "/v1/workspaces/{}/roots/{}/{endpoint}",
            api::segment(&self.local.view.selected.workspace),
            api::segment(&self.local.view.selected.root)
        )
    }

    pub(super) fn browse_history(&mut self) {
        self.browse_history_matching("");
    }

    pub(super) fn browse_history_matching(&mut self, query: &str) -> bool {
        self.request_history_listing(self.local.view.selected.clone(), None, query)
    }

    pub(super) fn browse_foreign_history(&mut self, source: &'static str) -> bool {
        self.request_history_listing(self.local.view.selected.clone(), Some(source), "")
    }

    fn request_history_listing(
        &mut self,
        target: Selection,
        source: Option<&'static str>,
        query: &str,
    ) -> bool {
        let request = uuid::Uuid::new_v4().to_string();
        let endpoint = source.map_or_else(
            || "sessions".into(),
            |source| format!("foreign-sessions/{source}"),
        );
        if self.http(
            Reply::HistoryList(request.clone()),
            format!(
                "/v1/workspaces/{}/roots/{}/{endpoint}",
                api::segment(&target.workspace),
                api::segment(&target.root)
            ),
            (!query.is_empty()).then(|| ("q", query.to_owned())),
            None,
        ) {
            self.history.listing = Some(Listing {
                target,
                request,
                query: query.into(),
                source,
                result: None,
            });
            true
        } else {
            false
        }
    }

    pub(super) fn history_listing(&mut self, id: String, result: Result<Value, String>) {
        if let Some(listing) = self
            .history
            .listing
            .as_mut()
            .filter(|listing| listing.request == id)
        {
            let result = Self::decode::<ListingResult>(result);
            let exact = result
                .as_ref()
                .ok()
                .filter(|_| listing.source.is_none())
                .and_then(|result| {
                    result
                        .sessions
                        .iter()
                        .find(|candidate| candidate.id.eq_ignore_ascii_case(&listing.query))
                        .cloned()
                });
            let target = listing.target.clone();
            listing.result = Some(result);
            if let Some(candidate) = exact
                && self.select_history_candidate(target, None, candidate)
            {
                self.history.listing = None;
            }
        }
    }

    fn select_history_candidate(
        &mut self,
        target: Selection,
        source: Option<&str>,
        candidate: Candidate,
    ) -> bool {
        if let Some(source) = source {
            if self.form_pending {
                return false;
            }
            self.form_pending = self.http(
                Reply::SessionCreated,
                format!(
                    "/v1/workspaces/{}/roots/{}/foreign-sessions/{source}",
                    api::segment(&target.workspace),
                    api::segment(&target.root)
                ),
                None,
                Some(json!({"id":candidate.id,"path":candidate.path})),
            );
            return self.form_pending;
        }
        if let Some(id) = candidate.imported_id {
            if let Some(session) = self.sessions.iter().find(|row| row.id == id).cloned() {
                self.choose_session(&session);
            } else {
                self.choose_root(target);
                self.set_session(Some(id));
                self.refresh();
            }
            return true;
        }
        if self.form_pending {
            return false;
        }
        self.form_pending = self.http(Reply::SessionCreated, "/v1/sessions", None, Some(json!({
            "workspace_id":target.workspace,"root_id":target.root,"name":candidate.name,"resume":candidate.path
        })));
        self.form_pending
    }

    pub(super) fn begin_history(&mut self, session: &str) {
        self.history.waiting.remove(session);
        if let Some(id) = self.action(session, "get_messages_page", json!({"limit":128})) {
            self.history
                .drains
                .insert(session.into(), PageDrain::new(id));
        }
    }

    pub(super) fn history_http_error(&mut self, session: &str, id: &str, error: &str) -> bool {
        self.history.forks.remove(id);
        if let Some((_, command)) = self.history.pending.remove(id)
            && matches!(command, "get_tree" | "get_entries")
            && let Some(view) = self
                .history
                .entries
                .as_mut()
                .filter(|view| view.session == session)
        {
            view.error = Some(error.to_owned());
        }
        if self
            .history
            .drains
            .get(session)
            .is_some_and(|drain| drain.matches(id))
        {
            self.history.drains.remove(session);
            let transcript = self.transcripts.entry(session.into()).or_default();
            transcript.notice = Some(error.to_owned());
            transcript.snapshot_ready = true;
            return true;
        }
        false
    }

    pub(super) fn history_event(&mut self, session: &str, event: &Value) {
        let id = field(event, "id");
        match field(event, "type") {
            "host_engine_exit" => {
                self.history.waiting.remove(session);
                self.history.drains.remove(session);
                self.history.forks.retain(|_, owner| owner != session);
                let transcript = self.transcripts.entry(session.into()).or_default();
                transcript.snapshot_ready = true;
                transcript.notice = Some(field(event, "message").into());
            }
            "host_session_forked" if self.history.forks.remove(id).is_some() => {
                match Self::decode::<Session>(Ok(event["session"].clone())) {
                    Ok(created) => {
                        self.history.entries = None;
                        self.choose_session(&created);
                        self.sessions.retain(|row| row.id != created.id);
                        self.sessions.push(created);
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            "host_fork_error" if self.history.forks.remove(id).is_some() => {
                self.error = Some(field(event, "message").to_owned());
            }
            "response" => {
                let command = field(event, "command");
                if super::transcript::empties_context(event) {
                    self.history.waiting.remove(session);
                    self.history.drains.remove(session);
                    if self
                        .history
                        .entries
                        .as_ref()
                        .is_some_and(|view| view.session == session)
                    {
                        self.history.entries = None;
                    }
                    self.local.view.scroll.remove(session);
                    if self.local.view.session.as_deref() == Some(session) {
                        self.transcript_view.reset_scroll();
                    }
                }
                if command == "fork"
                    && (event["success"] != true || event["data"]["cancelled"] == true)
                {
                    self.history.forks.remove(id);
                }
                if command == "get_messages_page"
                    && let Some(drain) = self.history.drains.get_mut(session)
                    && let Some(step) = drain.receive(event)
                {
                    match step {
                        PageStep::Next(cursor) => {
                            if let Some(next) =
                                self.action(session, command, json!({"cursor":cursor,"limit":128}))
                                && let Some(drain) = self.history.drains.get_mut(session)
                            {
                                drain.expect(next);
                            }
                        }
                        PageStep::Restart => {
                            if let Some(next) = self.action(session, command, json!({"limit":128}))
                                && let Some(drain) = self.history.drains.get_mut(session)
                            {
                                drain.expect(next);
                            }
                        }
                        PageStep::Wait => {
                            self.history.drains.remove(session);
                            self.history.waiting.insert(session.into());
                        }
                        PageStep::Complete(rows) => {
                            self.history.drains.remove(session);
                            self.transcripts
                                .entry(session.into())
                                .or_default()
                                .replace_messages(rows);
                        }
                        PageStep::Fallback => {
                            self.history.drains.remove(session);
                            self.action(session, "get_messages", json!({}));
                        }
                        PageStep::Failed(error) => {
                            self.history.drains.remove(session);
                            let transcript = self.transcripts.entry(session.into()).or_default();
                            transcript.notice = Some(error);
                            // A failed snapshot still leaves retained live rows available.
                            transcript.snapshot_ready = true;
                        }
                    }
                }
                let requested_here = self
                    .history
                    .pending
                    .remove(id)
                    .is_some_and(|(owner, expected)| owner == session && expected == command);
                if command == "navigate_tree" {
                    if event["success"] == true
                        && event["data"]["cancelled"] != true
                        && event["data"]["aborted"] != true
                    {
                        if requested_here {
                            let draft = self.local.drafts.entry(session.into()).or_default();
                            if draft.text.is_empty()
                                && !field(&event["data"], "editorText").is_empty()
                            {
                                draft.text = field(&event["data"], "editorText").into();
                                self.drafts_dirty = true;
                            }
                        }
                        if self
                            .history
                            .entries
                            .as_ref()
                            .is_some_and(|view| view.session == session)
                        {
                            self.history.entries = None;
                        }
                        self.local.view.scroll.remove(session);
                        if self.local.view.session.as_deref() == Some(session) {
                            self.transcript_view.reset_scroll();
                        }
                        if self.initialized.contains(session)
                            && self
                                .transcripts
                                .get(session)
                                .is_some_and(|transcript| transcript.attached)
                        {
                            self.begin_history(session);
                        }
                    }
                } else if requested_here
                    && let Some(view) = self.history.entries.as_mut().filter(|view| {
                        view.session == session && view.show_tree == (command == "get_tree")
                    })
                {
                    if event["success"] == true {
                        view.data = Some(event["data"].clone());
                    } else {
                        view.error = Some(field(event, "error").to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn open_entries(&mut self, session: &Session, tree: bool) {
        self.history.entries = Some(Entries {
            session: session.id.clone(),
            name: session.name.clone(),
            show_tree: tree,
            data: None,
            error: None,
        });
        self.entry_action(
            &session.id,
            if tree { "get_tree" } else { "get_entries" },
            json!({}),
        );
    }

    fn entry_action(&mut self, session: &str, command: &'static str, data: Value) {
        if let Some(id) = self.action(session, command, data) {
            self.history.pending.insert(id, (session.into(), command));
        }
    }

    pub(super) fn fork_session(&mut self, session: &str, entry: Option<String>) {
        if !self.history.forks.values().any(|owner| owner == session)
            && let Some(id) = self.action(
                session,
                "fork",
                entry.map_or_else(|| json!({}), |entry| json!({"entryId":entry})),
            )
        {
            self.history.forks.insert(id, session.to_owned());
        }
    }

    pub(super) fn export_session(&mut self, session: &str) {
        self.http(
            Reply::HistoryExport,
            format!("/v1/sessions/{}/export", api::segment(session)),
            None,
            Some(json!({})),
        );
    }

    pub(super) fn open_saved_history(&mut self, session: Session) {
        self.history.saved = Some(SavedHistory {
            session,
            request: None,
            page: 0,
            cursors: vec![None],
            messages: Vec::new(),
            total: 0,
            error: None,
        });
        self.request_saved_history(0);
    }

    fn request_saved_history(&mut self, page: usize) {
        let Some(saved) = self
            .history
            .saved
            .as_ref()
            .filter(|saved| saved.request.is_none())
        else {
            return;
        };
        let Some(cursor) = saved.cursors.get(page) else {
            return;
        };
        let request = Uuid::new_v4();
        let route = format!(
            "/v1/sessions/{}/saved-history",
            api::segment(&saved.session.id)
        );
        let body = json!({"limit":50,"cursor":cursor});
        if self.http(
            Reply::SavedHistory { request, page },
            route,
            None,
            Some(body),
        ) && let Some(saved) = self.history.saved.as_mut()
        {
            saved.request = Some(request);
            saved.error = None;
        }
    }

    pub(super) fn saved_history_reply(
        &mut self,
        request: Uuid,
        page: usize,
        result: Result<Value, String>,
    ) {
        let Some(saved) = self
            .history
            .saved
            .as_mut()
            .filter(|saved| saved.request == Some(request))
        else {
            return;
        };
        saved.request = None;
        match Self::decode::<SavedPage>(result) {
            Ok(result) => {
                saved.page = page;
                saved.cursors.truncate(page + 1);
                if let Some(cursor) = result.next_cursor {
                    saved.cursors.push(Some(cursor));
                }
                saved.total = result.total_messages;
                saved.messages = result.messages.iter().map(Message::from_wire).collect();
            }
            Err(error) => saved.error = Some(error),
        }
    }

    fn saved_history_window(&mut self, ctx: &egui::Context) {
        let Some(saved) = &self.history.saved else {
            return;
        };
        let mut open = true;
        let mut next = None;
        egui::Window::new("Saved transcript")
            .open(&mut open)
            .default_width(620.0)
            .show(ctx, |ui| {
                ui.label(format!(
                    "{} · {} · {}",
                    saved.session.name, saved.session.environment, saved.session.cwd
                ));
                let loading = saved.request.is_some();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!loading, Button::new("First page"))
                        .clicked()
                    {
                        next = Some(0);
                    }
                    if ui
                        .add_enabled(!loading && saved.page > 0, Button::new("Previous page"))
                        .clicked()
                    {
                        next = Some(saved.page - 1);
                    }
                    if ui
                        .add_enabled(
                            !loading && saved.page + 1 < saved.cursors.len(),
                            Button::new("Next page"),
                        )
                        .clicked()
                    {
                        next = Some(saved.page + 1);
                    }
                });
                if loading {
                    ui.label("Loading saved transcript…");
                } else if let Some(error) = &saved.error {
                    ui.label(error);
                } else {
                    ui.label(format!(
                        "Page {} · {} messages",
                        saved.page + 1,
                        saved.total
                    ));
                }
                ScrollArea::vertical()
                    .id_salt((&saved.session.id, saved.page))
                    .max_height(460.0)
                    .show(ui, |ui| {
                        for (index, message) in saved.messages.iter().enumerate() {
                            ui.push_id(index, |ui| {
                                super::transcript_view::show_message(ui, message, false)
                            });
                        }
                    });
            });
        if !open {
            self.history.saved = None;
        } else if let Some(page) = next {
            self.request_saved_history(page);
        }
    }

    pub(super) fn history_windows(&mut self, ctx: &egui::Context) {
        self.saved_history_window(ctx);
        if let Some(listing) = &mut self.history.listing {
            let mut open = true;
            let mut selected = None;
            let mut search = false;
            let title = match listing.source {
                Some("claude") => "Import Claude Code history",
                Some("codex") => "Import Codex history",
                _ => "Import OMP history",
            };
            let destination = self
                .workspaces
                .iter()
                .find(|workspace| workspace.id == listing.target.workspace)
                .and_then(|workspace| {
                    workspace
                        .roots
                        .iter()
                        .find(|root| root.id == listing.target.root)
                });
            egui::Window::new(title)
                .open(&mut open)
                .default_width(620.0)
                .show(ctx, |ui| {
                    if listing.source.is_some() {
                        if let Some(root) = destination {
                            ui.weak(format!("Import into {}", root.path));
                        }
                        ui.horizontal(|ui| {
                            let query = ui.add(
                                egui::TextEdit::singleline(&mut listing.query)
                                    .hint_text("Find a saved conversation"),
                            );
                            search = ui.button("Search").clicked()
                                || (query.lost_focus()
                                    && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                        });
                    }
                    match &listing.result {
                        None => {
                            ui.label("Finding OMP sessions…");
                        }
                        Some(Err(error)) => {
                            ui.label(error);
                        }
                        Some(Ok(result)) => {
                            if result.truncated {
                                ui.label("Showing the most recent matches.");
                            }
                            if result.sessions.is_empty() {
                                ui.label("No matching conversations found.");
                            }
                            ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                                for candidate in &result.sessions {
                                    ui.push_id((&candidate.id, &candidate.path), |ui| {
                                        ui.horizontal(|ui| {
                                            let label = if candidate.imported_id.is_some() {
                                                "Open"
                                            } else {
                                                "Import"
                                            };
                                            if ui.button(label).clicked() {
                                                selected = Some((
                                                    listing.target.clone(),
                                                    candidate.clone(),
                                                ));
                                            }
                                            ui.label(&candidate.name)
                                                .on_hover_text(&candidate.path);
                                        });
                                        if let Some(cwd) = &candidate.cwd {
                                            ui.weak(cwd);
                                        }
                                    });
                                }
                            });
                        }
                    }
                });
            let source = listing.source;
            let next_search = search.then(|| (listing.target.clone(), listing.query.clone()));
            if let Some((target, candidate)) = selected {
                open &= !self.select_history_candidate(target, source, candidate);
            }
            if !open {
                self.history.listing = None;
            } else if let Some((target, query)) = next_search {
                self.request_history_listing(target, source, &query);
            }
        }
        if let Some(entries) = &self.history.entries {
            let mut open = true;
            let mut navigate = None;
            let mut fork = None;
            let session = entries.session.clone();
            let enabled = !self.history.forks.values().any(|id| id == &session)
                && !self
                    .history
                    .pending
                    .values()
                    .any(|(id, command)| id == &session && *command == "navigate_tree")
                && self
                    .sessions
                    .iter()
                    .any(|row| row.id == session && !busy(&row.status) && !row.archived);
            egui::Window::new(if entries.show_tree {
                "Session tree"
            } else {
                "Session entries"
            })
            .open(&mut open)
            .default_width(660.0)
            .show(ctx, |ui| {
                ui.strong(&entries.name);
                if let Some(error) = &entries.error {
                    ui.label(error);
                } else if let Some(data) = &entries.data {
                    ScrollArea::vertical().max_height(510.0).show(ui, |ui| {
                        let mut rows = Vec::new();
                        if entries.show_tree {
                            let mut stack = Vec::new();
                            if let Some(nodes) = data["tree"].as_array() {
                                stack.extend(nodes.iter().rev().map(|node| (node, 0usize)));
                            }
                            while let Some((node, depth)) = stack.pop() {
                                rows.push((&node["entry"], field(node, "label"), depth));
                                if let Some(children) = node["children"].as_array() {
                                    stack.extend(
                                        children.iter().rev().map(|node| (node, depth + 1)),
                                    );
                                }
                            }
                        } else if let Some(items) = data["entries"].as_array() {
                            rows.extend(items.iter().map(|entry| (entry, "", 0)));
                        }
                        if rows.is_empty() {
                            ui.label("No entries.");
                        }
                        for (entry, label, depth) in rows {
                            let id = field(entry, "id");
                            ui.push_id(id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(depth.min(10) as f32 * 11.0);
                                    if !id.is_empty() && entries.show_tree {
                                        if ui
                                            .add_enabled(
                                                enabled && data["leafId"] != id,
                                                Button::new("Go to"),
                                            )
                                            .clicked()
                                        {
                                            navigate = Some(id.to_owned());
                                        }
                                        if ui.add_enabled(enabled, Button::new("Fork")).clicked() {
                                            fork = Some(id.to_owned());
                                        }
                                    }
                                    let kind = entry["message"]["role"]
                                        .as_str()
                                        .unwrap_or_else(|| field(entry, "type"));
                                    let active = if data["leafId"] == id {
                                        " (current)"
                                    } else {
                                        ""
                                    };
                                    let text = Message::from_wire(&entry["message"]).text;
                                    let excerpt: String = text.chars().take(95).collect();
                                    ui.label(format!("{kind}{active} {label} {excerpt}"))
                                        .on_hover_text(id);
                                });
                            });
                        }
                    });
                } else {
                    ui.label("Loading…");
                }
            });
            if !open {
                self.history.entries = None;
            }
            if let Some(id) = navigate {
                self.entry_action(&session, "navigate_tree", json!({"entryId":id}));
            }
            if let Some(id) = fork {
                self.fork_session(&session, Some(id));
            }
        }
    }
}

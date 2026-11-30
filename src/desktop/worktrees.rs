use eframe::egui::{self, Button, RichText, ScrollArea};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Desktop, Selection,
    api::{self, Reply},
    render::RED,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    List,
    Create,
    Preview(Uuid),
    Cleanup(Uuid),
}

#[derive(Deserialize)]
struct Worktree {
    id: Uuid,
    workspace_id: String,
    root_id: String,
    source_root_id: String,
    path: String,
    branch: String,
    merge_ref: String,
    environment: Option<String>,
}

#[derive(Deserialize)]
struct CleanupReply {
    removed: bool,
    confirmation: Option<Uuid>,
    worktree: Worktree,
}

struct Preview {
    token: Uuid,
    worktree: Worktree,
}

impl CleanupReply {
    fn preview(self, id: Uuid, workspace: &str) -> Result<Preview, String> {
        if let Some(token) = self.confirmation
            && !self.removed
            && self.worktree.id == id
            && self.worktree.workspace_id == workspace
        {
            return Ok(Preview {
                token,
                worktree: self.worktree,
            });
        }
        Err("Host returned an invalid cleanup preview".into())
    }
}

#[derive(Default)]
pub(super) struct WorktreeWindow {
    target: Selection,
    open: bool,
    pending: Option<Operation>,
    worktrees: Option<Vec<Worktree>>,
    preview: Option<Preview>,
    create_id: Option<Uuid>,
    error: Option<String>,
}

impl WorktreeWindow {
    fn request(&mut self, desktop: &mut Desktop, operation: Operation) {
        let preview = self.preview.take();
        let (path, body) = match operation {
            Operation::List => ("/v1/worktrees".into(), None),
            Operation::Create => {
                // A lost response can be retried with the same host registration ID.
                let id = self.create_id.get_or_insert_with(Uuid::new_v4);
                (
                    format!(
                        "/v1/workspaces/{}/roots/{}/worktrees",
                        api::segment(&self.target.workspace),
                        api::segment(&self.target.root)
                    ),
                    Some(json!({ "id": *id })),
                )
            }
            Operation::Preview(id) => (
                format!("/v1/worktrees/{id}/cleanup"),
                Some(json!({ "confirmation": null })),
            ),
            Operation::Cleanup(id) => {
                let Some(preview) = preview.filter(|preview| preview.worktree.id == id) else {
                    return;
                };
                (
                    format!("/v1/worktrees/{id}/cleanup"),
                    Some(json!({ "confirmation": preview.token })),
                )
            }
        };
        self.error = None;
        if desktop.http(Reply::Worktrees(operation), path, None, body) {
            self.pending = Some(operation);
        } else {
            self.error = Some("The host connection worker stopped".into());
        }
    }

    fn apply(
        &mut self,
        operation: Operation,
        result: Result<Value, String>,
    ) -> Result<Option<Worktree>, String> {
        match operation {
            Operation::List => {
                let mut worktrees: Vec<Worktree> = Desktop::decode(result)?;
                worktrees.retain(|worktree| worktree.workspace_id == self.target.workspace);
                if worktrees
                    .iter()
                    .any(|worktree| Some(worktree.id) == self.create_id)
                {
                    self.create_id = None;
                }
                self.worktrees = Some(worktrees);
            }
            Operation::Create => {
                let worktree: Worktree = Desktop::decode(result)?;
                if Some(worktree.id) != self.create_id
                    || worktree.workspace_id != self.target.workspace
                    || worktree.source_root_id != self.target.root
                {
                    return Err("Host returned an unexpected worktree".into());
                }
                self.create_id = None;
                let worktrees = self.worktrees.get_or_insert_with(Vec::new);
                worktrees.retain(|existing| existing.id != worktree.id);
                worktrees.push(worktree);
            }
            Operation::Preview(id) => {
                let response: CleanupReply = Desktop::decode(result)?;
                self.preview = Some(response.preview(id, &self.target.workspace)?);
            }
            Operation::Cleanup(id) => {
                let response: CleanupReply = Desktop::decode(result)?;
                if !response.removed
                    || response.worktree.id != id
                    || response.worktree.workspace_id != self.target.workspace
                {
                    return Err("Host did not confirm worktree removal".into());
                }
                if let Some(worktrees) = &mut self.worktrees {
                    worktrees.retain(|worktree| worktree.id != id);
                }
                return Ok(Some(response.worktree));
            }
        }
        Ok(None)
    }
}

impl Desktop {
    pub(super) fn open_worktrees(&mut self) {
        if let Some(view) = &mut self.worktrees
            && (view.pending.is_some() || view.target == self.local.view.selected)
        {
            view.open = true;
            return;
        }
        let mut view = WorktreeWindow {
            target: self.local.view.selected.clone(),
            open: true,
            ..Default::default()
        };
        view.request(self, Operation::List);
        self.worktrees = Some(view);
    }

    pub(super) fn apply_worktrees(&mut self, operation: Operation, result: Result<Value, String>) {
        let Some(mut view) = self.worktrees.take() else {
            return;
        };
        if view.pending != Some(operation) {
            self.worktrees = Some(view);
            return;
        }
        view.pending = None;
        match view.apply(operation, result) {
            Ok(removed) => {
                if let Some(removed) = removed
                    && self.local.view.selected.workspace == removed.workspace_id
                    && self.local.view.selected.root == removed.root_id
                {
                    self.choose_root(Selection {
                        workspace: removed.workspace_id,
                        root: removed.source_root_id,
                    });
                }
            }
            Err(error) if view.open => view.error = Some(error),
            Err(error) if matches!(operation, Operation::Create | Operation::Cleanup(_)) => {
                self.error = Some(error);
            }
            Err(_) => {}
        }
        if matches!(operation, Operation::Create | Operation::Cleanup(_)) {
            self.refresh();
        }
        if view.open {
            self.worktrees = Some(view);
        }
    }

    pub(super) fn worktree_window(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.worktrees.take() else {
            return;
        };
        if !view.open {
            self.worktrees = Some(view);
            return;
        }
        let workspace = self
            .workspaces
            .iter()
            .find(|item| item.id == view.target.workspace);
        let source =
            workspace.and_then(|item| item.roots.iter().find(|root| root.id == view.target.root));
        let connected = self.hello.is_some() && !self.connecting;
        if !connected {
            view.preview = None;
        }
        let ready = connected && workspace.is_some() && view.pending.is_none();
        let mut operation = None;
        let mut open = true;
        egui::Window::new("Worktrees")
            .open(&mut open)
            .default_width(520.0)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(workspace) = workspace {
                    ui.label(RichText::new(&workspace.name).strong());
                } else {
                    ui.label("Workspace unavailable");
                }
                if let Some(source) = source {
                    ui.label(format!(
                        "Source checkout · {} · {}",
                        source.environment, source.path
                    ));
                } else {
                    ui.label("Source checkout unavailable");
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(ready, Button::new("Refresh")).clicked() {
                        operation = Some(Operation::List);
                    }
                    let can_create = ready && source.is_some();
                    if ui
                        .add_enabled(can_create, Button::new("Create worktree"))
                        .clicked()
                    {
                        operation = Some(Operation::Create);
                    }
                    if view.pending.is_some() {
                        ui.label("Working…");
                    }
                });
                if let Some(error) = &view.error {
                    ui.label(RichText::new(error).color(super::render::tint(ui, RED)));
                }
                ui.separator();
                if let Some(worktrees) = &view.worktrees {
                    if worktrees.is_empty() {
                        ui.label("No managed worktrees in this workspace.");
                    }
                    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        for worktree in worktrees {
                            ui.push_id(worktree.id, |ui| {
                                ui.label(RichText::new(&worktree.branch).strong());
                                if let Some(environment) = &worktree.environment {
                                    ui.label(format!("{environment} · {}", worktree.path));
                                } else {
                                    ui.label(&worktree.path);
                                }
                                if ui
                                    .add_enabled(ready, Button::new("Preview cleanup"))
                                    .clicked()
                                {
                                    operation = Some(Operation::Preview(worktree.id));
                                }
                                ui.separator();
                            });
                        }
                    });
                }
                if let Some(preview) = &view.preview {
                    let id = preview.worktree.id;
                    ui.heading("Confirm cleanup");
                    if let Some(environment) = &preview.worktree.environment {
                        ui.label(environment);
                    }
                    ui.label(&preview.worktree.path);
                    ui.label(format!("Branch · {}", preview.worktree.branch));
                    ui.label(format!("Base · {}", preview.worktree.merge_ref));
                    ui.label("Remove this checkout and its workspace root. Keep the local branch.");
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            view.preview = None;
                        } else if ui
                            .add_enabled(ready, Button::new("Confirm removal"))
                            .clicked()
                        {
                            operation = Some(Operation::Cleanup(id));
                        }
                    });
                }
            });
        view.open = open;
        if open {
            if let Some(operation) = operation {
                view.request(self, operation);
                if operation == Operation::List {
                    self.refresh();
                }
            }
        } else {
            view.preview = None;
        }
        if open || view.pending.is_some() {
            self.worktrees = Some(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_preview_only_confirms_its_requested_worktree() {
        let id = Uuid::new_v4();
        let token = Uuid::new_v4();
        let response = || {
            serde_json::from_value::<CleanupReply>(json!({
                "removed": false,
                "confirmation": token,
                "worktree": {
                    "id": id, "workspace_id": "workspace", "root_id": "checkout",
                    "source_root_id": "source", "path": "D:/checkout",
                    "branch": "omp-gui/checkout", "merge_ref": "refs/heads/main",
                },
            }))
            .unwrap()
        };

        assert!(response().preview(Uuid::new_v4(), "workspace").is_err());
        assert!(response().preview(id, "other workspace").is_err());
        let preview = response().preview(id, "workspace").unwrap();
        assert_eq!(preview.token, token);
        assert_eq!(preview.worktree.id, id);
    }
}

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Desktop,
    api::{self, Reply},
    render::{self, AccessibleDisclosure},
};

const MAX_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Revision {
    pub revision: u64,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Merge {
    Pull,
    Keep,
    Conflict,
}

pub(super) fn merge(base: Option<&Revision>, local: &str, remote: &Revision) -> Merge {
    if local == remote.text
        || base.is_some_and(|base| base.text == remote.text)
        || (base.is_none() && remote.revision == 0 && remote.text.is_empty())
    {
        Merge::Keep
    } else if base.map_or("", |base| base.text.as_str()) == local {
        Merge::Pull
    } else {
        Merge::Conflict
    }
}

#[derive(Default)]
struct Sync {
    observed: bool,
    pending: bool,
    next: Option<Instant>,
    conflict: Option<Revision>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct SharedDrafts {
    sessions: HashMap<String, Sync>,
}

impl Desktop {
    pub(super) fn poll_shared_draft(&mut self, now: Instant) {
        let Some(id) = self.local.view.session.clone().filter(|id| {
            self.sessions
                .iter()
                .any(|session| session.id == *id && !session.archived)
        }) else {
            return;
        };
        let sync = self.shared_drafts.sessions.entry(id.clone()).or_default();
        if sync.pending || sync.next.is_some_and(|next| now < next) {
            return;
        }
        let text = self
            .local
            .drafts
            .get(&id)
            .map_or("", |draft| draft.text.as_str());
        let body = self
            .local
            .shared_drafts
            .get(&id)
            .filter(|base| {
                sync.observed
                    && sync.conflict.is_none()
                    && base.text != text
                    && text.len() <= MAX_BYTES
            })
            .map(|base| json!({"text":text,"expected":base.revision}));
        let reply = if body.is_some() {
            Reply::SharedDraftWrite(id.clone())
        } else {
            Reply::SharedDraftRead(id.clone())
        };
        sync.pending = true;
        if !self.http(
            reply,
            format!("/v1/sessions/{}/draft", api::segment(&id)),
            None,
            body,
        ) {
            self.shared_drafts.sessions.remove(&id);
        }
    }

    pub(super) fn shared_draft_reply(
        &mut self,
        id: String,
        write: bool,
        response: Result<Value, String>,
    ) {
        let sync = self.shared_drafts.sessions.entry(id.clone()).or_default();
        sync.pending = false;
        let remote: Revision = match Self::decode(response) {
            Ok(remote) => remote,
            Err(error) => {
                // Re-read after a failed PATCH before deciding whether to retry or resolve a conflict.
                sync.observed = false;
                if write {
                    if error != "This draft was edited on another client" {
                        sync.error = Some(error);
                    }
                    sync.next = Some(Instant::now());
                } else {
                    sync.next = Some(Instant::now() + Duration::from_secs(4));
                }
                return;
            }
        };
        sync.observed = true;
        sync.error = None;
        let draft = self.local.drafts.get(&id);
        let text = draft.map_or("", |draft| draft.text.as_str());
        let base = self.local.shared_drafts.get(&id);
        let disposition = if write {
            Merge::Keep
        } else {
            merge(base, text, &remote)
        };
        if disposition == Merge::Conflict {
            sync.conflict = Some(remote);
        } else {
            sync.conflict = None;
            if disposition == Merge::Pull {
                self.local.drafts.entry(id.clone()).or_default().text = remote.text.clone();
                self.drafts_dirty = true;
            }
            if base != Some(&remote) {
                self.local.shared_drafts.insert(id, remote);
                self.drafts_dirty = true;
            }
        }
        sync.next = Some(Instant::now() + Duration::from_millis(750));
    }

    pub(super) fn shared_draft_ui(&mut self, ui: &mut Ui, id: &str) {
        let Some(sync) = self.shared_drafts.sessions.get(id) else {
            return;
        };
        let text = self
            .local
            .drafts
            .get(id)
            .map_or("", |draft| draft.text.as_str());
        if text.len() > MAX_BYTES {
            ui.label("Draft saved on this device. Shared drafts support up to 128 KiB of text.");
        }
        if let Some(error) = &sync.error {
            ui.label(format!("Shared draft: {error}"));
        }
        let mut resolution = None;
        if let Some(remote) = &sync.conflict {
            ui.horizontal_wrapped(|ui| {
                ui.label("Shared draft changed on another client.");
                if ui
                    .add_enabled(!sync.pending, egui::Button::new("Keep my draft"))
                    .clicked()
                {
                    resolution = Some(false);
                }
                if ui
                    .add_enabled(!sync.pending, egui::Button::new("Use shared draft"))
                    .clicked()
                {
                    resolution = Some(true);
                }
            });
            egui::CollapsingHeader::new("View shared draft")
                .id_salt(id)
                .show_accessible(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(90.0)
                        .show(ui, |ui| render::text(ui, &remote.text));
                });
        }
        if let Some(use_shared) = resolution
            && let Some(sync) = self.shared_drafts.sessions.get_mut(id)
            && let Some(remote) = sync.conflict.take()
        {
            if use_shared {
                self.local.drafts.entry(id.into()).or_default().text = remote.text.clone();
            }
            self.local.shared_drafts.insert(id.into(), remote);
            self.drafts_dirty = true;
            sync.next = None;
        }
    }
}

use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, RichText, Ui};
use qrcode::{Color, QrCode};
use serde::Deserialize;
use serde_json::{Value, json};

use super::api::{Reply, Request, Worker, segment};

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const INVITE_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct PairingPanel {
    pub(super) open: bool,
    status: Option<RemoteStatus>,
    invite: Option<Invite>,
    approvals: HashMap<String, Approval>,
    pending: Option<(Response, Instant)>,
    next_refresh: Option<Instant>,
    refresh_error: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct RemoteStatus {
    origin: String,
    bind: Option<String>,
    scopes: Vec<String>,
    pairings: Vec<Pairing>,
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Pairing {
    id: String,
    name: String,
    status: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Device {
    id: String,
    name: String,
    scopes: Vec<String>,
    expires_in: u64,
}

struct Invite {
    url: String,
    qr: QrCode,
    expires: Instant,
}

#[derive(Default)]
struct Approval {
    code: String,
    scopes: BTreeSet<String>,
}

impl Approval {
    fn body(&self) -> Option<Value> {
        let exact_code = self.code.len() == 8
            && self
                .code
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F'));
        (exact_code && !self.scopes.is_empty())
            .then(|| json!({"code": self.code, "scopes": self.scopes}))
    }
}

enum Action {
    Refresh,
    Invite,
    Approve(String, Value),
    Deny(String),
    Revoke(String),
    RevokeScope(String, &'static str),
}

enum Response {
    Status,
    Invite,
    Change,
}

impl PairingPanel {
    pub(super) fn show(&mut self, ctx: &egui::Context, worker: &Worker) {
        if !self.open {
            self.clear_closed();
            return;
        }
        let now = Instant::now();
        if self
            .invite
            .as_ref()
            .is_some_and(|invite| now >= invite.expires)
        {
            self.invite = None;
        }
        if let Some(invite) = &self.invite {
            ctx.request_repaint_after(invite.expires.saturating_duration_since(now));
        }

        let mut open = self.open;
        let mut action = None;
        egui::Window::new("Remote pairing")
            .open(&mut open)
            .collapsible(false)
            .default_width(400.0)
            .vscroll(true)
            .show(ctx, |ui| self.contents(ui, &mut action));
        self.open = open;
        if !open {
            self.clear_closed();
            return;
        }
        if self.pending.is_none() {
            if let Some(action) = action {
                self.error = None;
                self.send(worker, action, now);
            } else if self.next_refresh.is_none_or(|next| now >= next) {
                self.next_refresh = Some(now + REFRESH_INTERVAL);
                self.send(worker, Action::Refresh, now);
            }
        }
        if self.pending.is_none()
            && let Some(next) = self.next_refresh
        {
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }

    fn clear_closed(&mut self) {
        *self = Self {
            pending: self.pending.take(),
            ..Self::default()
        };
    }

    fn contents(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(error) = &self.refresh_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let Some(status) = &self.status else {
            if self.pending.is_some() {
                ui.spinner();
            }
            return;
        };

        ui.label(format!("HTTPS origin: {}", status.origin));
        if let Some(bind) = &status.bind {
            ui.label(format!("Proxy loopback listener {bind}"));
        }
        if let Some(invite) = &self.invite {
            paint_qr(ui, &invite.qr);
            if ui.button("Copy one-time URL").clicked() {
                ui.ctx().copy_text(invite.url.clone());
            }
            ui.label("Scan on the phone. The invitation expires after five minutes.");
        }

        let ready = self.pending.is_none();
        if ui
            .add_enabled(ready, egui::Button::new("Create QR invitation"))
            .clicked()
        {
            *action = Some(Action::Invite);
        }
        ui.separator();
        ui.heading("Pairing requests");
        if status.pairings.is_empty() {
            ui.label("No pairing requests");
        }
        for pairing in &status.pairings {
            ui.push_id(("pairing", &pairing.id), |ui| {
                ui.group(|ui| {
                    ui.label(RichText::new(&pairing.name).strong());
                    ui.label(format!(
                        "{} · {} s left",
                        pairing.status, pairing.expires_in
                    ));
                    if pairing.status == "pending" {
                        let approval = self.approvals.entry(pairing.id.clone()).or_default();
                        let label = ui.label("Eight-character code shown on the phone");
                        ui.text_edit_singleline(&mut approval.code)
                            .labelled_by(label.id);
                        ui.label("Device scopes");
                        ui.horizontal_wrapped(|ui| {
                            for scope in &status.scopes {
                                let mut selected = approval.scopes.contains(scope);
                                if ui.checkbox(&mut selected, scope).changed() {
                                    if selected {
                                        approval.scopes.insert(scope.clone());
                                    } else {
                                        approval.scopes.remove(scope);
                                    }
                                }
                            }
                        });
                        let body = approval.body();
                        if ui
                            .add_enabled(ready && body.is_some(), egui::Button::new("Approve"))
                            .clicked()
                            && let Some(body) = body
                        {
                            *action = Some(Action::Approve(pairing.id.clone(), body));
                        }
                    }
                    if ui.add_enabled(ready, egui::Button::new("Deny")).clicked() {
                        *action = Some(Action::Deny(pairing.id.clone()));
                    }
                });
            });
        }

        ui.separator();
        ui.heading("Paired devices");
        if status.devices.is_empty() {
            ui.label("No paired devices");
        }
        for device in &status.devices {
            ui.push_id(("device", &device.id), |ui| {
                ui.group(|ui| {
                    ui.label(RichText::new(&device.name).strong());
                    ui.label(format!(
                        "{} · {} s left",
                        device.scopes.join(", "),
                        device.expires_in
                    ));
                    ui.horizontal_wrapped(|ui| {
                        for (scope, label) in
                            [("terminal", "Revoke terminal"), ("admin", "Revoke admin")]
                        {
                            if device.scopes.iter().any(|granted| granted == scope)
                                && ui.add_enabled(ready, egui::Button::new(label)).clicked()
                            {
                                *action = Some(Action::RevokeScope(device.id.clone(), scope));
                            }
                        }
                        if ui
                            .add_enabled(ready, egui::Button::new("Revoke device"))
                            .clicked()
                        {
                            *action = Some(Action::Revoke(device.id.clone()));
                        }
                    });
                });
            });
        }
    }

    fn send(&mut self, worker: &Worker, action: Action, now: Instant) {
        let (response, method, path, body) = match action {
            Action::Refresh => (Response::Status, "GET", "/v1/remote".into(), None),
            Action::Invite => (Response::Invite, "POST", "/v1/remote/invites".into(), None),
            Action::Approve(id, body) => (
                Response::Change,
                "POST",
                format!("/v1/remote/pairings/{}/approve", segment(&id)),
                Some(body),
            ),
            Action::Deny(id) => (
                Response::Change,
                "POST",
                format!("/v1/remote/pairings/{}/deny", segment(&id)),
                None,
            ),
            Action::Revoke(id) => (
                Response::Change,
                "DELETE",
                format!("/v1/remote/devices/{}", segment(&id)),
                None,
            ),
            Action::RevokeScope(id, scope) => (
                Response::Change,
                "DELETE",
                format!("/v1/remote/devices/{}/scopes/{scope}", segment(&id)),
                None,
            ),
        };
        let request = Request::Http {
            reply: Reply::Remote { method },
            path,
            query: Vec::new(),
            body,
        };
        match worker.send.send(request) {
            Ok(()) => self.pending = Some((response, now)),
            Err(_) => self.error = Some("The host connection worker stopped".into()),
        }
    }

    pub(super) fn on_reply(&mut self, result: Result<Value, String>) {
        let Some((response, started)) = self.pending.take() else {
            return;
        };
        if !self.open {
            return;
        }
        let result = match response {
            Response::Status => {
                self.next_refresh = Some(Instant::now() + REFRESH_INTERVAL);
                self.refresh_error = result.and_then(|value| self.apply_status(value)).err();
                if self.refresh_error.is_some() {
                    self.status = None;
                    self.invite = None;
                    self.approvals.clear();
                }
                return;
            }
            Response::Invite => result.and_then(|value| {
                let url = value["url"]
                    .as_str()
                    .ok_or("Host returned an invalid invitation")?;
                let qr = QrCode::new(url.as_bytes())
                    .map_err(|_| "Could not encode the invitation QR")?;
                self.invite = Some(Invite {
                    url: url.into(),
                    qr,
                    expires: started + INVITE_LIFETIME,
                });
                Ok(())
            }),
            Response::Change => {
                self.next_refresh = None;
                if result.is_ok() {
                    self.status = None;
                }
                result.map(|_| ())
            }
        };
        if let Err(error) = result {
            self.error = Some(error);
        }
    }

    fn apply_status(&mut self, value: Value) -> Result<(), String> {
        let mut status: RemoteStatus =
            serde_json::from_value(value).map_err(|_| "Host returned invalid remote status")?;
        status
            .pairings
            .sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        status
            .devices
            .sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        self.approvals.retain(|id, approval| {
            approval
                .scopes
                .retain(|scope| status.scopes.contains(scope));
            status
                .pairings
                .iter()
                .any(|row| row.id == *id && row.status == "pending")
        });
        self.status = Some(status);
        Ok(())
    }
}

fn paint_qr(ui: &mut Ui, qr: &QrCode) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    let modules = (qr.width() + 8) as f32;
    let step = (220.0 * pixels_per_point / modules).floor().max(1.0) / pixels_per_point;
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(modules * step), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, Color32::WHITE);
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == Color::Dark {
                let min = rect.min + egui::vec2((x + 4) as f32 * step, (y + 4) as f32 * step);
                let module = egui::Rect::from_min_size(min, egui::Vec2::splat(step));
                painter.rect_filled(module, 0.0, Color32::BLACK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_requires_the_phone_code_and_selected_scopes() {
        let mut form = Approval::default();
        assert_eq!(form.body(), None);
        form.code = "12AB34CD".into();
        assert_eq!(form.body(), None);
        form.scopes.insert("view".into());
        form.scopes.insert("terminal".into());
        assert_eq!(
            form.body(),
            Some(json!({"code": "12AB34CD", "scopes": ["terminal", "view"]})),
        );
        for invalid in ["12AB34C", "12AB34CD ", "12AB34CD0", "12AB34CZ", "12ab34cd"] {
            form.code = invalid.into();
            assert_eq!(form.body(), None, "{invalid:?}");
        }
    }
}

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, uri::Authority},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const PAIR_COOKIE: &str = "__Host-omp-pair";
const SESSION_COOKIE: &str = "__Host-omp-remote";
const PAIR_TTL: u64 = 300;
const SESSION_TTL: u64 = 43_200;
const PAIR_LIMIT: usize = 32;
const DEVICE_LIMIT: usize = 64;

type ApiResult = Result<Response, (StatusCode, Json<Value>)>;

#[derive(Clone)]
pub struct Remote {
    origin: String,
    authority: String,
    port: u16,
    state: Arc<Mutex<Access>>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
    View,
    CreateWorkspaces,
    CreateSessions,
    SessionActions,
    Review,
    ReviewWrite,
    Files,
    Admin,
    Terminal,
}

const SCOPES: [Scope; 9] = [
    Scope::View,
    Scope::CreateWorkspaces,
    Scope::CreateSessions,
    Scope::SessionActions,
    Scope::Review,
    Scope::ReviewWrite,
    Scope::Files,
    Scope::Admin,
    Scope::Terminal,
];

#[derive(Default)]
struct Access {
    invites: HashMap<String, Instant>,
    pairings: HashMap<String, Pairing>,
    devices: HashMap<String, Device>,
}

struct Pairing {
    token: String,
    name: String,
    code: String,
    expires: Instant,
    decision: Decision,
}

enum Decision {
    Pending,
    Approved(Vec<Scope>),
    Denied,
}

struct Device {
    id: String,
    name: String,
    scopes: Vec<Scope>,
    expires: Instant,
}

impl Remote {
    pub fn from_env() -> Result<Option<Self>, String> {
        fn setting(name: &str) -> Result<Option<String>, String> {
            match std::env::var(name) {
                Ok(value) => Ok(Some(value)),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(std::env::VarError::NotUnicode(_)) => Err(format!("{name} must be Unicode")),
            }
        }

        match (setting("OMP_REMOTE_ORIGIN")?, setting("OMP_REMOTE_PORT")?) {
            (None, None) => Ok(None),
            (Some(origin), Some(port)) => Self::new(
                &origin,
                port.parse()
                    .map_err(|_| "OMP_REMOTE_PORT must be a port number")?,
            )
            .map(Some),
            _ => {
                Err("Set both OMP_REMOTE_ORIGIN and OMP_REMOTE_PORT to enable remote access".into())
            }
        }
    }

    pub fn new(origin: &str, port: u16) -> Result<Self, String> {
        let invalid = || {
            "OMP_REMOTE_ORIGIN must be a canonical HTTPS origin without a trailing slash".to_owned()
        };
        let authority = origin.strip_prefix("https://").ok_or_else(invalid)?;
        let parsed: Authority = authority.parse().map_err(|_| invalid())?;
        let uri: Uri = origin.parse().map_err(|_| invalid())?;
        let host = parsed.host();
        let valid_host = host.len() <= 253
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            });
        let canonical_authority = match parsed.port_u16() {
            Some(1..=442 | 444..=u16::MAX) => format!("{host}:{}", parsed.port_u16().unwrap()),
            None => host.to_owned(),
            _ => return Err(invalid()),
        };
        if !valid_host
            || authority != canonical_authority
            || uri.authority() != Some(&parsed)
            || uri.query().is_some()
            || uri.path() != "/"
        {
            return Err(invalid());
        }
        if port == 0 {
            return Err("OMP_REMOTE_PORT must be nonzero".into());
        }
        Ok(Self {
            origin: origin.to_owned(),
            authority: authority.to_owned(),
            port,
            state: Arc::new(Mutex::default()),
        })
    }

    pub fn bind_addr(&self) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, self.port).into()
    }

    /// Attach to the dedicated desktop router before applying desktop Bearer authentication.
    pub fn local_routes(&self) -> Router {
        Router::new()
            .route("/v1/remote", get(local_status))
            .route("/v1/remote/invites", post(invite))
            .route("/v1/remote/pairings/{id}/approve", post(approve))
            .route("/v1/remote/pairings/{id}/deny", post(deny))
            .route("/v1/remote/devices/{id}", delete(revoke))
            .route(
                "/v1/remote/devices/{id}/scopes/{scope}",
                delete(revoke_scope),
            )
            .layer(DefaultBodyLimit::max(4096))
            .with_state(self.clone())
    }

    /// Supply the initialized v1 API router before mounting desktop routes or authentication.
    pub fn public_routes(&self, api: Router) -> Router {
        let browser = Router::new()
            .route(
                "/",
                get(|| async {
                    asset(
                        "text/html; charset=utf-8",
                        include_str!("../mobile/index.html"),
                    )
                }),
            )
            .route(
                "/app.css",
                get(|| async {
                    asset("text/css; charset=utf-8", include_str!("../mobile/app.css"))
                }),
            )
            .route(
                "/app.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        include_str!("../mobile/app.js"),
                    )
                }),
            )
            .route(
                "/terminal.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        include_str!("../mobile/terminal.js"),
                    )
                }),
            )
            .route(
                "/vendor/markdown-it.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        concat!(
                            "/*\n",
                            include_str!("../mobile/vendor/markdown-it.LICENSE"),
                            "\n*/\n",
                            include_str!("../mobile/vendor/markdown-it.js")
                        ),
                    )
                }),
            )
            .route(
                "/vendor/xterm.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        concat!(
                            "/*\n",
                            include_str!("../mobile/vendor/xterm.LICENSE"),
                            "\n*/\n",
                            include_str!("../mobile/vendor/xterm.js")
                        ),
                    )
                }),
            )
            .route(
                "/vendor/addon-fit.js",
                get(|| async {
                    asset(
                        "text/javascript; charset=utf-8",
                        concat!(
                            "/*\n",
                            include_str!("../mobile/vendor/addon-fit.LICENSE"),
                            "\n*/\n",
                            include_str!("../mobile/vendor/addon-fit.js")
                        ),
                    )
                }),
            )
            .route(
                "/vendor/xterm.css",
                get(|| async {
                    asset(
                        "text/css; charset=utf-8",
                        include_str!("../mobile/vendor/xterm.css"),
                    )
                }),
            )
            .route("/v1/remote/me", get(me).delete(sign_out))
            .route(
                "/v1/remote/pairing",
                get(pairing_status).post(start_pairing),
            )
            .route("/v1/remote/pairing/claim", post(claim))
            .layer(DefaultBodyLimit::max(4096))
            .with_state(self.clone());

        api.layer(middleware::from_fn_with_state(self.clone(), authorize_api))
            .merge(browser)
            .fallback(|| async { error(StatusCode::NOT_FOUND, "Remote route not found") })
            .layer(middleware::from_fn_with_state(
                self.clone(),
                public_boundary,
            ))
    }

    fn access(&self) -> MutexGuard<'_, Access> {
        let mut access = self.state.lock().expect("remote access mutex");
        let now = Instant::now();
        access.invites.retain(|_, expires| *expires > now);
        access.pairings.retain(|_, pairing| pairing.expires > now);
        access.devices.retain(|_, device| device.expires > now);
        access
    }

    /// Validate a browser session against one of the supported API method/path pairs.
    fn authorize(
        &self,
        headers: &HeaderMap,
        method: &Method,
        path: &str,
    ) -> Result<RemoteTerminalAccess, StatusCode> {
        let scope = api_scope(method, path).ok_or(StatusCode::NOT_FOUND)?;
        let access = self.access();
        let device = cookie(headers, SESSION_COOKIE)
            .and_then(|token| access.devices.get(token))
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let extra = match (method, path) {
            (&Method::POST, "/v1/terminals/resume") => Some(Scope::SessionActions),
            (&Method::POST, "/v1/terminals/provider-login") => Some(Scope::Admin),
            (&Method::POST, "/v1/engine/path" | "/v1/shutdown") => Some(Scope::Terminal),
            _ => None,
        };
        if !device.scopes.contains(&scope)
            || extra.is_some_and(|required| !device.scopes.contains(&required))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(RemoteTerminalAccess {
            admin: device.scopes.contains(&Scope::Admin),
        })
    }
}

fn api_scope(method: &Method, path: &str) -> Option<Scope> {
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        (&Method::GET, ["v1", "hello" | "workspaces" | "sessions" | "environments"])
        | (&Method::GET, ["v1", "sessions", _, "events"])
        | (&Method::POST, ["v1", "sessions", _, "history-page" | "saved-history"])
        | (&Method::GET, ["v1", "workspaces", _, "roots", _, "sessions"]) => Some(Scope::View),
        (&Method::POST, ["v1", "workspaces"]) | (&Method::PATCH, ["v1", "workspaces", _]) => {
            Some(Scope::CreateWorkspaces)
        }
        (&Method::POST, ["v1", "sessions"]) => Some(Scope::CreateSessions),
        (&Method::PATCH, ["v1", "sessions", _])
        | (&Method::GET | &Method::PATCH, ["v1", "sessions", _, "draft"])
        | (&Method::POST, ["v1", "sessions", _, "actions" | "detach" | "export"]) => {
            Some(Scope::SessionActions)
        }
        (&Method::GET, ["v1", "engine"])
        | (&Method::GET, ["v1", "engine", "releases" | "change"])
        | (&Method::POST, ["v1", "workspaces", _, "roots", _, "editor"])
        | (
            &Method::POST,
            [
                "v1",
                "engine",
                "install" | "rollback" | "path" | "bun-update",
            ],
        )
        | (&Method::POST, ["v1", "shutdown"]) => Some(Scope::Admin),
        (&Method::GET, ["v1", "workspaces", _, "roots", _, "management"])
        | (
            &Method::POST,
            [
                "v1",
                "workspaces",
                _,
                "roots",
                _,
                "management",
                "config" | "resource" | "plugin",
            ],
        ) => Some(Scope::Admin),
        (&Method::GET | &Method::POST | &Method::DELETE, ["v1", "providers"])
        | (&Method::GET | &Method::POST | &Method::DELETE, ["v1", "providers", "custom"])
        | (&Method::POST, ["v1", "providers", "check" | "accounts"]) => Some(Scope::Admin),
        (&Method::GET | &Method::POST, ["v1", "terminals"])
        | (&Method::POST, ["v1", "terminals", "resume" | "provider-login"])
        | (&Method::GET | &Method::DELETE, ["v1", "terminals", _])
        | (&Method::POST, ["v1", "terminals", _, "input" | "resize" | "terminate"]) => {
            Some(Scope::Terminal)
        }
        (&Method::GET, ["v1", "worktrees"])
        | (&Method::GET, ["v1", "workspaces", _, "roots", _, "review"])
        | (&Method::GET, ["v1", "workspaces", _, "roots", _, "review", "file"]) => {
            Some(Scope::Review)
        }
        (&Method::POST, ["v1", "worktrees", _, "cleanup"])
        | (&Method::POST, ["v1", "workspaces", _, "roots", _, "review" | "worktrees"]) => {
            Some(Scope::ReviewWrite)
        }
        (&Method::GET, ["v1", "workspaces", _, "roots", _, "files" | "search"]) => {
            Some(Scope::Files)
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RemoteTerminalAccess {
    pub(crate) admin: bool,
}

async fn authorize_api(State(remote): State<Remote>, mut request: Request, next: Next) -> Response {
    match remote.authorize(request.headers(), request.method(), request.uri().path()) {
        Ok(access) => {
            request.extensions_mut().insert(access);
            next.run(request).await
        }
        Err(StatusCode::UNAUTHORIZED) => {
            error(StatusCode::UNAUTHORIZED, "Pair this browser to continue").into_response()
        }
        Err(StatusCode::FORBIDDEN) => error(
            StatusCode::FORBIDDEN,
            "This device lacks the required scope",
        )
        .into_response(),
        Err(status) => error(status, "Remote API route not found").into_response(),
    }
}

async fn public_boundary(State(remote): State<Remote>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| request.uri().authority().map(Authority::as_str));
    let origin = headers.get(header::ORIGIN);
    let write = !matches!(*request.method(), Method::GET | Method::HEAD);
    let wrong_origin = origin.map_or(write, |value| value.as_bytes() != remote.origin.as_bytes());
    let landing = !write && request.uri().path() == "/";
    let cross_site = !landing
        && headers
            .get("sec-fetch-site")
            .is_some_and(|value| value != "same-origin" && value != "none");
    let https = headers
        .get("x-forwarded-proto")
        .is_some_and(|value| value == "https");
    let mut response = if host != Some(remote.authority.as_str())
        || !https
        || wrong_origin
        || cross_site
        || headers.contains_key(header::UPGRADE)
    {
        error(
            StatusCode::FORBIDDEN,
            "Request must come from the configured HTTPS origin",
        )
        .into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
            // xterm's DOM renderer generates styles based on measured cell dimensions.
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
    ));
    response
}

fn asset(content_type: &'static str, contents: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], contents).into_response()
}

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error": message.into()})))
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .filter_map(|(key, value)| (key == name).then_some(value));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

fn set_cookie(response: &mut Response, name: &str, token: &str, seconds: u64) {
    let value =
        format!("{name}={token}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite=Strict");
    response
        .headers_mut()
        .append(header::SET_COOKIE, HeaderValue::from_str(&value).unwrap());
}

fn pairing_id<'a>(access: &'a Access, headers: &HeaderMap) -> Option<&'a str> {
    let token = cookie(headers, PAIR_COOKIE)?;
    access
        .pairings
        .iter()
        .find(|(_, pairing)| bool::from(pairing.token.as_bytes().ct_eq(token.as_bytes())))
        .map(|(id, _)| id.as_str())
}

fn random_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn seconds_left(expires: Instant) -> u64 {
    expires.saturating_duration_since(Instant::now()).as_secs()
}

fn decision_name(decision: &Decision) -> &'static str {
    match decision {
        Decision::Pending => "pending",
        Decision::Approved(_) => "approved",
        Decision::Denied => "denied",
    }
}

fn pairing_view(id: &str, pairing: &Pairing) -> Value {
    json!({
        "id": id, "name": pairing.name, "code": pairing.code,
        "status": decision_name(&pairing.decision), "expires_in": seconds_left(pairing.expires),
    })
}

fn device_view(device: &Device) -> Value {
    json!({
        "id": device.id, "name": device.name, "scopes": device.scopes,
        "expires_in": seconds_left(device.expires),
    })
}

async fn local_status(State(remote): State<Remote>) -> Response {
    let access = remote.access();
    let pairings: Vec<_> = access
        .pairings
        .iter()
        .filter(|(_, pairing)| !matches!(pairing.decision, Decision::Denied))
        .map(|(id, pairing)| {
            json!({
                "id": id, "name": pairing.name, "status": decision_name(&pairing.decision),
                "expires_in": seconds_left(pairing.expires),
            })
        })
        .collect();
    let devices: Vec<_> = access.devices.values().map(device_view).collect();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"origin": remote.origin, "bind": remote.bind_addr().to_string(), "scopes": SCOPES, "pairings": pairings, "devices": devices})),
    ).into_response()
}

async fn invite(State(remote): State<Remote>) -> ApiResult {
    let mut access = remote.access();
    if access.invites.len() >= PAIR_LIMIT {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many live invitations. Try again after they expire",
        ));
    }
    let challenge = random_token();
    let url = format!("{}/#pair={challenge}", remote.origin);
    access
        .invites
        .insert(challenge, Instant::now() + Duration::from_secs(PAIR_TTL));
    Ok((
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"url": url})),
    )
        .into_response())
}

#[derive(Deserialize)]
struct Approval {
    code: String,
    scopes: Vec<Scope>,
}

async fn approve(
    State(remote): State<Remote>,
    Path(id): Path<String>,
    body: Result<Json<Approval>, JsonRejection>,
) -> ApiResult {
    let Json(approval) = body.map_err(|e| error(e.status(), e.body_text()))?;
    if approval.scopes.is_empty()
        || approval.scopes.len() > SCOPES.len()
        || approval
            .scopes
            .iter()
            .enumerate()
            .any(|(index, scope)| approval.scopes[..index].contains(scope))
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Choose at least one scope without duplicates",
        ));
    }
    let mut access = remote.access();
    let pairing = access.pairings.get_mut(&id).ok_or_else(pairing_missing)?;
    if !matches!(pairing.decision, Decision::Pending) {
        return Err(error(StatusCode::CONFLICT, "Pairing was already decided"));
    }
    if !bool::from(
        pairing
            .code
            .as_bytes()
            .ct_eq(approval.code.trim().to_ascii_uppercase().as_bytes()),
    ) {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Verification code does not match",
        ));
    }
    pairing.decision = Decision::Approved(approval.scopes);
    Ok(Json(json!({"status": "approved"})).into_response())
}

async fn deny(State(remote): State<Remote>, Path(id): Path<String>) -> ApiResult {
    let mut access = remote.access();
    let pairing = access.pairings.get_mut(&id).ok_or_else(pairing_missing)?;
    pairing.decision = Decision::Denied;
    Ok(Json(json!({"status": "denied"})).into_response())
}

async fn revoke(State(remote): State<Remote>, Path(id): Path<String>) -> ApiResult {
    let mut access = remote.access();
    let before = access.devices.len();
    access.devices.retain(|_, device| device.id != id);
    if before == access.devices.len() {
        return Err(error(StatusCode::NOT_FOUND, "Device is expired or revoked"));
    }
    Ok(Json(json!({"status": "revoked"})).into_response())
}

async fn revoke_scope(
    State(remote): State<Remote>,
    Path((id, scope)): Path<(String, Scope)>,
) -> ApiResult {
    let mut access = remote.access();
    let device = access
        .devices
        .values_mut()
        .find(|device| device.id == id)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Device is expired or revoked"))?;
    device.scopes.retain(|granted| *granted != scope);
    Ok(Json(device_view(device)).into_response())
}

#[derive(Deserialize)]
struct PairRequest {
    name: String,
    challenge: Option<String>,
}

async fn start_pairing(
    State(remote): State<Remote>,
    headers: HeaderMap,
    body: Result<Json<PairRequest>, JsonRejection>,
) -> ApiResult {
    let Json(body) = body.map_err(|e| error(e.status(), e.body_text()))?;
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Enter a device name of 1 to 64 characters",
        ));
    }
    let mut access = remote.access();
    let existing = pairing_id(&access, &headers).map(str::to_owned);
    if let Some(id) = existing.as_deref() {
        let pairing = &access.pairings[id];
        if body.challenge.is_none() && !matches!(pairing.decision, Decision::Denied) {
            return Ok(Json(pairing_view(id, pairing)).into_response());
        }
    }
    if existing.is_none() && access.pairings.len() >= PAIR_LIMIT {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many pairing requests. Try again after they expire",
        ));
    }
    if let Some(challenge) = body.challenge
        && access.invites.remove(&challenge).is_none()
    {
        return Err(error(
            StatusCode::GONE,
            "Pairing invitation expired or was already used",
        ));
    }
    if let Some(id) = existing {
        access.pairings.remove(&id);
    }
    let id = Uuid::new_v4().to_string();
    let pairing = Pairing {
        token: random_token(),
        name: name.to_owned(),
        code: Uuid::new_v4().simple().to_string()[..8].to_ascii_uppercase(),
        expires: Instant::now() + Duration::from_secs(PAIR_TTL),
        decision: Decision::Pending,
    };
    let mut response = (StatusCode::CREATED, Json(pairing_view(&id, &pairing))).into_response();
    set_cookie(&mut response, PAIR_COOKIE, &pairing.token, PAIR_TTL);
    access.pairings.insert(id, pairing);
    Ok(response)
}

fn pairing_missing() -> (StatusCode, Json<Value>) {
    error(StatusCode::NOT_FOUND, "Pairing is missing or expired")
}

async fn pairing_status(State(remote): State<Remote>, headers: HeaderMap) -> ApiResult {
    let access = remote.access();
    let id = pairing_id(&access, &headers).ok_or_else(pairing_missing)?;
    Ok(Json(pairing_view(id, &access.pairings[id])).into_response())
}

async fn claim(State(remote): State<Remote>, headers: HeaderMap) -> ApiResult {
    let mut access = remote.access();
    let id = pairing_id(&access, &headers)
        .ok_or_else(pairing_missing)?
        .to_owned();
    match access.pairings[&id].decision {
        Decision::Pending => {
            return Err(error(StatusCode::CONFLICT, "Waiting for desktop approval"));
        }
        Decision::Denied => {
            return Err(error(StatusCode::FORBIDDEN, "Desktop denied this pairing"));
        }
        Decision::Approved(_) => {}
    }
    if access.devices.len() >= DEVICE_LIMIT {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Revoke an existing device before pairing another",
        ));
    }
    let pairing = access.pairings.remove(&id).expect("pairing is locked");
    let Decision::Approved(scopes) = pairing.decision else {
        unreachable!()
    };
    let device = Device {
        id,
        name: pairing.name,
        scopes,
        expires: Instant::now() + Duration::from_secs(SESSION_TTL),
    };
    let token = random_token();
    let mut response = Json(device_view(&device)).into_response();
    set_cookie(&mut response, SESSION_COOKIE, &token, SESSION_TTL);
    set_cookie(&mut response, PAIR_COOKIE, "", 0);
    if let Some(previous) = cookie(&headers, SESSION_COOKIE) {
        access.devices.remove(previous);
    }
    access.devices.insert(token, device);
    Ok(response)
}

async fn me(State(remote): State<Remote>, headers: HeaderMap) -> ApiResult {
    let access = remote.access();
    let device = cookie(&headers, SESSION_COOKIE)
        .and_then(|token| access.devices.get(token))
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Pair this browser to continue"))?;
    Ok(Json(device_view(device)).into_response())
}

async fn sign_out(State(remote): State<Remote>, headers: HeaderMap) -> Response {
    if let Some(token) = cookie(&headers, SESSION_COOKIE) {
        remote.access().devices.remove(token);
    }
    let mut response = Json(json!({"status": "signed_out"})).into_response();
    set_cookie(&mut response, SESSION_COOKIE, "", 0);
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    const ORIGIN: &str = "https://omp.example.ts.net";

    #[test]
    fn engine_management_and_detach_use_distinct_scopes() {
        assert_eq!(
            api_scope(&Method::GET, "/v1/environments"),
            Some(Scope::View)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/sessions/test/history-page"),
            Some(Scope::View)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/sessions/test/actions"),
            Some(Scope::SessionActions)
        );
        assert_eq!(api_scope(&Method::GET, "/v1/engine"), Some(Scope::Admin));
        assert_eq!(
            api_scope(&Method::GET, "/v1/engine/change"),
            Some(Scope::Admin)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/engine/install"),
            Some(Scope::Admin)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/engine/bun-update"),
            Some(Scope::Admin)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/engine/rollback"),
            Some(Scope::Admin)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/sessions/test/detach"),
            Some(Scope::SessionActions)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/engine/path"),
            Some(Scope::Admin)
        );
        assert_eq!(api_scope(&Method::POST, "/v1/shutdown"), Some(Scope::Admin));
        assert_eq!(api_scope(&Method::GET, "/v1/providers"), Some(Scope::Admin));
        assert_eq!(
            api_scope(&Method::DELETE, "/v1/providers/custom"),
            Some(Scope::Admin)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/terminals/test/resize"),
            Some(Scope::Terminal)
        );
        assert_eq!(
            api_scope(&Method::GET, "/v1/terminals/test"),
            Some(Scope::Terminal)
        );
        assert_eq!(
            api_scope(&Method::POST, "/v1/workspaces/w/roots/r/review"),
            Some(Scope::ReviewWrite)
        );
        assert_eq!(
            api_scope(&Method::GET, "/v1/workspaces/w/roots/r/review"),
            Some(Scope::Review)
        );
    }

    #[test]
    fn validates_the_exact_https_origin() {
        assert_eq!(
            Remote::new(ORIGIN, 31844).unwrap().bind_addr().to_string(),
            "127.0.0.1:31844"
        );
        for origin in [
            "http://omp.example.ts.net",
            "https://omp.example.ts.net/",
            "https://omp.example.ts.net:443",
            "https://omp.example.ts.net/v1",
            "https://omp.example.ts.net?x=1",
            "https://omp.example.ts.net#fragment",
            "https://user@omp.example.ts.net",
            "https://OMP.example.ts.net",
        ] {
            assert!(Remote::new(origin, 31844).is_err(), "{origin}");
        }
    }

    async fn call(
        router: &Router,
        method: &str,
        path: &str,
        origin: &str,
        cookie: &str,
        body: Value,
    ) -> (StatusCode, HeaderMap, Value) {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::HOST, "omp.example.ts.net")
                    .header("x-forwarded-proto", "https")
                    .header(header::ORIGIN, origin)
                    .header(header::COOKIE, cookie)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 1_000_000).await.unwrap();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (parts.status, parts.headers, body)
    }

    #[tokio::test]
    async fn approval_grants_only_selected_routes_until_revoked() {
        let remote = Remote::new(ORIGIN, 31844).unwrap();
        let local = remote.local_routes();
        let public = remote.public_routes(
            Router::new()
                .route("/v1/hello", get(|| async { Json(json!({"version": 1})) }))
                .route("/v1/engine", get(|| async { StatusCode::OK }))
                .route("/v1/providers/accounts", post(|| async { StatusCode::OK }))
                .route("/v1/terminals", get(|| async { StatusCode::OK }))
                .route("/v1/terminals/resume", post(|| async { StatusCode::OK }))
                .route(
                    "/v1/terminals/provider-login",
                    post(|| async { StatusCode::OK }),
                )
                .route("/v1/sessions", post(|| async { StatusCode::CREATED }))
                .route("/v1/private", get(|| async { StatusCode::OK })),
        );
        let (status, _, _) = call(&public, "GET", "/v1/hello", ORIGIN, "", Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, _, _) = call(
            &public,
            "POST",
            "/v1/remote/pairing",
            "https://other.example.ts.net",
            "",
            json!({"name":"Synthetic phone"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, headers, pairing) = call(
            &public,
            "POST",
            "/v1/remote/pairing",
            ORIGIN,
            "",
            json!({"name":"Synthetic phone"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let cookie = headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let claim = "/v1/remote/pairing/claim";
        let (status, _, _) = call(&public, "POST", claim, ORIGIN, cookie, Value::Null).await;
        assert_eq!(status, StatusCode::CONFLICT);

        let id = pairing["id"].as_str().unwrap();
        let approval = format!("/v1/remote/pairings/{id}/approve");
        let (status, _, _) = call(
            &public,
            "POST",
            &approval,
            ORIGIN,
            cookie,
            json!({"code":pairing["code"],"scopes":["view"]}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) = call(
            &local,
            "POST",
            &approval,
            ORIGIN,
            "",
            json!({"code":"wrong","scopes":["view"]}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call(
            &local,
            "POST",
            &approval,
            ORIGIN,
            "",
            json!({"code":pairing["code"],"scopes":["view","admin","terminal"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&public, "POST", claim, ORIGIN, "", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, headers, device) =
            call(&public, "POST", claim, ORIGIN, cookie, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let session = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(session.contains("Secure; HttpOnly; SameSite=Strict"));
        let session = session.split(';').next().unwrap();
        let (status, _, _) = call(&public, "POST", claim, ORIGIN, cookie, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        for (method, path, expected) in [
            ("GET", "/v1/hello", StatusCode::OK),
            ("GET", "/v1/engine", StatusCode::OK),
            ("GET", "/v1/terminals", StatusCode::OK),
            ("POST", "/v1/terminals/resume", StatusCode::FORBIDDEN),
            ("POST", "/v1/terminals/provider-login", StatusCode::OK),
            ("POST", "/v1/providers/accounts", StatusCode::OK),
            ("POST", "/v1/sessions", StatusCode::FORBIDDEN),
            ("GET", "/v1/private", StatusCode::NOT_FOUND),
        ] {
            let (status, _, _) = call(&public, method, path, ORIGIN, session, Value::Null).await;
            assert_eq!(status, expected);
        }
        let device_path = format!("/v1/remote/devices/{}", device["id"].as_str().unwrap());
        for (scope, path) in [("admin", "/v1/engine"), ("terminal", "/v1/terminals")] {
            let revoke_path = format!("{device_path}/scopes/{scope}");
            let (status, _, _) = call(
                &public,
                "DELETE",
                &revoke_path,
                ORIGIN,
                session,
                Value::Null,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            let (status, _, _) =
                call(&local, "DELETE", &revoke_path, ORIGIN, "", Value::Null).await;
            assert_eq!(status, StatusCode::OK);
            let (status, _, _) = call(&public, "GET", path, ORIGIN, session, Value::Null).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let (status, _, _) = call(
                &public,
                "POST",
                "/v1/terminals/provider-login",
                ORIGIN,
                session,
                Value::Null,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            let (status, _, _) = call(
                &public,
                "POST",
                "/v1/providers/accounts",
                ORIGIN,
                session,
                Value::Null,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }
        let (status, _, _) = call(&public, "GET", "/v1/hello", ORIGIN, session, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&local, "DELETE", &device_path, ORIGIN, "", Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&public, "GET", "/v1/hello", ORIGIN, session, Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn desktop_invite_is_fragment_only_single_use_and_requires_approval() {
        let remote = Remote::new(ORIGIN, 31844).unwrap();
        let local = remote.local_routes();
        let public = remote.public_routes(Router::new());
        let invite_path = "/v1/remote/invites";
        let start = "/v1/remote/pairing";
        let (status, _, _) = call(&public, "POST", invite_path, ORIGIN, "", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, invitation) =
            call(&local, "POST", invite_path, ORIGIN, "", Value::Null).await;
        assert_eq!(status, StatusCode::CREATED);
        let url = invitation["url"].as_str().unwrap();
        let challenge = url.strip_prefix(&format!("{ORIGIN}/#pair=")).unwrap();
        assert_eq!(challenge.len(), 64);
        let payload = json!({"name": "Synthetic QR phone", "challenge": challenge});
        let (first, second) = tokio::join!(
            call(&public, "POST", start, ORIGIN, "", payload.clone()),
            call(&public, "POST", start, ORIGIN, "", payload),
        );
        let (successful, rejected) = if first.0 == StatusCode::CREATED {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(successful.0, StatusCode::CREATED);
        assert_eq!(rejected.0, StatusCode::GONE);
        let cookie = successful.1[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let (status, _, _) = call(
            &public,
            "POST",
            "/v1/remote/pairing/claim",
            ORIGIN,
            cookie,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (_, _, invitation) = call(&local, "POST", invite_path, ORIGIN, "", Value::Null).await;
        let challenge = invitation["url"]
            .as_str()
            .unwrap()
            .split_once("#pair=")
            .unwrap()
            .1;
        remote
            .access()
            .invites
            .insert(challenge.into(), Instant::now() - Duration::from_secs(1));
        let (status, _, _) = call(
            &public,
            "POST",
            start,
            ORIGIN,
            "",
            json!({"name":"Expired QR","challenge":challenge}),
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
    }
}

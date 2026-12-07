use super::*;
use crate::management::valid_mcp_server_name;
use base64::Engine as _;

pub(super) struct Fork {
    request: String,
    original: String,
    switched: bool,
}

pub(super) struct McpAuth {
    request: String,
    url: Option<String>,
}

pub(super) struct McpCheck {
    request: String,
    server: String,
    result: Option<Value>,
}

fn safe_mcp_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
}

fn mcp_result(server: &str, output: &str) -> Option<Value> {
    let mut lines = output.lines();
    let heading = lines.next()?;
    if let Some(count) = heading
        .strip_prefix(&format!("Server \"{server}\" connected ("))
        .and_then(|tail| tail.strip_suffix(" tools)."))
        .and_then(|count| count.parse::<u64>().ok())
    {
        let tools: Vec<_> = lines
            .filter_map(|line| {
                line.strip_prefix("  - ")
                    .filter(|name| safe_mcp_tool_name(name))
            })
            .take(50)
            .collect();
        return Some(json!({"status":"connected","tool_count":count,"tools":tools}));
    }
    if heading == format!("Server \"{server}\" not found. Run /mcp list to see configured servers.")
    {
        return Some(json!({"status":"not_found"}));
    }
    // OMP's error can include the configured endpoint, environment, or server diagnostics.
    if let Some(reason) = heading.strip_prefix(&format!("Connection to \"{server}\" failed: ")) {
        let status = if reason.starts_with("HTTP 401:") {
            "authentication_failed"
        } else {
            "connection_failed"
        };
        return Some(json!({"status":status}));
    }
    None
}

#[test]
fn mcp_result_only_exposes_recognized_status_and_tool_names() {
    let failure = "Connection to \"echo\" failed: https://example.invalid/?token=fixture-secret";
    assert_eq!(
        mcp_result("echo", failure),
        Some(json!({"status":"connection_failed"}))
    );
    assert_eq!(mcp_result("other", failure), None);
    let unauthorized =
        "Connection to \"echo\" failed: HTTP 401: [WWW-Authenticate: Bearer fixture-secret]";
    assert_eq!(
        mcp_result("echo", unauthorized),
        Some(json!({"status":"authentication_failed"}))
    );
    assert_eq!(
        mcp_result(
            "echo",
            "Connection to \"echo\" failed: invalid endpoint mentioned HTTP 401"
        ),
        Some(json!({"status":"connection_failed"}))
    );
    let success = "Server \"echo\" connected (2 tools).\n  - fixture_echo\n  - https://example.invalid/?token=fixture-secret";
    assert_eq!(
        mcp_result("echo", success),
        Some(json!({"status":"connected","tool_count":2,"tools":["fixture_echo"]}))
    );
    assert!(!safe_mcp_tool_name("echo\n/exit"));
    assert!(safe_mcp_tool_name("fixture:echo"));
}

pub(super) fn context_paths(host: &Host, session: &store::Session) -> Result<Vec<PathBuf>> {
    session
        .context_ids
        .iter()
        .map(|id| {
            let root = store::root(&host.db, &session.workspace_id, id)?;
            if root.environment != session.environment {
                return Err(ApiError::conflict("The context root environment changed"));
            }
            if let Some(target) = root.wsl()? {
                Ok(PathBuf::from(target.real_directory()?))
            } else {
                Ok(workspace::canonical_dir(&root.path)?)
            }
        })
        .collect()
}

pub(super) fn verify_free(command: std::process::Command, omp_id: &str) -> Result<()> {
    let output = history::probe(command, &["session", "lease", "--json", "--", omp_id])
        .map_err(|_| ApiError::conflict("OMP could not verify ownership of this session"))?;
    let lease: Value = serde_json::from_slice(&output)
        .map_err(|_| ApiError::conflict("OMP could not verify ownership of this session"))?;
    if ["held", "unknown"].iter().any(|key| {
        lease[key]
            .as_array()
            .is_none_or(|ids| ids.iter().any(|id| id == omp_id))
    }) {
        return Err(ApiError::conflict(
            "Another OMP process owns this session or its lease status is unknown",
        ));
    }
    Ok(())
}

pub(super) fn require_execution(session: &store::Session) -> Result<()> {
    let message = match session.execution_block.as_deref() {
        None => return Ok(()),
        Some("environment_unavailable") => "WSL sessions are unavailable in this build",
        Some("root_removed") => "The session's execution root was removed from its workspace",
        Some("root_relocated") => {
            "The session's execution root moved. Start a new session in the registered checkout or restore the original root"
        }
        Some("context_changed") => {
            "A context root moved or was removed. Restore its original registration or start a new session"
        }
        Some(_) => "The session's execution target is unavailable",
    };
    Err(ApiError::conflict(message))
}

pub(super) fn ensure_live(app: &App, host: &mut Host, session: &store::Session) -> Result<()> {
    if host.live.contains_key(&session.id) {
        return Ok(());
    }
    require_execution(session)?;
    if host.live.len() >= MAX_LIVE {
        return Err(ApiError::conflict(
            "Detach an idle session before opening another engine",
        ));
    }
    let root = store::root(&host.db, &session.workspace_id, &session.root_id)?;
    host.require_omp_available(&root.environment)?;
    let wsl = root.wsl()?;
    let wsl_executable = wsl
        .as_ref()
        .map(|target| {
            let selection = engines::wsl_selection(&host.db, &root)?;
            engines::probe_wsl_selection(target, &selection)
        })
        .transpose()?;
    let native_executable = if wsl.is_none() {
        Some(host.engine.native_launch_path()?.to_path_buf())
    } else {
        None
    };
    let command = || -> Result<std::process::Command> {
        if let Some((target, executable)) = wsl.as_ref().zip(wsl_executable.as_deref()) {
            return Ok(target.command(executable)?);
        }
        let path = native_executable
            .as_deref()
            .ok_or_else(|| ApiError::conflict("OMP is unavailable"))?;
        history::native_program(path, &root.path)
    };
    let contexts = context_paths(host, session)?;
    let resume = session
        .omp_file
        .as_deref()
        .map(|file| validate_resume(file, &root))
        .transpose()?;
    if let Some((file, omp_id)) = &resume {
        terminals::require_unbound(app, &session.id)?;
        // OMP can report a busy canonical session itself. This catches duplicate GUI attachment first.
        let other: bool = host.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM session WHERE omp_environment=?3 AND id!=?2
              AND (omp_file=?1 OR (?3='windows' AND lower(omp_file)=lower(?1))))",
            params![file, session.id, session.environment],
            |row| row.get(0),
        )?;
        if other {
            return Err(ApiError::conflict(
                "This OMP history is already associated with a GUI session",
            ));
        }
        verify_free(command()?, omp_id)?;
    }

    let generation = Uuid::new_v4();
    let weak = Arc::downgrade(&app.host);
    let program = command()?;
    let mut engine = Engine::spawn_target(
        program,
        resume.as_ref().map(|(path, _)| path.as_str()),
        &contexts,
        session.model.as_deref(),
        |path| {
            wsl.as_ref().map_or_else(
                || Ok(path.to_path_buf()),
                |target| target.translate_windows_path(path),
            )
        },
        move |event| {
            if let Some(host) = weak.upgrade()
                && let Ok(mut host) = host.lock()
                && let Some(id) = host
                    .live
                    .iter()
                    .find_map(|(id, live)| (live.generation == generation).then(|| id.clone()))
            {
                receive(&mut host, &id, generation, event);
            }
        },
    )?;
    engine.send(&json!({"type":"set_ask_dialog","id":"host:enable-ask","enabled":true}))?;
    engine.send(&json!({"type":"get_state","id":"host:initial-state"}))?;
    if resume.is_some() {
        engine.send(&json!({"type":"get_messages_page","id":"host:history","limit":128}))?;
    }
    host.live.insert(
        session.id.clone(),
        Live {
            engine,
            generation,
            pending: HashMap::new(),
            prompts: HashSet::new(),
            pending_resume: None,
            settled: false,
            started_from: session.status.clone(),
            ready: false,
            environment: session.environment.clone(),
            fork: None,
            mcp_check: None,
            supports_mcp_lifecycle: false,
            mcp_lifecycle: None,
            supports_mcp_oauth: false,
            supports_goal_editing: false,
            supports_guided_goal: false,
            supports_loop: false,
            supports_plan_mode: false,
            supports_vibe_mode: false,
            supports_session_delete: false,
            saved_session_id: None,
            supports_session_diagnostics: false,
            supports_mcp_unauth: false,
            supports_resource_reload: false,
            resources_stale: false,
            reloading_resources: false,
            mcp_auth: None,
            extension_presentation: Default::default(),
            view_history: None,
        },
    );
    store::status(&host.db, &session.id, "starting")?;
    Ok(())
}

fn publish(host: &mut Host, id: &str, event: Value) {
    host.journal.entry(id.into()).or_default().push(event);
}

const RESOURCE_RELOAD_ID: &str = "host:reload-resources";

pub(super) fn resources_changed(app: &App, cwd: &FsPath, scope: crate::management::Scope) {
    let Ok(mut host) = app.lock() else { return };
    if host.stopping {
        return;
    }
    let Host { db, live, .. } = &mut *host;
    for (id, engine) in live {
        if engine.environment == "windows"
            && (scope == crate::management::Scope::User
                || store::session(db, id)
                    .is_ok_and(|session| FsPath::new(&session.cwd).starts_with(cwd)))
        {
            engine.resources_stale = true;
            reload_resources(engine);
        }
    }
}

fn reload_resources(live: &mut Live) {
    if live.supports_resource_reload
        && live.resources_stale
        && !live.reloading_resources
        && live.ready
        && live.is_settled()
        && live.pending.is_empty()
        && live.prompts.is_empty()
        && live.fork.is_none()
        && live
            .engine
            .send(&json!({"type":"reload_resources","id":RESOURCE_RELOAD_ID}))
            .is_ok()
    {
        live.resources_stale = false;
        live.reloading_resources = true;
    }
}

fn receive(host: &mut Host, id: &str, generation: Uuid, event: EngineEvent) {
    let Some(live) = host
        .live
        .get_mut(id)
        .filter(|live| live.generation == generation)
    else {
        return;
    };
    let mut frame = match event {
        EngineEvent::Frame(frame) => frame,
        EngineEvent::Exited => {
            let status = if live.is_settled() {
                "engine-exited"
            } else if !live.ready && live.started_from != "interrupted" {
                "startup-error"
            } else {
                "interrupted"
            };
            host.live.remove(id);
            let _ = store::record_engine_exit(&host.db, id, status);
            let message = if status == "startup-error" {
                "OMP exited before ready. Configure an available model or inspect the selected environment in the separate OMP terminal."
            } else {
                "The OMP process exited."
            };
            publish(
                host,
                id,
                json!({"type":"host_engine_exit","status":status,"message":message}),
            );
            return;
        }
        EngineEvent::ProtocolError(_) => {
            publish(
                host,
                id,
                json!({"type":"host_protocol_error","message":"OMP emitted an unreadable protocol frame"}),
            );
            return;
        }
    };
    if frame["id"] == "host:history"
        && frame["command"] == "get_messages_page"
        && frame["success"] == true
        && frame["data"]["nextCursor"].is_null()
    {
        // Preserve the existing complete-history event when the saved session fits in one page.
        frame["command"] = json!("get_messages");
    }
    let kind = frame["type"].as_str().unwrap_or_default();
    let frame_id = frame["id"].as_str().unwrap_or_default();
    if kind == "response"
        && frame["command"] == "get_messages_page"
        && live
            .view_history
            .as_ref()
            .is_some_and(|(request, _)| request == frame_id)
    {
        live.view_history = None;
    }
    if kind == "mcp_auth_url" {
        if let Some(auth) = live
            .mcp_auth
            .as_mut()
            .filter(|auth| auth.request == frame_id)
            && let Some(raw) = frame["url"].as_str().filter(|url| url.len() <= 8192)
            && let Ok(url) = url::Url::parse(raw)
            && matches!(url.scheme(), "https" | "http")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
        {
            auth.url = Some(url.to_string());
        }
        // OAuth state is only available in the local pending snapshot.
        return;
    }
    if kind == "command_output"
        && let Some(check) = &mut live.mcp_check
    {
        if let Some(result) = frame["text"]
            .as_str()
            .and_then(|text| mcp_result(&check.server, text))
        {
            check.result = Some(result);
        }
        return;
    }
    let check_response = kind == "response"
        && frame["command"] == "prompt"
        && live
            .mcp_check
            .as_ref()
            .is_some_and(|check| check.request == frame_id);
    let checked = check_response.then(|| {
        let check = live.mcp_check.take().expect("matched MCP check");
        let mut result = check.result.filter(|_| frame["success"] == true && frame["data"]["agentInvoked"] == false)
            .unwrap_or_else(|| json!({"status":"unconfirmed"}));
        let server = check.server;
        let message = match result["status"].as_str() {
            Some("connected") => format!("Temporary connection to {server} succeeded. Tools: {}.", result["tool_count"]),
            Some("not_found") => format!("OMP did not find {server}. Check the server name and effective configuration."),
            Some("authentication_failed") => {
                let command = format!("/mcp reauth {server}");
                let message = format!("Authentication failed for {server} (HTTP 401). For OAuth, run {command} in the OMP terminal for this root, then retry. For other credentials, check the server's configured authentication.");
                result["reauth_command"] = json!(command);
                message
            }
            Some("connection_failed") => format!("Connection to {server} failed. Check its configuration or run /mcp test in the saved-session OMP terminal for details."),
            _ => format!("OMP did not confirm the connection check for {server}."),
        };
        result["server"] = json!(server);
        result["message"] = json!(message);
        json!({"type":"response","id":check.request,"command":"mcp_check","success":true,"data":result})
    });
    if kind == "response" && live.fork.is_some() {
        let fork = live.fork.as_mut().expect("verified pending fork");
        if !fork.switched && frame_id == fork.request && frame["command"] == "fork" {
            if frame["success"] == true && frame["data"]["cancelled"] != true {
                fork.switched = true;
                let next = json!({"type":"get_state","id":format!("host:fork:{}", fork.request)});
                if live.engine.send(&next).is_err() {
                    failed_fork(
                        host,
                        id,
                        "OMP switched history but its new identity could not be requested",
                    );
                }
            } else {
                live.fork = None;
            }
            publish(host, id, frame);
            return;
        }
        if fork.switched && frame_id.strip_prefix("host:fork:") == Some(fork.request.as_str()) {
            finish_fork(host, id, frame);
            return;
        }
    }
    let current = store::session(&host.db, id)
        .ok()
        .map(|s| s.status)
        .unwrap_or_default();
    let mut status = None;
    let mut outgoing = None;
    match kind {
        "ready" => {
            live.ready = true;
            live.supports_mcp_lifecycle = frame["supportsMcpLifecycle"] == true;
            live.supports_mcp_oauth = frame["supportsMcpOAuth"] == true;
            live.supports_goal_editing = frame["supportsGoalEditing"] == true;
            live.supports_guided_goal = frame["supportsGuidedGoal"] == true;
            live.supports_loop = frame["supportsLoop"] == true;
            live.supports_plan_mode = frame["supportsPlanMode"] == true;
            live.supports_vibe_mode = frame["supportsVibeMode"] == true;
            live.supports_session_delete = frame["supportsSessionDelete"] == true;
            live.supports_session_diagnostics = frame["supportsSessionDiagnostics"] == true;
            live.supports_mcp_unauth = frame["supportsMcpUnauth"] == true;
            live.supports_resource_reload = frame["supportsResourceReload"] == true;
            if frame["supportedProtocolVersions"]
                .as_array()
                .is_some_and(|versions| versions.iter().any(|version| version == 2))
            {
                let _ = live.engine.send(&json!({"type":"negotiate_protocol","id":"host:protocol-v2","protocolVersion":2}));
            }
        }
        "agent_start" => {
            live.settled = false;
            status = Some("working");
            let _ = live
                .engine
                .send(&json!({"type":"get_state","id":"host:running-state"}));
        }
        "agent_end" if frame["isTerminal"] != false && frame["yielded"] != false => {
            if current == "working" {
                status = Some("waiting");
            }
        }
        "response"
            if frame["command"] == "new_session"
                && frame["success"] == true
                && frame["data"]["cancelled"] != true =>
        {
            live.saved_session_id = None;
            let _ = live
                .engine
                .send(&json!({"type":"get_state","id":"host:new-session-state"}));
        }
        "session_settled" => {
            live.settled = true;
            if live.is_settled()
                && live.prompts.is_empty()
                && current != "error"
                && current != "cancelled"
            {
                status = Some("idle");
            }
            let _ = live
                .engine
                .send(&json!({"type":"get_state","id":"host:settled-state"}));
        }
        "response" if frame_id == RESOURCE_RELOAD_ID && frame["command"] == "reload_resources" => {
            live.reloading_resources = false;
            if frame["code"] == "session_busy" {
                live.resources_stale = true;
                return;
            }
        }
        "prompt_result" => {
            live.prompts.remove(frame_id);
            if frame["sessionSettled"] == true {
                live.settled = true;
            }
            if live.pending_resume.is_none() {
                status = Some(match frame["status"].as_str() {
                    Some("error") => "error",
                    Some("aborted") => "cancelled",
                    _ if live.settled => "idle",
                    _ => "waiting",
                });
            }
            let _ = live
                .engine
                .send(&json!({"type":"get_state","id":"host:yield-state"}));
        }
        "response"
            if frame["command"] == "prompt"
                && (frame["success"] == false || frame["data"]["agentInvoked"] == false) =>
        {
            live.prompts.remove(frame_id);
            if live.pending_resume.is_none()
                && live.prompts.is_empty()
                && matches!(current.as_str(), "working" | "starting")
            {
                status = Some(if frame["success"] == true {
                    "idle"
                } else {
                    "error"
                });
                live.settled = true;
            }
        }
        "response"
            if frame["command"] == "resume" && live.pending_resume.as_deref() == Some(frame_id) =>
        {
            // OMP acknowledges admission. Its state distinguishes a fast completion
            // or a failed continuation from an abort-and-restart handoff still in progress.
            let snapshot = format!("host:resume-state:{frame_id}");
            if live
                .engine
                .send(&json!({"type":"get_state","id":snapshot}))
                .is_ok()
            {
                live.pending_resume = Some(snapshot);
            } else {
                live.pending_resume = None;
                status = Some(if live.settled { "idle" } else { "working" });
            }
        }
        "response"
            if frame["command"] == "get_state"
                && live.pending_resume.as_deref() == Some(frame_id) =>
        {
            live.pending_resume = None;
            if let Some(settled) = frame["data"]["isSettled"].as_bool() {
                live.settled = settled;
            }
            status = Some(if live.settled && live.prompts.is_empty() {
                "idle"
            } else {
                "working"
            });
        }
        "response"
            if matches!(
                frame["command"].as_str(),
                Some("mcp_reload" | "mcp_reconnect" | "mcp_reauth" | "mcp_unauth")
            ) && live.mcp_lifecycle.as_deref() == Some(frame_id) =>
        {
            live.mcp_lifecycle = None;
            live.mcp_auth = None;
            status = Some(if live.is_settled() { "idle" } else { "working" });
        }
        "response" if frame["command"] == "get_state" && frame["success"] == true => {
            let state = &frame["data"];
            let path = state["sessionFile"].as_str().and_then(|path| {
                let physical = history_location(path, &live.environment).ok()?;
                if !physical.is_file() {
                    return None;
                }
                Some(if live.environment == "windows" {
                    physical.to_string_lossy().into_owned()
                } else {
                    path.to_owned()
                })
            });
            let model = state["model"]["provider"]
                .as_str()
                .zip(state["model"]["id"].as_str())
                .map(|(provider, model)| format!("{provider}/{model}"));
            live.saved_session_id = path
                .as_ref()
                .and_then(|_| state["sessionId"].as_str().map(str::to_owned));
            let _ = host.db.execute(
                "UPDATE session SET omp_file = COALESCE(?2,omp_file), model = ?3, omp_environment=?4,
                    execution_cwd = COALESCE(execution_cwd,(SELECT path FROM root WHERE id=session.root_id)) WHERE id = ?1",
                params![id, path, model, live.environment],
            );
            if current == "starting" && live.prompts.is_empty() {
                live.settled = state["isSettled"] != false;
                status = Some(if live.started_from == "interrupted" {
                    "interrupted"
                } else {
                    "idle"
                });
            }
        }
        "extension_ui_request" if !frame_id.is_empty() => match frame["method"].as_str() {
            Some("setStatus" | "setWidget") => live.extension_presentation.apply(&frame),
            Some("cancel") => {
                live.pending
                    .remove(frame["targetId"].as_str().unwrap_or(frame_id));
            }
            Some("select" | "confirm" | "input" | "editor" | "ask" | "form" | "custom") => {
                live.pending.insert(frame_id.into(), frame.clone());
                if live.pending.len() > 64 {
                    live.pending.remove(frame_id);
                    let _ = live.engine.send(
                        &json!({"type":"extension_ui_response","id":frame_id,"cancelled":true}),
                    );
                    outgoing = Some(
                        json!({"type":"host_protocol_error","message":"OMP exceeded the pending dialog limit"}),
                    );
                }
                if (frame["terminal"].is_object() || frame["planReview"] == true)
                    && outgoing.is_none()
                {
                    return;
                }
            }
            _ => {}
        },
        _ => {}
    }
    if let Some(status) = status {
        let _ = store::status(&host.db, id, status);
    }
    reload_resources(live);
    publish(host, id, checked.or(outgoing).unwrap_or(frame));
}

fn failed_fork(host: &mut Host, id: &str, message: &str) {
    let request = host
        .live
        .remove(id)
        .and_then(|live| live.fork.map(|fork| fork.request));
    let _ = store::status(&host.db, id, "detached");
    publish(
        host,
        id,
        json!({"type":"host_fork_error","id":request,"message":message}),
    );
}

fn finish_fork(host: &mut Host, id: &str, frame: Value) {
    let result = (|| -> Result<store::Session> {
        if frame["command"] != "get_state" || frame["success"] != true {
            return Err(ApiError::conflict(
                "OMP could not confirm the forked history",
            ));
        }
        let fork = host
            .live
            .get(id)
            .and_then(|live| live.fork.as_ref())
            .ok_or_else(|| ApiError::internal("Missing fork request"))?;
        let source = store::session(&host.db, id)?;
        let root = store::root(&host.db, &source.workspace_id, &source.root_id)?;
        let path = frame["data"]["sessionFile"]
            .as_str()
            .ok_or_else(|| ApiError::conflict("OMP did not return a saved file for the fork"))?;
        let (path, omp_id) = validate_resume(path, &root)?;
        let (_, original_id) = validate_resume(&fork.original, &root)?;
        if omp_id == original_id || frame["data"]["sessionId"] != omp_id {
            return Err(ApiError::conflict(
                "OMP did not confirm a distinct session identity",
            ));
        }
        let tx = host.db.transaction()?;
        tx.execute(
            "INSERT INTO session (id,workspace_id,root_id,name,status,omp_file,model,context_ids,omp_environment,execution_cwd)
             SELECT ?2,workspace_id,root_id,substr(name,1,113)||' (fork)','idle',?3,model,context_ids,omp_environment,execution_cwd
             FROM session WHERE id=?1",
            params![id, fork.request, path],
        )?;
        tx.execute(
            "INSERT INTO session_context SELECT ?2, root_id, path, environment
             FROM session_context WHERE session_id=?1",
            params![id, fork.request],
        )?;
        store::status(&tx, id, "detached")?;
        let result = store::session(&tx, &fork.request)?;
        tx.commit()?;
        Ok(result)
    })();
    match result {
        Ok(session) => {
            let mut engine = host.live.remove(id).expect("fork engine exists");
            engine.fork = None;
            engine.started_from = "idle".into();
            let new_id = session.id.clone();
            host.live.insert(new_id.clone(), engine);
            publish(
                host,
                id,
                json!({"type":"host_session_forked","id":new_id,"session":session}),
            );
            publish(host, &new_id, frame);
        }
        Err(error) => failed_fork(host, id, &error.1),
    }
}

#[derive(Deserialize)]
pub(super) struct After {
    #[serde(default)]
    after: u64,
    epoch: Option<Uuid>,
}

pub(super) async fn events(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<After>,
    remote: Option<axum::Extension<crate::remote::RemoteTerminalAccess>>,
) -> Result<Json<Value>> {
    let host = app.lock()?;
    let session = store::session(&host.db, &id)?;
    let reset = query.epoch.is_some_and(|epoch| epoch != app.epoch);
    let (gap, cursor, mut events) = host
        .journal
        .get(&id)
        .map(|log| log.after(if reset { 0 } else { query.after }))
        .unwrap_or((query.after != 0, 0, Vec::new()));
    if remote.is_some() {
        for event in &mut events {
            if event.event["type"] == "response"
                && event.event["command"] == "get_session_stats"
                && let Some(data) = event.event["data"].as_object_mut()
            {
                data.remove("diagnostics");
            }
        }
    }
    let mut pending: Vec<_> = host
        .live
        .get(&id)
        .map(|live| {
            live.pending
                .values()
                .filter(|frame| {
                    remote.is_none()
                        || (!frame["terminal"].is_object() && frame["planReview"] != true)
                })
                .collect()
        })
        .unwrap_or_default();
    pending.sort_by_key(|frame| {
        (
            frame["method"] == "custom",
            std::cmp::Reverse(frame["id"].as_str().and_then(|id| id.parse::<u64>().ok())),
        )
    });
    let local_auth = host.live.get(&id).filter(|_| remote.is_none());
    Ok(Json(json!({
        "mcp_oauth": local_auth.is_some_and(|live| live.supports_mcp_oauth),
        "goal_editing": local_auth.is_some_and(|live| live.supports_goal_editing),
        "guided_goal": local_auth.is_some_and(|live| live.supports_guided_goal),
        "loop_supported": local_auth.is_some_and(|live| live.supports_loop),
        "plan_supported": local_auth.is_some_and(|live| live.supports_plan_mode),
        "vibe_supported": local_auth.is_some_and(|live| live.supports_vibe_mode),
        "deletable_session_id": local_auth.filter(|live| live.supports_session_delete).and_then(|live| live.saved_session_id.as_deref()),
        "session_diagnostics": local_auth.is_some_and(|live| live.supports_session_diagnostics),
        "mcp_unauth": local_auth.is_some_and(|live| live.supports_mcp_unauth),
        "mcp_auth_url": local_auth.and_then(|live| live.mcp_auth.as_ref()?.url.as_deref()),
        "events":events, "cursor":cursor, "gap":gap || reset, "status":session.status, "epoch":app.epoch,
        "pending":pending, "attached":host.live.contains_key(&id),
        "extension_presentation":host.live.get(&id).map(|live| &live.extension_presentation),
        "mcp_lifecycle":host.live.get(&id).is_some_and(|live| live.supports_mcp_lifecycle),
        "has_saved_history":session.omp_file.is_some(),
        "root_registered":session.root_registered,
        "execution_block":session.execution_block,
        "interruption_reason":session.interruption_reason
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ViewHistoryPage {
    id: Uuid,
    cursor: Option<String>,
    limit: u16,
}

pub(super) async fn history_page(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<ViewHistoryPage>,
) -> Result<Json<Value>> {
    if !(1..=128).contains(&input.limit)
        || input
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.is_empty() || cursor.len() > 2048)
    {
        return Err(ApiError::bad(
            "Use a valid OMP page cursor and a limit between 1 and 128",
        ));
    }
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let live = host
        .live
        .get_mut(&id)
        .filter(|live| live.ready && live.fork.is_none())
        .ok_or_else(|| {
            ApiError::conflict("Attach this session to OMP before viewing its transcript")
        })?;
    if live
        .view_history
        .as_ref()
        .is_some_and(|(_, submitted)| submitted.elapsed().as_secs() < 10)
    {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "OMP is already reading a transcript page".into(),
        ));
    }
    // View requests share the event feed with session actions. Use a distinct ID namespace.
    let request = format!("view-history:{}", input.id);
    let mut frame = json!({"type":"get_messages_page","id":request,"limit":input.limit});
    if let Some(cursor) = input.cursor {
        frame["cursor"] = json!(cursor);
    }
    live.engine.send(&frame)?;
    live.view_history = Some((request, std::time::Instant::now()));
    Ok(Json(json!({"accepted":true})))
}

#[derive(Deserialize)]
pub(super) struct Action {
    id: Uuid,
    action: String,
    #[serde(default)]
    data: Map<String, Value>,
}

fn rpc(action: &Action) -> Result<Value> {
    let allowed: &[&str] = match action.action.as_str() {
        "mcp_check" | "mcp_reconnect" | "mcp_reauth" | "mcp_unauth" => &["server"],
        "mcp_reload" => &[],
        "prompt" => &["message", "images", "streamingBehavior"],
        "steer" | "follow_up" => &["message", "images"],
        "delete_session" => &["sessionId", "confirmed"],
        "remove_queued_message" => &["message", "queue"],
        "promote_queued_message" => &["message"],
        "abort"
        | "abort_and_deliver_queue"
        | "resume"
        | "new_session"
        | "clear_context"
        | "get_state"
        | "get_messages"
        | "get_commands"
        | "get_available_commands"
        | "get_available_models"
        | "get_session_stats"
        | "get_thinking_levels"
        | "get_available_thinking_levels"
        | "get_tree"
        | "get_subagents"
        | "get_agents" => &[],
        "set_agent" => &["name", "property", "value"],
        "get_messages_page" => &["cursor", "limit"],
        "get_entries" => &["since"],
        "fork" | "navigate_tree" => &["entryId"],
        "set_subagent_subscription" => &["level"],
        "get_subagent_messages" => &["subagentId", "fromByte"],
        "cancel_subagent" => &["subagentId"],
        "steer_subagent" => &["subagentId", "message"],
        "get_model_picker" => &["query", "limit"],
        "goal" => &["op", "objective", "token_budget"],
        "loop" => &["op", "args", "images"],
        "set_plan_mode" => &["enabled"],
        "set_vibe_mode" => &["enabled"],
        "get_keybindings" => &[],
        "set_model" => &["provider", "modelId", "thinkingLevel", "role"],
        "set_thinking_level" => &["level"],
        "compact" => &["customInstructions"],
        "set_session_name" => &["name"],
        "extension_ui_response" => &["id", "value", "confirmed", "cancelled", "answers", "data"],
        _ => return Err(ApiError::bad("Unknown or unsupported OMP action")),
    };
    if action
        .data
        .keys()
        .any(|key| !allowed.contains(&key.as_str()))
    {
        return Err(ApiError::bad("Unexpected fields for OMP action"));
    }
    if action.action == "get_model_picker"
        && (action
            .data
            .get("query")
            .is_some_and(|query| query.as_str().is_none_or(|q| q.len() > 512))
            || action
                .data
                .get("limit")
                .is_some_and(|limit| !matches!(limit.as_u64(), Some(1..=1000))))
    {
        return Err(ApiError::bad(
            "Model search accepts up to 512 bytes and a limit between 1 and 1000",
        ));
    }
    if matches!(
        action.action.as_str(),
        "mcp_reconnect" | "mcp_reauth" | "mcp_unauth"
    ) && !action
        .data
        .get("server")
        .and_then(Value::as_str)
        .is_some_and(valid_mcp_server_name)
    {
        return Err(ApiError::bad("Enter a valid MCP server name"));
    }
    if action.action == "mcp_check" {
        let server = action.data.get("server").and_then(Value::as_str).filter(|name| valid_mcp_server_name(name) && !name.contains(' '))
            .ok_or_else(|| ApiError::bad("Enter an MCP server name without spaces, using letters, digits, periods, underscores, colons or hyphens"))?;
        return Ok(json!({"type":"prompt","id":action.id,"message":format!("/mcp test {server}")}));
    }
    if action.action == "goal" {
        let valid_budget = action
            .data
            .get("token_budget")
            .is_none_or(|budget| matches!(budget.as_u64(), Some(1..=9_007_199_254_740_991)));
        let valid = match action.data.get("op").and_then(Value::as_str) {
            Some("create" | "replace") => {
                valid_budget
                    && action
                        .data
                        .get("objective")
                        .and_then(Value::as_str)
                        .is_some_and(|text| !text.trim().is_empty())
            }
            Some("get" | "pause" | "resume" | "drop") => action.data.len() == 1,
            Some("guide") => {
                !action.data.contains_key("token_budget")
                    && action.data.get("objective").is_none_or(|value| {
                        value
                            .as_str()
                            .is_some_and(|text| text.chars().count() <= 8192)
                    })
            }
            Some("budget") => !action.data.contains_key("objective") && valid_budget,
            _ => false,
        };
        if !valid {
            return Err(ApiError::bad("Invalid goal action, objective, or budget"));
        }
    }
    if action.action == "loop" {
        let valid = match action.data.get("op").and_then(Value::as_str) {
            Some("toggle") => action
                .data
                .get("args")
                .is_none_or(|value| value.as_str().is_some_and(|args| args.len() <= 32_768)),
            Some("pause" | "disable") => action.data.len() == 1,
            _ => false,
        };
        if !valid {
            return Err(ApiError::bad("Invalid loop action or arguments"));
        }
    }
    if action.action == "set_plan_mode" && action.data["enabled"].as_bool().is_none() {
        return Err(ApiError::bad("Choose whether to enable plan mode"));
    }
    if action.action == "set_vibe_mode" && action.data["enabled"].as_bool().is_none() {
        return Err(ApiError::bad("Choose whether to enable vibe mode"));
    }
    if action.action == "delete_session" {
        let target = action
            .data
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
            .ok_or_else(|| ApiError::bad("Choose a saved OMP session to delete"))?;
        if action.data.get("confirmed") != Some(&Value::Bool(true)) {
            return Err(ApiError::bad("Confirm deletion of this saved OMP session"));
        }
        return Ok(json!({"type":"new_session","id":action.id,"deleteSessionId":target}));
    }
    let mut data = action.data.clone();
    if let Some(images) = data.get("images") {
        validate_images(images)?;
    }
    if matches!(
        action.action.as_str(),
        "remove_queued_message" | "promote_queued_message"
    ) && (data.get("message").and_then(Value::as_str).is_none()
        || action.action == "remove_queued_message"
            && !matches!(
                data.get("queue").and_then(Value::as_str),
                Some("steering" | "followUp")
            ))
    {
        return Err(ApiError::bad(
            "Choose an upstream queued message and its queue",
        ));
    }
    let wire = match action.action.as_str() {
        "get_commands" => "get_available_commands",
        "get_thinking_levels" => "get_available_thinking_levels",
        name => name,
    };
    data.insert("type".into(), json!(wire));
    if action.action == "extension_ui_response" {
        let dialog = data.get("id").and_then(Value::as_str).unwrap_or_default();
        if dialog.is_empty() || dialog.len() > 256 {
            return Err(ApiError::bad("A dialog id is required"));
        }
    } else {
        data.insert("id".into(), json!(action.id));
    }
    if matches!(action.action.as_str(), "prompt" | "steer" | "follow_up")
        && data
            .get("message")
            .and_then(Value::as_str)
            .is_none_or(|message| message.trim().is_empty())
        && data
            .get("images")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        return Err(ApiError::bad("Enter a prompt or attach an image"));
    }
    if matches!(action.action.as_str(), "prompt" | "steer" | "follow_up")
        && data
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(is_session_delete_command)
    {
        return Err(ApiError::bad("Use the confirmed session deletion action"));
    }
    Ok(Value::Object(data))
}

fn validate_images(images: &Value) -> Result<()> {
    let images = images
        .as_array()
        .filter(|images| images.len() <= 4)
        .ok_or_else(|| ApiError::bad("Attach up to four images"))?;
    let invalid =
        || ApiError::bad("Attach PNG, JPEG, GIF, or WebP images smaller than 680 KiB total");
    let mut bytes_total = 0;
    for image in images {
        let object = image
            .as_object()
            .filter(|object| object.len() == 3 && image["type"] == "image")
            .ok_or_else(invalid)?;
        let data = object
            .get("data")
            .and_then(Value::as_str)
            .filter(|data| data.len() <= 930_000)
            .ok_or_else(invalid)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| invalid())?;
        let format = match image["mimeType"].as_str() {
            Some("image/png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Some("image/jpeg") => bytes.starts_with(b"\xff\xd8\xff"),
            Some("image/gif") => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            Some("image/webp") => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
            _ => false,
        };
        bytes_total += bytes.len();
        if !format || bytes_total > 680 * 1024 {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) async fn action(
    State(app): State<App>,
    Path(id): Path<String>,
    remote: Option<axum::Extension<crate::remote::RemoteTerminalAccess>>,
    Json(input): Json<Action>,
) -> Result<Json<Value>> {
    let authorizing = input.action == "mcp_reauth";
    let clearing_auth = input.action == "mcp_unauth";
    if (authorizing || clearing_auth) && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage MCP authorization on the workstation".into(),
        ));
    }
    if input.action == "goal" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage session goals on the workstation".into(),
        ));
    }
    if input.action == "loop" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage repeat loops on the workstation".into(),
        ));
    }
    if input.action == "set_plan_mode" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage plan mode on the workstation".into(),
        ));
    }
    if input.action == "set_vibe_mode" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage vibe mode on the workstation".into(),
        ));
    }
    if input.action == "set_agent" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Manage agent settings on the workstation".into(),
        ));
    }
    if input.action == "delete_session" && remote.is_some() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Delete saved OMP sessions on the workstation".into(),
        ));
    }
    let mut frame = rpc(&input)?;
    let mut host = app.lock()?;
    if host.stopping {
        return Err(ApiError::conflict("Host is shutting down"));
    }
    let session = store::session(&host.db, &id)?;
    if session.archived {
        return Err(ApiError::conflict(
            "Restore this archived session before starting its engine",
        ));
    }
    let readonly =
        input.action.starts_with("get_") || (input.action == "goal" && frame["op"] == "get");
    let loop_supported = host.live.get(&id).is_some_and(|live| live.supports_loop);
    if input.action == "set_plan_mode"
        && !host
            .live
            .get(&id)
            .is_some_and(|live| live.supports_plan_mode)
    {
        return Err(ApiError::conflict(
            "Plan mode requires an attached companion OMP engine",
        ));
    }
    if input.action == "set_vibe_mode"
        && !host
            .live
            .get(&id)
            .is_some_and(|live| live.supports_vibe_mode)
    {
        return Err(ApiError::conflict(
            "Vibe mode requires an attached companion OMP engine",
        ));
    }
    if input.action == "loop" && !loop_supported {
        return Err(ApiError::conflict(
            "Repeat loops require an attached companion OMP engine",
        ));
    }
    if matches!(
        input.action.as_str(),
        "get_messages" | "get_messages_page" | "get_session_stats" | "goal"
    ) && !host.live.contains_key(&id)
    {
        return Err(ApiError::conflict(
            "OMP is detached. Open the saved transcript or reattach the engine first",
        ));
    }
    if input.action == "goal"
        && frame["op"] == "guide"
        && !host
            .live
            .get(&id)
            .is_some_and(|live| live.supports_guided_goal)
    {
        return Err(ApiError::conflict(
            "This OMP engine does not support guided goals",
        ));
    }
    if input.action == "goal"
        && matches!(frame["op"].as_str(), Some("replace" | "budget"))
        && !host
            .live
            .get(&id)
            .is_some_and(|live| live.supports_goal_editing)
    {
        return Err(ApiError::conflict(
            "This OMP engine cannot edit an active goal",
        ));
    }
    let digest = Sha256::digest(if input.action == "extension_ui_response" {
        frame["id"].as_str().unwrap_or_default().to_string()
    } else if input.action == "mcp_check" {
        format!("mcp_check\n{frame}")
    } else {
        frame.to_string()
    });
    if matches!(input.action.as_str(), "prompt" | "steer" | "follow_up")
        && remote.is_none()
        && loop_supported
    {
        frame["captureLoop"] = json!(true);
    }
    if input.action == "get_session_stats"
        && remote.is_none()
        && host
            .live
            .get(&id)
            .is_some_and(|live| live.supports_session_diagnostics)
    {
        frame["includeDiagnostics"] = json!(true);
    }
    let encoded = Engine::encode(&frame)
        .map_err(|_| ApiError::bad("OMP commands must fit within the 1 MiB input frame limit"))?;
    let key = input.id.to_string();
    if !readonly
        && let Some(prior) = host
            .db
            .query_row(
                "SELECT session_id,digest FROM mutation WHERE id = ?",
                [&key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?
    {
        if prior.0 != id || prior.1 != digest.as_slice() {
            return Err(ApiError::conflict("Request identifier was already used"));
        }
        return Ok(Json(json!({"accepted":true,"duplicate":true})));
    }
    let resume = input.action == "resume";
    if resume
        && host
            .live
            .get(&id)
            .is_some_and(|live| live.pending_resume.is_some())
    {
        return Err(ApiError::conflict(
            "An OMP resume is already being admitted",
        ));
    }
    let ui = input.action == "extension_ui_response";
    let dialog = frame["id"].as_str().unwrap_or_default();
    if ui {
        let pending = host
            .live
            .get(&id)
            .and_then(|live| live.pending.get(dialog))
            .ok_or_else(|| ApiError::conflict("This dialog has already closed"))?;
        if remote.is_some() && pending["planReview"] == true {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "Review the plan on the workstation".into(),
            ));
        }
        if remote.is_some()
            && (pending["terminal"].is_object() || frame["data"]["terminalSupported"] == true)
        {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "Use the extension terminal on the workstation".into(),
            ));
        }
        validate_dialog(pending, &input.data)?;
    }
    if matches!(
        input.action.as_str(),
        "abort" | "abort_and_deliver_queue" | "remove_queued_message" | "promote_queued_message"
    ) && !host.live.contains_key(&id)
    {
        return Err(ApiError::conflict("Session is detached"));
    }
    if host.live.get(&id).is_some_and(|live| live.fork.is_some()) {
        return Err(ApiError::conflict(
            "Wait for OMP to finish forking this session",
        ));
    }
    if !readonly
        && host
            .live
            .get(&id)
            .is_some_and(|live| live.mcp_check.is_some())
    {
        return Err(ApiError::conflict(
            "Wait for the OMP MCP connection check to finish",
        ));
    }
    if input.action == "clear_context"
        && !host.live.get(&id).is_some_and(|live| {
            live.ready && live.is_settled() && live.pending.is_empty() && live.prompts.is_empty()
        })
    {
        return Err(ApiError::conflict(
            "Open a settled OMP session before clearing the conversation",
        ));
    }
    if input.action == "new_session"
        && !host
            .live
            .get(&id)
            .is_some_and(|live| live.ready && live.pending.is_empty())
    {
        return Err(ApiError::conflict(
            "Open the OMP engine and resolve any pending dialog before starting a new conversation",
        ));
    }
    if input.action == "delete_session" {
        let live = host
            .live
            .get(&id)
            .filter(|live| live.supports_session_delete)
            .ok_or_else(|| {
                ApiError::conflict("Attach the companion OMP engine before deleting a session")
            })?;
        if !live.ready || !live.is_settled() || !live.pending.is_empty() || !live.prompts.is_empty()
        {
            return Err(ApiError::conflict(
                "Wait for the OMP session to settle before deleting it",
            ));
        }
        if live.saved_session_id.as_deref() != frame["deleteSessionId"].as_str() {
            return Err(ApiError::conflict(
                "The saved OMP session changed. Review it again before deleting",
            ));
        }
    }
    let lifecycle = authorizing
        || clearing_auth
        || matches!(input.action.as_str(), "mcp_reload" | "mcp_reconnect");
    if !readonly
        && !ui
        && host.live.get(&id).is_some_and(|live| {
            live.mcp_lifecycle.is_some() && !(input.action == "abort" && live.mcp_auth.is_some())
        })
    {
        return Err(ApiError::conflict(
            "Wait for the MCP connection operation to finish",
        ));
    }
    if lifecycle {
        let live = host
            .live
            .get(&id)
            .filter(|live| {
                if authorizing {
                    live.supports_mcp_oauth
                } else if clearing_auth {
                    live.supports_mcp_unauth
                } else {
                    live.supports_mcp_lifecycle
                }
            })
            .ok_or_else(|| {
                ApiError::conflict("This session's OMP engine does not support live MCP controls")
            })?;
        if !live.is_settled() || !live.pending.is_empty() || !live.prompts.is_empty() {
            return Err(ApiError::conflict(
                "Wait for OMP to settle before changing live MCP connections",
            ));
        }
    }
    let checking = input.action == "mcp_check";
    if checking
        && !host.live.get(&id).is_some_and(|live| {
            live.ready && live.is_settled() && live.pending.is_empty() && live.prompts.is_empty()
        })
    {
        return Err(ApiError::conflict(
            "Open a settled OMP session before checking an MCP server",
        ));
    }
    let fork = if input.action == "fork" {
        if !host.live.get(&id).is_some_and(|live| {
            live.is_settled() && live.pending.is_empty() && live.prompts.is_empty()
        }) {
            return Err(ApiError::conflict(
                "Open a saved, settled session before forking",
            ));
        }
        if host.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM session WHERE id = ?1)",
            [&key],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(ApiError::conflict(
                "A session already uses this fork identifier",
            ));
        }
        let original = session.omp_file.clone().ok_or_else(|| {
            ApiError::conflict("Send a prompt to save this OMP session before forking")
        })?;
        Some(Fork {
            request: key.clone(),
            original,
            switched: false,
        })
    } else {
        None
    };
    ensure_live(&app, &mut host, &session)?;
    let prior_status = store::session(&host.db, &id)?.status;
    // Persist the claim before touching stdin. A crash can make delivery uncertain, never repeat it.
    if !readonly {
        let started = resume
            || checking
            || lifecycle
            || matches!(input.action.as_str(), "prompt" | "compact");
        let tx = host.db.transaction()?;
        tx.execute(
            "INSERT INTO mutation VALUES (?1,?2,?3)",
            params![key, id, &digest[..]],
        )?;
        if started {
            store::status(&tx, &id, "working")?;
        }
        tx.commit()?;
    }
    let live = host.live.get_mut(&id).expect("engine attached");
    if let Err(error) = live.engine.send_encoded(encoded) {
        let busy = error.kind() == io::ErrorKind::WouldBlock;
        let tx = host.db.transaction()?;
        if !readonly {
            tx.execute("DELETE FROM mutation WHERE id=?1", [&key])?;
        }
        store::status(&tx, &id, if busy { &prior_status } else { "interrupted" })?;
        tx.commit()?;
        return Err(if busy {
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "The OMP command queue is full. Retry the same request ID.".into(),
            )
        } else {
            ApiError::conflict("The OMP command stream closed before accepting this request")
        });
    }
    let custom_input = ui
        && live
            .pending
            .get(dialog)
            .is_some_and(|request| request["method"] == "custom")
        && input.data.get("cancelled") != Some(&Value::Bool(true));
    if ui && !custom_input {
        live.pending.remove(dialog);
    }
    if checking {
        live.mcp_check = Some(McpCheck {
            request: key.clone(),
            server: input.data["server"]
                .as_str()
                .expect("validated server name")
                .into(),
            result: None,
        });
    }
    if lifecycle {
        live.mcp_lifecycle = Some(key.clone());
        if authorizing {
            live.mcp_auth = Some(McpAuth {
                request: key.clone(),
                url: None,
            });
        }
    }
    if checking || input.action == "prompt" {
        live.prompts.insert(key);
        live.settled = false;
    } else if resume {
        live.pending_resume = Some(key);
    }
    if let Some(fork) = fork {
        live.fork = Some(fork);
    }
    if ui && !custom_input {
        publish(
            &mut host,
            &id,
            json!({"type":"host_dialog_resolved","id":dialog}),
        );
    }
    Ok(Json(json!({"accepted":true})))
}

fn validate_dialog(pending: &Value, data: &Map<String, Value>) -> Result<()> {
    let invalid = || ApiError::bad("The reply does not match this OMP dialog");
    if data.len() != 2 {
        return Err(invalid());
    }
    if data.get("cancelled") == Some(&Value::Bool(true)) {
        return Ok(());
    }
    if pending["planReview"] == true
        && let Some(answer) = data.get("data")
    {
        let feedback = answer["feedback"]
            .as_str()
            .filter(|text| text.len() <= 8192);
        let fields = answer.as_object().map_or(0, Map::len);
        // Optional tier role and inline plan edit ride along with any decision;
        // a role must name a tier this review actually offered.
        let role_ok = match answer.get("role") {
            None => true,
            Some(role) => {
                role.as_str()
                    .is_some_and(|text| !text.is_empty() && text.len() <= 64)
                    && pending["planOptions"]["tiers"]
                        .as_array()
                        .is_some_and(|tiers| tiers.iter().any(|tier| tier["role"] == *role))
            }
        };
        let edit_ok = answer.get("content").is_none_or(|content| {
            content
                .as_str()
                .is_some_and(|text| !text.is_empty() && text.len() <= 65_536)
        });
        let valid = role_ok
            && edit_ok
            && match (answer["action"].as_str(), feedback) {
                (Some("approve" | "execute" | "compact"), None) => {
                    (1..=3).contains(&fields)
                        && (answer["action"].as_str() == Some("approve")
                            || pending["planOptions"]["contextChoices"] == true)
                }
                (Some("refine"), Some(text)) => {
                    (2..=4).contains(&fields) && !text.trim().is_empty()
                }
                (Some("save"), Some(_)) => {
                    (3..=5).contains(&fields)
                        && answer["path"].as_str().is_some_and(|path| {
                            !path.trim().is_empty()
                                && path.len() <= 2048
                                && !path.chars().any(char::is_control)
                        })
                }
                _ => false,
            };
        return if valid { Ok(()) } else { Err(invalid()) };
    }
    let valid = match pending["method"].as_str() {
        Some("confirm") => data.get("confirmed").is_some_and(Value::is_boolean),
        Some("select") => data
            .get("value")
            .and_then(Value::as_str)
            .is_some_and(|selected| {
                pending["options"]
                    .as_array()
                    .is_some_and(|options| options.iter().any(|option| option == selected))
            }),
        Some("input" | "editor") => data.get("value").is_some_and(Value::is_string),
        Some("ask") => data.get("answers").is_some_and(Value::is_array),
        Some("form") => data.get("data").is_some_and(Value::is_object),
        Some("custom") => data
            .get("data")
            .and_then(Value::as_object)
            .is_some_and(|value| {
                let valid_size = (value.len() == 2
                    || value.len() == 3
                        && value.get("terminalSupported") == Some(&Value::Bool(true)))
                    && matches!(value.get("columns").and_then(Value::as_u64), Some(20..=240))
                    && matches!(value.get("rows").and_then(Value::as_u64), Some(4..=80));
                if valid_size {
                    return true;
                }
                let valid_input = value
                    .get("input")
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty() && text.len() <= 8192);
                if let Some(terminal) = pending["terminal"]["id"].as_str() {
                    return valid_input
                        && value.len() == 2
                        && value.get("terminalId").and_then(Value::as_str) == Some(terminal);
                }
                let valid_paint = value.get("paint").is_some_and(|paint| {
                    matches!(pending["mouse"].as_str(), Some("click" | "drag" | "any"))
                        && paint
                            .as_u64()
                            .zip(pending["paint"].as_u64())
                            .is_some_and(|(paint, current)| (1..=current).contains(&paint))
                });
                valid_input && (value.len() == 1 || value.len() == 2 && valid_paint)
            }),
        _ => false,
    };
    if valid { Ok(()) } else { Err(invalid()) }
}

pub(super) async fn detach(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>> {
    let mut host = app.lock()?;
    let session = store::session(&host.db, &id)?;
    if host.live.get(&id).is_some_and(|live| {
        !live.is_settled()
            || !live.pending.is_empty()
            || !live.prompts.is_empty()
            || live.fork.is_some()
    }) {
        return Err(ApiError::conflict(
            "Wait for OMP to settle or abort before detaching this engine",
        ));
    }
    if let Some(live) = host.live.get(&id) {
        live.engine.close()?;
    }
    let engine = host.live.remove(&id);
    if session.status != "interrupted" {
        store::status(&host.db, &id, "detached")?;
    }
    publish(&mut host, &id, json!({"type":"host_detached"}));
    drop(host);
    drop(engine);
    Ok(Json(json!({"detached":true})))
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    name: Option<String>,
    archived: Option<bool>,
    pinned: Option<bool>,
}

pub(super) async fn metadata(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(input): Json<Metadata>,
) -> Result<Json<store::Session>> {
    let mut host = app.lock()?;
    let session = store::session(&host.db, &id)?;
    if input.archived == Some(true) && host.live.contains_key(&id) {
        return Err(ApiError::conflict(
            "Detach the settled engine before archiving",
        ));
    }
    if input.archived == Some(true) {
        terminals::require_unbound(&app, &id)?;
    }
    if input.archived == Some(false) {
        store::root(&host.db, &session.workspace_id, &session.root_id)?;
    }
    let name = input.name.as_deref().map(label).transpose()?;
    host.db.execute(
        "UPDATE session SET name = COALESCE(?2,name), archived = COALESCE(?3,archived),
         pinned = COALESCE(?4,pinned), updated = CURRENT_TIMESTAMP WHERE id = ?1",
        params![id, name, input.archived, input.pinned],
    )?;
    let current = store::session(&host.db, &id)?;
    if input.archived == Some(true) {
        host.journal.remove(&id);
    }
    Ok(Json(current))
}

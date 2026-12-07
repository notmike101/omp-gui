use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use std::time::Duration;
use tower::ServiceExt;

#[test]
fn replay_reports_expired_cursor_and_keeps_order() {
    let mut replay = Replay::default();
    for index in 0..MAX_REPLAY_EVENTS + 1 {
        replay.push(json!({"index":index}));
    }
    let (gap, cursor, events) = replay.after(0);
    assert!(gap);
    assert_eq!(events.first().unwrap().seq, 2);
    assert_eq!(cursor, (MAX_REPLAY_EVENTS + 1) as u64);
    let (gap, cursor_after, remaining) = replay.after(cursor);
    assert!(!gap);
    assert_eq!(cursor, cursor_after);
    assert!(remaining.is_empty());
}

fn test_app(path: &std::path::Path) -> App {
    App {
        host: Arc::new(Mutex::new(Host {
            db: store::open(&path.join("db")).unwrap(),
            engine: EngineInfo {
                path: None,
                version: None,
                error: None,
                source: "test",
                environment: "windows",
            },
            live: HashMap::new(),
            journal: HashMap::new(),
            stopping: false,
            engine_changes: Default::default(),
            bun_update: Default::default(),
            worktree_previews: HashMap::new(),
        })),
        stop: watch::channel(false).0,
        authority: "127.0.0.1:41000".into(),
        token: "synthetic".into(),
        epoch: Uuid::new_v4(),
        root: path.into(),
        profile: Arc::new(crate::management::Scratch::profile().unwrap()),
        engine_update: Arc::default(),
        terminals: Arc::default(),
        terminal_records: Arc::default(),
    }
}

#[tokio::test]
async fn local_router_checks_token_host_and_browser_origin() {
    let path = tempfile::tempdir().unwrap();
    let app = test_app(path.path());
    let router = api()
        .route_layer(middleware::from_fn_with_state(app.clone(), local_auth))
        .with_state(app);
    for (authority, token, origin, expected) in [
        ("127.0.0.1:41000", "Bearer synthetic", None, StatusCode::OK),
        (
            "127.0.0.1:41000",
            "Bearer wrong",
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "attacker.invalid",
            "Bearer synthetic",
            None,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "127.0.0.1:41000",
            "Bearer synthetic",
            Some("https://example.test"),
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let mut request = Request::builder()
            .uri("/v1/hello")
            .header("host", authority)
            .header("authorization", token);
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            assert_eq!(response.headers()["cache-control"], "no-store");
            let bytes = to_bytes(response.into_body(), 8192).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap()["version"],
                1
            );
        }
    }
}

#[tokio::test]
async fn session_diagnostics_remain_local_during_event_replay() {
    let path = tempfile::tempdir().unwrap();
    let app = test_app(path.path());
    {
        let mut host = app.lock().unwrap();
        host.db.execute_batch(
            "INSERT INTO project (id,name) VALUES ('p','Project');
             INSERT INTO workspace (id,project_id,name) VALUES ('w','p','Workspace');
             INSERT INTO root (id,workspace_id,path,position,environment) VALUES ('r','w','C:/fixture',0,'windows');
             INSERT INTO session (id,workspace_id,root_id,name,status,context_ids)
             VALUES ('s','w','r','Fixture','detached','[]');"
        ).unwrap();
        host.journal.entry("s".into()).or_default().push(json!({
            "type":"response","command":"get_session_stats","id":"stats","success":true,
            "data":{"sessionId":"omp-fixture","diagnostics":[{"title":"Private provider detail"}]}
        }));
    }
    for remote in [
        None,
        Some(axum::Extension(crate::remote::RemoteTerminalAccess {
            admin: true,
        })),
        None,
    ] {
        let expected_local = remote.is_none();
        let result = session::events(
            State(app.clone()),
            Path("s".into()),
            Query(serde_json::from_value(json!({})).unwrap()),
            remote,
        )
        .await
        .unwrap()
        .0;
        let response = &result["events"][0]["event"];
        assert_eq!(response["data"]["sessionId"], "omp-fixture");
        assert_eq!(
            response["data"].get("diagnostics").is_some(),
            expected_local
        );
    }
}

#[tokio::test]
async fn engine_change_keeps_its_lock_and_result_after_the_caller_detaches() {
    let path = tempfile::tempdir().unwrap();
    let app = test_app(path.path());
    let preview = operations::shutdown_host(
        State(app.clone()),
        Json(serde_json::from_value(json!({})).unwrap()),
    )
    .await
    .unwrap()
    .0;
    assert!(preview["engine_change"].is_null());
    let (started, running) = tokio::sync::oneshot::channel();
    let (resume, gate) = tokio::sync::oneshot::channel();
    let id = Uuid::new_v4();
    let target: engines::ReleaseTarget = serde_json::from_value(json!({"request_id": id})).unwrap();
    let request = tokio::spawn(engines::run_change(
        app.clone(),
        target.clone(),
        "install",
        |app, _, _| async move {
            started.send(()).unwrap();
            gate.await.unwrap();
            app.lock()?.engine.version = Some("fixture".into());
            Ok(Json(json!({})))
        },
    ));
    running.await.unwrap();
    request.abort();
    assert!(request.await.unwrap_err().is_cancelled());

    let running = engines::change_status(State(app.clone())).await.unwrap().0;
    assert_eq!(running["change"]["state"], "running");
    assert_eq!(running["change"]["environment"], "windows");
    assert_eq!(running["change"]["id"], json!(id));
    let confirmation = || {
        Json(
            serde_json::from_value(json!({"confirmed":true,"sessions":[],"terminals":[]})).unwrap(),
        )
    };
    let blocked_shutdown = operations::shutdown_host(State(app.clone()), confirmation())
        .await
        .unwrap()
        .0;
    assert_eq!(blocked_shutdown["stopping"], false);
    assert_eq!(blocked_shutdown["engine_change"]["id"], json!(id));
    assert!(!app.lock().unwrap().stopping);
    let duplicate = engines::run_change(app.clone(), target.clone(), "install", |_, _, _| async {
        panic!("The same request ID started twice")
    })
    .await
    .unwrap_err();
    assert_eq!(duplicate.0, StatusCode::CONFLICT);
    let blocked = engines::run_change(
        app.clone(),
        Default::default(),
        "rollback",
        |_, _, _| async {
            panic!("A second change ran while a detached install still held the lock")
        },
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.0, StatusCode::CONFLICT);

    resume.send(()).unwrap();
    let guard = tokio::time::timeout(Duration::from_secs(1), app.engine_update.lock())
        .await
        .expect("The detached mutation must finish");
    let finished = engines::change_status(State(app.clone())).await.unwrap().0;
    assert_eq!(finished["change"]["id"], running["change"]["id"]);
    assert_eq!(finished["change"]["state"], "completed");
    assert_eq!(
        app.lock().unwrap().engine.version.as_deref(),
        Some("fixture")
    );
    drop(guard);
    let replay = engines::run_change(app.clone(), target, "install", |_, _, _| async {
        panic!("A completed request ID was run again")
    })
    .await
    .unwrap();
    assert_eq!(replay.0, json!({}));

    let error = engines::run_change(app.clone(), Default::default(), "path", |_, _, _| async {
        Err(ApiError::conflict("Fixture executable unavailable"))
    })
    .await
    .unwrap_err();
    let failed = engines::change_status(State(app.clone())).await.unwrap().0;
    assert_eq!(failed["change"]["state"], "failed");
    assert_eq!(failed["change"]["error"], error.1);

    let crashed = engines::run_change(
        app.clone(),
        Default::default(),
        "install",
        |_, _, _| async { panic!("synthetic engine worker panic") },
    )
    .await
    .unwrap_err();
    assert_eq!(crashed.0, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        engines::change_status(State(app.clone())).await.unwrap().0["change"]["state"],
        "failed"
    );
    assert_eq!(
        operations::shutdown_host(State(app), confirmation())
            .await
            .unwrap()
            .0["stopping"],
        true
    );
}

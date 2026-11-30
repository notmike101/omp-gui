use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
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

#[tokio::test]
async fn local_router_checks_token_host_and_browser_origin() {
    let path = tempfile::tempdir().unwrap();
    let app = App {
        host: Arc::new(Mutex::new(Host {
            db: store::open(&path.path().join("db")).unwrap(),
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
            bun_update: Default::default(),
            worktree_previews: HashMap::new(),
        })),
        stop: watch::channel(false).0,
        authority: "127.0.0.1:41000".into(),
        token: "synthetic".into(),
        epoch: Uuid::new_v4(),
        root: path.path().into(),
        engine_update: Arc::default(),
        terminals: Arc::default(),
        terminal_records: Arc::default(),
    };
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

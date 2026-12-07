use super::*;
use crate::management::{
    ConfigEdit, ConfigKind, Management, PluginAction, PluginEdit, ResourceEdit, ResourceKind, Scope,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResourceQuery {
    scope: Option<Scope>,
    kind: Option<ResourceKind>,
    name: Option<String>,
    plugin: Option<String>,
    option: Option<String>,
}

#[derive(Default, Deserialize)]
pub(super) struct RootExpectation {
    root_path: Option<PathBuf>,
    root_environment: Option<String>,
}

fn selected(
    app: &App,
    workspace_id: &str,
    root_id: &str,
    expected: RootExpectation,
) -> Result<Management> {
    let (root, native_engine, wsl_selection) = {
        let host = app.lock()?;
        if host.stopping {
            return Err(ApiError::conflict("Host is shutting down"));
        }
        let root = store::root(&host.db, workspace_id, root_id)?;
        match (expected.root_path, expected.root_environment) {
            (None, None) => {}
            (Some(path), Some(environment))
                if root.path == path && root.environment == environment => {}
            (Some(_), Some(_)) => {
                return Err(ApiError::conflict(
                    "The execution root changed. Refresh the workspace and review the target again.",
                ));
            }
            _ => return Err(ApiError::bad("Supply both the root path and environment")),
        }
        host.require_omp_available(&root.environment)?;
        let wsl_selection = root
            .wsl()?
            .map(|target| {
                engines::wsl_selection(&host.db, &root).map(|selection| (target, selection))
            })
            .transpose()?;
        (root, host.engine.clone(), wsl_selection)
    };
    if let Some((target, selection)) = wsl_selection {
        let executable = engines::probe_wsl_selection(&target, &selection)?;
        return Management::for_wsl(&root, executable).map_err(management_error);
    }
    if root.environment != "windows" {
        return Err(ApiError::bad("Unsupported workspace environment"));
    }
    native_management(native_engine, root.path)
}

fn native_management(native_engine: engines::EngineInfo, cwd: PathBuf) -> Result<Management> {
    if native_engine.version.as_deref() != Some(crate::install::PINNED_VERSION)
        || native_engine.error.is_some()
    {
        return Err(ApiError::conflict("Select the pinned native OMP engine"));
    }
    let path = native_engine
        .path
        .ok_or_else(|| ApiError::conflict("Select the pinned native OMP engine"))?;
    Management::new(path, cwd).map_err(management_error)
}

fn management_error(error: io::Error) -> ApiError {
    match error.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => {
            ApiError::bad(error.to_string())
        }
        io::ErrorKind::AlreadyExists => ApiError::conflict(error.to_string()),
        io::ErrorKind::TimedOut => ApiError(StatusCode::GATEWAY_TIMEOUT, error.to_string()),
        _ => error.into(),
    }
}

async fn run(
    app: App,
    ids: (String, String),
    expected: RootExpectation,
    operation: impl FnOnce(Management) -> io::Result<Value> + Send + 'static,
) -> Result<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let management = selected(&app, &ids.0, &ids.1, expected)?;
        operation(management).map(Json).map_err(management_error)
    })
    .await
    .map_err(|_| ApiError::internal("OMP management did not finish"))?
}

async fn global_operation(app: App, edit: Option<ConfigEdit>) -> Result<Json<Value>> {
    if let Some(edit) = &edit
        && (!edit.confirmed
            || edit.scope != Scope::User
            || !matches!(edit.kind, ConfigKind::Setting | ConfigKind::Role))
    {
        return Err(ApiError::bad(
            "Expected a confirmed global setting or model role change",
        ));
    }
    tokio::task::spawn_blocking(move || {
        let engine = {
            let host = app.lock()?;
            if host.stopping {
                return Err(ApiError::conflict("Host is shutting down"));
            }
            host.require_omp_available("windows")?;
            host.engine.clone()
        };
        let management = native_management(engine, app.profile.path().to_owned())?;
        if let Some(edit) = edit {
            management.edit_config(edit).map_err(management_error)?;
            Ok(Json(json!({"ok":true})))
        } else {
            management
                .global_settings()
                .map(Json)
                .map_err(management_error)
        }
    })
    .await
    .map_err(|_| ApiError::internal("Global settings operation did not finish"))?
}

pub(super) async fn inspect_global(State(app): State<App>) -> Result<Json<Value>> {
    global_operation(app, None).await
}

pub(super) async fn edit_global(
    State(app): State<App>,
    Json(edit): Json<ConfigEdit>,
) -> Result<Json<Value>> {
    global_operation(app, Some(edit)).await
}

pub(super) async fn inspect(
    State(app): State<App>,
    Path(ids): Path<(String, String)>,
    Query(query): Query<ResourceQuery>,
) -> Result<Json<Value>> {
    run(
        app,
        ids,
        RootExpectation::default(),
        move |management| match (
            query.scope,
            query.kind,
            query.name,
            query.plugin,
            query.option,
        ) {
            (None, None, None, None, None) => management.inspect(),
            (scope, None, None, Some(plugin), Some(option)) => {
                management.plugin_option(scope.unwrap_or(Scope::User), &plugin, &option)
            }
            (Some(scope), Some(kind), Some(name), None, None) => {
                let resource = management.read_resource(scope, kind, &name)?;
                serde_json::to_value(resource).map_err(io::Error::other)
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Supply scope, kind, and name together, or supply plugin and option together",
            )),
        },
    )
    .await
}

pub(super) async fn config(
    State(app): State<App>,
    Path(ids): Path<(String, String)>,
    Query(expected): Query<RootExpectation>,
    Json(edit): Json<ConfigEdit>,
) -> Result<Json<Value>> {
    if !edit.confirmed {
        return Err(ApiError::bad(
            "Confirm that you trust this OMP configuration change",
        ));
    }
    run(app, ids, expected, move |management| {
        management.edit_config(edit)?;
        Ok(json!({"ok":true}))
    })
    .await
}

#[derive(Deserialize)]
pub(super) struct SkillQuery {
    q: Option<String>,
}

pub(super) async fn skills(
    State(app): State<App>,
    Path(ids): Path<(String, String)>,
    Query(query): Query<SkillQuery>,
) -> Result<Json<Value>> {
    run(app, ids, RootExpectation::default(), move |management| {
        management.skills(query.q.as_deref())
    })
    .await
}

pub(super) async fn resource(
    State(app): State<App>,
    Path(ids): Path<(String, String)>,
    Query(expected): Query<RootExpectation>,
    Json(edit): Json<ResourceEdit>,
) -> Result<Json<Value>> {
    if !edit.confirmed {
        return Err(ApiError::bad(
            "Confirm that you trust this OMP configuration change",
        ));
    }
    let host = app.clone();
    run(app, ids, expected, move |management| {
        let scope = edit.scope;
        let refresh = matches!(edit.kind, ResourceKind::Skill | ResourceKind::Command);
        management.edit_resource(edit)?;
        if refresh && let Some(cwd) = management.windows_cwd() {
            session::resources_changed(&host, cwd, scope);
        }
        Ok(json!({"ok":true}))
    })
    .await
}

pub(super) async fn plugin(
    State(app): State<App>,
    Path(ids): Path<(String, String)>,
    Query(expected): Query<RootExpectation>,
    Json(edit): Json<PluginEdit>,
) -> Result<Json<Value>> {
    if !edit.confirmed {
        return Err(ApiError::bad(
            "Confirm that you trust this OMP configuration change",
        ));
    }
    let host = app.clone();
    run(app, ids, expected, move |management| {
        let scope = edit.scope;
        let refresh = matches!(
            edit.action,
            PluginAction::Install
                | PluginAction::Uninstall
                | PluginAction::Upgrade
                | PluginAction::Enable
                | PluginAction::Disable
                | PluginAction::Link
                | PluginAction::SkillInstall
                | PluginAction::SkillUpdate
                | PluginAction::SkillUninstall
                | PluginAction::SkillForget
        );
        if let Some(review) = management.edit_plugin(edit)? {
            return Ok(json!({"script_review":review}));
        }
        if refresh && let Some(cwd) = management.windows_cwd() {
            session::resources_changed(&host, cwd, scope);
        }
        Ok(json!({"ok":true}))
    })
    .await
}

#[cfg(test)]
#[tokio::test]
async fn registered_resource_route_requires_auth_and_confirmation() {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    let fixture = tempfile::tempdir().unwrap();
    let mut db = store::open(&fixture.path().join("workbench.db")).unwrap();
    let workspace = store::add_workspace(
        &mut db,
        "Fixture".into(),
        "Mgmt".into(),
        vec![(fixture.path().into(), "windows".into())],
    )
    .unwrap();
    let root = &workspace.roots[0];
    let uri = format!(
        "/v1/workspaces/{}/roots/{}/management",
        workspace.id, root.id
    );
    let fake_engine = fixture.path().join("omp.exe");
    fs::write(&fake_engine, b"not invoked by a project resource edit").unwrap();
    let app = App {
        host: Arc::new(Mutex::new(Host {
            db,
            engine: EngineInfo {
                path: Some(fake_engine),
                version: Some(crate::install::PINNED_VERSION.into()),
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
        token: "fixture".into(),
        authority: "127.0.0.1:41000".into(),
        epoch: Uuid::new_v4(),
        root: fixture.path().into(),
        profile: Arc::new(crate::management::Scratch::profile().unwrap()),
        engine_update: Arc::default(),
        terminals: Arc::default(),
        terminal_records: Arc::default(),
    };
    let router = api()
        .route_layer(middleware::from_fn_with_state(app.clone(), local_auth))
        .with_state(app);
    for (token, scope, kind, confirmed, expected) in [
        (
            "Bearer wrong",
            "user",
            "setting",
            true,
            StatusCode::UNAUTHORIZED,
        ),
        (
            "Bearer fixture",
            "project",
            "setting",
            true,
            StatusCode::BAD_REQUEST,
        ),
        (
            "Bearer fixture",
            "user",
            "mcp",
            true,
            StatusCode::BAD_REQUEST,
        ),
        (
            "Bearer fixture",
            "user",
            "setting",
            false,
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let request = Request::post("/v1/management/global")
            .header("host", "127.0.0.1:41000")
            .header("authorization", token)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "scope":scope,"kind":kind,"key":"autoResume","value":true,"confirmed":confirmed
                })
                .to_string(),
            ))
            .unwrap();
        assert_eq!(
            router.clone().oneshot(request).await.unwrap().status(),
            expected
        );
    }
    let edit = |token: &str, confirmed, query: &str| {
        Request::post(format!("{uri}/resource{query}"))
            .header("host", "127.0.0.1:41000")
            .header("authorization", token)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "scope":"project","kind":"template","name":"fixture.md",
                    "content":"Fixture template","confirmed":confirmed
                })
                .to_string(),
            ))
            .unwrap()
    };
    let expected_root = format!(
        "?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("root_path", &root.path.to_string_lossy())
            .append_pair("root_environment", &root.environment)
            .finish()
    );
    for (token, confirmed, query, expected) in [
        ("Bearer wrong", true, "", StatusCode::UNAUTHORIZED),
        ("Bearer fixture", false, "", StatusCode::BAD_REQUEST),
        (
            "Bearer fixture",
            true,
            "?root_path=%2Ftmp%2Fprevious&root_environment=windows",
            StatusCode::CONFLICT,
        ),
        (
            "Bearer fixture",
            true,
            "?root_environment=windows",
            StatusCode::BAD_REQUEST,
        ),
        ("Bearer fixture", true, &expected_root, StatusCode::OK),
    ] {
        let response = router
            .clone()
            .oneshot(edit(token, confirmed, query))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        assert_eq!(
            fixture.path().join(".omp/prompts/fixture.md").exists(),
            expected == StatusCode::OK
        );
    }
    let response = router
        .oneshot(
            Request::get(format!("{uri}?scope=project&kind=template&name=fixture.md"))
                .header("host", "127.0.0.1:41000")
                .header("authorization", "Bearer fixture")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 8192).await.unwrap();
    let resource: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(resource["content"], "Fixture template");
    assert_eq!(resource["revision"].as_str().unwrap().len(), 64);
}

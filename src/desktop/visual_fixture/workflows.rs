use super::*;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

fn frame(app: &mut Desktop, events: Vec<Event>) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(760.0, 720.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = app.context.clone().run_ui(input, |ui| {
        app.draw(ui);
        app.history_windows(ui.ctx());
        app.palette_window(ui.ctx());
    });
    output.textures_delta.clear();
    output
}

fn label(output: &egui::FullOutput, name: &str) -> Option<Pos2> {
    output.shapes.iter().find_map(|shape| {
        let egui::Shape::Text(text) = &shape.shape else {
            return None;
        };
        let center = text.pos + text.galley.size() * 0.5;
        (text.galley.text() == name && shape.clip_rect.contains(center)).then_some(center)
    })
}

fn click(app: &mut Desktop, name: &str) {
    let output = frame(app, vec![]);
    let pos = label(&output, name).unwrap_or_else(|| panic!("missing visible control {name}"));
    click_at(app, pos);
}

fn click_at(app: &mut Desktop, pos: Pos2) {
    for pressed in [true, false] {
        frame(
            app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
}

fn key(app: &mut Desktop, modifiers: Modifiers, key: Key) {
    for pressed in [true, false] {
        frame(
            app,
            vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            }],
        );
    }
}

#[test]
fn native_goal_pause_uses_the_session_action_and_preserves_the_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.transcripts.get_mut(SESSION).unwrap().apply(99, json!({
        "type":"goal_updated",
        "goal":{"objective":"Synthetic objective","status":"active","tokenBudget":5000,"tokensUsed":100,"timeUsedSeconds":2}
    }));
    app.open_goal_dialog(SESSION);
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Synthetic objective").is_some());
    click(&mut app, "Pause goal");
    assert!(requests.try_iter().any(
        |request| matches!(request, Request::Http {body:Some(body), ..}
        if body["action"] == "goal" && body["data"]["op"] == "pause")
    ));
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn repeat_loop_routes_the_slash_command_and_shows_controls() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.local.drafts.get_mut(SESSION).unwrap().text = "/loop 3 Check the fixture".into();
    app.submit_message(SESSION);
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { body: Some(body), .. } if body["action"] == "loop"
            && body["data"] == json!({"op":"toggle","args":"3 Check the fixture"})
    )));
    let transcript = app.transcripts.get_mut(SESSION).unwrap();
    transcript.loop_supported = true;
    transcript.apply(
        99,
        json!({"type":"loop_update","status":"running","limit":"3 of 3 iterations remaining"}),
    );
    frame(&mut app, vec![]);
    assert!(label(&frame(&mut app, vec![]), "Loop running").is_some());
    click(&mut app, "Pause loop");
    click(&mut app, "End loop");
    let mut ops = requests.try_iter().filter_map(|request| match request {
        Request::Http {
            body: Some(body), ..
        } if body["action"] == "loop" => body["data"]["op"].as_str().map(str::to_owned),
        _ => None,
    });
    assert_eq!(ops.next().as_deref(), Some("pause"));
    assert_eq!(ops.next().as_deref(), Some("disable"));
}

#[test]
fn plan_mode_routes_the_slash_command_and_requires_an_answer() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.transcripts.get_mut(SESSION).unwrap().plan_supported = true;
    app.local.drafts.get_mut(SESSION).unwrap().text = "/plan".into();
    app.submit_message(SESSION);
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { body: Some(body), .. } if body["action"] == "set_plan_mode"
            && body["data"] == json!({"enabled":true})
    )));
    let transcript = app.transcripts.get_mut(SESSION).unwrap();
    transcript.apply(
        99,
        json!({
            "type":"response","command":"set_plan_mode","success":true,"data":{"enabled":true}
        }),
    );
    transcript.dialogs.push_back(json!({
        "id":"plan-review","method":"confirm","planReview":true,
        "title":"Review plan","message":"# Synthetic plan\n\n".repeat(32),
        "planOptions":{"savePath":"SYNTHETIC_PLAN.md","feedback":"Add test coverage","contextChoices":true}
    }));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Plan mode").is_some());
    assert!(label(&output, "Approve and keep context").is_some());
    assert!(label(&output, "Approve and execute").is_some());
    assert!(label(&output, "Approve and compact context").is_some());
    assert!(label(&output, "Copy plan").is_some());
    assert!(label(&output, "Save plan").is_some());
    assert!(requests.try_iter().all(|request| !matches!(request,
        Request::Http { body: Some(body), .. } if body["action"] == "extension_ui_response"
    )));
    click(&mut app, "Refine plan");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { body: Some(body), .. } if body["action"] == "extension_ui_response"
            && body["data"]["data"] == json!({"action":"refine","feedback":"Add test coverage"})
    )));
    // Note flow: a selection plus a note merges into the TUI feedback format.
    app.plan_target = Some(super::super::view::PlanNoteTarget::Quote(
        "Synthetic plan".to_owned(),
    ));
    app.plan_note_draft = "Be explicit".to_owned();
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Add note").is_some());
    click(&mut app, "Add note");
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Clear notes").is_some());
    click(&mut app, "Refine plan");
    // The first refine cleared the free-text box (dialog responses clear it),
    // so only the note rides along here.
    let feedback = "Refinement feedback on the plan:\n\n## Synthetic plan\n> \"Synthetic plan\"\n- Be explicit\n";
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { body: Some(body), .. } if body["data"]["data"] == json!({"action":"refine","feedback": feedback})
    )));
}

#[test]
fn session_usage_reads_the_current_engine_and_preserves_the_composer() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].clone();
    frame(&mut app, vec![]);
    key(&mut app, Modifiers::CTRL, Key::K);
    frame(&mut app, vec![Event::Text("Session usage".into())]);
    key(&mut app, Modifiers::NONE, Key::Enter);
    let request_id = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                body: Some(body), ..
            } if body["action"] == "get_session_stats" => body["id"].as_str().map(str::to_owned),
            _ => None,
        })
        .expect("native session statistics request");
    let mut response = json!({
        "id":"old-request","type":"response","command":"get_session_stats","success":true,
        "data":{"sessionId":"fixture-session","tokens":{"input":1234,"output":567},"cost":0.0123,
            "diagnostics":[{"title":"OMP runtime","rows":[{"label":"Build","value":"Synthetic desktop build"}]}]}
    });
    let replay = |app: &mut Desktop, seq, event| {
        app.apply_reply(
            Reply::Events(SESSION.into()),
            Ok(json!({
                "events":[{"seq":seq,"event":event}], "cursor":seq, "gap":false,
                "status":"idle","epoch":"fixture","pending":[],"attached":true
            })),
        )
        .unwrap();
    };
    replay(&mut app, 5, response.clone());
    assert!(label(&frame(&mut app, vec![]), "Loading usage…").is_some());
    response["id"] = json!(request_id);
    replay(&mut app, 6, response);
    frame(&mut app, vec![]);
    let usage = frame(&mut app, vec![]);
    for name in ["fixture-session", "1234", "567", "0.0123"] {
        assert!(label(&usage, name).is_some(), "{name} is missing");
    }
    click(&mut app, "Diagnostics");
    let diagnostics = frame(&mut app, vec![]);
    assert!(label(&diagnostics, "Synthetic desktop build").is_some());
    assert!(label(&diagnostics, "1234").is_none());
    click(&mut app, "Close");
    assert!(app.session_usage.is_none());
    assert_eq!(app.local.drafts[SESSION], draft);
    app.local.drafts.get_mut(SESSION).unwrap().text = "/session info".into();
    app.submit_message(SESSION);
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), ..} if body["action"] == "get_session_stats"
    )));
}

#[test]
fn new_omp_session_clears_the_loop_transcript_and_preserves_the_draft() {
    let (mut app, _) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].clone();
    let transcript = app.transcripts.get_mut(SESSION).unwrap();
    assert!(!transcript.messages.is_empty());
    transcript.apply(
        99,
        json!({"type":"loop_update","status":"running","limit":"1 iteration remaining"}),
    );
    transcript.apply(
        100,
        json!({"type":"response","command":"new_session","success":true,"data":{"cancelled":true}}),
    );
    assert!(!transcript.messages.is_empty());
    transcript.apply(
        101,
        json!({"type":"response","command":"new_session","success":true,"data":{"cancelled":false}}),
    );
    assert!(transcript.messages.is_empty());
    assert_eq!(transcript.repeat_loop.as_ref().unwrap().0, "Loop running");
    assert_eq!(app.local.drafts[SESSION], draft);
}

#[test]
fn composer_routes_session_commands_without_using_the_delivery_mode() {
    for (command, action, payload) in [
        ("/new", "new_session", json!({})),
        ("/clear", "clear_context", json!({})),
        ("/fresh", "prompt", json!({"message":"/fresh"})),
    ] {
        let (mut app, requests) =
            fixture(egui::Context::default(), "discussion", state::Theme::Light);
        app.mode = "steer";
        app.local.drafts.get_mut(SESSION).unwrap().text = command.into();
        app.submit_message(SESSION);
        assert!(requests.try_iter().any(|request| matches!(request,
            Request::Http {body:Some(body), ..} if body["action"] == action && body["data"] == payload)));
    }
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.local.drafts.get_mut(SESSION).unwrap().text = "/resume fixture-id".into();
    app.submit_message(SESSION);
    let history = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply: Reply::HistoryList(id),
                query,
                body: None,
                ..
            } if query == vec![("q", "fixture-id".into())] => Some(id),
            _ => None,
        })
        .unwrap();
    assert!(!app.local.drafts.contains_key(SESSION));
    app.apply_reply(Reply::HistoryList(history), Ok(json!({
        "sessions":[{"id":"fixture-id","path":"C:/Fixture/previous.jsonl","name":"Earlier conversation"}],
        "truncated":false
    }))).unwrap();
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {reply:Reply::SessionCreated, body:Some(body), ..}
            if body["resume"] == "C:/Fixture/previous.jsonl")));
}

#[test]
fn foreign_history_picker_imports_the_selected_source_file() {
    for source in ["claude", "codex"] {
        let (mut app, requests) =
            fixture(egui::Context::default(), "discussion", state::Theme::Light);
        app.local.drafts.get_mut(SESSION).unwrap().text = format!("/resume @{source}");
        app.submit_message(SESSION);
        let suffix = format!("/foreign-sessions/{source}");
        let id = requests
            .try_iter()
            .find_map(|request| match request {
                Request::Http {
                    reply: Reply::HistoryList(id),
                    path,
                    body: None,
                    ..
                } if path.ends_with(&suffix) => Some(id),
                _ => None,
            })
            .unwrap();
        let source_path = "C:/Fixture/source.jsonl";
        app.apply_reply(Reply::HistoryList(id), Ok(json!({
            "sessions":[{"id":"source-id","path":source_path,"name":"Saved conversation","cwd":"C:/Original"}],
            "truncated":false
        }))).unwrap();
        frame(&mut app, vec![]);
        click(&mut app, "Import");
        assert!(requests.try_iter().any(|request| matches!(request,
            Request::Http { reply: Reply::SessionCreated, path, body: Some(body), .. }
                if path.ends_with(&suffix) && body == json!({"id":"source-id","path":source_path}))));
    }
}

#[test]
fn session_boundary_drops_a_stale_history_page_in_the_same_poll() {
    let (mut app, _) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].clone();
    app.history.drains.insert(
        SESSION.into(),
        crate::desktop::history::PageDrain::new("old".into()),
    );
    app.apply_reply(Reply::Events(SESSION.into()), Ok(json!({
        "events":[
            {"seq":99,"event":{"id":"old","type":"response","command":"get_messages_page","success":true,
                "data":{"totalMessages":1,"messages":[{"role":"user","content":"Previous session"}]}}},
            {"seq":100,"event":{"type":"response","command":"new_session","success":true,
                "data":{"cancelled":false}}}
        ],
        "cursor":100,"gap":false,"status":"idle","epoch":"fixture","pending":[],"attached":true
    }))).unwrap();
    assert!(app.transcripts[SESSION].messages.is_empty());
    assert!(!app.history.drains.contains_key(SESSION));
    assert_eq!(app.local.drafts[SESSION], draft);
}

#[test]
fn session_delete_confirms_the_saved_identity_before_sending() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let saved = uuid::Uuid::new_v4().to_string();
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .deletable_session_id = Some(saved.clone());
    app.local.drafts.get_mut(SESSION).unwrap().text = "/session:delete".into();
    app.submit_message(SESSION);
    assert!(requests.try_iter().all(|request| !matches!(request,
        Request::Http {body:Some(body), ..} if body["action"] == "delete_session" || body["action"] == "prompt")));
    assert!(
        matches!(&app.form, Some(Form::DeleteSession {session_id, ..}) if session_id == &saved)
    );
    frame(&mut app, vec![]);
    assert!(label(&frame(&mut app, vec![]), &saved).is_some());
    click(&mut app, "Delete history");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), ..} if body["action"] == "delete_session"
            && body["data"] == json!({"sessionId":saved,"confirmed":true}))));
}

#[test]
fn guided_goal_returns_to_the_composer_without_consuming_the_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.transcripts.get_mut(SESSION).unwrap().guided_goal = true;
    app.open_goal_dialog(SESSION);
    frame(&mut app, vec![]);
    click(&mut app, "Guided goal");
    assert!(requests.try_iter().any(
        |request| matches!(request, Request::Http { body:Some(body), .. }
        if body["action"] == "goal" && body["data"]["op"] == "guide")
    ));
    assert!(app.goal_dialog.is_none());
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn extension_terminal_renders_pty_output_and_routes_keys_by_terminal_id() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.hello
        .as_mut()
        .unwrap()
        .capabilities
        .push("extension-terminal".into());
    app.transcripts.get_mut(SESSION).unwrap().dialogs.push_back(json!({
        "type":"extension_ui_request","id":"fixture-editor","method":"custom",
        "overlay":true,"fullscreen":true,"columns":80,"rows":24,"lines":[],
        "terminal":{"id":"fixture-pty","offset":0,"data":STANDARD.encode(b"\x1b[2J\x1b[HFixture editor in PTY")}
    }));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![Event::Text("q".into())]);
    assert!(label(&output, "Fixture editor in PTY").is_some());
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { body:Some(body), .. } if body["action"] == "extension_ui_response"
        && body["data"]["data"] == json!({"input":"q","terminalId":"fixture-pty"})
    )));
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn fullscreen_extension_uses_the_workbench_and_keeps_its_styled_grid() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .dialogs
        .push_back(json!({
            "type":"extension_ui_request","id":"fixture-fullscreen","method":"custom",
            "overlay":true,"fullscreen":true,
            "lines":["\x1b[38;2;34;56;78;48;2;210;220;230;4mStyled fixture\x1b[0m"]
        }));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Projects").is_none());
    assert!(label(&output, "Cancel extension").is_some());
    assert!(label(&output, &draft).is_none());
    let text = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Styled fixture" => Some(text),
            _ => None,
        })
        .expect("styled extension row");
    assert!(text.pos.x < 8.0 && text.pos.y < 8.0, "{:?}", text.pos);
    let style = &text.galley.job.sections[0].format;
    assert_eq!(style.color, egui::Color32::from_rgb(34, 56, 78));
    assert_eq!(style.background, egui::Color32::from_rgb(210, 220, 230));
    assert!(style.underline.width > 0.0);
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), ..}
        if body["data"]["data"]["columns"].as_u64().is_some_and(|cols| cols >= 88)
        && body["data"]["data"]["rows"].as_u64().is_some_and(|rows| rows >= 40)
    )));
    render::apply_accessibility(
        &app.context,
        app.local.view.accessibility,
        native::SystemAccessibility {
            contrast: Some(render::SystemContrast {
                background: egui::Color32::BLACK,
                foreground: egui::Color32::YELLOW,
                link: egui::Color32::LIGHT_BLUE,
                highlight: egui::Color32::WHITE,
            }),
            ..Default::default()
        },
    );
    let high_contrast = frame(&mut app, vec![]);
    assert!(
        high_contrast
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "Styled fixture"
                    && text.galley.job.sections.first().is_some_and(|section|
                        section.format.color == egui::Color32::YELLOW
                        && section.format.background == egui::Color32::TRANSPARENT)
            ))
    );
    click(&mut app, "Cancel extension");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), ..} if body["data"]["cancelled"] == true
    )));
    app.transcripts.get_mut(SESSION).unwrap().dialogs.clear();
    frame(&mut app, vec![]);
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn extension_click_uses_the_painted_row_and_revision() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .dialogs
        .push_back(json!({
            "type":"extension_ui_request","id":"fixture-pointer","method":"custom",
            "overlay":false,"mouse":"click","columns":48,"paint":7,
            "lines":["Fixture first row","\x1b[32mFixture second row\x1b[0m"]
        }));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let start = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Fixture second row" => Some(text.pos),
            _ => None,
        })
        .expect("visible second row");
    click_at(&mut app, start + egui::vec2(2.0, 4.0));
    let presses: Vec<_> = requests
        .try_iter()
        .filter_map(|request| match request {
            Request::Http {
                body: Some(body), ..
            } if body["data"]["data"]["paint"] == 7 => {
                body["data"]["data"]["input"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert!(
        presses.iter().any(|input| input == "\x1b[<0;1;2M"),
        "{presses:?}"
    );
}

#[test]
fn inline_extension_replaces_composer_and_returns_to_its_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .dialogs
        .push_back(json!({
            "type":"extension_ui_request","id":"fixture-inline","method":"custom","overlay":false,
            "lines":["Fixture inline control"]
        }));
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![Event::Text("q".into())]);
    assert!(label(&output, "Fixture inline control").is_some());
    assert!(label(&output, "Coalesce within one batch").is_some());
    assert!(label(&output, &draft).is_none());
    assert!(requests.try_iter().any(
        |request| matches!(request, Request::Http { body:Some(body), .. }
        if body["action"] == "extension_ui_response" && body["data"]["id"] == "fixture-inline"
        && body["data"]["data"]["input"] == "q")
    ));
    app.transcripts.get_mut(SESSION).unwrap().dialogs.clear();
    frame(&mut app, vec![]);
    frame(&mut app, vec![Event::Text("!".into())]);
    assert_eq!(app.local.drafts[SESSION].text, format!("{draft}!"));
}

#[test]
fn custom_extension_keeps_raw_keys_out_of_the_composer() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    app.transcripts.get_mut(SESSION).unwrap().dialogs.push_back(json!({
        "type":"extension_ui_request","id":"fixture-custom","method":"custom","lines":["Fixture interactive rows"]
    }));
    frame(&mut app, vec![]);
    let out = frame(&mut app, vec![]);
    assert!(label(&out, "Fixture interactive rows").is_some());
    frame(&mut app, vec![Event::Text("q".into())]);
    assert!(requests.try_iter().any(
        |request| matches!(request, Request::Http { body:Some(body), .. }
        if body["action"] == "extension_ui_response" && body["data"]["id"] == "fixture-custom"
        && body["data"]["data"]["input"] == "q")
    ));
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn extension_widgets_surround_the_composer_and_clear_with_the_snapshot() {
    let (mut app, _) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .extension_presentation = serde_json::from_value(json!({
        "statuses":{"fixture":"Fixture status"},
        "widgets":{
            "above":{"lines":["Fixture above"],"below_editor":false},
            "below":{"lines":["Fixture below"],"below_editor":true}
        }
    }))
    .unwrap();
    frame(&mut app, vec![]);
    let out = frame(&mut app, vec![]);
    let draft = &app.local.drafts[SESSION].text;
    let composer = label(&out, draft).expect("composer draft").y;
    assert!(label(&out, "Fixture above").unwrap().y < composer);
    assert!(label(&out, "Fixture below").unwrap().y > composer);
    assert!(label(&out, "Fixture status").is_some());
    app.transcripts
        .get_mut(SESSION)
        .unwrap()
        .extension_presentation = Default::default();
    let out = frame(&mut app, vec![]);
    assert!(label(&out, "Fixture above").is_none() && label(&out, "Fixture below").is_none());
}

#[test]
fn mcp_oauth_opens_the_browser_only_after_a_click() {
    let (mut app, _requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let fixture_url = "http://127.0.0.1:8123/authorize?state=fixture";
    app.transcripts.get_mut(SESSION).unwrap().mcp_auth_url = Some(fixture_url.into());
    let output = frame(&mut app, vec![]);
    assert!(
        !output
            .platform_output
            .commands
            .iter()
            .any(|command| matches!(command, egui::OutputCommand::OpenUrl(_)))
    );
    let pos = label(&output, "Open authorization in browser").unwrap();
    let mut opened = false;
    for pressed in [true, false] {
        let output = frame(
            &mut app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        opened |= output.platform_output.commands.iter().any(|command| {
            matches!(command,
            egui::OutputCommand::OpenUrl(url) if url.url == fixture_url)
        });
    }
    assert!(opened);
}

#[test]
fn quick_role_picker_uses_omp_results_without_editing_the_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.hello
        .as_mut()
        .unwrap()
        .capabilities
        .push("model-picker".into());
    let draft = app.local.drafts[SESSION].text.clone();
    app.open_model_picker(true);
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                body: Some(body), ..
            } if body["action"] == "get_model_picker" && body["data"]["query"] == "@" => {
                body["id"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .unwrap();
    app.model_picker.as_mut().unwrap().event(SESSION,&json!({
        "id":id,"type":"response","command":"get_model_picker","success":true,
        "data":{"rows":[{"provider":"fixture","id":"model","name":"Fixture","role":"slow","thinkingLevel":"high"}],
            "total":1,"recent":0}
    }));
    frame(&mut app, vec![]);
    click(&mut app, "Use model");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), ..} if body["action"] == "set_model"
        && body["data"] == json!({"provider":"fixture","modelId":"model","role":"slow","thinkingLevel":"high"}))));
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn compact_tools_return_to_the_focused_draft() {
    let (mut app, _requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    for (name, tab) in [
        ("Review", SideTab::Review),
        ("Files", SideTab::Files),
        ("Terminal", SideTab::Terminal),
    ] {
        let draft = app.local.drafts[SESSION].text.clone();
        click(&mut app, name);
        assert!(app.tool_fills_window(), "{name}");
        assert_eq!(app.local.view.side_tab, tab);
        click(&mut app, "Back to conversation");
        frame(&mut app, vec![]);
        assert!(!app.local.view.side_open);
        assert_eq!(app.local.drafts[SESSION].text, draft);
        frame(&mut app, vec![Event::Text("!".into())]);
        assert_eq!(
            app.local.drafts[SESSION].text,
            format!("{draft}!"),
            "{name}"
        );
    }
}

#[test]
fn keyboard_shortcuts_focus_palette_and_find_without_editing_the_draft() {
    let (mut app, _requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].text.clone();
    frame(&mut app, vec![]);
    key(&mut app, Modifiers::CTRL, Key::K);
    assert!(label(&frame(&mut app, vec![]), "Search workspace files").is_some());
    let palette = frame(&mut app, vec![Event::Text("Open Git".into())]);
    assert!(label(&palette, "Open Git review").is_some());
    assert!(label(&palette, "Search workspace files").is_none());
    key(&mut app, Modifiers::NONE, Key::Escape);
    key(&mut app, Modifiers::CTRL, Key::F);
    frame(&mut app, vec![Event::Text("destination".into())]);
    let find = frame(&mut app, vec![]);
    assert!(label(&find, "1 / 2").is_some());
    key(&mut app, Modifiers::NONE, Key::Escape);
    assert!(app.transcript_view.search.is_none());
    assert_eq!(app.local.drafts[SESSION].text, draft);
}

#[test]
fn reconnect_click_preserves_the_current_session_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let draft = app.local.drafts[SESSION].clone();
    app.apply_reply(Reply::Disconnected, Ok(Value::Null))
        .unwrap();
    assert!(label(&frame(&mut app, vec![]), "Disconnected").is_some());
    assert!(!requests.try_iter().any(|r| matches!(r, Request::Connect)));

    click(&mut app, "Reconnect");
    assert!(app.connecting);
    assert_eq!(
        requests
            .try_iter()
            .filter(|r| matches!(r, Request::Connect))
            .count(),
        1
    );
    app.apply_reply(
        Reply::Connect,
        Ok(json!({"version":1,"engine":{},"capabilities":[]})),
    )
    .unwrap();
    let connected = frame(&mut app, vec![]);
    assert!(app.hello.is_some() && !app.connecting);
    assert!(label(&connected, "Reconnect").is_none());
    assert_eq!(app.local.view.session.as_deref(), Some(SESSION));
    assert_eq!(app.local.drafts[SESSION], draft);
    assert!(label(&connected, &draft.text).is_some());
}

#[test]
fn pending_session_approval_renders_without_answering() {
    let (mut app, _requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let transcript = app.transcripts.get_mut(SESSION).unwrap();
    transcript.apply(
        transcript.cursor + 1,
        json!({
            "type":"extension_ui_request", "id":"approval", "method":"confirm",
            "title":"Change approval", "message":"Apply the proposed change?"
        }),
    );
    frame(&mut app, vec![]);
    let approval = frame(&mut app, vec![]);
    for name in [
        "Change approval",
        "Apply the proposed change?",
        "Confirm",
        "Decline",
    ] {
        assert!(label(&approval, name).is_some(), "missing {name}");
    }
    assert_eq!(
        app.transcripts[SESSION].dialogs.front().unwrap()["id"],
        "approval"
    );
}

#[test]
fn settings_opens_from_both_layouts_and_returns_to_the_draft() {
    for sidebar in [true, false] {
        let (mut app, requests) =
            fixture(egui::Context::default(), "discussion", state::Theme::Light);
        app.local.view.navigator_open = sidebar;
        let draft = app.local.drafts[SESSION].text.clone();
        click(&mut app, "Settings");
        frame(&mut app, vec![]);
        let inspect = requests
            .try_iter()
            .find_map(|request| match request {
                Request::Http {
                    reply: Reply::Management(id),
                    ..
                } => Some(id),
                _ => None,
            })
            .unwrap();
        app.apply_management(inspect, Ok(json!({"settings":{
            "effective":{"autoResume":{"type":"boolean"},"loop.mode":{"type":"enum","value":"reset"}},
            "project":{"loop.mode":{"value":"reset"}},
            "global_effective":{"loop.mode":{"value":"prompt"}}
        }})));
        let global = frame(&mut app, vec![]);
        assert!(label(&global, "autoResume").is_some());
        assert!(label(&global, "prompt").is_some());
        if sidebar {
            click(&mut app, "Project");
            assert!(label(&frame(&mut app, vec![]), "reset").is_some());
        }
        click(&mut app, "On");
        assert!(label(&frame(&mut app, vec![]), "Confirm OMP change").is_some());
        click(&mut app, "Confirm and apply");
        assert!(requests.try_iter().any(|request| matches!(request,
            Request::Http {body: Some(body), ..} if body["key"] == "autoResume" && body["value"] == true && body["scope"] == if sidebar {"project"} else {"user"})));
        click(&mut app, "Appearance");
        click(&mut app, "Dark");
        assert!(matches!(app.local.view.theme, state::Theme::Dark));
        click(&mut app, "Host");
        assert!(label(&frame(&mut app, vec![]), "OMP installation…").is_some());
        click(&mut app, "Providers");
        assert!(label(&frame(&mut app, vec![]), "Sign in to a provider…").is_some());
        click(&mut app, "OMP configuration");
        click(&mut app, "Back to workbench");
        assert!(app.settings.is_none());
        assert_eq!(app.local.drafts[SESSION].text, draft);
        assert_eq!(app.local.view.navigator_open, sidebar);
    }
}

#[test]
fn configuration_commands_open_native_settings_pages() {
    for (command, page) in [
        ("/settings", "OMP configuration"),
        ("/setup providers", "Providers"),
        ("/plugins list", "Plugins"),
        ("/skills installed", "Skills"),
    ] {
        let (mut app, requests) =
            fixture(egui::Context::default(), "discussion", state::Theme::Light);
        app.local.drafts.get_mut(SESSION).unwrap().text = command.into();
        app.submit_message(SESSION);
        assert_eq!(app.management_title(), page);
        assert!(!app.local.drafts.contains_key(SESSION));
        assert!(requests.try_iter().all(|request| !matches!(
            request,
            Request::Http {
                reply: Reply::Action { .. },
                ..
            }
        )));
    }
}

#[test]
fn skills_registry_and_learned_rows_route_through_settings() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    let response = |suffix: &str, query: &[(&'static str, String)]| {
        requests
            .try_iter()
            .find_map(|request| match request {
                Request::Http {
                    reply: Reply::Management(id),
                    path,
                    query: actual,
                    body: None,
                } if path.ends_with(suffix) && actual == query => Some(id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing settings request {suffix} {query:?}"))
    };
    app.local.drafts.get_mut(SESSION).unwrap().text = "/skills search pdf tools".into();
    app.submit_message(SESSION);
    let inspect = response("/management", &[]);
    app.apply_management(inspect, Ok(json!({})));
    frame(&mut app, vec![]);
    let search = response("/management/skills", &[("q", "pdf tools".into())]);
    app.apply_management(
        search,
        Ok(json!({"total":1,"hits":[
            {"scope":"fixture","name":"pdf","version":"1.2.3","description":"Synthetic tools"}
        ]})),
    );
    click(&mut app, "Install…");
    assert!(label(&frame(&mut app, vec![]), "@fixture/pdf@1.2.3").is_some());
    click(&mut app, "Review save");
    frame(&mut app, vec![]);
    click(&mut app, "Confirm and apply");
    let install = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply: Reply::Management(id),
                path,
                body: Some(body),
                ..
            } if path.ends_with("/management/plugin")
                && body["action"] == "skill_install"
                && body.get("approval").is_some_and(Value::is_null) =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap();
    let approval = "a".repeat(64);
    app.apply_management(
        install,
        Ok(json!({"script_review":{
            "id":"@fixture/pdf", "version":"1.2.3", "approval":approval,
            "files":[{"path":"scripts/preview.sh","executable":true}]
        }})),
    );
    frame(&mut app, vec![]);
    let painted = frame(&mut app, vec![]);
    assert!(label(&painted, "@fixture/pdf@1.2.3").is_some());
    assert!(label(&painted, "scripts/preview.sh (executable)").is_some());
    assert!(requests.try_iter().all(|request| !matches!(request,
        Request::Http { body: Some(body), .. } if body["approval"].is_string())));
    click(&mut app, "Approve scripts and apply");
    let installed = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply: Reply::Management(id),
                path,
                body: Some(body),
                ..
            } if path.ends_with("/management/plugin")
                && body["action"] == "skill_install"
                && body["target"] == "@fixture/pdf@1.2.3"
                && body["approval"] == approval =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap();
    app.apply_management(installed, Ok(json!({"ok":true})));
    let refresh = response("/management", &[]);
    app.apply_management(refresh, Ok(json!({})));
    click(&mut app, "Learned");
    let learned = response("/management/skills", &[]);
    app.apply_management(
        learned,
        Ok(json!({"skills":[{
            "name":"fixture-learned","description":"Learned skill","provenance":{
                "generator":"learn","updated":"2025-01-01","sessions":["fixture-session"]}
        }]})),
    );
    assert!(label(&frame(&mut app, vec![]), "fixture-session").is_some());
    click(&mut app, "Forget…");
    assert!(requests.try_iter().all(|request| !matches!(request,
        Request::Http { body: Some(body), .. } if body["action"] == "skill_forget")));
    frame(&mut app, vec![]);
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http { path, body: Some(body), .. }
            if path.ends_with("/management/plugin") && body["action"] == "skill_forget"
                && body["scope"] == "user" && body["confirmed"] == true && body["target"] == "fixture-learned")));
}

#[test]
fn profile_providers_open_and_sign_in_without_a_checkout() {
    for sign_in in [false, true] {
        let (mut app, requests) = fixture(egui::Context::default(), "empty", state::Theme::Light);
        app.hello
            .as_mut()
            .unwrap()
            .capabilities
            .push("provider-profile".into());
        click(&mut app, "Settings");
        frame(&mut app, vec![]);
        let inspect = requests
            .try_iter()
            .find_map(|request| match request {
                Request::ProfileSettings { id, edit: None, .. } => Some(id),
                _ => None,
            })
            .unwrap();
        app.apply_management(inspect, Ok(json!({})));
        click(&mut app, "Providers");
        if sign_in {
            click(&mut app, "Sign in to a provider…");
            assert!(requests.try_iter().any(|request| matches!(request,
                Request::Http { reply: Reply::TerminalCreated, path, body: Some(body), .. }
                    if path == "/v1/terminals/provider-login" && body["scope"] == "profile")));
            app.apply_reply(
                Reply::TerminalCreated,
                Ok(json!({"id":"profile-login",
                "workspace_id":"","root_id":"","cwd":"C:/Fixture/profile",
                "environment":"windows","shell":"omp-login"})),
            )
            .unwrap();
            assert!(app.settings.is_none() && app.local.view.side_open);
            assert_eq!(app.local.view.side_tab, SideTab::Terminal);
            assert!(label(&frame(&mut app, vec![]), "Windows OMP profile").is_some());
        } else {
            click(&mut app, "Models and connection test…");
            assert!(requests.try_iter().any(|request| matches!(request,
                Request::Http { reply: Reply::Providers, path, query, body: None }
                    if path == "/v1/providers" && query == vec![("scope", "profile".into())])));
            app.apply_reply(Reply::Providers, Ok(json!({"agent_dir":"C:/Fixture/agent", "custom_provider_id":"omp-gui-custom",
                "models":[{"provider":"fixture","id":"fixture-model","selector":"fixture/fixture-model"}]
            }))).unwrap();
            frame(&mut app, vec![]);
            click(&mut app, "fixture / fixture-model");
            click(
                &mut app,
                "Send a small model request, which may incur charges",
            );
            click(&mut app, "Check selected model");
            assert!(requests.try_iter().any(|request| matches!(request,
                Request::Http { reply: Reply::ProviderChecked, path, body: Some(body), .. }
                    if path == "/v1/providers/check" && body["scope"] == "profile"
                        && body["model"] == "fixture/fixture-model" && body["confirmed"] == true)));
        }
        assert!(app.workspaces.is_empty() && app.sessions.is_empty());
    }
}

#[test]
fn global_configuration_is_available_without_a_checkout() {
    let (mut app, requests) = fixture(egui::Context::default(), "empty", state::Theme::Light);
    app.hello = None;
    click(&mut app, "Settings");
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|r| match r {
            Request::ProfileSettings { id, edit: None, .. } => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(
        id,
        Ok(json!({
            "settings":{"effective":{"autoResume":{"type":"boolean"}}},
            "plugins":{"npm":[{"name":"fixture-plugin","enabled":true,"manifest":{
                "settings":{"mode":{"type":"enum","values":["safe","fast"]}},
                "features":{"index":{"default":true}}
            }}]}
        })),
    );
    for (tab, action) in [
        ("Skills", "New skill"),
        ("Plugins", "Install plugin…"),
        ("Providers", "Add provider"),
        ("MCP", "Configure MCP"),
    ] {
        click(&mut app, tab);
        assert!(label(&frame(&mut app, vec![]), action).is_some());
    }
    click(&mut app, "Plugins");
    assert!(label(&frame(&mut app, vec![]), "Disable feature").is_some());
    click(&mut app, "Edit option");
    let option_id = requests
        .try_iter()
        .find_map(|r| match r {
            Request::ProfileSettings {
                id,
                route: "plugin_option",
                edit: Some(body),
                ..
            } if body["name"] == "fixture-plugin" && body["option"] == "mode" => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(
        option_id,
        Ok(json!({"source":"configured","value":"fast","secret":false})),
    );
    let out = frame(&mut app, vec![]);
    assert!(label(&out, "mode").is_some());
    assert!(label(&out, "Configured").is_some());
    click(&mut app, "fast");
    click(&mut app, "safe");
    click(&mut app, "Review action");
    assert!(
        label(
            &frame(&mut app, vec![]),
            "Set plugin option · Global · fixture-plugin · mode"
        )
        .is_some()
    );
    key(&mut app, Modifiers::NONE, Key::Escape);
    click(&mut app, "Cancel");
    click(&mut app, "OMP configuration");
    click(&mut app, "On");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(
        |r| matches!(r, Request::ProfileSettings {edit:Some(body), ..}
        if body["scope"] == "user" && body["value"] == true)
    ));
}

#[test]
fn settings_display_stored_values_inline_and_mask_credentials() {
    let (mut app, requests) = fixture(egui::Context::default(), "empty", state::Theme::Light);
    app.hello = None;
    click(&mut app, "Settings");
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|r| match r {
            Request::ProfileSettings { id, edit: None, .. } => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(
        id,
        Ok(json!({"settings":{"effective":{
            "defaultModel":{"type":"string","value":"synthetic-theme"},
            "searxng.token":{"type":"string","redacted":true,"value":"synthetic-secret"}
        }}})),
    );
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "synthetic-theme").is_some());
    assert!(label(&output, "synthetic-secret").is_none());
    assert!(label(&output, "Load value").is_none());
    click(&mut app, "synthetic-theme");
    key(&mut app, Modifiers::COMMAND, Key::A);
    frame(&mut app, vec![Event::Text("updated-theme".into())]);
    click(&mut app, "Save");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(
        |r| matches!(r, Request::ProfileSettings {edit:Some(body), ..}
        if body["scope"] == "user" && body["key"] == "defaultModel" && body["value"] == "updated-theme")
    ));
}

#[test]
fn marketplace_catalog_installs_a_qualified_plugin_without_a_checkout() {
    let (mut app, requests) = fixture(egui::Context::default(), "empty", state::Theme::Light);
    app.hello = None;
    click(&mut app, "Settings");
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|r| match r {
            Request::ProfileSettings { id, edit: None, .. } => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(id, Ok(json!({
        "marketplace_catalogs":[
            {"name":"fixture","plugins":[{"name":"catalog-item","version":"1.0.0","description":"Local sample"}]},
            {"name":"broken","error":"Catalog unavailable. Update the marketplace to reload it."}
        ]
    })));
    click(&mut app, "Plugins");
    click(&mut app, "Marketplaces");
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "catalog-item@fixture").is_some());
    assert!(
        label(
            &output,
            "Catalog unavailable. Update the marketplace to reload it."
        )
        .is_some()
    );
    click(&mut app, "Install");
    click(&mut app, "Review action");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(
        |r| matches!(r, Request::ProfileSettings {route:"plugin", edit:Some(body), ..}
        if body["scope"] == "user" && body["action"] == "install" && body["target"] == "catalog-item@fixture")
    ));
}

#[test]
fn project_marketplace_option_preserves_its_install_scope() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    click(&mut app, "Settings");
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply: Reply::Management(id),
                ..
            } => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(
        id,
        Ok(json!({"plugins":{"marketplace":[{
            "id":"fixture@local","scope":"project","entries":[{"version":"1.0.0"}],
            "settings":{"mode":{"type":"enum","values":["safe","fast"]}}
        }]}})),
    );
    click(&mut app, "Plugins");
    assert!(label(&frame(&mut app, vec![]), "fixture@local · Project · mode").is_some());
    click(&mut app, "Edit option");
    let option_read = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply: Reply::Management(id),
                query,
                body: None,
                ..
            } if query.contains(&("scope", "project".into()))
                && query.contains(&("plugin", "fixture@local".into()))
                && query.contains(&("option", "mode".into())) =>
            {
                Some(id)
            }
            _ => None,
        })
        .unwrap();
    app.apply_management(
        option_read,
        Ok(json!({"source":"default","secret":false,"value":"safe"})),
    );
    click(&mut app, "safe");
    click(&mut app, "fast");
    click(&mut app, "Review action");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(|request| matches!(request,
        Request::Http {body:Some(body), path, ..} if path.ends_with("/management/plugin")
            && body["scope"] == "project" && body["target"] == "fixture@local"
            && body["value"] == "fast" && body["confirmed"] == true)));
}

#[test]
fn existing_provider_shows_configured_fields_and_writes_only_the_change() {
    let (mut app, requests) = fixture(egui::Context::default(), "empty", state::Theme::Light);
    app.hello = None;
    click(&mut app, "Settings");
    frame(&mut app, vec![]);
    let id = requests
        .try_iter()
        .find_map(|r| match r {
            Request::ProfileSettings { id, edit: None, .. } => Some(id),
            _ => None,
        })
        .unwrap();
    app.apply_management(id, Ok(json!({
        "providers":["fixture"],
        "provider_details":{"fixture":{"api":"openai-completions","auth":"apiKey",
            "endpoint_origin":"https://example.test","api_key_configured":true,"model_ids":["fixture-model"]}}
    })));
    click(&mut app, "Providers");
    click(&mut app, "Edit");
    let output = frame(&mut app, vec![]);
    assert!(label(&output, "Configured models · fixture-model").is_some());
    assert!(label(&output, "https://example.test").is_some());
    click(&mut app, "Keep · API key");
    click(&mut app, "None");
    click(&mut app, "Review save");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(
        |r| matches!(r, Request::ProfileSettings {route:"config", edit:Some(body), ..}
        if body["key"] == "fixture" && body["value"] == json!({"auth":"none"}))
    ));
}

#[test]
fn footer_rows_accept_clicks_at_the_far_edge_of_the_narrowest_sidebar() {
    let (mut app, _requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.local.view.navigator_width = 175.0;
    for name in ["Settings", "Commands"] {
        let out = frame(&mut app, vec![]);
        let mut center = label(&out, name).unwrap();
        let mut focused = None;
        for _ in 0..100 {
            key(&mut app, Modifiers::NONE, Key::Tab);
            if let Some(rect) = app
                .context
                .memory(|m| m.focused())
                .and_then(|id| app.context.read_response(id))
                .filter(|r| r.rect.contains(center))
                .map(|r| r.rect)
            {
                focused = Some(rect);
                break;
            }
        }
        let rect = focused.expect("footer row reachable by keyboard");
        assert!(rect.width() >= 140.0 && rect.height() >= 28.0);
        assert!(rect.bottom() + 2.0 < app.context.content_rect().bottom());
        center.x = app.local.view.navigator_width - 19.0;
        click_at(&mut app, center);
        if name == "Settings" {
            assert!(app.settings.is_some());
            click(&mut app, "Back to workbench");
        } else {
            assert!(label(&frame(&mut app, vec![]), "Open Git review").is_some());
        }
    }
}

#[test]
fn removing_a_project_override_sends_only_a_project_reset() {
    let (mut app, requests) = fixture(egui::Context::default(), "settings", state::Theme::Light);
    click(&mut app, "Project");
    click(&mut app, "Remove project override");
    click(&mut app, "Confirm and apply");
    assert!(requests.try_iter().any(|r| matches!(r, Request::Http {body:Some(body), ..}
        if body["key"] == "autoResume" && body["scope"] == "project" && body["value"].is_null() && body["confirmed"] == true)));
}

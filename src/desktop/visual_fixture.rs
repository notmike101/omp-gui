use super::*;
use std::{env, fs, io::Write, path::PathBuf};
use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
use winit::platform::windows::EventLoopBuilderExtWindows;

mod workflows;

const SESSION: &str = "watcher";
const FILE: &str = "src/watcher.rs";

fn fixture(
    ctx: egui::Context,
    scene: &str,
    theme: state::Theme,
) -> (Desktop, std::sync::mpsc::Receiver<Request>) {
    let mut local = ClientState::default();
    local.view.theme = theme;
    local.view.accessibility.high_contrast = scene == "contrast";
    local.view.accessibility.reduced_motion = true;
    let (worker, requests) = api::Worker::disconnected();
    let mut app = Desktop::with_state(ctx, worker, local, None, Default::default());
    app.hello =
        Some(serde_json::from_value(json!({"version":1,"engine":{},"capabilities":[]})).unwrap());
    if scene == "empty" {
        return (app, requests);
    }
    let path = "C:/Projects/atlas";
    app.workspaces.push(
        serde_json::from_value(json!({"id":"atlas","project":"Developer tools",
        "name":"Atlas","roots":[{"id":"main","path":path,"environment":"windows"}],"revision":"1"}))
        .unwrap(),
    );
    for (id, name) in [
        (SESSION, "Coalesce file watcher events"),
        ("tests", "Trace rename ordering"),
    ] {
        app.sessions.push(
            serde_json::from_value(json!({"id":id,"workspace_id":"atlas","root_id":"main",
            "name":name,"status":"idle","cwd":path,"archived":false,"pinned":id == SESSION}))
            .unwrap(),
        );
    }
    app.choose_session(&app.sessions[0].clone());
    let t = app.transcripts.entry(SESSION.into()).or_default();
    t.attached = true;
    t.snapshot_ready = true;
    t.model = Some(json!({"provider":"local", "id":"qwen-coder", "name":"Qwen Coder"}));
    for (i, (role, content)) in [
        ("user", "Saving a file triggers two rebuilds. Can we coalesce watcher events without losing a rename?"),
        ("assistant", "### Coalesce within one batch\nThe editor writes a temporary file, then renames it. Queue each **destination path** once and drain the batch after the debounce interval.\n\n```rust\nfor path in pending.drain() {\n    rebuild(path);\n}\n```\nA second save after the drain still schedules a new build."),
        ("user", "Please cover a burst of writes and a rename in the same directory."),
        ("assistant", "Added both cases. The burst rebuilds once, and the rename rebuilds the destination."),
    ].into_iter().enumerate() {
        t.apply(i as u64 + 1, json!({"type":"message_end","message":{"role":role,"content":content}}));
    }
    app.local.drafts.entry(SESSION.into()).or_default().text =
        "What happens if the destination is deleted before the drain?".into();
    let file = json!({"path":FILE,"index":" ","worktree":"M","binary":false});
    let diff = concat!(
        "diff --git a/src/watcher.rs b/src/watcher.rs\n",
        "--- a/src/watcher.rs\n+++ b/src/watcher.rs\n@@ -18,3 +18,3 @@\n",
        " fn changed(path: PathBuf) {\n-    rebuild(path);\n+    pending.insert(path);\n }"
    );
    app.review = Some(
        serde_json::from_value(json!({"branch":"watcher/coalesce",
        "status":" M src/watcher.rs","diff":diff,"staged":"","token":"fixture","files":[file]}))
        .unwrap(),
    );
    if scene == "settings" {
        app.open_management();
        let id = requests
            .try_iter()
            .find_map(|request| match request {
                Request::Http {
                    reply: Reply::Management(id),
                    ..
                } => Some(id),
                _ => None,
            })
            .expect("in-memory configuration request");
        app.apply_management(id, Ok(json!({"settings":{"effective":{
            "autoResume":{"type":"boolean","description":"Resume the last session when opening OMP.","value":false},
            "defaultThinkingLevel":{"type":"enum","description":"Default reasoning effort for new sessions.","value":"high"},
            "temperature":{"type":"number","description":"Sampling temperature for new requests.","value":0.7},
            "enabledModels":{"type":"array","description":"Model selectors available in the picker."}
        },"user":{"autoResume":{"value":true}},"project":{"autoResume":{"value":false}}}})));
    }
    if scene == "review" {
        app.local.view.side_open = true;
        app.load_review_file(Some(FILE.into()));
        app.apply_reply(
            Reply::ReviewFile(app.request_number),
            Ok(json!({
                "file":file,"token":"fixture","diff":diff,"staged":"",
                "hunks":[{"id":"batch","side":"worktree","header":"@@ -18,3 +18,3 @@"}]
            })),
        )
        .unwrap();
        assert!(!app.loading_side && app.file_review.is_some());
    }
    if scene == "files" {
        app.local.view.side_open = true;
        app.local.view.side_tab = SideTab::Files;
        let entries = ["src", "tests", "Cargo.toml", "README.md"].map(
            |name| json!({"name":name,"path":name,"directory":matches!(name, "src" | "tests")}),
        );
        app.files = Some(serde_json::from_value(json!({"entries":entries})).unwrap());
    }
    if scene == "terminal" {
        app.local.view.side_open = true;
        app.local.view.side_tab = SideTab::Terminal;
        app.apply_reply(
            Reply::TerminalCreated,
            Ok(json!({
                "id":"shell-1","workspace_id":"atlas","root_id":"main",
                "environment":"windows","cwd":path,"shell":"powershell"
            })),
        )
        .unwrap();
        let output = b"PS C:\\Projects\\atlas> cargo test watcher\r\n\r\nrunning 2 tests\r\ntest watcher::rename ... ok\r\ntest watcher::burst ... ok\r\n\r\nPS C:\\Projects\\atlas> ";
        app.apply_reply(Reply::TerminalEvents("shell-1".into()), Ok(json!({
            "bytes":output.as_slice(),"cursor":output.len(),"gap":false,"closed":false,"exit_code":null
        }))).unwrap();
    }
    (app, requests)
}

#[test]
fn switch_session_and_submit_draft() {
    let (mut app, requests) = fixture(egui::Context::default(), "discussion", state::Theme::Light);
    app.choose_session(&app.sessions[1].clone());
    assert_eq!(app.local.view.session.as_deref(), Some("tests"));
    app.choose_session(&app.sessions[0].clone());
    let draft = app.local.drafts[SESSION].text.clone();
    app.submit_message(SESSION);
    let reply = requests
        .try_iter()
        .find_map(|request| match request {
            Request::Http {
                reply,
                body: Some(body),
                ..
            } if body["action"] == "prompt" && body["data"]["message"] == draft => Some(reply),
            _ => None,
        })
        .expect("submitted draft");
    app.apply_reply(reply, Ok(json!({"accepted":true})))
        .unwrap();
    assert!(app.pending.is_empty() && !app.local.drafts.contains_key(SESSION));
}

fn review_frame(app: &mut Desktop, events: Vec<egui::Event>) -> egui::FullOutput {
    let ctx = app.context.clone();
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        },
        |ui| app.draw(ui),
    );
    output.textures_delta.clear();
    output
}

fn click_review(app: &mut Desktop, label: &str) {
    // Modal and popup positions settle on the pass after they open.
    review_frame(app, vec![]);
    let output = review_frame(app, vec![]);
    let tree = output.platform_output.accesskit_update.unwrap();
    let bounds = tree
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
        })
        .unwrap_or_else(|| panic!("missing Review control {label}"));
    let center = ((bounds.x0 + bounds.x1) * 0.5, (bounds.y0 + bounds.y1) * 0.5);
    let pos = egui::pos2(center.0 as f32, center.1 as f32);
    for pressed in [true, false] {
        review_frame(
            app,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

#[test]
fn stage_selected_hunk_through_review() {
    let (mut app, requests) = fixture(egui::Context::default(), "review", state::Theme::Dark);
    click_review(&mut app, "Stage hunk");
    assert!(
        requests
            .try_iter()
            .any(|r| matches!(r, Request::Http {body:Some(body), ..}
        if body == json!({"kind":"stage","path":FILE,"token":"fixture","hunk":"batch"})))
    );
}

#[test]
fn discard_requires_confirmation_after_cancel() {
    for (menu, action, hunk) in [
        ("File actions", "Discard file changes…", false),
        ("Hunk actions", "Discard hunk…", true),
    ] {
        let (mut app, requests) = fixture(egui::Context::default(), "review", state::Theme::Dark);
        let writes = || {
            requests
                .try_iter()
                .filter_map(|r| match r {
                    Request::Http { body, .. } => body,
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for answer in ["Cancel", "Discard"] {
            click_review(&mut app, menu);
            click_review(&mut app, action);
            assert!(app.discard_change.is_some() && writes().is_empty());
            click_review(&mut app, answer);
            assert!(app.discard_change.is_none());
            if answer == "Cancel" {
                assert!(writes().is_empty());
            }
        }
        let mut expected = json!({"kind":"discard","path":FILE,"token":"fixture","confirmed":true});
        if hunk {
            expected["hunk"] = json!("batch");
        }
        assert_eq!(writes(), [expected]);
    }
}

// Check the actual Win32 objects before eframe can create any window.
fn require_inactive_desktop() {
    let expected = env::var("OMP_VISUAL_DESKTOP").expect("run tests/desktop_visual.py");
    assert!(expected.starts_with("OmpVisual-"));
    fn name(handle: HDESK) -> String {
        assert!(!handle.is_null());
        let mut buffer = [0u16; 256];
        let mut bytes = 0;
        assert_ne!(
            unsafe {
                GetUserObjectInformationW(
                    handle,
                    UOI_NAME,
                    buffer.as_mut_ptr().cast(),
                    512,
                    &mut bytes,
                )
            },
            0
        );
        String::from_utf16(&buffer[..bytes as usize / 2 - 1]).unwrap()
    }
    assert_eq!(
        name(unsafe { GetThreadDesktop(GetCurrentThreadId()) }),
        expected
    );
    let input = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    let active = name(input);
    unsafe { CloseDesktop(input) };
    assert_ne!(active, expected);
}

struct Capture {
    app: Desktop,
    _requests: std::sync::mpsc::Receiver<Request>,
    size: egui::Vec2,
    scale: f32,
    output: PathBuf,
    frames: usize,
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.set_pixels_per_point(self.scale);
        self.app.draw(ui);
        if (ctx.content_rect().size() - self.size).length() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(self.size));
            self.frames = 0;
        } else {
            self.frames += 1;
            if self.frames == 8 {
                let path = self.output.clone();
                let finish = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |image| {
                        let mut out = std::io::BufWriter::new(fs::File::create(path).unwrap());
                        writeln!(out, "P6\n{} {}\n255", image.width(), image.height()).unwrap();
                        for pixel in &image.pixels {
                            out.write_all(&pixel.to_array()[..3]).unwrap();
                        }
                        out.flush().unwrap();
                        finish.send_viewport_cmd(egui::ViewportCommand::Close);
                    }),
                ));
            }
        }
        ctx.request_repaint();
    }
}

#[test]
#[ignore = "launch on a new inactive desktop using tests/desktop_visual.py"]
fn capture_native() {
    require_inactive_desktop();
    let config: Value = serde_json::from_str(&env::var("OMP_VISUAL_CASE").unwrap()).unwrap();
    let size = egui::vec2(
        config["width"].as_u64().unwrap() as f32,
        config["height"].as_u64().unwrap() as f32,
    );
    let output = PathBuf::from(config["output"].as_str().unwrap());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(size)
            .with_decorations(false)
            .with_active(false),
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "OMP visual fixture",
        options,
        Box::new(move |cc| {
            render::install(&cc.egui_ctx);
            let theme = if config["theme"] == "light" {
                state::Theme::Light
            } else {
                state::Theme::Dark
            };
            let (app, requests) = fixture(
                cc.egui_ctx.clone(),
                config["scene"].as_str().unwrap(),
                theme,
            );
            Ok(Box::new(Capture {
                app,
                _requests: requests,
                size,
                output,
                scale: config["scale"].as_f64().unwrap() as f32,
                frames: 0,
            }))
        }),
    )
    .unwrap();
}

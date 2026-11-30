use omp_gui::engine::{Engine, EngineEvent};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);

fn fixture_binary(dir: &Path) -> PathBuf {
    let binary = dir.join(format!("engine-child{}", std::env::consts::EXE_SUFFIX));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let source = dir.join("child.rs");
    std::fs::write(&source, include_str!("fixtures/omp/child.rs")).unwrap();
    let status = Command::new(rustc)
        .args(["--edition=2024", "-o"])
        .arg(&binary)
        .arg(source)
        .status()
        .unwrap();
    assert!(status.success());
    binary
}

fn recv(events: &Receiver<EngineEvent>) -> EngineEvent {
    events.recv_timeout(TIMEOUT).expect("engine event")
}

#[test]
fn framing_recovers_and_delivers_all_complete_frames_before_exit() {
    let dir = tempfile::tempdir().unwrap();
    let binary = fixture_binary(dir.path());
    let cwd = dir.path().join("the cwd");
    let context = dir.path().join("extra root");
    std::fs::create_dir(&cwd).unwrap();
    std::fs::create_dir(&context).unwrap();

    let (tx, rx) = channel();
    let mut engine = Engine::spawn(
        &binary,
        &cwd,
        Some("synthetic-session"),
        &[context],
        move |event| {
            let _ = tx.send(event);
        },
    )
    .unwrap();

    assert!(matches!(recv(&rx), EngineEvent::Frame(v) if v["type"] == "ready"));

    let too_large = json!({"type":"prompt","message":"x".repeat(1024 * 1024)});
    assert_eq!(
        engine.send(&too_large).unwrap_err().kind(),
        std::io::ErrorKind::InvalidInput,
    );
    let command = json!({"id":"test-1","type":"prompt","message":"synthetic\n梨"});
    engine.send(&command).unwrap();
    assert!(matches!(recv(&rx), EngineEvent::Frame(v) if v == command));

    engine.send(&json!({"type":"end"})).unwrap();
    assert!(matches!(recv(&rx), EngineEvent::ProtocolError(_)));
    assert!(matches!(recv(&rx), EngineEvent::ProtocolError(_)));
    assert!(matches!(recv(&rx), EngineEvent::Frame(v) if v["type"] == "last"));
    assert!(matches!(recv(&rx), EngineEvent::ProtocolError(_)));
    assert!(matches!(recv(&rx), EngineEvent::Exited));
    assert!(engine.send(&command).is_err());

    #[cfg(windows)]
    {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };

        let (tx, rx) = channel();
        let mut engine = Engine::spawn(&binary, &cwd, Some("hold"), &[], move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        let EngineEvent::Frame(frame) = recv(&rx) else {
            panic!("missing descendant PID");
        };
        let pid = u32::try_from(frame["pid"].as_u64().unwrap()).unwrap();
        // SAFETY: the PID is from our fixture, and the successful handle is owned below.
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null());
        // SAFETY: OpenProcess returned a new, uniquely owned handle.
        let _owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        let large = json!({"type":"prompt","message":"x".repeat(256 * 1024)});
        let mut full = false;
        for _ in 0..12 {
            if let Err(err) = engine.send(&large) {
                assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
                full = true;
                break;
            }
        }
        assert!(full, "the writer queue must fill while a child stalls");
        drop(engine);
        // SAFETY: the owned handle stays live through the wait.
        assert_eq!(unsafe { WaitForSingleObject(handle, 5000) }, WAIT_OBJECT_0);
        match recv(&rx) {
            EngineEvent::ProtocolError(err) => {
                assert!(err.starts_with("OMP stdin write failed"));
                assert!(matches!(recv(&rx), EngineEvent::Exited));
            }
            EngineEvent::Exited => {}
            event => panic!("unexpected engine event {event:?}"),
        }
    }
}

#[cfg(windows)]
#[test]
fn stdout_eof_waits_for_process_and_stdin_failure_interrupts_it() {
    use std::sync::mpsc::RecvTimeoutError;

    let dir = tempfile::tempdir().unwrap();
    let binary = fixture_binary(dir.path());
    let (tx, rx) = channel();
    let engine = Engine::spawn(
        &binary,
        dir.path(),
        Some("early-stdout"),
        &[],
        move |event| {
            let _ = tx.send(event);
        },
    )
    .unwrap();
    assert!(matches!(recv(&rx), EngineEvent::Frame(v) if v["type"] == "closing-stdout"));
    assert!(matches!(
        rx.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout)
    ));
    drop(engine);
    assert!(matches!(recv(&rx), EngineEvent::Exited));

    let (tx, rx) = channel();
    let mut engine = Engine::spawn(
        &binary,
        dir.path(),
        Some("broken-stdin"),
        &[],
        move |event| {
            let _ = tx.send(event);
        },
    )
    .unwrap();
    assert!(matches!(recv(&rx), EngineEvent::Frame(value) if value["type"] == "will-not-read"));
    engine.send(&json!({"type":"get_state"})).unwrap();
    assert!(
        matches!(recv(&rx), EngineEvent::ProtocolError(err) if err.starts_with("OMP stdin write failed"))
    );
    assert!(matches!(recv(&rx), EngineEvent::Exited));
}

#[test]
#[ignore = "run through tests/fixtures/omp/probe.py with the pinned OMP executable"]
fn probe_pinned_omp() {
    use serde_json::Value;
    use std::io::Write;
    use std::process::Stdio;

    fn receive_frame(rx: &Receiver<EngineEvent>) -> Value {
        match recv(rx) {
            EngineEvent::Frame(frame) => frame,
            event => panic!("unexpected engine event {event:?}"),
        }
    }

    fn response(rx: &Receiver<EngineEvent>, id: &str) -> Value {
        loop {
            let frame = receive_frame(rx);
            if frame["type"] == "response" && frame["id"] == id {
                assert_eq!(frame["success"], true, "command {id} failed");
                return frame;
            }
        }
    }

    fn lease(exe: &Path, cwd: &Path, id: &str) -> Value {
        let result = Command::new(exe)
            .current_dir(cwd)
            .args(["session", "lease", "--json", "--", id])
            .output()
            .unwrap();
        assert!(result.status.success(), "OMP lease probe failed");
        serde_json::from_slice(&result.stdout).unwrap()
    }

    let exe = PathBuf::from(std::env::var_os("OMP_PROBE_EXE").unwrap());
    let root = PathBuf::from(std::env::var_os("OMP_PROBE_ROOT").unwrap());
    let cwd = root.join("primary");
    let contexts = [root.join("extra root")];
    let (tx, rx) = channel();
    let mut engine = Engine::spawn(&exe, &cwd, None, &contexts, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();

    let ready = receive_frame(&rx);
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["protocolVersion"], 1);
    assert_eq!(ready["maxFrameBytes"], 1024 * 1024);
    println!(
        "fixture {}",
        json!({"type": ready["type"], "protocolVersion": ready["protocolVersion"], "maxFrameBytes": ready["maxFrameBytes"]})
    );

    for name in [
        "get_state",
        "get_messages",
        "get_available_commands",
        "get_available_models",
        "abort",
    ] {
        engine.send(&json!({"id":name,"type":name})).unwrap();
        let frame = response(&rx, name);
        assert_eq!(frame["command"], name);
        if name == "get_state" {
            assert_eq!(frame["data"]["model"]["id"], "fixture-model");
        }
        println!(
            "fixture {}",
            json!({"type":frame["type"],"id":frame["id"],"command":frame["command"],"success":frame["success"]})
        );
    }

    engine.send(&json!({"id":"prompt","type":"prompt","message":"Ask for the synthetic fixture answer."})).unwrap();
    response(&rx, "prompt");
    let mut streamed = false;
    let mut answered = false;
    loop {
        let frame = receive_frame(&rx);
        match frame["type"].as_str().unwrap() {
            "extension_ui_request" if frame["method"] == "form" => {
                let id = frame["id"].as_str().unwrap();
                engine.send(&json!({"type":"extension_ui_response","id":id,"data":{"answer":"synthetic"}})).unwrap();
                answered = true;
                println!(
                    "fixture {}",
                    json!({"type":frame["type"],"method":frame["method"],"id":"fixture-ui-id"})
                );
            }
            "message_update" => {
                if !streamed {
                    println!("fixture {}", json!({"type":frame["type"]}));
                }
                streamed = true;
            }
            "prompt_result" if frame["id"] == "prompt" => {
                assert_eq!(frame["status"], "completed");
                assert_eq!(frame["agentInvoked"], true);
                println!(
                    "fixture {}",
                    json!({"type":frame["type"],"id":frame["id"],"status":frame["status"],"agentInvoked":frame["agentInvoked"]})
                );
                break;
            }
            _ => {}
        }
    }
    assert!(answered && streamed);
    engine
        .send(&json!({"id":"set-name","type":"set_session_name","name":"Synthetic session"}))
        .unwrap();
    response(&rx, "set-name");
    engine
        .send(&json!({"id":"before-resume","type":"get_state"}))
        .unwrap();
    let state = response(&rx, "before-resume")["data"].clone();
    let session_file = state["sessionFile"].as_str().unwrap();
    let session_id = state["sessionId"].as_str().unwrap();
    assert!(Path::new(session_file).is_file());
    assert_eq!(
        lease(&exe, &cwd, session_id),
        json!({"held":[session_id],"unknown":[]})
    );

    drop(engine);
    while !matches!(recv(&rx), EngineEvent::Exited) {}
    assert_eq!(
        lease(&exe, &cwd, session_id),
        json!({"held":[],"unknown":[]})
    );

    let mut alias = Command::new(&exe)
        .current_dir(&cwd)
        .args(["--mode", "rpc-ui", &format!("--resume={session_id}")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        alias.stdin.as_mut().unwrap(),
        "{}",
        json!({"id":"alias","type":"get_state"})
    )
    .unwrap();
    let output = alias.wait_with_output().unwrap();
    assert!(output.status.success(), "OMP --resume alias probe failed");
    let frame = output
        .stdout
        .split(|&b| b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|frame| frame["id"] == "alias")
        .expect("get_state response from --resume");
    assert_eq!(frame["data"]["sessionId"], session_id);

    let (tx, rx) = channel();
    let mut resumed = Engine::spawn(&exe, &cwd, Some(session_file), &contexts, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    assert_eq!(receive_frame(&rx)["type"], "ready");
    resumed
        .send(&json!({"id":"resumed","type":"get_state"}))
        .unwrap();
    let frame = response(&rx, "resumed");
    assert_eq!(frame["data"]["sessionId"], state["sessionId"]);
    assert_eq!(frame["data"]["sessionName"], "Synthetic session");
    assert!(frame["data"]["messageCount"].as_u64().unwrap() > 0);
    println!(
        "fixture {}",
        json!({"type":frame["type"],"id":frame["id"],"command":frame["command"],"success":frame["success"],"data":{"sessionId":"fixture-session-id","sessionName":frame["data"]["sessionName"],"messageCount":frame["data"]["messageCount"]}})
    );

    resumed
        .send(
            &json!({"id":"repeat","type":"prompt","message":"Ask for a second synthetic answer."}),
        )
        .unwrap();
    response(&rx, "repeat");
    loop {
        let frame = receive_frame(&rx);
        assert_ne!(
            frame["type"], "prompt_result",
            "second turn must request a new form"
        );
        if frame["type"] == "extension_ui_request" && frame["method"] == "form" {
            break;
        }
    }
    drop(resumed);
    while !matches!(recv(&rx), EngineEvent::Exited) {}

    let (tx, rx) = channel();
    let mut fresh = Engine::spawn(&exe, &cwd, None, &contexts, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    assert_eq!(receive_frame(&rx)["type"], "ready");
    fresh
        .send(&json!({"id":"fresh","type":"get_state"}))
        .unwrap();
    let frame = response(&rx, "fresh");
    assert_ne!(frame["data"]["sessionId"], session_id);
    assert_eq!(frame["data"]["messageCount"], 0);
}

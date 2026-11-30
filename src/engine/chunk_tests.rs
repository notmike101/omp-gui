use super::*;
use serde_json::json;
use std::cell::RefCell;

fn run(frames: Vec<Value>) -> Vec<EngineEvent> {
    let wire = frames
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let events = RefCell::new(Vec::new());
    read_frames(BufReader::with_capacity(9, wire.as_bytes()), &|event| {
        events.borrow_mut().push(event);
    })
    .unwrap();
    events.into_inner()
}

fn ready() -> Vec<Value> {
    vec![
        json!({"type":"ready","supportedProtocolVersions":[1,2],"maxReassembledFrameBytes":1024}),
        json!({"type":"response","command":"negotiate_protocol","success":true,"data":{"protocolVersion":2}}),
    ]
}

fn chunks(frame: &[u8]) -> Vec<Value> {
    let split = frame.len() / 2;
    [&frame[..split], &frame[split..]].iter().enumerate().map(|(index,bytes)| {
        json!({"type":"rpc_chunk","chunkId":"one","index":index,"count":2,"byteLength":frame.len(),
            "data":base64::engine::general_purpose::STANDARD.encode(bytes)})
    }).collect()
}

#[test]
fn retrieves_negotiated_utf8_chunks_in_order() {
    let frame = json!({"type":"response","id":"request","data":{"message":"Example Ω"}});
    let mut frames = ready();
    frames.extend(chunks(frame.to_string().as_bytes()));
    let events = run(frames);
    assert!(
        matches!(events.as_slice(), [EngineEvent::Frame(_),EngineEvent::Frame(_),EngineEvent::Frame(out)] if out == &frame)
    );
}

#[test]
fn detects_interrupted_and_inconsistent_chunk_sequences() {
    let response = br#"{"type":"response","id":"request"}"#;
    let pieces = chunks(response);
    let mut frames = ready();
    frames.push(pieces[0].clone());
    frames.push(json!({"type":"agent_end"}));
    frames.push(pieces[1].clone());
    let mut oversized = pieces[0].clone();
    oversized["byteLength"] = json!(1025);
    frames.push(oversized);
    let events = run(frames);
    assert!(matches!(events[2], EngineEvent::ProtocolError(_)));
    assert!(matches!(&events[3],EngineEvent::Frame(frame) if frame["type"] == "agent_end"));
    assert!(matches!(events[4], EngineEvent::ProtocolError(_)));
    assert!(matches!(events[5], EngineEvent::ProtocolError(_)));
}

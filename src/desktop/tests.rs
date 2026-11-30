use super::api::HostFile;
use super::transcript::Transcript;
use serde_json::json;

#[test]
fn host_address_must_be_an_http_loopback_origin() {
    for url in ["http://127.0.0.1:6123", "http://[::1]:6123/"] {
        assert!(HostFile::validate_url(url).is_some(), "{url}");
    }
    for url in [
        "http://127.0.0.1:6123@remote.test",
        "http://127.0.0.1:6123/path",
        "http://127.0.0.1:6123?next=remote.test",
        "https://127.0.0.1:6123",
        "http://192.0.2.1:6123",
    ] {
        assert!(HostFile::validate_url(url).is_none(), "{url}");
    }
}

#[test]
fn streaming_replaces_a_message_without_duplicating_it() {
    let mut transcript = Transcript::default();
    for (seq, kind, text) in [
        (1, "message_start", ""),
        (2, "message_update", "Hey"),
        (3, "message_end", "Hey there"),
    ] {
        transcript.apply(
            seq,
            json!({
                "type": kind, "messageId": "msg-1",
                "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}
            }),
        );
    }
    transcript.apply(3, json!({"type": "message_end", "messageId": "duplicate"}));
    assert_eq!(transcript.messages.len(), 1);
    assert_eq!(transcript.messages[0].text, "Hey there");
    assert_eq!(transcript.cursor, 3);
}

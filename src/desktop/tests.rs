use super::api::HostFile;
use super::transcript::{Message, Transcript};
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

#[test]
fn desktop_state_survives_reopening_without_sharing_drafts_between_sessions() {
    use super::state::{ClientState, Draft, Position, StateStore, Theme};
    let dir = tempfile::tempdir().unwrap();
    let mut store = StateStore::open(dir.path()).unwrap();
    let mut state = ClientState::default();
    state.view.theme = Theme::Light;
    state.view.session = Some("synthetic-b".into());
    state.view.selected.root = "root-b".into();
    state.view.scroll.insert(
        "synthetic-b".into(),
        Position {
            row: 241,
            within: 19.0,
        },
    );
    state.drafts.insert(
        "synthetic-a".into(),
        Draft {
            text: "first draft".into(),
            ..Default::default()
        },
    );
    state.drafts.insert(
        "synthetic-b".into(),
        Draft {
            text: "second draft".into(),
            ..Default::default()
        },
    );
    store.save(&state).unwrap();
    drop(store);
    assert_eq!(
        StateStore::open(dir.path())
            .unwrap()
            .load()
            .unwrap()
            .unwrap(),
        state
    );
    assert!(
        StateStore::open(tempfile::tempdir().unwrap().path())
            .unwrap()
            .load()
            .unwrap()
            .is_none()
    );
}

#[test]
fn restart_restores_offset_inside_a_wrapped_virtual_row() {
    use super::{state::Position, transcript_view::TranscriptView};
    use eframe::egui;
    use std::collections::HashMap;

    let saved = Position {
        row: 2399,
        within: 653.3906,
    };
    let mut positions = HashMap::from([(String::from("session"), saved)]);
    let mut transcript = Transcript::default();
    let mut rows: Vec<_> = (0..=saved.row).map(|_| Message::default()).collect();
    rows[saved.row] = Message::from_wire(&json!({
        "role": "assistant", "content": "Long wrapped message. ".repeat(500)
    }));
    transcript.replace_messages(rows);
    let ctx = egui::Context::default();
    let mut view = TranscriptView::default();
    for width in [420.0, 300.0] {
        let mut viewport_offset = 0.0;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 240.0),
                )),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let output = view.show_rows(
                    ui,
                    egui::ScrollArea::vertical().id_salt("transcript"),
                    "session",
                    &mut transcript,
                    &mut positions,
                    None,
                );
                viewport_offset = output.state.clamped_offset().y;
            });
            frame.textures_delta.clear();
        }
        let actual = positions.get("session").expect("restored above the bottom");
        assert_eq!(actual.row, saved.row);
        assert!((actual.within - saved.within).abs() < 0.1, "{actual:?}");
        let expected = transcript.heights.top(saved.row) + saved.within;
        assert!((viewport_offset - expected).abs() < 0.1);
    }
}

#[test]
fn transcript_index_locates_variable_height_rows_after_measurement() {
    use super::transcript::RowHeights;
    let mut heights = RowHeights::default();
    heights.prepare(500.0, 10_000);
    heights.measure(0, 37.0);
    heights.measure(1, 200.0);
    heights.measure(2, 55.0);
    heights.prepare(500.0, 10_000);
    assert_eq!(heights.row_at(36.0), 0);
    assert_eq!(heights.row_at(37.0), 1);
    assert_eq!(heights.row_at(238.0), 2);
    assert_eq!(heights.top(3), 292.0);
    assert_eq!(heights.row_at(heights.top(9999)), 9999);
}

#[test]
fn split_diff_aligns_replacements_and_keeps_literal_marker_lines() {
    use super::render::split_rows;
    let rows = split_rows(
        "diff --git a/file b/file\n--- a/file\n+++ b/file\n@@ -9,4 +20,3 @@\n here\n---literal\n-old\n+++literal\n tail\n\\ No newline at end of file\n",
    );
    let (left, right) = rows[5].pair().unwrap();
    assert_eq!(
        left.map(|cell| (cell.number, cell.text)),
        Some((10, "--literal"))
    );
    assert_eq!(
        right.map(|cell| (cell.number, cell.text)),
        Some((21, "++literal"))
    );
    assert_eq!(rows[6].pair().unwrap().1, None);
    assert_eq!(rows[7].pair().unwrap().0.unwrap().number, 12);
}

#[test]
fn history_pages_require_matching_ids_and_a_complete_snapshot() {
    use super::history::{PageDrain, PageStep};
    let mut drain = PageDrain::new("first".into());
    let page = json!({"id":"other","success":true,"data":{"totalMessages":2,"nextCursor":"more","messages":[{"role":"user","content":"first"}]}});
    assert!(drain.receive(&page).is_none());
    let mut page = page;
    page["id"] = json!("first");
    assert!(matches!(drain.receive(&page), Some(PageStep::Next(cursor)) if cursor == "more"));
    drain.expect("second".into());
    let last = json!({"id":"second","success":true,"data":{"totalMessages":2,"messages":[{"role":"assistant","content":"second"}]}});
    assert!(
        matches!(drain.receive(&last), Some(PageStep::Complete(messages)) if messages.len() == 2)
    );
}

#[test]
fn a_busy_or_inconsistent_history_page_never_replaces_the_transcript() {
    use super::history::{PageDrain, PageStep};
    let mut drain = PageDrain::new("request".into());
    assert!(matches!(
        drain.receive(&json!({"id":"request","success":false,"code":"session_busy"})),
        Some(PageStep::Wait)
    ));
    assert!(matches!(
        drain.receive(&json!({"id":"request","success":true,"data":{"totalMessages":2,"messages":[{"role":"user","content":"partial"}]}})),
        Some(PageStep::Failed(_))
    ));
}

#[test]
fn a_stale_history_cursor_discards_partial_pages_and_restarts_once() {
    use super::history::{PageDrain, PageStep};
    let first = json!({"id":"first","success":true,"data":{"totalMessages":2,"nextCursor":"more","messages":[{"role":"user","content":"stale"}]}});
    let mut drain = PageDrain::new("first".into());
    assert!(matches!(drain.receive(&first), Some(PageStep::Next(_))));
    drain.expect("next".into());
    let stale =
        json!({"id":"next","success":false,"code":"stale_cursor","error":"History changed"});
    assert!(matches!(drain.receive(&stale), Some(PageStep::Restart)));
    assert!(matches!(drain.receive(&stale), Some(PageStep::Failed(_))));
    drain.expect("restart".into());
    let current = json!({"id":"restart","success":true,"data":{"totalMessages":1,"messages":[{"role":"user","content":"current"}]}});
    assert!(
        matches!(drain.receive(&current), Some(PageStep::Complete(rows)) if rows.len() == 1 && rows[0].text == "current")
    );
}

#[test]
fn command_output_is_bounded_and_independent_of_the_omp_transcript() {
    use super::transcript::Transcript;
    let mut transcript = Transcript::default();
    for seq in 1..=9 {
        transcript.apply(
            seq,
            json!({"type":"command_output","text":format!("Output {seq}")}),
        );
    }
    assert_eq!(transcript.command_output.len(), 8);
    assert_eq!(transcript.command_output.front().unwrap().0, 2);
    transcript.apply(10, json!({"type":"command_output","text":"✓".repeat(6000)}));
    assert!(
        transcript
            .command_output
            .back()
            .unwrap()
            .1
            .contains("Output shortened")
    );
    assert!(transcript.messages.is_empty());
    transcript.new_epoch();
    assert!(transcript.command_output.is_empty());
}

#[test]
fn clear_context_keeps_the_conversation_until_omp_confirms() {
    let mut transcript = Transcript::default();
    transcript.replace_messages(vec![Message::from_wire(&json!({
        "role":"user","content":"Existing conversation"
    }))]);
    transcript.queued[1].push("Queued input".into());
    transcript.apply(1,json!({"type":"response","command":"clear_context","success":false,"error":"Session is busy"}));
    assert_eq!(transcript.messages.len(), 1);
    assert_eq!(transcript.queued[1].len(), 1);
    transcript.apply(2,json!({"type":"response","command":"clear_context","success":true,"data":{"droppedCount":1}}));
    assert!(transcript.messages.is_empty());
    assert!(transcript.queued[1].is_empty());
    assert!(transcript.snapshot_ready);
}

#[test]
fn mcp_result_replaces_previous_reauthorization_action() {
    use super::transcript::Transcript;
    let mut transcript = Transcript::default();
    transcript.apply(
        1,
        json!({"type":"response", "command":"mcp_check", "success":true,
        "data":{"message":"Authentication failed", "reauth_command":"/mcp reauth fixture:auth"}}),
    );
    assert_eq!(
        transcript.mcp_reauth_command.as_deref(),
        Some("/mcp reauth fixture:auth")
    );
    transcript.apply(
        2,
        json!({"type":"response", "command":"mcp_check", "success":true,
        "data":{"message":"Connected", "tools":["echo"]}}),
    );
    assert_eq!(
        transcript.mcp_result.as_deref(),
        Some("Connected\n  • echo")
    );
    assert!(transcript.mcp_reauth_command.is_none());
}

#[test]
fn tool_outcomes_use_the_same_omp_fields_in_stream_and_saved_history() {
    use super::transcript::{Message, Transcript};
    let message = json!({"role":"toolResult","toolName":"read","toolCallId":"fixture",
        "isError":true,"content":[{"type":"text","text":"File unavailable"}]});
    let saved = Message::from_wire(&message);
    assert_eq!(saved.tool_result, Some(("read".into(), Some(true))));
    let mut transcript = Transcript::default();
    transcript.apply(
        1,
        json!({"type":"message_end","messageId":"result","message":message}),
    );
    assert_eq!(transcript.messages[0].tool_result, saved.tool_result);
    assert_eq!(transcript.messages[0].text, saved.text);
}

#[test]
fn attachments_use_image_signatures_instead_of_file_names() {
    use super::native::image_mime;
    assert_eq!(image_mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
    assert_eq!(image_mime(b"RIFF\0\0\0\0WEBP"), Some("image/webp"));
    assert_eq!(image_mime(b"synthetic.jpg"), None);
}

#[test]
fn shared_draft_merges_only_when_local_and_remote_edits_do_not_conflict() {
    use super::shared_draft::{Merge, Revision, merge};
    let base = Revision {
        revision: 4,
        text: "start".into(),
    };
    let remote = Revision {
        revision: 5,
        text: "other client".into(),
    };
    assert_eq!(merge(Some(&base), "start", &remote), Merge::Pull);
    assert_eq!(
        merge(Some(&base), "my unsent edit", &remote),
        Merge::Conflict
    );
    assert_eq!(merge(Some(&base), "my unsent edit", &base), Merge::Keep);
    assert_eq!(merge(Some(&base), "other client", &remote), Merge::Keep);
    assert_eq!(
        merge(None, "recovered local edit", &Revision::default()),
        Merge::Keep
    );
    assert_eq!(
        merge(None, "recovered local edit", &remote),
        Merge::Conflict
    );
}
#[test]
fn queued_messages_only_change_on_authoritative_omp_snapshots() {
    let mut log = super::transcript::Transcript::default();
    log.apply(
        1,
        serde_json::json!({"type":"response","command":"get_state","success":true,
        "data":{"queuedMessages":{"steering":["first"],"followUp":["next"]}}}),
    );
    assert_eq!(
        log.queued,
        [vec!["first".to_owned()], vec!["next".to_owned()]]
    );
    log.apply(
        2,
        serde_json::json!({"type":"response","command":"remove_queued_message","success":true,
        "data":{"removed":true}}),
    );
    assert_eq!(log.queued[0], ["first"]);
    log.apply(
        3,
        serde_json::json!({"type":"queue_update","steering":[],"followUp":["next"]}),
    );
    assert!(log.queued[0].is_empty());
    assert_eq!(log.queued[1], ["next"]);
    log.new_epoch();
    assert!(log.queued.iter().all(Vec::is_empty));
}

#[test]
fn subagent_progress_uses_nested_id_and_terminal_lifecycle_blocks_late_progress() {
    use super::subagents::Roster;
    let mut roster = Roster::default();
    roster.apply(&json!({"type":"subagent_lifecycle","payload":{
        "id":"worker","index":2,"agent":"task","status":"started","parentToolCallId":"call-a"
    }}));
    let progress = json!({"type":"subagent_progress","payload":{
        "index":2,"agent":"task","task":"fixture","parentToolCallId":"call-a",
        "progress":{"id":"worker","status":"running","stage":"Reading output","completionPercent":40}
    }});
    roster.apply(&progress);
    assert_eq!(roster.rows["worker"].progress["stage"], "Reading output");
    roster.apply(&json!({"type":"subagent_lifecycle","payload":{
        "id":"worker","index":2,"agent":"task","status":"aborted","parentToolCallId":"call-a"
    }}));
    roster.apply(&progress);
    assert_eq!(roster.rows["worker"].status, "aborted");
}

#[test]
fn subagent_transcript_applies_only_matching_byte_ranges_and_replaces_on_reset() {
    use super::subagents::{Log, TranscriptPage};
    let mut log = Log::default();
    let first: TranscriptPage = serde_json::from_value(json!({
        "sessionFile":"fixture.jsonl","fromByte":0,"nextByte":130,"reset":false,
        "entries":[],"messages":[{"role":"assistant","content":"first"}]
    }))
    .unwrap();
    log.append(first).unwrap();
    let wrong: TranscriptPage = serde_json::from_value(json!({
        "sessionFile":"fixture.jsonl","fromByte":100,"nextByte":180,"reset":false,"messages":[]
    }))
    .unwrap();
    assert!(log.append(wrong).is_err());
    let reset: TranscriptPage = serde_json::from_value(json!({
        "sessionFile":"fixture.jsonl","fromByte":0,"nextByte":52,"reset":true,
        "messages":[{"role":"user","content":"replacement"}]
    }))
    .unwrap();
    log.append(reset).unwrap();
    assert_eq!(log.next, 52);
    assert_eq!(log.messages.len(), 1);
    assert_eq!(log.messages[0].text, "replacement");
}

#[test]
fn context_usage_requires_both_upstream_values() {
    let mut transcript = Transcript::default();
    for (seq, usage) in [
        (
            1,
            json!({"tokens":123,"contextWindow":32768,"percent":0.375}),
        ),
        (2, json!({"tokens":456})),
    ] {
        transcript.apply(seq, json!({"type":"response","command":"get_state","success":true,"data":{"contextUsage":usage}}));
        assert_eq!(
            transcript.context_usage,
            if seq == 1 { Some((123, 32768)) } else { None }
        );
    }
}

#[test]
fn fresh_desktop_opens_conversation_and_upgrades_keep_explicit_pane_choices() {
    use super::{SideTab, state::ViewState};

    let fresh = ViewState::default();
    assert!(fresh.navigator_open);
    assert!(!fresh.side_open);
    assert!(!fresh.split_diff);

    let saved: ViewState = serde_json::from_value(json!({
        "navigator_open": false, "side_open": true, "side_tab": "Review", "split_diff": true
    }))
    .unwrap();
    assert!(!saved.navigator_open);
    assert!(saved.side_open && saved.split_diff);
    assert_eq!(saved.side_tab, SideTab::Review);
}

#[test]
fn project_roots_restore_independent_views() {
    use super::{
        SideTab,
        state::{RootView, ViewState},
    };
    let mut state = ViewState::default();
    state.root_views.insert(
        "alpha".into(),
        RootView {
            session: Some("alpha-session".into()),
            side_tab: SideTab::Files,
            file_path: "notes.txt".into(),
            editor_line: 7,
            ..Default::default()
        },
    );
    state.root_views.insert(
        "beta".into(),
        RootView {
            session: Some("beta-session".into()),
            split_diff: true,
            ..Default::default()
        },
    );
    let encoded = serde_json::to_vec(&state).unwrap();
    let restored: ViewState = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(restored.root_views["alpha"].file_path, "notes.txt");
    assert_eq!(restored.root_views["alpha"].side_tab, SideTab::Files);
    assert_eq!(
        restored.root_views["beta"].session.as_deref(),
        Some("beta-session")
    );
    assert!(restored.root_views["beta"].split_diff);
    let legacy: ViewState =
        serde_json::from_str(r#"{"session":"legacy","split_diff":true}"#).unwrap();
    assert!(legacy.root_views.is_empty());
    assert_eq!(legacy.session.as_deref(), Some("legacy"));
}

#[test]
fn accessibility_styles_raise_contrast_and_disable_motion() {
    use super::render::{self, BASE, TEXT};
    for theme in [eframe::egui::Theme::Dark, eframe::egui::Theme::Light] {
        let style = render::desktop_style(theme, true, true, None);
        let dark = theme == eframe::egui::Theme::Dark;
        assert_eq!(style.visuals.panel_fill, render::contrast(dark, BASE));
        assert_eq!(
            style.visuals.override_text_color,
            Some(render::contrast(dark, TEXT))
        );
        assert!(style.visuals.selection.stroke.width >= 2.0);
        assert_eq!(style.animation_time, 0.0);
        assert_eq!(
            style.scroll_animation,
            eframe::egui::style::ScrollAnimation::none()
        );
        assert_eq!(style.spacing.scroll.kinetic.decay_time, 0.0);
        assert!(!style.spacing.scroll.kinetic.rubber_band);
    }
}

#[test]
fn windows_contrast_colors_override_brightness_and_keep_selection_readable() {
    use super::render;
    use eframe::egui::{Color32, Theme};
    let system = render::SystemContrast {
        background: Color32::BLACK,
        foreground: Color32::YELLOW,
        link: Color32::LIGHT_BLUE,
        highlight: Color32::WHITE,
    };
    let style = render::desktop_style(Theme::Light, true, false, Some(system));
    assert!(style.visuals.dark_mode);
    assert_eq!(style.visuals.panel_fill, system.background);
    assert_eq!(style.visuals.override_text_color, Some(system.foreground));
    assert_eq!(style.visuals.hyperlink_color, system.link);
    assert_ne!(style.visuals.selection.bg_fill, system.highlight);
    assert_ne!(style.visuals.selection.bg_fill, system.background);
    assert!(render::contrast_ratio(style.visuals.selection.bg_fill, system.foreground) >= 4.5);
}

#[test]
fn terminal_resume_requires_saved_detached_session_and_no_existing_terminal() {
    use super::{api::Session, terminal::can_resume};
    let mut session: Session = serde_json::from_value(json!({
        "id":"synthetic","workspace_id":"w","root_id":"r","name":"Synthetic","status":"detached",
        "cwd":"fixture","archived":false,"pinned":false,"omp_file":"fixture.jsonl"
    }))
    .unwrap();
    assert_eq!(session.environment, "windows");
    assert!(can_resume(&session, Some(false), false));
    assert!(!can_resume(&session, Some(true), false));
    assert!(!can_resume(&session, None, false));
    assert!(!can_resume(&session, Some(false), true));
    session.archived = true;
    assert!(!can_resume(&session, Some(false), false));
    session.archived = false;
    session.omp_file = None;
    assert!(!can_resume(&session, Some(false), false));
}
#[test]
fn shared_directories_match_the_execution_environment_and_skip_archived_sessions() {
    let mut session: super::api::Session = serde_json::from_value(serde_json::json!({
        "id":"fixture", "workspace_id":"different-workspace", "root_id":"different-root",
        "name":"Fixture", "status":"idle", "cwd":"D:/Fixture", "environment":"windows",
        "archived":false, "pinned":false
    }))
    .unwrap();
    assert!(session.uses_directory("windows", "d:/fixture"));
    assert!(!session.uses_directory("wsl:Ubuntu", "D:/Fixture"));
    session.cwd = "/tmp/Fixture".into();
    session.environment = "wsl:Ubuntu".into();
    assert!(session.uses_directory("wsl:Ubuntu", "/tmp/Fixture"));
    assert!(!session.uses_directory("wsl:Ubuntu", "/tmp/fixture"));
    session.archived = true;
    assert!(!session.uses_directory("wsl:Ubuntu", "/tmp/Fixture"));
}
#[test]
fn file_mentions_show_path_and_omissions_from_live_and_saved_messages() {
    let message = json!({"role":"fileMention","files":[
        {"path":"C:/fixture/File Ω.txt","content":"already represented by the reference"},
        {"path":"C:/fixture/large.txt","skippedReason":"tooLarge"},
        {"path":"C:/fixture/binary.bin","skippedReason":"binary"}
    ]});
    let expected = "C:/fixture/File Ω.txt\nC:/fixture/large.txt (contents omitted: too large)\nC:/fixture/binary.bin (contents omitted: binary file)";
    let mut transcript = Transcript::default();
    transcript.apply(1, json!({"type":"message_end","message":message}));
    assert_eq!(transcript.messages[0].text, expected);
    assert_eq!(Message::from_wire(&message).text, expected);
}

//! B1 TOON frames, unknown-kind skip, 64 KiB cap (0015 4.2, 4.9).

#![cfg(unix)]

use xai_grok_shell::session_bus::frames::{
    FrameError, MAX_MESSAGE_BYTES, ParsedFrame, parse_socket_frame,
};

fn framed(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn framed_str(payload: &str) -> Vec<u8> {
    framed(payload.as_bytes())
}

const VALID_TURN_END: &str = "\
v: 1
kind: turn.end
seq: 3
session: sess-frames
turn_id: t3
summary: done
";

#[test]
fn session_bus_socket_frames_are_toon_and_validated_before_field_read() {
    assert_eq!(MAX_MESSAGE_BYTES, 65536);
    match parse_socket_frame(&framed_str(VALID_TURN_END)).expect("valid TOON v:1 frame") {
        ParsedFrame::Validated { v, kind } => {
            assert_eq!(v, 1);
            assert_eq!(kind, "turn.end");
        }
        ParsedFrame::SkippedUnknownKind { kind } => {
            panic!("known kind turn.end must not be skipped, got {kind}")
        }
    }

    let json_with_kind = r#"{"v":1,"kind":"turn.end","seq":3}"#;
    let json_err = parse_socket_frame(&framed_str(json_with_kind))
        .expect_err("JSON is not TOON and must be rejected before any field is read");
    match json_err {
        FrameError::MalformedToon | FrameError::NotToon => {}
        other => panic!("JSON frame must be a TOON validation error, got {other:?}"),
    }
}

#[test]
fn session_bus_unknown_event_kind_is_skipped() {
    let payload = "\
v: 1
kind: future.kind.not.in.list
seq: 1
session: sess-frames
turn_id: t1
summary: skip me
";
    match parse_socket_frame(&framed_str(payload)).expect("unknown kind is not a bad frame") {
        ParsedFrame::SkippedUnknownKind { kind } => {
            assert_eq!(kind, "future.kind.not.in.list");
        }
        ParsedFrame::Validated { kind, .. } => {
            panic!("unknown event kind must be skipped, got Validated kind={kind}")
        }
    }
}

#[test]
fn session_bus_malformed_toon_frame_is_rejected_without_reading_fields() {
    let malformed = "\
kind: turn.end
v: 1
[this is not TOON
";
    let err =
        parse_socket_frame(&framed_str(malformed)).expect_err("malformed TOON must be rejected");
    match err {
        FrameError::MalformedToon | FrameError::NotToon => {}
        other => panic!("malformed TOON must not be classified as {other:?}"),
    }

    let missing_v = "\
kind: turn.end
seq: 1
";
    let err = parse_socket_frame(&framed_str(missing_v))
        .expect_err("payload without v: 1 is a bad frame");
    match err {
        FrameError::MalformedToon | FrameError::NotToon | FrameError::VersionNotOne { .. } => {}
        other => panic!("missing v must be a bad frame, got {other:?}"),
    }

    let v2 = "\
v: 2
kind: turn.end
seq: 1
";
    match parse_socket_frame(&framed_str(v2)).expect_err("v other than 1 is a bad frame") {
        FrameError::VersionNotOne { v } => assert_eq!(v, Some(2)),
        FrameError::MalformedToon | FrameError::NotToon => {}
        other => panic!("v: 2 must not be treated as an unknown event kind, got {other:?}"),
    }
}

#[test]
fn session_bus_message_over_64_kib_is_rejected() {
    assert_eq!(MAX_MESSAGE_BYTES, 65536);
    let over = 65536u32 + 1;
    let mut lying_prefix = over.to_be_bytes().to_vec();
    lying_prefix.extend_from_slice(b"kind: turn.end\nv: 1\n");
    let err = parse_socket_frame(&lying_prefix)
        .expect_err("length greater than 65536 must be rejected without reading the payload");
    match err {
        FrameError::Oversize { length } => assert_eq!(length, over),
        other => panic!("expected Oversize, got {other:?}"),
    }

    let mut honest = (over).to_be_bytes().to_vec();
    honest.extend(vec![b'x'; over as usize]);
    match parse_socket_frame(&honest).expect_err("payload over 64 KiB must be rejected") {
        FrameError::Oversize { length } => assert_eq!(length, over),
        other => panic!("expected Oversize for a 65537-byte payload, got {other:?}"),
    }
}

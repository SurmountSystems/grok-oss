//! B1 TOON frames, unknown-kind skip, 64 KiB cap (0015 4.2, 4.9).

#![cfg(unix)]

use xai_grok_shell::session_bus::frames::{
    FrameError, MAX_MESSAGE_BYTES, ParsedFrame, act_from_frame, encode_act_frame,
    encode_transcript_frame, parse_socket_frame, transcript_since_from_frame, wire_text_decode,
    wire_text_encode,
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

/// Stream F: escaped wire text round-trips newlines, CRLF, tabs, backslashes, and edge whitespace.
#[test]
fn wire_text_round_trips_newlines_crlf_tabs_backslashes_and_edge_whitespace() {
    let no_escape = "plain-one-line";
    assert_eq!(wire_text_encode(no_escape), no_escape);

    let mixed = "line1\n\nline2\r\ncol\tcol\\n trailing ";
    assert_eq!(wire_text_decode(&wire_text_encode(mixed)), mixed);

    let nbsp_ends = "\u{a0}nbsp body\u{a0}";
    assert_eq!(wire_text_decode(&wire_text_encode(nbsp_ends)), nbsp_ends);
    assert_eq!(wire_text_encode(nbsp_ends), "\\u{a0}nbsp body\\u{a0}");

    let form_feed_ends = "\u{c}ff body\u{c}";
    assert_eq!(
        wire_text_decode(&wire_text_encode(form_feed_ends)),
        form_feed_ends
    );
    assert_eq!(wire_text_encode(form_feed_ends), "\\u{c}ff body\\u{c}");

    let cases = [
        "hello\nworld",
        "crlf\r\nnext",
        "tab\there",
        "slash\\n",
        "trail ",
        " lead",
        " both ",
        "\thello\t",
        "a\u{a0}b",
        "mid\u{c}dle",
        "line1\n\nline2\r\ncol\tcol\\n trailing ",
    ];
    for raw in cases {
        let encoded = wire_text_encode(raw);
        assert_eq!(wire_text_decode(&encoded), raw, "round-trip {raw:?}");
        assert_eq!(
            wire_text_encode(&wire_text_decode(&encoded)),
            encoded,
            "decode of encoded form round-trips {raw:?}"
        );
    }

    assert_eq!(wire_text_encode("hello "), "hello\\s");
    assert_eq!(wire_text_encode(" hello"), "\\shello");
    assert_eq!(wire_text_encode("a\nb"), "a\\nb");
    assert_eq!(wire_text_encode("a\tb"), "a\\tb");
    assert_eq!(wire_text_encode("a\rb"), "a\\rb");
    assert_eq!(wire_text_encode("a\\b"), "a\\\\b");
    assert_eq!(wire_text_encode("a\u{a0}b"), "a\u{a0}b");
}

/// Stream F: transcript request `since` is optional; empty and absent both decode as None.
#[test]
fn transcript_frame_round_trips_optional_since() {
    let with_since = encode_transcript_frame(Some("1654"));
    assert_eq!(
        transcript_since_from_frame(&with_since).as_deref(),
        Some("1654")
    );

    assert_eq!(
        transcript_since_from_frame(&encode_transcript_frame(Some(""))),
        None
    );
    assert_eq!(
        transcript_since_from_frame(&encode_transcript_frame(None)),
        None
    );

    let empty_field = framed_str("v: 1\nkind: transcript\nsince: \n");
    assert_eq!(transcript_since_from_frame(&empty_field), None);

    let absent = framed_str("v: 1\nkind: transcript\n");
    assert_eq!(transcript_since_from_frame(&absent), None);
}

/// Stream F: a simple single-line type frame is byte-identical to today's TOON (no `enc:`).
#[test]
fn single_line_act_frame_is_byte_identical_to_today() {
    let method = "type";
    let client = "e2e";
    let origin_id = "bus-type-1";
    let text = "E2EBUSMARKER";
    let bytes = encode_act_frame(method, client, origin_id, text);
    let payload =
        format!("v: 1\nkind: {method}\nclient: {client}\norigin_id: {origin_id}\ntext: {text}\n");
    let expected = framed(payload.as_bytes());
    assert_eq!(bytes, expected);
    let payload_text = std::str::from_utf8(&bytes[4..]).expect("utf8 payload");
    assert!(
        !payload_text.contains("enc:"),
        "no-escape type frame must not grow an enc header, got {payload_text:?}"
    );
}

/// Stream F: a typed literal backslash-n without `enc: esc1` is not unescaped.
#[test]
fn act_frame_without_enc_header_decodes_as_before() {
    let payload = "v: 1\nkind: type\nclient: e2e\norigin_id: o1\ntext: hello\\nworld\n";
    let bytes = framed_str(payload);
    let parsed = act_from_frame(&bytes).expect("type frame");
    assert_eq!(parsed.text, "hello\\nworld");
    assert!(!parsed.text.contains('\n'));
}

/// Stream F: encode_act_frame / act_from_frame round-trip escaped multi-line acts.
#[test]
fn act_frame_round_trips_escaped_multiline_text() {
    let text = "line1\n\nline2\r\ncol\tcol\\n trailing ";
    for method in ["type", "interject", "queue"] {
        let bytes = encode_act_frame(method, "elephant", "origin-ml", text);
        let payload = std::str::from_utf8(&bytes[4..]).expect("utf8 payload");
        assert!(
            payload.contains("enc: esc1"),
            "{method} frame with newlines must write enc: esc1, got {payload:?}"
        );
        let parsed = act_from_frame(&bytes).expect("act frame");
        assert_eq!(parsed.method, method);
        assert_eq!(parsed.client, "elephant");
        assert_eq!(parsed.origin_id, "origin-ml");
        assert_eq!(parsed.text, text);
    }
}

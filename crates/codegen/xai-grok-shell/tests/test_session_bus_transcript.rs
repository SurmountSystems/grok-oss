//! B2 transcript: since a turn id returns deltas only. Not the full session text.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::frames::MAX_MESSAGE_BYTES;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket, grok_oss_dir,
    transcript_over_socket,
};
use xai_grok_shell::session_bus::methods::{
    TranscriptError, TranscriptRequest, TranscriptTurn, transcript,
};

const TURN_A_TEXT: &str = "UNIQUE_TURN_A_FULL_BODY_BEFORE_CURSOR";
const TURN_B_TEXT: &str = "UNIQUE_TURN_B_CURSOR_BODY";
const TURN_C_TEXT: &str = "UNIQUE_TURN_C_DELTA_BODY";
const TURN_D_TEXT: &str = "UNIQUE_TURN_D_DELTA_BODY";
const TURN_E_TEXT: &str = "UNIQUE_TURN_E_DELTA_BODY";
const TURN_F_TEXT: &str = "UNIQUE_TURN_F_DELTA_BODY";

const FULL_SESSION_TEXT: &str = "FULL_SESSION_DUMP_MARKER\n\
UNIQUE_TURN_A_FULL_BODY_BEFORE_CURSOR\n\
UNIQUE_TURN_B_CURSOR_BODY\n\
UNIQUE_TURN_C_DELTA_BODY\n\
UNIQUE_TURN_D_DELTA_BODY\n\
UNIQUE_TURN_E_DELTA_BODY\n\
UNIQUE_TURN_F_DELTA_BODY";

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

/// Short labels only. `short_temp` already unique-izes the runtime dir.
/// pid + nanos in the session id overflowed Unix `SUN_LEN` on
/// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
fn unique_session(label: &str) -> String {
    label.to_string()
}

fn short_temp(label: &'static str) -> TempDir {
    match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
        Ok(dir) => dir,
        Err(_) => tempfile::Builder::new().prefix("e").tempdir().expect(label),
    }
}

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

fn user_prompt_turn(id: &str, text: &str) -> TranscriptTurn {
    TranscriptTurn {
        id: id.into(),
        text: text.into(),
        started_at: None,
    }
}

fn six_transcript_turns() -> Vec<TranscriptTurn> {
    vec![
        user_prompt_turn("turn-a", TURN_A_TEXT),
        user_prompt_turn("turn-b", TURN_B_TEXT),
        user_prompt_turn("turn-c", TURN_C_TEXT),
        user_prompt_turn("turn-d", TURN_D_TEXT),
        user_prompt_turn("turn-e", TURN_E_TEXT),
        user_prompt_turn("turn-f", TURN_F_TEXT),
    ]
}

fn three_user_prompt_turns() -> Vec<TranscriptTurn> {
    vec![
        user_prompt_turn("turn-1", "USER_PROMPT_ONE"),
        user_prompt_turn("turn-2", "USER_PROMPT_TWO"),
        user_prompt_turn("turn-3", "USER_PROMPT_THREE"),
    ]
}

fn bind_with_six_turns(xdg: &Path, grok_oss: &Path, session_id: &str) -> SessionListener {
    fs::create_dir_all(grok_oss).expect("mkdir grok-oss");
    chmod_0700(grok_oss);
    let mut listener = bind_session_socket(l1_bind(xdg, session_id)).expect("bind L1");
    listener.set_transcript_turns(six_transcript_turns());
    listener
}

/// Temp dirs plus live_meta transcript turns on a bound L1.
fn bind_live_transcript(
    session_id: &str,
    turns: Vec<TranscriptTurn>,
) -> (TempDir, TempDir, SessionListener) {
    let xdg = short_temp("xdg runtime dir");
    let grok_home = short_temp("grok home");
    let grok_oss = grok_oss_dir(xdg.path());
    fs::create_dir_all(&grok_oss).expect("mkdir grok-oss");
    chmod_0700(&grok_oss);
    let mut listener = bind_session_socket(l1_bind(xdg.path(), session_id)).expect("bind L1");
    listener.set_transcript_turns(turns);
    (xdg, grok_home, listener)
}

fn turn_ids(turns: &[TranscriptTurn]) -> Vec<&str> {
    turns.iter().map(|turn| turn.id.as_str()).collect()
}

fn in_process_transcript(
    xdg: &Path,
    grok_home: &Path,
    session_id: &str,
    since_turn_id: &str,
) -> Result<Vec<TranscriptTurn>, TranscriptError> {
    transcript(TranscriptRequest {
        xdg_runtime_dir: xdg,
        grok_home,
        session_id,
        since_turn_id,
        ..Default::default()
    })
    .map(|slice| slice.turns)
}

#[test]
fn transcript_since_turn_id_returns_deltas_only() {
    let xdg = short_temp("xdg runtime dir");
    let grok_home = short_temp("grok home");
    let listener = bind_with_six_turns(xdg.path(), &grok_oss_dir(xdg.path()), "sess-transcript");
    let slice = transcript(TranscriptRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-transcript",
        since_turn_id: "turn-b",
        ..Default::default()
    })
    .expect("transcript since turn-b");
    let ids: Vec<&str> = slice.turns.iter().map(|turn| turn.id.as_str()).collect();
    assert_eq!(
        ids,
        ["turn-c", "turn-d", "turn-e", "turn-f"],
        "transcript since a turn id must return later turns only, not history at or before that id"
    );
    assert!(
        !slice
            .turns
            .iter()
            .any(|turn| turn.id == "turn-a" || turn.id == "turn-b"),
        "deltas must not include the cursor turn or turns before it"
    );
    drop(listener);
}

#[test]
fn transcript_does_not_return_the_full_session_text() {
    let xdg = short_temp("xdg runtime dir");
    let grok_home = short_temp("grok home");
    let listener = bind_with_six_turns(
        xdg.path(),
        &grok_oss_dir(xdg.path()),
        "sess-transcript-full",
    );
    let slice = transcript(TranscriptRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-transcript-full",
        since_turn_id: "turn-b",
        ..Default::default()
    })
    .expect("transcript since turn-b");
    assert!(
        !slice.turns.is_empty(),
        "cursor deltas must include the turns after turn-b"
    );
    let joined: String = slice.turns.iter().map(|turn| turn.text.as_str()).collect();
    assert_ne!(
        joined, FULL_SESSION_TEXT,
        "transcript must not return the full session text"
    );
    assert!(
        !joined.contains("FULL_SESSION_DUMP_MARKER"),
        "transcript must not dump the full session text"
    );
    assert!(
        !joined.contains(TURN_A_TEXT),
        "transcript must not include full text from before the cursor"
    );
    assert!(
        !joined.contains(TURN_B_TEXT),
        "transcript must not include the cursor turn full text"
    );
    let debug = format!("{slice:?}");
    assert!(
        !debug.contains(FULL_SESSION_TEXT),
        "transcript must not serialize the full session text"
    );
    for turn in &slice.turns {
        assert_ne!(
            turn.text.as_str(),
            FULL_SESSION_TEXT,
            "no delta may be the full session text"
        );
    }
    drop(listener);
}

#[test]
fn transcript_strips_system_reminder_blocks() {
    let session_id = unique_session("sess-transcript-strip-rem");
    let mixed =
        "operator bytes\n<system-reminder>\nnudge\n</system-reminder>\nkeep <withheld:SECRET>";
    let reminder_only = "<system-reminder>\nonly a reminder\n</system-reminder>";
    let (xdg, grok_home, listener) = bind_live_transcript(
        &session_id,
        vec![
            user_prompt_turn("tmix", mixed),
            user_prompt_turn("trem", reminder_only),
            user_prompt_turn("tkeep", "plain operator text"),
        ],
    );
    let turns = in_process_transcript(xdg.path(), grok_home.path(), &session_id, "")
        .expect("empty since after reminder strip");
    assert_eq!(
        turn_ids(&turns),
        ["tmix", "tkeep"],
        "a reminder-only prompt must be skipped"
    );
    assert!(
        turns
            .iter()
            .all(|turn| !turn.text.contains("<system-reminder>")
                && !turn.text.contains("</system-reminder>")),
        "transcript text must not contain reminder tags"
    );
    let mixed_text = turns
        .iter()
        .find(|turn| turn.id == "tmix")
        .map(|turn| turn.text.as_str())
        .expect("mixed operator turn remains");
    assert_eq!(
        mixed_text, "operator bytes\n\nkeep <withheld:SECRET>",
        "mixed operator text remains byte-for-byte after the reminder block is stripped"
    );
    assert!(
        mixed_text.contains("<withheld:SECRET>"),
        "<withheld:CLASS> stays"
    );
    drop(listener);
}

#[test]
fn bus_transcript_over_socket_returns_live_turns_with_and_without_since() {
    let session_id = unique_session("sess-transcript-socket-since");
    let (xdg, _grok_home, listener) = bind_live_transcript(&session_id, three_user_prompt_turns());

    let no_since = transcript_over_socket(xdg.path(), &session_id, None)
        .expect("no since returns every live turn");
    assert_eq!(
        turn_ids(&no_since),
        ["turn-1", "turn-2", "turn-3"],
        "no since returns all three UserPrompt turns"
    );

    let empty_since = transcript_over_socket(xdg.path(), &session_id, Some(""))
        .expect("empty since returns every live turn");
    assert_eq!(
        turn_ids(&empty_since),
        ["turn-1", "turn-2", "turn-3"],
        "empty since returns all three UserPrompt turns"
    );

    let after_first = transcript_over_socket(xdg.path(), &session_id, Some("turn-1"))
        .expect("since the first id");
    assert_eq!(
        turn_ids(&after_first),
        ["turn-2", "turn-3"],
        "since the first id returns turns 2 and 3"
    );

    let after_last =
        transcript_over_socket(xdg.path(), &session_id, Some("turn-3")).expect("since the last id");
    assert!(
        after_last.is_empty(),
        "since the last id returns an empty list, got {after_last:?}"
    );

    match transcript_over_socket(xdg.path(), &session_id, Some("no-such-turn")) {
        Err(err) => {
            assert_eq!(
                err.code(),
                "unknown_turn",
                "unknown since is unknown_turn, got {err:?}"
            );
            assert!(
                matches!(err, TranscriptError::UnknownTurn { .. }),
                "unknown since is TranscriptError::UnknownTurn, got {err:?}"
            );
        }
        Ok(turns) => panic!("unknown since must be unknown_turn, got {turns:?}"),
    }
    drop(listener);
}

#[test]
fn transcript_empty_since_returns_all_turns() {
    let session_id = unique_session("sess-transcript-empty-since");
    let (xdg, grok_home, listener) = bind_live_transcript(&session_id, three_user_prompt_turns());
    let turns = in_process_transcript(xdg.path(), grok_home.path(), &session_id, "")
        .expect("empty since is every turn");
    assert_eq!(
        turn_ids(&turns),
        ["turn-1", "turn-2", "turn-3"],
        "empty since returns every UserPrompt turn"
    );
    drop(listener);
}

#[test]
fn transcript_is_cut_once_on_socket_and_in_process_paths() {
    let session_id = unique_session("sess-transcript-cut-once");
    let (xdg, grok_home, listener) = bind_live_transcript(&session_id, three_user_prompt_turns());

    let cases: &[(&str, Option<&str>)] = &[
        ("no since", None),
        ("empty since", Some("")),
        ("since first", Some("turn-1")),
        ("since last", Some("turn-3")),
    ];
    for (label, since) in cases {
        let live = in_process_transcript(
            xdg.path(),
            grok_home.path(),
            &session_id,
            since.unwrap_or(""),
        )
        .unwrap_or_else(|err| panic!("{label}: live_meta path: {err:?}"));
        let sock = transcript_over_socket(xdg.path(), &session_id, *since)
            .unwrap_or_else(|err| panic!("{label}: socket path: {err:?}"));
        assert_eq!(
            turn_ids(&live),
            turn_ids(&sock),
            "{label}: socket and live_meta paths must return the same turn ids"
        );
        assert_eq!(
            live, sock,
            "{label}: socket and live_meta paths must return the same turns"
        );
    }

    let live_unknown =
        in_process_transcript(xdg.path(), grok_home.path(), &session_id, "no-such-turn");
    let sock_unknown = transcript_over_socket(xdg.path(), &session_id, Some("no-such-turn"));
    let live_err = live_unknown.expect_err("unknown id is an error on the live_meta path");
    let sock_err = sock_unknown.expect_err("unknown id is an error on the socket path");
    assert_eq!(
        live_err.code(),
        "unknown_turn",
        "unknown id is unknown_turn on the live_meta path, not a second cut, got {live_err:?}"
    );
    assert_eq!(
        sock_err.code(),
        "unknown_turn",
        "unknown id is unknown_turn on the socket path, not a second cut, got {sock_err:?}"
    );
    assert!(
        matches!(live_err, TranscriptError::UnknownTurn { .. }),
        "live_meta unknown id is UnknownTurn, got {live_err:?}"
    );
    assert!(
        matches!(sock_err, TranscriptError::UnknownTurn { .. }),
        "socket unknown id is UnknownTurn, got {sock_err:?}"
    );
    drop(listener);
}

#[test]
fn transcript_over_socket_unknown_since_is_unknown_turn() {
    let session_id = unique_session("sess-transcript-unknown-since");
    let (xdg, _grok_home, listener) = bind_live_transcript(&session_id, three_user_prompt_turns());
    match transcript_over_socket(xdg.path(), &session_id, Some("no-such-turn")) {
        Err(err) => {
            assert_eq!(
                err.code(),
                "unknown_turn",
                "unknown since on the socket is TranscriptError unknown_turn, got {err:?}"
            );
            assert!(
                matches!(err, TranscriptError::UnknownTurn { .. }),
                "unknown since on the socket is TranscriptError::UnknownTurn, got {err:?}"
            );
        }
        Ok(turns) => panic!("unknown since must be unknown_turn, got {turns:?}"),
    }
    drop(listener);
}

#[test]
fn transcript_over_socket_over_the_cap_is_transcript_too_large() {
    let session_id = unique_session("sess-transcript-too-large");
    let huge = "H".repeat(70_001);
    assert!(
        huge.len() > 70_000,
        "one UserPrompt text is over 70000 bytes"
    );
    assert!(
        huge.len() > MAX_MESSAGE_BYTES,
        "that text cannot fit in one {MAX_MESSAGE_BYTES}-byte frame"
    );
    let (xdg, _grok_home, listener) = bind_live_transcript(
        &session_id,
        vec![
            user_prompt_turn("turn-huge", &huge),
            user_prompt_turn("turn-after-a", "after-a"),
            user_prompt_turn("turn-after-b", "after-b"),
        ],
    );

    for (label, since) in [("full / no since", None), ("empty since", Some(""))] {
        match transcript_over_socket(xdg.path(), &session_id, since) {
            Err(err) => {
                assert_eq!(
                    err.code(),
                    "transcript_too_large",
                    "{label} over the cap is transcript_too_large, got {err:?}"
                );
                assert!(
                    matches!(err, TranscriptError::TooLarge { .. }),
                    "{label} over the cap is TranscriptError::TooLarge, got {err:?}"
                );
            }
            Ok(turns) => panic!("{label} must be transcript_too_large, got {turns:?}"),
        }
    }

    let after_huge = transcript_over_socket(xdg.path(), &session_id, Some("turn-huge"))
        .expect("a since after the huge turn returns the later small turns");
    assert_eq!(
        turn_ids(&after_huge),
        ["turn-after-a", "turn-after-b"],
        "a since after the huge turn returns the later small turn(s)"
    );
    drop(listener);
}

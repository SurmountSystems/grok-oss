//! B2 transcript: since a turn id returns deltas only. Not the full session text.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BindRequest, SessionLayer, SessionListener, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::methods::{TranscriptRequest, TranscriptTurn, transcript};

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

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

fn six_transcript_turns() -> Vec<TranscriptTurn> {
    vec![
        TranscriptTurn {
            id: "turn-a".into(),
            text: TURN_A_TEXT.into(),
        },
        TranscriptTurn {
            id: "turn-b".into(),
            text: TURN_B_TEXT.into(),
        },
        TranscriptTurn {
            id: "turn-c".into(),
            text: TURN_C_TEXT.into(),
        },
        TranscriptTurn {
            id: "turn-d".into(),
            text: TURN_D_TEXT.into(),
        },
        TranscriptTurn {
            id: "turn-e".into(),
            text: TURN_E_TEXT.into(),
        },
        TranscriptTurn {
            id: "turn-f".into(),
            text: TURN_F_TEXT.into(),
        },
    ]
}

fn bind_with_six_turns(xdg: &Path, grok_oss: &Path, session_id: &str) -> SessionListener {
    fs::create_dir_all(grok_oss).expect("mkdir grok-oss");
    chmod_0700(grok_oss);
    let mut listener = bind_session_socket(l1_bind(xdg, session_id)).expect("bind L1");
    listener.set_transcript_turns(six_transcript_turns());
    listener
}

#[test]
fn transcript_since_turn_id_returns_deltas_only() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let listener = bind_with_six_turns(xdg.path(), &grok_oss_dir(xdg.path()), "sess-transcript");
    let slice = transcript(TranscriptRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-transcript",
        since_turn_id: "turn-b",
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
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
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

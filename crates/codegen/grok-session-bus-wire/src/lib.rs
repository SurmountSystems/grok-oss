//! ACP-free 0015 Session Bus wire protocol framing, screen wire codecs,
//! look/descendant contract, session name resolution, `[bus]` config,
//! client identity resolution, audit log, and shared value types.

#![deny(clippy::indexing_slicing)]

pub mod audit;
pub mod client_identity;
pub mod config;
pub mod frames;
pub mod look_contract;
pub mod resolve;
pub mod screen_wire;
pub mod types;

pub use audit::{
    AuditError, AuditRecord, bus_audit_log_path, load_audit_records, record_act, record_connect,
    record_disconnect,
};
pub use client_identity::{
    ClientIdentity, ClientIdentityCache, IDENTITY_CACHE_MIN_INTERVAL, ResolveClientIdentityRequest,
    resolve_client_identity,
};
pub use config::{
    BusConfig, GROK_BUS_INGEST_COMMAND, GROK_BUS_INGEST_HOST, load_bus_config, parse_bus_config,
    resolved_ingest_host_and_command,
};
pub use frames::{
    ActFrame, ConnectFrame, FrameError, MAX_MESSAGE_BYTES, ParsedFrame, act_error_code_from_frame,
    act_from_frame, connect_client_from_frame, connect_from_frame, encode_act_error_frame,
    encode_act_frame, encode_act_frame_labeled, encode_act_ok_frame,
    encode_act_ok_frame_with_status, encode_connect_frame, encode_connect_identity,
    encode_expect_frame, encode_expect_ok_frame, encode_look_frame, encode_look_ok_frame,
    encode_screen_frame, encode_screen_frame_request, encode_screen_ok_frame,
    encode_screen_subagent_frame_request, encode_transcript_frame, expect_needles_from_frame,
    is_act_ok_frame, is_expect_frame, is_expect_ok_frame, is_look_frame, is_look_ok_frame,
    is_screen_frame, is_screen_ok_frame, is_screen_subagent_frame, parse_socket_frame,
    screen_png_from_frame, transcript_since_from_frame, wire_text_decode, wire_text_encode,
};
pub use look_contract::{
    BgCommandRow, DescendantRow, SubagentsSnapshot, clip_last_line, descendant_layer,
    descendant_visible_at_depth, filter_bg_commands_for_visible_owners,
    filter_descendants_by_depth, normalize_look_state, project_bg_command_row,
    project_descendant_row,
};
pub use resolve::{
    MatchedField, ResolveError, ResolveMatch, ResolveSession, SessionBinaryIdentity, resolve_name,
    resolve_prefer_newest_binary,
};
pub use screen_wire::{
    PNG_MAGIC, SCREEN_OK, ScreenError, ScreenReply, ScreenRequest, ScreenViewport,
    encode_screen_ok_toon, encode_screen_request_toon, git_working_tree_root, refuse_repo_png_path,
    screen_reply_from_toon_fields,
};
pub use types::{
    ActAccepted, ActEffect, ActError, BusEvent, DEFAULT_LONG_THINKING_SECS, EVENT_RING_SIZE,
    MAX_SUBSCRIBERS, SessionLayer, SessionLookState, TranscriptTurn, TurnSummary, bus_prompt_text,
    is_known_key_name, is_quit_key_name, last_three_look_turns, sanitize_look_turns,
    sanitize_transcript_turns, strip_system_reminder_blocks, turns_after_since,
};

//! Session bus helpers in `xai-grok-shell`.
//!
//! [`resolve`] is the pure name matcher. Socket, frames, methods,
//! transcript, owns, events, ingest, and `[bus]` config live in sibling modules.

pub mod act;
pub mod act_inbox;
pub mod approve;
pub mod audit;
pub mod client_identity;
pub mod config;
pub mod events;
pub mod frames;
pub mod ingest;
mod limits;
pub mod listen;
pub mod look_contract;
pub mod mcp_serve;
pub mod methods;
mod output;
pub mod owns;
pub mod resolve;
pub mod screen;
pub mod transcript;

pub use client_identity::{
    ClientIdentity, ClientIdentityCache, IDENTITY_CACHE_MIN_INTERVAL, ResolveClientIdentityRequest,
    resolve_client_identity,
};
pub use ingest::{
    ConsiderLookChange, EmitSessionEnd, consider_look_change, dedupe_key, emit_session_end,
    flush_outbox_before_exit, ingest_dir, maybe_flush_outbox, occupancy_path_is_nested,
    should_skip_ingest, ssh_argv,
};
pub use limits::limits_reply;
pub use look_contract::{
    BgCommandRow, DescendantRow, SubagentsSnapshot, descendant_layer, normalize_look_state,
};
pub use output::{OutputFormat, RenderOptions, Verbosity, render_error, render_reply};

#[cfg(test)]
mod e1_bus_command_tests;
#[cfg(test)]
mod quit_key_tests;

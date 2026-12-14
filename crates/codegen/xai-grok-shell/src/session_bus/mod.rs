//! Session bus helpers in `xai-grok-shell`.
//!
//! [`resolve`] is the pure name matcher. Socket, frames, methods,
//! transcript, owns, events, and `[bus]` config live in sibling modules.

pub mod act;
pub mod act_inbox;
pub mod approve;
pub mod audit;
pub mod config;
pub mod events;
pub mod frames;
pub mod listen;
pub mod look_contract;
pub mod mcp_serve;
pub mod methods;
mod output;
pub mod owns;
pub mod resolve;
pub mod transcript;

pub use look_contract::{
    BgCommandRow, DescendantRow, SubagentsSnapshot, descendant_layer, normalize_look_state,
};
pub use output::{OutputFormat, RenderOptions, Verbosity, render_error, render_reply};

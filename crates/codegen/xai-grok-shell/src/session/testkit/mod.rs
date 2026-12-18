//! Session synthesis for the load-perf and fork bench tests.
//!
//! Lives in `xai-grok-shell` (not `xai-grok-test-support`): synthesis drives
//! the real `JsonlStorageAdapter`. Always exported so implicit `tests/*.rs`
//! binaries compile without `required-features = ["test-support"]`.

pub mod e2e;
pub mod synth;
pub use synth::{SessionSpec, expected_replay_lines, locate_session_dir, prepare_session, sid};

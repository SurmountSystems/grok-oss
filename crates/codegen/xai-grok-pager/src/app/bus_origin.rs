//! Input origin for `AppView::handle_input_at_with_paste_provenance`.
//!
//! Distinct from `PasteProvenance` (clipboard vs X11 PRIMARY). `Bus` skips
//! `on_operator_tui_key` and BusArm disarm. `Terminal` still trips first-keystroke
//! preemption and clears BusArm.

/// Who delivered this input: the Operator TTY or a session-bus act.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum InputOrigin {
    /// Crossterm event from the Operator TTY.
    #[default]
    Terminal,
    /// Injected session-bus act (`type` / `key` / later `touch` / `scroll`).
    Bus,
}

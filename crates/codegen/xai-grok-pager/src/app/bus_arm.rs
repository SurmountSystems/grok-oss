//! Per-session bus arm. Connect records the client; disconnect clears it.
//! There is no `/bus arm` or `/bus off`.
//!
//! `status_chip` maps a recorded client to compact status text `◉ <client>`.
//! Hollow `◎` is render-only while the 500 ms activity pulse is open.
//! Two matching Operator Press events within [`OPERATOR_TAKEOVER_WINDOW`]
//! disarm until the next connect. A replay at the same Instant (the
//! `ActionThenForward` re-handle of one physical key) is not a second press.
//! Bus-origin keys never call this path.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Wire code for a refused connect or act. TOON `error: <code>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BusArmError {
    /// Session is not connected.
    NotArmed,
    /// `connect` when `allow_act` is false.
    ActDisabled,
    /// Operator takeover disarmed; acts fail until the next connect.
    Preempted,
}

impl BusArmError {
    /// Plan error codes: `not_armed`, `act_disabled`, `preempted`.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::NotArmed => "not_armed",
            Self::ActDisabled => "act_disabled",
            Self::Preempted => "preempted",
        }
    }
}

impl std::fmt::Display for BusArmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for BusArmError {}

/// Arm state for one live session. Empty is disarmed. The status bar paints
/// nothing until a connect records a connected client.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct BusArm {
    /// Status-indicator display name. `status_chip` paints `◉ {display}`.
    connected_client: Option<String>,
    /// Auth id. [`Self::refuse_act_for_client`] compares this, not the display.
    connected_client_id: Option<String>,
    /// Identity JSON path while connected. `poll_connects` refreshes display.
    identity_file: Option<PathBuf>,
    connected_session: Option<String>,
    /// Two matching Operator presses within the takeover window while armed.
    /// `refuse_act_if_not_armed` then returns `preempted`, not `not_armed`,
    /// until the next connect. Disconnect clears this so a later act is
    /// `not_armed`.
    preempted: bool,
    /// First matching Operator Press while armed. Connect, disconnect, and a
    /// successful disarm clear this.
    pending: Option<(KeyCode, KeyModifiers, Instant)>,
    /// Last connect or `note_activity` stamp. Render pulses for 500 ms after this.
    /// Disconnect, Operator preemption, and connect-reject clear it. `None` is idle.
    pub(crate) last_activity_at: Option<Instant>,
    /// Set by [`Self::note_activity`]. Cleared on disconnect, Operator
    /// preemption, connect-reject, idle with no stamp, and the one settle frame.
    pulse_dirty: bool,
    /// One poll after a bus read. Connect stamps activity then clears this.
    /// Pulse after connect or a bus read is not an act and must not make
    /// `poll` return true. `poll` is true only on filled chip delta or
    /// applied act.
    pulse_poll_pending: bool,
    /// Set when [`Self::tick_pulse`] would have requested a redraw. Event
    /// loop paints the modem-light without ORing this into ticked.
    pulse_paint: bool,
    /// Last status-bar glyph cell. Chip-only paint writes here.
    chip_cell: Option<(u16, u16)>,
    /// Composer text from the last bus `type` act. Enter that submits this
    /// text is type-then-enter: live submit, no queued duplicate.
    typed_awaiting_enter: Option<String>,
}

/// How long the status-bar modem-light toggles after bus activity.
pub(crate) const BUS_CHIP_PULSE: Duration = Duration::from_millis(500);

/// Two matching Operator Press events within this window disarm the live client.
pub(crate) const OPERATOR_TAKEOVER_WINDOW: Duration = Duration::from_secs(2);

impl BusArm {
    #[allow(dead_code)] // S6 tests and later connect CLI read the client.
    pub(crate) fn connected_client(&self) -> Option<&str> {
        self.connected_client.as_deref()
    }

    #[allow(dead_code)]
    pub(crate) fn connected_client_id(&self) -> Option<&str> {
        self.connected_client_id.as_deref()
    }

    #[allow(dead_code)]
    pub(crate) fn identity_file(&self) -> Option<&Path> {
        self.identity_file.as_deref()
    }

    /// Update the status-indicator display. Auth id and connection stay.
    pub(crate) fn set_connected_display(&mut self, display_name: &str) {
        let trimmed = display_name.trim();
        if trimmed.is_empty() {
            return;
        }
        self.connected_client = Some(trimmed.to_owned());
    }

    #[allow(dead_code)] // S6 tests read the named session after connect.
    pub(crate) fn connected_session(&self) -> Option<&str> {
        self.connected_session.as_deref()
    }

    /// `None` paints no chip. Filled form is `◉ <client>`. Hollow `◎` is render-only.
    pub(crate) fn status_chip(&self) -> Option<String> {
        self.connected_client
            .as_deref()
            .map(|client| format!("◉ {client}"))
    }

    /// Stamp `last_activity_at` to now and set pulse-dirty. Connect records activity.
    pub(crate) fn note_activity(&mut self) {
        self.last_activity_at = Some(Instant::now());
        self.pulse_dirty = true;
        self.pulse_poll_pending = true;
    }

    /// True once after a bus read. Connect does not leave this set.
    pub(crate) fn take_pulse_poll_pending(&mut self) -> bool {
        let pending = self.pulse_poll_pending;
        self.pulse_poll_pending = false;
        pending
    }

    /// Listen tests assert the stamp after look / Stream D.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn last_activity_instant(&self) -> Option<Instant> {
        self.last_activity_at
    }

    /// Drop the pulse stamp and pulse-dirty without disarming. Listen tests use this after connect.
    #[cfg(test)]
    pub(crate) fn clear_last_activity(&mut self) {
        self.last_activity_at = None;
        self.pulse_dirty = false;
        self.pulse_poll_pending = false;
        self.pulse_paint = false;
    }

    /// True while `now - last_activity_at` is within [`BUS_CHIP_PULSE`]. Idle is false.
    #[must_use]
    pub(crate) fn pulse_window_active(&self, now: Instant) -> bool {
        self.last_activity_at
            .is_some_and(|at| now.saturating_duration_since(at) < BUS_CHIP_PULSE)
    }

    /// True while the 500 ms pulse window is open, true exactly once after
    /// expiry (settle redraw), then false. Pulse-dirty is set on
    /// [`Self::note_activity`] and cleared on disconnect, Operator preemption,
    /// and connect-reject.
    #[must_use]
    pub(crate) fn tick_pulse(&mut self, now: Instant) -> bool {
        if !self.pulse_dirty {
            return false;
        }
        let Some(at) = self.last_activity_at else {
            self.pulse_dirty = false;
            return false;
        };
        if now.saturating_duration_since(at) < BUS_CHIP_PULSE {
            self.pulse_paint = true;
            return true;
        }
        self.pulse_dirty = false;
        self.pulse_paint = true;
        true
    }

    /// True when this tick should paint the modem-light without follow-bottom.
    pub(crate) fn take_pulse_paint(&mut self) -> bool {
        std::mem::take(&mut self.pulse_paint)
    }

    /// Record the status-bar glyph cell from the last full draw.
    pub(crate) fn place_chip_cell(&mut self, cell: Option<(u16, u16)>) {
        self.chip_cell = cell;
    }

    /// Last status-bar glyph cell, if a full draw placed the chip.
    #[must_use]
    pub(crate) fn chip_cell(&self) -> Option<(u16, u16)> {
        self.chip_cell
    }

    /// True while pulsing or awaiting the one settle frame. Idle once settled.
    #[must_use]
    pub(crate) fn pulse_tick_needed(&self) -> bool {
        self.pulse_dirty && self.last_activity_at.is_some()
    }

    /// Status-bar text. `status_chip` stays filled. Hollow `◎` is render-only.
    /// Phase is `(elapsed_ms / 100) % 2`, not `tick`.
    #[must_use]
    pub(crate) fn painted_status_chip(&self, _tick: u64, now: Instant) -> Option<String> {
        let chip = self.status_chip()?;
        if !self.pulse_window_active(now) {
            return Some(chip);
        }
        let elapsed_ms = self
            .last_activity_at
            .map(|at| now.saturating_duration_since(at).as_millis())
            .unwrap_or(0);
        if (elapsed_ms / 100) % 2 == 1 {
            Some(chip.replacen('◉', "◎", 1))
        } else {
            Some(chip)
        }
    }

    /// Connect records the client. `allow_act == false` does not record session or client.
    /// It clears pulse-dirty so there is no settle redraw.
    #[allow(dead_code)]
    pub(crate) fn connect(
        &mut self,
        session_id: &str,
        client: &str,
        allow_act: bool,
    ) -> Result<(), BusArmError> {
        self.connect_identity(session_id, client, client, None, allow_act)
    }

    /// Connect with a status-indicator display name and optional identity file.
    pub(crate) fn connect_identity(
        &mut self,
        session_id: &str,
        client_id: &str,
        display_name: &str,
        identity_file: Option<PathBuf>,
        allow_act: bool,
    ) -> Result<(), BusArmError> {
        self.pending = None;
        if !allow_act {
            delete_rebuild_bus_restore(session_id);
            self.pulse_dirty = false;
            self.pulse_poll_pending = false;
            self.pulse_paint = false;
            self.last_activity_at = None;
            return Err(BusArmError::ActDisabled);
        }
        let display = display_name.trim();
        let display = if display.is_empty() {
            client_id
        } else {
            display
        };
        self.connected_session = Some(session_id.to_owned());
        self.connected_client_id = Some(client_id.to_owned());
        self.connected_client = Some(display.to_owned());
        self.identity_file = identity_file;
        self.preempted = false;
        self.typed_awaiting_enter = None;
        self.note_activity();
        // Pulse after connect is not an act. Connect itself is a filled chip
        // delta, so that poll may return true once. Pulse-only ticks after
        // that must not make poll true.
        self.pulse_poll_pending = false;
        write_rebuild_bus_restore(
            session_id,
            client_id,
            display,
            self.identity_file.as_deref(),
        );
        Ok(())
    }

    /// Restore from the single-use rebuild file after `/rebuild` re-exec.
    /// No-op unless `GROK_REBUILD_RELAUNCH` is set, the file's session id
    /// matches, `allow_act` is true, and this arm is not preempted. Then
    /// calls [`Self::connect_identity`] and deletes the file.
    pub(crate) fn try_restore_rebuild(&mut self, session_id: &str, allow_act: bool) -> bool {
        if std::env::var_os("GROK_REBUILD_RELAUNCH").is_none() {
            return false;
        }
        if self.preempted {
            return false;
        }
        if !allow_act {
            return false;
        }
        let Some(record) = read_rebuild_bus_restore(session_id) else {
            return false;
        };
        if record.session_id != session_id {
            return false;
        }
        let restored = self
            .connect_identity(
                &record.session_id,
                &record.client_id,
                &record.display_name,
                record.identity_file,
                allow_act,
            )
            .is_ok();
        delete_rebuild_bus_restore(session_id);
        restored
    }

    /// Disconnect is always allowed. Clears session, client, preemption, and activity.
    #[allow(dead_code)]
    pub(crate) fn disconnect(&mut self) {
        if let Some(session) = self.connected_session.as_deref() {
            delete_rebuild_bus_restore(session);
        }
        self.connected_session = None;
        self.connected_client = None;
        self.connected_client_id = None;
        self.identity_file = None;
        self.preempted = false;
        self.last_activity_at = None;
        self.pulse_dirty = false;
        self.pulse_poll_pending = false;
        self.pulse_paint = false;
        self.chip_cell = None;
        self.typed_awaiting_enter = None;
        self.pending = None;
    }

    /// Count only [`KeyEventKind::Press`]. Repeat, Release, and modifier-only
    /// keys leave `pending` unchanged and do not disarm.
    /// First Press stores `pending` and stays armed.
    /// A second Press with the same [`KeyCode`] and [`KeyModifiers`] within
    /// [`OPERATOR_TAKEOVER_WINDOW`] disarms and returns true.
    /// A replay at the same Instant is the same physical key, not a second
    /// press (`ActionThenForward` re-handles `j` after FocusPrompt).
    /// Any other Press becomes the new first pending press.
    pub(crate) fn on_operator_keystroke(&mut self, key: &KeyEvent, now: Instant) -> bool {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if matches!(key.code, KeyCode::Modifier(_)) {
            return false;
        }
        if self.connected_client_id.is_none() && self.connected_client.is_none() {
            return false;
        }
        if let Some((code, modifiers, instant)) = self.pending {
            if key.code == code && key.modifiers == modifiers {
                let elapsed = now.saturating_duration_since(instant);
                if elapsed.is_zero() {
                    return false;
                }
                if elapsed <= OPERATOR_TAKEOVER_WINDOW {
                    if let Some(session) = self.connected_session.as_deref() {
                        delete_rebuild_bus_restore(session);
                    }
                    self.connected_session = None;
                    self.connected_client = None;
                    self.connected_client_id = None;
                    self.identity_file = None;
                    self.preempted = true;
                    self.last_activity_at = None;
                    self.pulse_dirty = false;
                    self.pulse_poll_pending = false;
                    self.pulse_paint = false;
                    self.chip_cell = None;
                    self.typed_awaiting_enter = None;
                    self.pending = None;
                    return true;
                }
            }
        }
        self.pending = Some((key.code, key.modifiers, now));
        false
    }

    /// Remember composer text after a bus `type` act.
    pub(crate) fn note_bus_type(&mut self, composer: &str) {
        let text = composer.trim();
        self.typed_awaiting_enter = if text.is_empty() {
            None
        } else {
            Some(text.to_owned())
        };
    }

    /// True when this Enter submits the last bus `type` text. Clears the stamp.
    pub(crate) fn take_bus_type_then_enter(&mut self, captured: &str) -> bool {
        let Some(typed) = self.typed_awaiting_enter.take() else {
            return false;
        };
        let captured = captured.trim();
        !captured.is_empty()
            && (captured == typed || captured.contains(&typed) || typed.contains(captured))
    }

    /// Armed means a connected client is recorded.
    #[allow(dead_code)]
    pub(crate) fn is_armed(&self) -> bool {
        self.connected_client_id.is_some() || self.connected_client.is_some()
    }

    /// Not connected is `not_armed`. After Operator preemption, `preempted`.
    #[allow(dead_code)]
    pub(crate) fn refuse_act_if_not_armed(&self) -> Result<(), BusArmError> {
        if self.is_armed() {
            Ok(())
        } else if self.preempted {
            Err(BusArmError::Preempted)
        } else {
            Err(BusArmError::NotArmed)
        }
    }

    /// Connect records the client. Wrong client is `not_armed` without dropping the live arm.
    pub(crate) fn refuse_act_for_client(&self, client: &str) -> Result<(), BusArmError> {
        self.refuse_act_if_not_armed()?;
        if self.connected_client_id.as_deref() != Some(client) {
            return Err(BusArmError::NotArmed);
        }
        Ok(())
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct RebuildBusRestore {
    session_id: String,
    client_id: String,
    display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity_file: Option<PathBuf>,
}

/// `$XDG_RUNTIME_DIR/grok-oss/rebuild-bus-restore-<session_id>`.
pub(crate) fn rebuild_bus_restore_path(xdg_runtime_dir: &Path, session_id: &str) -> PathBuf {
    xdg_runtime_dir
        .join("grok-oss")
        .join(format!("rebuild-bus-restore-{session_id}"))
}

fn xdg_restore_path(session_id: &str) -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(rebuild_bus_restore_path(&xdg, session_id))
}

fn ensure_grok_oss_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        if !dir.exists() {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            builder.mode(0o700);
            builder.create(dir)?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

fn write_rebuild_bus_restore(
    session_id: &str,
    client_id: &str,
    display_name: &str,
    identity_file: Option<&Path>,
) {
    let Some(path) = xdg_restore_path(session_id) else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    if ensure_grok_oss_dir(dir).is_err() {
        return;
    }
    let record = RebuildBusRestore {
        session_id: session_id.to_owned(),
        client_id: client_id.to_owned(),
        display_name: display_name.to_owned(),
        identity_file: identity_file.map(Path::to_path_buf),
    };
    let Ok(body) = serde_json::to_vec(&record) else {
        return;
    };
    if std::fs::write(&path, body).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
}

fn read_rebuild_bus_restore(session_id: &str) -> Option<RebuildBusRestore> {
    let path = xdg_restore_path(session_id)?;
    let body = std::fs::read(&path).ok()?;
    serde_json::from_slice(&body).ok()
}

fn delete_rebuild_bus_restore(session_id: &str) {
    let Some(path) = xdg_restore_path(session_id) else {
        return;
    };
    let _ = std::fs::remove_file(path);
}

/// After [`crate::app::dispatch::rebuild::announce_rebuild_relaunch_identity`].
/// Restores only when `GROK_REBUILD_RELAUNCH` is set, the session id matches,
/// and `[bus] allow_act` is true.
pub(crate) fn restore_rebuild_bus_after_announce(arm: &mut BusArm, session_id: &str) {
    if std::env::var_os("GROK_REBUILD_RELAUNCH").is_none() {
        return;
    }
    let grok_home = xai_grok_config::grok_home();
    let allow_act = xai_grok_shell::session_bus::config::load_bus_config(&grok_home).allow_act;
    let _ = arm.try_restore_rebuild(session_id, allow_act);
}

#[cfg(test)]
#[path = "bus_arm_tests.rs"]
mod bus_arm_tests;

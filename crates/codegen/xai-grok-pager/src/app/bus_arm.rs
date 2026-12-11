//! Per-session bus arm. Connecting is the arm. There is no `/bus arm` or `/bus off`.
//!
//! `status_chip` maps a recorded client to D1 status text `bus: connected <client>`.
//! Connect arms. Disconnect disarms. Operator first keystroke disarms until the next connect.

/// Wire code for a refused connect or act. TOON `error: <code>`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BusArmError {
    /// Session is not connected.
    NotArmed,
    /// `connect` when `allow_act` is false.
    ActDisabled,
    /// Operator first keystroke disarmed; acts fail until the next connect.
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
    connected_client: Option<String>,
    connected_session: Option<String>,
    /// Operator first keystroke while armed. `refuse_act_if_not_armed` then
    /// returns `preempted`, not `not_armed`, until the next connect.
    /// Disconnect clears this so a later act is `not_armed`.
    preempted: bool,
}

impl BusArm {
    #[allow(dead_code)] // S6 tests and later connect CLI read the client.
    pub(crate) fn connected_client(&self) -> Option<&str> {
        self.connected_client.as_deref()
    }

    #[allow(dead_code)] // S6 tests read the named session after connect.
    pub(crate) fn connected_session(&self) -> Option<&str> {
        self.connected_session.as_deref()
    }

    /// `None` paints no chip. D1 text is `bus: connected <client>`.
    pub(crate) fn status_chip(&self) -> Option<String> {
        self.connected_client
            .as_deref()
            .map(|client| format!("bus: connected {client}"))
    }

    /// Connecting is the arm. `allow_act == false` does not record session or client.
    #[allow(dead_code)]
    pub(crate) fn connect(
        &mut self,
        session_id: &str,
        client: &str,
        allow_act: bool,
    ) -> Result<(), BusArmError> {
        if !allow_act {
            return Err(BusArmError::ActDisabled);
        }
        self.connected_session = Some(session_id.to_owned());
        self.connected_client = Some(client.to_owned());
        self.preempted = false;
        Ok(())
    }

    /// Disconnect is always allowed. Clears session, client, and preemption.
    #[allow(dead_code)]
    pub(crate) fn disconnect(&mut self) {
        self.connected_session = None;
        self.connected_client = None;
        self.preempted = false;
    }

    /// First Operator keystroke while armed disarms until the next connect.
    pub(crate) fn on_operator_keystroke(&mut self) {
        if self.connected_client.is_none() {
            return;
        }
        self.connected_session = None;
        self.connected_client = None;
        self.preempted = true;
    }

    /// Armed means a connected client is recorded.
    #[allow(dead_code)]
    pub(crate) fn is_armed(&self) -> bool {
        self.connected_client.is_some()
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

    /// Connecting is the arm. Wrong client is `not_armed` without dropping the live arm.
    pub(crate) fn refuse_act_for_client(&self, client: &str) -> Result<(), BusArmError> {
        self.refuse_act_if_not_armed()?;
        if self.connected_client.as_deref() != Some(client) {
            return Err(BusArmError::NotArmed);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "bus_arm_tests.rs"]
mod bus_arm_tests;

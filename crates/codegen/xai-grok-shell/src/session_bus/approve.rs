//! Permission-prompt `approve` and `deny` on the session bus.
//!
//! `[bus] allow_act` and `[bus] allow_approve` must both be true.
//! `[bus] readonly` rejects the act tier. This path is not plan-panel Approve.

use super::act::{self, ActAccepted, ActError, ActRequest};

/// Permission-prompt approve. Not plan-panel Approve.
pub fn approve(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    act::accept(request, "approve", true)
}

/// Permission-prompt deny. Same `[bus]` gates as [`approve`].
pub fn deny(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    act::accept(request, "deny", true)
}

//! Pulse the modem-light without snapping follow-bottom.
//!
//! A full `presenter.request` runs `prepare_layout` / `handle_follow_mode`.
//! Pulse-only ticks clone the last presented buffer, rewrite the chip glyph,
//! and flush that diff. Connect records the client; disconnect clears it. Plan-panel Approve has no bus
//! path.

use std::time::Instant;

use super::app_view::AppView;
use super::bus_arm::BusArm;
use crate::render::draw::PagerTerminal;

const FILLED_GLYPH: &str = "◉";
const HOLLOW_GLYPH: &str = "◎";

/// True when [`BusArm::tick_pulse`] advanced a pulse frame this tick.
pub(crate) fn take_any_pulse_paint(app: &mut AppView) -> bool {
    app.agents
        .values_mut()
        .any(|agent| agent.bus_arm.take_pulse_paint())
}

/// Paint hollow/filled chip cells without `app.draw` or follow-bottom.
pub(crate) fn paint(app: &mut AppView, terminal: &mut PagerTerminal) {
    let now = Instant::now();
    let presented = terminal.last_presented_buffer().clone();
    {
        let current = terminal.current_buffer_mut();
        *current = presented;
        for agent in app.agents.values() {
            patch_chip_cell(current, &agent.bus_arm, now);
        }
    }
    let _ = terminal.flush();
    terminal.swap_buffers();
    #[cfg(unix)]
    if !crate::app::bus_listen::last_presented_store_blocked(app) {
        crate::app::bus_listen::publish_last_presented_from_app(
            app,
            terminal.last_presented_buffer(),
        );
    }
    app.cursor.restore_after_cell_writes(terminal.backend_mut());
}

fn patch_chip_cell(buf: &mut ratatui::buffer::Buffer, arm: &BusArm, now: Instant) {
    let Some((x, y)) = arm.chip_cell() else {
        return;
    };
    let Some(chip) = arm.painted_status_chip(0, now) else {
        return;
    };
    let Some(glyph) = chip.chars().next() else {
        return;
    };
    let Some(cell) = buf.cell_mut((x, y)) else {
        return;
    };
    let symbol = cell.symbol();
    if symbol != FILLED_GLYPH && symbol != HOLLOW_GLYPH {
        return;
    }
    let mut tmp = [0u8; 4];
    cell.set_symbol(glyph.encode_utf8(&mut tmp));
}

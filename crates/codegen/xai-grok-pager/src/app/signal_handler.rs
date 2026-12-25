//! TUI-side signal handlers that restore the terminal before exiting.
//!
//! Without these, signal-triggered termination (SIGINT, SIGTERM, SIGHUP from WSL/SSH disconnect) leaves the terminal in raw mode.
//! The alternate screen stays active, mouse capture stays on, and Kitty keyboard protocol flags stay pushed.
//! The next time the terminal becomes visible the user sees a stale snapshot of the TUI that looks alive but is backed by a dead process.
//!
//! SIGINT / SIGTERM / SIGHUP are handled in a tokio task.
//! The handler runs in normal Rust context (not actual signal-handler context).
//! It can therefore use the full [`crate::app::terminal_restore::emit_terminal_teardown_sequences`] path (locked stderr, conditional cursor-style reset, multiplexer flush).
//! It then runs `disable_raw_mode`, flushes Sentry/OpenTelemetry, and exits.
//!
//! SIGPIPE is intentionally left alone.
//! The disposition is `SIG_IGN` (Rust's stdlib default), so writes to a closed pipe return `Err(BrokenPipe)` instead of terminating the process.
//! The writer thread already swallows those errors.
//! Installing a custom handler would change the disposition inherited by fork+exec children (MCP servers, hooks) from `SIG_IGN` to `SIG_DFL`.
//! That re-introduces a prior SIGPIPE regression.

use std::sync::atomic::{AtomicBool, Ordering};

use agent_client_protocol::v1::schema as acp;

use super::ScreenMode;
use crate::signal_streams::SignalStreams;

/// Whether the active screen mode is fullscreen. Set by [`install`].
static SCREEN_MODE_FULLSCREEN: AtomicBool = AtomicBool::new(false);

/// Most recently active session ID for signal-handler cleanup.
/// `parking_lot::Mutex` avoids poisoning in the `-> !` exit path.
static CURRENT_SESSION_ID: parking_lot::Mutex<Option<acp::SessionId>> =
    parking_lot::Mutex::new(None);

pub(crate) fn set_current_session_id(id: Option<acp::SessionId>) {
    *CURRENT_SESSION_ID.lock() = id;
}

pub(crate) fn clear_current_session_id_if(session_id: &acp::SessionId) {
    let mut current = CURRENT_SESSION_ID.lock();
    if current.as_ref() == Some(session_id) {
        *current = None;
    }
}

/// Lets the signal handler route SIGINT/SIGTERM/SIGHUP into the same graceful quit as `/exit` instead of a hard exit.
/// The graceful quit runs teardown and history/telemetry flushes. Registered by the event loop before it starts.
static QUIT_NOTIFY: parking_lot::Mutex<Option<std::sync::Arc<tokio::sync::Notify>>> =
    parking_lot::Mutex::new(None);

pub(crate) fn set_quit_notify(notify: std::sync::Arc<tokio::sync::Notify>) {
    *QUIT_NOTIFY.lock() = Some(notify);
}

/// Deregister the quit notify once the event loop has exited; a later first signal force-exits instead of notifying nobody.
pub(crate) fn clear_quit_notify() {
    *QUIT_NOTIFY.lock() = None;
}

/// SIGUSR1 marks a pending peer rebuild and wakes the event loop. Separate from [`QUIT_NOTIFY`].
static PEER_REBUILD_WAKE: parking_lot::Mutex<Option<std::sync::Arc<tokio::sync::Notify>>> =
    parking_lot::Mutex::new(None);

pub(crate) fn set_peer_rebuild_wake(notify: std::sync::Arc<tokio::sync::Notify>) {
    *PEER_REBUILD_WAKE.lock() = Some(notify);
}

/// Drop the peer-rebuild wake once the event loop has exited.
pub(crate) fn clear_peer_rebuild_wake() {
    *PEER_REBUILD_WAKE.lock() = None;
}

fn notify_peer_rebuild_wake() {
    if let Some(n) = PEER_REBUILD_WAKE.lock().clone() {
        n.notify_one();
    }
}

/// What the Unix signal task does with one lifecycle code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnixSignalTaskAction {
    /// SIGUSR1: mark pending, wake the event loop, stay in the current phase.
    PeerRebuildWake,
    /// First SIGINT / SIGTERM / SIGHUP: graceful quit.
    GracefulQuit,
    /// Second SIGINT / SIGTERM / SIGHUP: force-exit.
    ForceExit,
}

/// SIGUSR1 always wakes. A later SIGUSR1 never force-exits.
/// SIGINT / SIGTERM / SIGHUP: first graceful-quits, second force-exits.
pub(crate) fn unix_signal_task_action(
    already_graceful_quit: bool,
    code: i32,
) -> UnixSignalTaskAction {
    if crate::signal_streams::peer_rebuild_code_arms_reexec(code) {
        UnixSignalTaskAction::PeerRebuildWake
    } else if already_graceful_quit {
        UnixSignalTaskAction::ForceExit
    } else {
        UnixSignalTaskAction::GracefulQuit
    }
}

fn handle_unix_lifecycle_code(already_graceful_quit: bool, code: i32) -> UnixSignalTaskAction {
    let action = unix_signal_task_action(already_graceful_quit, code);
    match action {
        UnixSignalTaskAction::PeerRebuildWake => {
            apply_unix_lifecycle_signal(UnixLifecycleSignal::User1);
        }
        UnixSignalTaskAction::GracefulQuit => request_graceful_or_exit(code),
        UnixSignalTaskAction::ForceExit => {}
    }
    action
}

/// Whether the TUI currently owns the terminal.
/// Set by [`install`], cleared by [`mark_restored`] or by [`shutdown_with_terminal_restore`] after teardown completes.
/// The SIGPIPE path (SIG_IGN, no handler) does not interact with this flag.
static TERMINAL_OWNED: AtomicBool = AtomicBool::new(false);

/// Mode-only update for in-process switches; never re-run [`install`] (it would spawn a second signal task).
pub(crate) fn set_mode(mode: ScreenMode) {
    SCREEN_MODE_FULLSCREEN.store(mode.is_fullscreen(), Ordering::Release);
}

/// Unix lifecycle signals the TUI maps to quit or rebuild re-exec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnixLifecycleSignal {
    /// Ctrl-C / SIGINT: quit. Must not arm peer rebuild re-exec.
    Interrupt,
    Terminate,
    Hangup,
    /// Cooperative `/rebuild` re-exec.
    User1,
}

/// SIGUSR1 arms peer rebuild. SIGINT / SIGTERM / SIGHUP do not.
pub(crate) fn unix_lifecycle_signal_arms_peer_rebuild(signal: UnixLifecycleSignal) -> bool {
    matches!(signal, UnixLifecycleSignal::User1)
}

/// First-signal exit code for the graceful quit path.
pub(crate) fn unix_lifecycle_signal_exit_code(signal: UnixLifecycleSignal) -> i32 {
    match signal {
        UnixLifecycleSignal::Interrupt => 130,
        UnixLifecycleSignal::Terminate => 143,
        UnixLifecycleSignal::Hangup => 129,
        UnixLifecycleSignal::User1 => 0,
    }
}

fn apply_unix_lifecycle_signal(signal: UnixLifecycleSignal) {
    if unix_lifecycle_signal_arms_peer_rebuild(signal) {
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        notify_peer_rebuild_wake();
        return;
    }
    request_graceful_or_exit(unix_lifecycle_signal_exit_code(signal));
}

/// Install signal handlers for the TUI lifecycle. Call after `init_terminal`.
pub(crate) fn install(mode: ScreenMode) {
    set_mode(mode);
    TERMINAL_OWNED.store(true, Ordering::Release);

    // Ignore SIGTTIN/SIGTTOU so the pager can't be suspended if a child (or grandchild) briefly steals the terminal's foreground process group
    // Every TUI that reads from stdin should do this
    // Without it, a single tcsetpgrp() from a rogue child stops the entire pager, leaving the terminal in raw mode
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
    }

    spawn_async_signal_task();
}

/// Mark the terminal as no longer owned by the TUI.
/// Called by the clean shutdown path and the panic hook so a signal arriving after the shell has reclaimed the terminal does not re-run teardown.
pub(crate) fn mark_restored() {
    TERMINAL_OWNED.store(false, Ordering::Release);
}

fn spawn_async_signal_task() {
    #[cfg(unix)]
    {
        let mut streams = SignalStreams::install();
        tokio::spawn(async move {
            // SIGUSR1 marks a pending peer rebuild and wakes the event loop.
            // SIGINT / SIGTERM / SIGHUP still graceful-quit immediately.
            // A later SIGUSR1 stays a wake. A second SIGINT / SIGTERM / SIGHUP force-exits.
            let mut already_graceful_quit = false;
            loop {
                let code = streams.next_code().await;
                match handle_unix_lifecycle_code(already_graceful_quit, code) {
                    UnixSignalTaskAction::PeerRebuildWake => continue,
                    UnixSignalTaskAction::GracefulQuit => {
                        already_graceful_quit = true;
                    }
                    UnixSignalTaskAction::ForceExit => {
                        shutdown_with_terminal_restore(code);
                    }
                }
            }
        });
    }
    #[cfg(windows)]
    {
        // ctrl_c gets the first-graceful / second-force treatment
        // Console close, logoff, and shutdown stay immediate: the OS grants only a short window, so graceful teardown may not finish
        use tokio::signal::windows;
        let mut streams = SignalStreams::install();
        let mut ctrl_close = windows::ctrl_close().ok();
        let mut ctrl_logoff = windows::ctrl_logoff().ok();
        let mut ctrl_shutdown = windows::ctrl_shutdown().ok();
        tokio::spawn(async move {
            tokio::select! {
                code = streams.next_code() => {
                    request_graceful_or_exit(code);
                    let code2 = streams.next_code().await;
                    shutdown_with_terminal_restore(code2);
                }
                _ = recv_optional_ctrl_close(&mut ctrl_close) => {
                    shutdown_with_terminal_restore(1);
                }
                _ = recv_optional_ctrl_logoff(&mut ctrl_logoff) => {
                    shutdown_with_terminal_restore(0);
                }
                _ = recv_optional_ctrl_shutdown(&mut ctrl_shutdown) => {
                    shutdown_with_terminal_restore(0);
                }
            }
        });
    }
    #[cfg(not(any(unix, windows)))]
    {
        tokio::spawn(async {
            if tokio::signal::ctrl_c().await.is_ok() {
                request_graceful_or_exit(130);
                let _ = tokio::signal::ctrl_c().await;
                shutdown_with_terminal_restore(130);
            }
        });
    }
}

// Tokio exposes distinct CtrlClose / CtrlLogoff / CtrlShutdown types with no shared trait; generate the three identical recv helpers from one body
#[cfg(windows)]
macro_rules! define_recv_optional_windows_signal {
    ($name:ident, $ty:ty) => {
        async fn $name(sig: &mut Option<$ty>) {
            if let Some(s) = sig.as_mut() {
                let _ = s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        }
    };
}

#[cfg(windows)]
define_recv_optional_windows_signal!(recv_optional_ctrl_close, tokio::signal::windows::CtrlClose);
#[cfg(windows)]
define_recv_optional_windows_signal!(
    recv_optional_ctrl_logoff,
    tokio::signal::windows::CtrlLogoff
);
#[cfg(windows)]
define_recv_optional_windows_signal!(
    recv_optional_ctrl_shutdown,
    tokio::signal::windows::CtrlShutdown
);

/// Request the event loop's graceful quit when it is registered and the TUI still owns the terminal.
/// Otherwise hard-exit (agent mode, or a signal after teardown already started).
fn request_graceful_or_exit(code: i32) {
    let notify = QUIT_NOTIFY.lock().clone();
    if TERMINAL_OWNED.load(Ordering::Acquire)
        && let Some(n) = notify
    {
        // An orphan never gets the second, forcing signal; bound the quit.
        super::exit_timeout::arm(code);
        n.notify_one();
    } else {
        shutdown_with_terminal_restore(code);
    }
}

/// The second-signal teardown, exposed for the exit-timeout path.
pub(crate) fn force_exit(exit_code: i32) -> ! {
    shutdown_with_terminal_restore(exit_code)
}

/// Restore must precede the (up to 2-second) Sentry flush.
/// Otherwise the user stares at a raw-mode, alt-screen, mouse-SGR terminal for that whole window.
/// The writer thread is not reachable from here without a deadlock risk.
fn shutdown_with_terminal_restore(exit_code: i32) -> ! {
    // The graceful quit (or a prior teardown) already restored the terminal; skip teardown and just flush telemetry before exiting
    if !TERMINAL_OWNED.load(Ordering::Acquire) {
        flush_telemetry_and_exit(exit_code);
    }
    let mode = if SCREEN_MODE_FULLSCREEN.load(Ordering::Acquire) {
        ScreenMode::Fullscreen
    } else {
        ScreenMode::Inline
    };
    // Signal-path shutdown has no terminal handle, so fall back to the screen bottom for the final cursor position
    crate::app::terminal_restore::emit_terminal_teardown_sequences(mode, None);
    let _ = crossterm::terminal::disable_raw_mode();
    // Mark after teardown so concurrent paths see TERMINAL_OWNED == true until all escape sequences and tcsetattr have been written
    TERMINAL_OWNED.store(false, Ordering::Release);
    // Best-effort unregister (non-blocking file lock to avoid hanging).
    if let Some(ref sid) = *CURRENT_SESSION_ID.lock() {
        let _ = xai_grok_active_sessions::try_unregister(sid);
    }
    flush_telemetry_and_exit(exit_code);
}

/// Shared `-> !` exit tail of `shutdown_with_terminal_restore`'s early-return and full-teardown paths.
fn flush_telemetry_and_exit(exit_code: i32) -> ! {
    {
        let _exit_span = tracing::info_span!("teardown.process_exit").entered();
        xai_tty_utils::global_process_scope().kill_all();
        xai_tty_utils::restore_native_stderr();
        crate::app::status_line::metrics::global().report_health();
        xai_grok_telemetry::sentry::flush_on_shutdown();
    }
    xai_grok_telemetry::otel_layer::shutdown_otel();
    // Flush the --debug firehose on TUI signal exit (this path bypasses main's flush).
    xai_grok_telemetry::debug_log::flush();
    if let Some(path) = xai_grok_telemetry::span_profile::finalize() {
        eprintln!("grok: span profile written to {}", path.display());
    }
    std::process::exit(exit_code);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Restores `TERMINAL_OWNED` to its prior value on drop, including on panic.
    struct TerminalOwnedGuard(bool);

    impl TerminalOwnedGuard {
        fn set(value: bool) -> Self {
            Self(TERMINAL_OWNED.swap(value, Ordering::AcqRel))
        }
    }

    impl Drop for TerminalOwnedGuard {
        fn drop(&mut self) {
            TERMINAL_OWNED.store(self.0, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn request_graceful_or_exit_notifies_registered_quit() {
        let notify = std::sync::Arc::new(tokio::sync::Notify::new());
        set_quit_notify(notify.clone());
        let stored = QUIT_NOTIFY.lock().clone().expect("quit notify registered");
        assert!(std::sync::Arc::ptr_eq(&stored, &notify));

        // request_graceful_or_exit only notifies (vs process::exit) while the terminal reads as owned; the guard restores the flag even on panic
        let _owned_guard = TerminalOwnedGuard::set(true);
        request_graceful_or_exit(130);

        tokio::time::timeout(std::time::Duration::from_secs(1), notify.notified())
            .await
            .expect("graceful branch notified the registered quit handle");
    }

    /// Contract: SIGUSR1 must set the peer-rebuild flag (not default terminate).
    /// A failed `/rebuild` never sends the signal; this only arms the receiver.
    #[test]
    fn sigusr1_sets_peer_rebuild_flag_once() {
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "SIGUSR1 must set the cooperative re-exec flag (peek must not consume)"
        );
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "peek must leave the flag so a later arm retry still sees SIGUSR1"
        );
        assert!(
            crate::app::dispatch::rebuild::take_peer_rebuild_relaunch(),
            "SIGUSR1 must set the cooperative re-exec flag"
        );
        assert!(
            !crate::app::dispatch::rebuild::take_peer_rebuild_relaunch(),
            "flag is one-shot so a later /exit does not re-exec"
        );
    }

    /// Contract: Ctrl-C / SIGINT quits and does not arm peer re-exec.
    /// SIGUSR1 still rebuilds grok-oss.
    #[test]
    fn sigint_does_not_arm_peer_rebuild_sigusr1_does() {
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        assert!(
            !unix_lifecycle_signal_arms_peer_rebuild(UnixLifecycleSignal::Interrupt),
            "SIGINT / Ctrl-C must quit without arming peer re-exec"
        );
        assert!(!unix_lifecycle_signal_arms_peer_rebuild(
            UnixLifecycleSignal::Terminate
        ));
        assert!(!unix_lifecycle_signal_arms_peer_rebuild(
            UnixLifecycleSignal::Hangup
        ));
        assert!(unix_lifecycle_signal_arms_peer_rebuild(
            UnixLifecycleSignal::User1
        ));
        assert_eq!(
            unix_lifecycle_signal_exit_code(UnixLifecycleSignal::Interrupt),
            130
        );
        assert_eq!(
            unix_lifecycle_signal_exit_code(UnixLifecycleSignal::User1),
            0
        );
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        if unix_lifecycle_signal_arms_peer_rebuild(UnixLifecycleSignal::Interrupt) {
            crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        }
        assert!(
            !crate::app::dispatch::rebuild::take_peer_rebuild_relaunch(),
            "SIGINT must not set the peer-rebuild flag"
        );
        if unix_lifecycle_signal_arms_peer_rebuild(UnixLifecycleSignal::User1) {
            crate::app::dispatch::rebuild::mark_peer_rebuild_relaunch_from_sigusr1();
        }
        assert!(
            crate::app::dispatch::rebuild::take_peer_rebuild_relaunch(),
            "SIGUSR1 must set the peer-rebuild flag"
        );
    }

    #[test]
    fn second_sigusr1_does_not_force_exit_while_peer_rebuild_pending() {
        let src = include_str!("signal_handler.rs");
        let spawn = src
            .split("fn spawn_async_signal_task")
            .nth(1)
            .expect("spawn_async_signal_task");
        let unix = spawn.split("#[cfg(windows)]").next().unwrap_or(spawn);
        assert!(
            !unix.contains("shutdown_with_terminal_restore(code2)"),
            "a second SIGUSR1 must not reach shutdown_with_terminal_restore"
        );
        assert!(
            unix.contains("PeerRebuildWake") && unix.contains("continue"),
            "spawn must loop while receiving PEER_REBUILD_SIGNAL_CODE"
        );
        assert_eq!(
            unix_signal_task_action(false, crate::signal_streams::PEER_REBUILD_SIGNAL_CODE),
            UnixSignalTaskAction::PeerRebuildWake
        );
        assert_eq!(
            unix_signal_task_action(false, crate::signal_streams::PEER_REBUILD_SIGNAL_CODE),
            UnixSignalTaskAction::PeerRebuildWake,
            "a second SIGUSR1 stays a wake, not a force-exit"
        );
        assert_eq!(
            unix_signal_task_action(true, crate::signal_streams::PEER_REBUILD_SIGNAL_CODE),
            UnixSignalTaskAction::PeerRebuildWake,
            "SIGUSR1 after a graceful quit still does not force-exit"
        );
        assert_eq!(
            unix_signal_task_action(
                true,
                unix_lifecycle_signal_exit_code(UnixLifecycleSignal::Interrupt)
            ),
            UnixSignalTaskAction::ForceExit,
            "a second SIGINT / SIGTERM / SIGHUP still force-exits"
        );
    }

    #[tokio::test]
    async fn sigusr1_wake_does_not_set_graceful_quit_flag() {
        let quit = std::sync::Arc::new(tokio::sync::Notify::new());
        let wake = std::sync::Arc::new(tokio::sync::Notify::new());
        set_quit_notify(quit.clone());
        set_peer_rebuild_wake(wake.clone());
        let _owned = TerminalOwnedGuard::set(true);
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        let action =
            handle_unix_lifecycle_code(false, crate::signal_streams::PEER_REBUILD_SIGNAL_CODE);
        assert_eq!(action, UnixSignalTaskAction::PeerRebuildWake);
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "SIGUSR1 must mark the pending peer rebuild"
        );
        tokio::time::timeout(std::time::Duration::from_millis(200), wake.notified())
            .await
            .expect("SIGUSR1 must notify PEER_REBUILD_WAKE");
        let quit_fired =
            tokio::time::timeout(std::time::Duration::from_millis(50), quit.notified())
                .await
                .is_ok();
        assert!(!quit_fired, "SIGUSR1 must not set the graceful-quit flag");
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        clear_quit_notify();
        clear_peer_rebuild_wake();
    }

    #[tokio::test]
    async fn sigint_while_peer_rebuild_pending_still_graceful_quits() {
        let quit = std::sync::Arc::new(tokio::sync::Notify::new());
        let wake = std::sync::Arc::new(tokio::sync::Notify::new());
        set_quit_notify(quit.clone());
        set_peer_rebuild_wake(wake.clone());
        let _owned = TerminalOwnedGuard::set(true);
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        let usr1 =
            handle_unix_lifecycle_code(false, crate::signal_streams::PEER_REBUILD_SIGNAL_CODE);
        assert_eq!(usr1, UnixSignalTaskAction::PeerRebuildWake);
        let usr1_took_quit =
            tokio::time::timeout(std::time::Duration::from_millis(50), quit.notified())
                .await
                .is_ok();
        assert!(
            !usr1_took_quit,
            "SIGUSR1 must not consume the graceful-quit slot"
        );
        let sigint = handle_unix_lifecycle_code(
            false,
            unix_lifecycle_signal_exit_code(UnixLifecycleSignal::Interrupt),
        );
        assert_eq!(sigint, UnixSignalTaskAction::GracefulQuit);
        tokio::time::timeout(std::time::Duration::from_millis(200), quit.notified())
            .await
            .expect("SIGINT while a peer rebuild is pending still graceful-quits");
        assert!(
            crate::app::dispatch::rebuild::peek_peer_rebuild_relaunch(),
            "SIGINT must not clear the pending peer rebuild"
        );
        let _ = crate::app::dispatch::rebuild::take_peer_rebuild_relaunch();
        clear_quit_notify();
        clear_peer_rebuild_wake();
    }
}

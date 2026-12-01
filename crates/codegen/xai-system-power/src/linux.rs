//! Linux system sleep/wake via systemd-logind's `PrepareForSleep` D-Bus
//! signal, with a `delay` inhibitor lock so we get a short window to react
//! before the system actually sleeps.
//!
//! Uses `zbus::block_on` on a dedicated thread so we don't require the
//! caller to run any particular async runtime. zbus 6 dropped the blocking
//! API. If the system bus or logind is unavailable (non-systemd distro,
//! container, permission error), `start` returns `None` and the caller
//! degrades gracefully.

use std::future::poll_fn;
use std::pin::Pin;
use std::thread;

use futures_core::stream::Stream;

use super::{PowerCallback, PowerEvent};

const DEST: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const IFACE: &str = "org.freedesktop.login1.Manager";

/// There is intentionally no clean stop: the worker thread parks on a logind signal stream, which cannot be
/// interrupted without a signal arriving, so dropping this neither joins nor cancels it. (macOS can `CFRunLoopStop` from
/// `Drop` and so joins; Linux cannot — hence the asymmetry, and why there is no `Drop` impl here.)
pub(crate) struct Listener;

impl Listener {
    pub(crate) fn start(callback: PowerCallback) -> Option<Self> {
        // Probe synchronously so registration failures return `None` to the
        // caller rather than dying silently on the worker thread.
        let (proxy, signals) = zbus::block_on(async {
            let conn = zbus::Connection::system().await.ok()?;
            let proxy = zbus::Proxy::new(&conn, DEST, PATH, IFACE).await.ok()?;
            let signals = proxy.receive_signal("PrepareForSleep").await.ok()?;
            Some((proxy, signals))
        })?;

        thread::Builder::new()
            .name("xai-power-listener".into())
            .spawn(move || run_thread(proxy, signals, callback))
            .ok()?;

        Some(Self)
    }
}

/// Take a `delay` sleep inhibitor: logind holds off sleep until the returned fd
/// drops. `None` if unavailable — we then react without a pre-sleep window.
async fn take_inhibitor(proxy: &zbus::Proxy<'_>) -> Option<zbus::OwnedFd> {
    proxy
        .call(
            "Inhibit",
            &("sleep", "grok", "Pause token refresh across sleep", "delay"),
        )
        .await
        .ok()
}

async fn next_signal(signals: &mut zbus::proxy::SignalStream<'static>) -> Option<zbus::Message> {
    poll_fn(|cx| Pin::new(&mut *signals).poll_next(cx)).await
}

fn run_thread(
    proxy: zbus::Proxy<'static>,
    mut signals: zbus::proxy::SignalStream<'static>,
    callback: PowerCallback,
) {
    zbus::block_on(async move {
        // Hold the delay lock so the first PrepareForSleep(true) gives us a window.
        let mut inhibitor = take_inhibitor(&proxy).await;

        while let Some(msg) = next_signal(&mut signals).await {
            let Ok(about_to_sleep) = msg.body().deserialize::<bool>() else {
                continue;
            };
            if about_to_sleep {
                // The callback may block (bounded) waiting for an in-flight token refresh to finish; the `delay` inhibitor is still held
                // across it, so that wait holds off the suspend (up to logind's `InhibitDelayMaxSec`, default 5 s). Release it only once
                // the callback returns so the system can then proceed to sleep.
                callback(PowerEvent::WillSleep);
                inhibitor = None;
            } else {
                callback(PowerEvent::DidWake);
                // Re-acquire the delay lock for the next sleep cycle.
                inhibitor = take_inhibitor(&proxy).await;
            }
        }

        drop(inhibitor);
    });
}

pub(crate) fn current_power_state() -> crate::PowerState {
    // Linux has no "dark wake" equivalent to query (the system is either
    // suspended or fully awake); report Unknown so callers fall back to the
    // logind `PrepareForSleep` path.
    crate::PowerState::Unknown
}

/// No power-assertion support on this platform: callers carry on unprotected, which is the same behaviour as before
/// assertions existed. Never constructed here (`hold_awake` always returns `None`); it exists so the cross-platform
/// `SleepAssertion` has a field type on every target.
#[derive(Debug)]
#[allow(dead_code)]
pub(crate) struct Assertion;

pub(crate) fn hold_awake(_reason: &str) -> Option<Assertion> {
    None
}

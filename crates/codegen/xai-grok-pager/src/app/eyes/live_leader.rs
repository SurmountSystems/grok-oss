//! Live-leader look and first-keystroke drop for `grok-oss eyes`.
//!
//! When an L1 session-bus socket exists, look/expect/score read that bus
//! snapshot. They do not load `eyes/live.json` as the live L1 source. Type, key,
//! touch, and scroll call `act::*` when `[bus] allow_act` is true. They fail
//! closed with `act_disabled` when `allow_act` is false. When no L1 socket
//! exists, verbs may still use `eyes/live.json` for an in-process TUI publisher,
//! or a labeled PTY simulation. The first Operator keystroke in the TUI ends
//! eyes and focuses the Operator box. Look does not call the model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::SessionUiState;
use super::session::{EyesError, EyesSession, apply};
#[cfg(test)]
use super::short_toon_look;
use crate::app::agent_view::ActivePane;
use crate::app::app_view::{ActiveView, AppView};
use crate::app::cli::EyesCommand;
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::SessionLayer;
use xai_grok_shell::session_bus::methods::{
    BusListContext, LookRequest, SessionLookState, bus_sessions, look as bus_look,
};

/// Session kind stored in `$GROK_HOME/eyes/live.json`.
pub(super) const LIVE_KIND: &str = "eyes-live-leader";

const LIVE_FILE: &str = "live.json";
const ATTACHED_FILE: &str = "attached";
const LEADER_SOCK: &str = "leader.sock";
const LEADER_SOCKET_ENV: &str = "GROK_LEADER_SOCKET";

static LAST_APPLIED_GENERATION: AtomicU64 = AtomicU64::new(0);
static LIVE_PUBLISHER_ENABLED: AtomicBool = AtomicBool::new(false);
static ACT_ORIGIN_SEQ: AtomicU64 = AtomicU64::new(0);

/// Real TUI session register turns on live.json publishing. Unit tests stay off.
pub(crate) fn enable_live_publisher() {
    LIVE_PUBLISHER_ENABLED.store(true, Ordering::Relaxed);
}

/// Counts whether look started a second grok-oss or opened a PTY.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct SpawnProbe {
    pub grok_oss_spawns: u32,
    pub pty_opens: u32,
}

/// Snapshot the live TUI publishes for `grok-oss eyes look`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct LiveLookSnapshot {
    pub kind: String,
    pub status: String,
    pub composer: String,
    pub composer_focused: bool,
    pub composer_caret: bool,
    #[serde(default)]
    pub queue: Vec<String>,
    #[serde(default)]
    pub transcript: Vec<String>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub eyes_live: bool,
    #[serde(default)]
    pub generation: u64,
}

impl SessionUiState for LiveLookSnapshot {
    fn status_text(&self) -> String {
        self.status.clone()
    }

    fn composer_text(&self) -> String {
        self.composer.clone()
    }

    fn composer_focused(&self) -> bool {
        self.composer_focused
    }

    fn composer_caret(&self) -> bool {
        self.composer_caret
    }

    fn queued_prompts(&self) -> Vec<String> {
        self.queue.clone()
    }

    fn transcript_lines(&self) -> Vec<String> {
        self.transcript.clone()
    }

    fn plan_line(&self) -> Option<String> {
        self.plan.clone()
    }
}

/// Eyes attach on a live window. The first Operator keystroke ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EyesLiveWindow {
    pub eyes_live: bool,
    pub operator_box_focused: bool,
}

impl EyesLiveWindow {
    /// First Operator keystroke: end eyes and focus the Operator box.
    pub fn operator_keystroke(&mut self) -> bool {
        if !self.eyes_live {
            return false;
        }
        self.eyes_live = false;
        self.operator_box_focused = true;
        true
    }
}

pub(super) fn leader_socket_path(grok_home: &Path) -> PathBuf {
    std::env::var_os(LEADER_SOCKET_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| grok_home.join(LEADER_SOCK))
}

pub(super) fn live_leader_is_running(grok_home: &Path) -> bool {
    leader_socket_path(grok_home).exists()
}

fn eyes_dir(grok_home: &Path) -> PathBuf {
    grok_home.join("eyes")
}

fn live_path(grok_home: &Path) -> PathBuf {
    eyes_dir(grok_home).join(LIVE_FILE)
}

fn attached_path(grok_home: &Path) -> PathBuf {
    eyes_dir(grok_home).join(ATTACHED_FILE)
}

pub(super) fn is_attached(grok_home: &Path) -> bool {
    attached_path(grok_home).is_file()
}

fn mark_attached(grok_home: &Path) -> Result<(), EyesError> {
    let dir = eyes_dir(grok_home);
    std::fs::create_dir_all(&dir).map_err(|error| io_err(&dir, error))?;
    let path = attached_path(grok_home);
    write_private(&path, b"1")
}

fn drop_attached(grok_home: &Path) {
    let _ = std::fs::remove_file(attached_path(grok_home));
}

fn io_err(path: &Path, error: std::io::Error) -> EyesError {
    EyesError::new(format!("eyes live {}: {error}", path.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), EyesError> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|error| io_err(&tmp, error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|error| io_err(path, error))
}

pub(super) fn load_live(grok_home: &Path) -> Result<LiveLookSnapshot, EyesError> {
    let path = live_path(grok_home);
    let body = std::fs::read_to_string(&path).map_err(|error| io_err(&path, error))?;
    let snap: LiveLookSnapshot = serde_json::from_str(&body).map_err(|error| {
        EyesError::new(format!(
            "eyes live {} is not readable: {error}",
            path.display()
        ))
    })?;
    if snap.kind != LIVE_KIND {
        return Err(EyesError::new(format!(
            "eyes live {} is not a live-leader look",
            path.display()
        )));
    }
    Ok(snap)
}

fn empty_live() -> LiveLookSnapshot {
    LiveLookSnapshot {
        kind: LIVE_KIND.to_string(),
        status: super::STARTING_STATUS.to_string(),
        composer: String::new(),
        composer_focused: true,
        composer_caret: true,
        queue: Vec::new(),
        transcript: Vec::new(),
        plan: None,
        eyes_live: true,
        generation: 0,
    }
}

fn load_live_or_empty(grok_home: &Path) -> LiveLookSnapshot {
    load_live(grok_home).unwrap_or_else(|_| empty_live())
}

pub(super) fn save_live(grok_home: &Path, snap: &LiveLookSnapshot) -> Result<(), EyesError> {
    let dir = eyes_dir(grok_home);
    std::fs::create_dir_all(&dir).map_err(|error| io_err(&dir, error))?;
    let path = live_path(grok_home);
    let body = serde_json::to_string_pretty(snap)
        .map_err(|error| EyesError::new(format!("eyes live look could not be saved: {error}")))?;
    write_private(&path, body.as_bytes())
}

pub(super) fn run_in(grok_home: &Path, command: &EyesCommand) -> Result<(), EyesError> {
    let mut probe = SpawnProbe::default();
    run_in_with_probe(grok_home, command, &mut probe)
}

pub(super) fn run_in_with_probe(
    grok_home: &Path,
    command: &EyesCommand,
    probe: &mut SpawnProbe,
) -> Result<(), EyesError> {
    if let Some((session_id, state)) = live_l1_bus_snapshot(grok_home)? {
        return run_bus_client(grok_home, &session_id, state, command, probe);
    }
    if live_leader_is_running(grok_home) {
        return run_live(grok_home, command, probe);
    }
    let session_path = super::session::pty_session_path(grok_home);
    if !session_path.is_file() {
        probe.pty_opens = probe.pty_opens.saturating_add(1);
    }
    super::session::run_at(&session_path, command)?;
    probe.grok_oss_spawns = probe
        .grok_oss_spawns
        .saturating_add(super::session::take_grok_oss_spawns());
    Ok(())
}

fn xdg_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Live L1 look via the session-bus client. Sockets without look state are skipped.
/// This does not key on `leader.sock`.
fn live_l1_bus_snapshot(grok_home: &Path) -> Result<Option<(String, SessionLookState)>, EyesError> {
    let Some(xdg) = xdg_runtime_dir() else {
        return Ok(None);
    };
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home,
    })
    .map_err(|err| EyesError::new(format!("eyes bus sessions: {err}")))?;
    for row in rows {
        if let Ok(state) = bus_look(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home,
            session_id: &row.id,
        }) {
            return Ok(Some((row.id, state)));
        }
    }
    Ok(None)
}

fn run_bus_client(
    grok_home: &Path,
    session_id: &str,
    state: SessionLookState,
    command: &EyesCommand,
    probe: &mut SpawnProbe,
) -> Result<(), EyesError> {
    let result = match command {
        EyesCommand::Look | EyesCommand::Expect { .. } | EyesCommand::Score => {
            run_bus_look(state, command)
        }
        EyesCommand::Type { text } => run_bus_act(grok_home, session_id, "type", &text.join(" ")),
        EyesCommand::Key { key } => run_bus_act(grok_home, session_id, "key", key),
        EyesCommand::Touch { label } => run_bus_act(grok_home, session_id, "touch", label),
        EyesCommand::Scroll { lines } => {
            run_bus_act(grok_home, session_id, "scroll", &lines.to_string())
        }
    };
    probe.grok_oss_spawns = probe
        .grok_oss_spawns
        .saturating_add(super::session::take_grok_oss_spawns());
    result
}

fn fail_closed_act(grok_home: &Path) -> Result<(), EyesError> {
    if !load_bus_config(grok_home).allow_act {
        return Err(EyesError::new("act_disabled"));
    }
    Ok(())
}

fn run_bus_act(
    grok_home: &Path,
    session_id: &str,
    method: &str,
    text: &str,
) -> Result<(), EyesError> {
    fail_closed_act(grok_home)?;
    let xdg = xdg_runtime_dir().ok_or_else(|| EyesError::new("XDG_RUNTIME_DIR is not set"))?;
    let state_home = xdg_state_home().ok_or_else(|| EyesError::new("XDG_STATE_HOME is not set"))?;
    let client = bus_client_name();
    let origin_id = next_act_origin(method);
    let request = ActRequest {
        xdg_runtime_dir: &xdg,
        grok_home,
        xdg_state_home: &state_home,
        session_id,
        client: &client,
        origin_id: &origin_id,
        text,
        target_layer: SessionLayer::L1,
    };
    let accepted = match method {
        "type" => act::type_text(request),
        "key" => act::key(request),
        "touch" => act::touch(request),
        "scroll" => act::scroll(request),
        _ => return Err(EyesError::new("eyes act over the session bus is not wired")),
    };
    accepted
        .map(|_| ())
        .map_err(|err| EyesError::new(err.to_string()))
}

fn xdg_state_home() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn bus_client_name() -> String {
    std::env::var("GROK_BUS_CLIENT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "eyes".to_string())
}

fn next_act_origin(method: &str) -> String {
    let seq = ACT_ORIGIN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("eyes-{method}-{}-{seq}", std::process::id())
}

fn run_bus_look(state: SessionLookState, command: &EyesCommand) -> Result<(), EyesError> {
    let mut session = eyes_session_from_bus(state);
    let printed = apply(&mut session, command)?;
    super::emit_eyes_output(&printed);
    Ok(())
}

/// Map session-bus look (goal/plan/todos) to composer/plan/queue. Transcript stays empty.
fn eyes_session_from_bus(state: SessionLookState) -> EyesSession {
    EyesSession::from_live_snapshot(LiveLookSnapshot {
        kind: LIVE_KIND.to_string(),
        status: "Idle".to_string(),
        composer: state.goal.unwrap_or_default(),
        composer_focused: true,
        composer_caret: true,
        queue: state.todos,
        transcript: Vec::new(),
        plan: state.plan,
        eyes_live: false,
        generation: 0,
    })
}

fn run_live(
    grok_home: &Path,
    command: &EyesCommand,
    probe: &mut SpawnProbe,
) -> Result<(), EyesError> {
    let snap = load_live_or_empty(grok_home);
    let generation = snap.generation;
    let bump = !matches!(
        command,
        EyesCommand::Look | EyesCommand::Expect { .. } | EyesCommand::Score
    );
    let mut session = EyesSession::from_live_snapshot(snap);
    let printed = super::session::apply(&mut session, command)?;
    let mut out = session.into_live_snapshot(generation, true);
    if bump {
        out.generation = generation.saturating_add(1);
    }
    save_live(grok_home, &out)?;
    mark_attached(grok_home)?;
    super::emit_eyes_output(&printed);
    // Live look does not start grok-oss. Count a child if a regression shelled out.
    probe.grok_oss_spawns = probe
        .grok_oss_spawns
        .saturating_add(super::session::take_grok_oss_spawns());
    Ok(())
}

fn snapshot_from_app(app: &AppView, generation: u64, eyes_live: bool) -> LiveLookSnapshot {
    LiveLookSnapshot {
        kind: LIVE_KIND.to_string(),
        status: app.status_text(),
        composer: app.composer_text(),
        composer_focused: app.composer_focused(),
        composer_caret: app.composer_caret(),
        queue: app.queued_prompts(),
        transcript: app.transcript_lines(),
        plan: app.plan_line(),
        eyes_live,
        generation,
    }
}

fn apply_newer_snapshot(app: &mut AppView, grok_home: &Path) {
    if !is_attached(grok_home) {
        return;
    }
    let Ok(snap) = load_live(grok_home) else {
        return;
    };
    let last = LAST_APPLIED_GENERATION.load(Ordering::SeqCst);
    if snap.generation <= last {
        return;
    }
    if let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        agent.prompt.set_text(&snap.composer);
    }
    LAST_APPLIED_GENERATION.store(snap.generation, Ordering::SeqCst);
}

fn restore_operator_box(app: &mut AppView) {
    if let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        let _ = agent.set_active_pane(ActivePane::Prompt, true);
    }
}

/// Live `$GROK_HOME`, not the process OnceLock. Key-drop and look must see the
/// same home the TUI is using this turn.
fn process_grok_home() -> PathBuf {
    xai_dirs::resolve_grok_home().unwrap_or_else(xai_grok_shell::util::grok_home::grok_home)
}

/// Publish the live look and apply eyes type/key/touch while attached.
pub(crate) fn sync_live_leader(app: &mut AppView) {
    let home = process_grok_home();
    let publisher_on = LIVE_PUBLISHER_ENABLED.load(Ordering::Relaxed);
    if !publisher_on && !is_attached(&home) {
        return;
    }
    if !live_leader_is_running(&home) && !is_attached(&home) {
        return;
    }
    apply_newer_snapshot(app, &home);
    let generation = load_live(&home).map(|snap| snap.generation).unwrap_or(0);
    let snap = snapshot_from_app(app, generation, is_attached(&home));
    let _ = save_live(&home, &snap);
}

/// First Operator keystroke in this TUI: end eyes and focus the Operator box.
pub(crate) fn on_operator_tui_key(app: &mut AppView) -> bool {
    let home = process_grok_home();
    let mut window = EyesLiveWindow {
        eyes_live: is_attached(&home),
        operator_box_focused: false,
    };
    if !window.operator_keystroke() {
        return false;
    }
    drop_attached(&home);
    if window.operator_box_focused {
        restore_operator_box(app);
    }
    if let Ok(mut snap) = load_live(&home) {
        snap.eyes_live = false;
        snap.composer_focused = app.composer_focused();
        snap.composer_caret = app.composer_caret();
        let _ = save_live(&home, &snap);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

    struct TempHome(PathBuf);

    impl TempHome {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "grok-eyes-live-{name}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_leader_socket(home: &Path) {
        std::fs::write(home.join(LEADER_SOCK), b"leader").unwrap();
    }

    /// `grok-oss eyes look` prints composer text already in the live leader
    /// window and does not spawn a second grok-oss.
    #[test]
    fn look_prints_composer_text_already_in_the_live_leader_window_and_does_not_spawn_a_second_grok_oss()
     {
        const CONTRACT: &str = "grok-oss eyes look prints composer text already in the live leader window and does not spawn a second grok-oss.";
        let home = TempHome::new("look");
        write_leader_socket(&home.0);
        let composer = "already in the live window";
        save_live(
            &home.0,
            &LiveLookSnapshot {
                kind: LIVE_KIND.to_string(),
                status: "Idle".to_string(),
                composer: composer.to_string(),
                composer_focused: true,
                composer_caret: true,
                queue: Vec::new(),
                transcript: Vec::new(),
                plan: None,
                eyes_live: false,
                generation: 1,
            },
        )
        .expect("write live look");
        let mut probe = SpawnProbe::default();
        run_in_with_probe(&home.0, &EyesCommand::Look, &mut probe).expect("live look");
        let snap = load_live(&home.0).expect("live look remains");
        let look = short_toon_look(&snap);
        assert!(look.contains(composer), "{CONTRACT} look={look:?}");
        assert!(
            look.contains("composer: already in the live window"),
            "{CONTRACT} look={look:?}"
        );
        assert_eq!(
            probe.grok_oss_spawns, 0,
            "{CONTRACT} spawned a second grok-oss"
        );
        assert_eq!(
            probe.pty_opens, 0,
            "{CONTRACT} opened a pseudoterminal while a leader was running"
        );
        assert!(
            is_attached(&home.0),
            "{CONTRACT} look did not attach to the live window"
        );
    }

    struct GrokHomeGuard {
        prev: Option<std::ffi::OsString>,
    }

    impl GrokHomeGuard {
        fn set(path: &Path) -> Self {
            let prev = std::env::var_os("GROK_HOME");
            // Safety: this test is serialized on eyes_live_grok_home and Drop restores.
            unsafe { std::env::set_var("GROK_HOME", path) };
            Self { prev }
        }
    }

    impl Drop for GrokHomeGuard {
        fn drop(&mut self) {
            // Safety: paired with `set`.
            unsafe {
                match self.prev.take() {
                    Some(prev) => std::env::set_var("GROK_HOME", prev),
                    None => std::env::remove_var("GROK_HOME"),
                }
            }
        }
    }

    fn operator_tui_key(kind: KeyEventKind) -> Event {
        Event::Key(crossterm::event::KeyEvent::new_with_kind(
            KeyCode::Char('1'),
            KeyModifiers::NONE,
            kind,
        ))
    }

    fn focused_operator_pane(app: &AppView) -> Option<ActivePane> {
        let ActiveView::Agent(id) = app.active_view else {
            return None;
        };
        app.agents.get(&id).map(|agent| agent.active_pane)
    }

    /// A key in that window ends eyes and restores the Operator box.
    #[test]
    #[serial_test::serial(eyes_live_grok_home)]
    fn first_operator_keystroke_in_the_live_window_ends_eyes_and_restores_the_operator_box() {
        const CONTRACT: &str = "The first Operator keystroke in that TUI terminates eyes mode and returns the Operator box.";
        let home = TempHome::new("keydrop");
        let _grok_home = GrokHomeGuard::set(&home.0);
        write_leader_socket(&home.0);
        save_live(
            &home.0,
            &LiveLookSnapshot {
                kind: LIVE_KIND.to_string(),
                status: "Idle".to_string(),
                composer: "draft in the Operator box".to_string(),
                composer_focused: false,
                composer_caret: false,
                queue: Vec::new(),
                transcript: Vec::new(),
                plan: None,
                eyes_live: true,
                generation: 1,
            },
        )
        .expect("write live look");
        mark_attached(&home.0).expect("eyes attached");
        assert!(is_attached(&home.0), "{CONTRACT} eyes was not live");

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        assert_eq!(
            focused_operator_pane(&app),
            Some(ActivePane::Scrollback),
            "{CONTRACT} fixture must start off the Operator box"
        );

        let _ = app.handle_input(&operator_tui_key(KeyEventKind::Release));
        assert!(is_attached(&home.0), "{CONTRACT} key Release ended eyes");
        assert_eq!(
            focused_operator_pane(&app),
            Some(ActivePane::Scrollback),
            "{CONTRACT} key Release restored the Operator box"
        );
        let snap = load_live(&home.0).expect("live look after release");
        assert!(
            snap.eyes_live,
            "{CONTRACT} key Release cleared eyes live: {snap:?}"
        );

        let _ = app.handle_input(&operator_tui_key(KeyEventKind::Press));
        assert!(
            !is_attached(&home.0),
            "{CONTRACT} the first key did not end eyes"
        );
        assert_eq!(
            focused_operator_pane(&app),
            Some(ActivePane::Prompt),
            "{CONTRACT} Operator box was not restored"
        );
        assert!(
            app.composer_focused() && app.composer_caret(),
            "{CONTRACT} Operator box was not focused after the key"
        );
        let snap = load_live(&home.0).expect("live look after press");
        assert!(!snap.eyes_live, "{CONTRACT} live look still said eyes live");
        assert!(
            snap.composer_focused && snap.composer_caret,
            "{CONTRACT} Operator box was not focused after the key: {snap:?}"
        );

        let _ = app.handle_input(&operator_tui_key(KeyEventKind::Press));
        assert!(
            !is_attached(&home.0),
            "{CONTRACT} a later key re-attached eyes"
        );
        assert_eq!(
            focused_operator_pane(&app),
            Some(ActivePane::Prompt),
            "{CONTRACT} a later key left the Operator box"
        );
    }

    /// Named E contract: Operator first keystroke ends eyes control.
    #[test]
    #[serial_test::serial(eyes_live_grok_home)]
    fn operator_first_keystroke_ends_eyes_control() {
        first_operator_keystroke_in_the_live_window_ends_eyes_and_restores_the_operator_box();
    }
}

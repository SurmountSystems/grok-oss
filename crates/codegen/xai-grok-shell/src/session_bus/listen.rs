//! L1 session-bus Unix socket: 0600 socket, 0700 dir, file lock, bind temp then rename.

use super::events::EventRing;
pub use super::look_contract::SubagentsSnapshot;
use super::transcript::TranscriptError;
#[cfg(unix)]
use std::collections::VecDeque;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(unix)]
use std::time::Duration;

pub use grok_session_bus_wire::types::{
    MAX_SUBSCRIBERS, SessionLayer, SessionLookState, TranscriptTurn, TurnSummary, bus_prompt_text,
    last_three_look_turns, sanitize_look_turns, sanitize_transcript_turns,
    strip_system_reminder_blocks, turns_after_since,
};
pub use grok_session_bus_wire::{BgCommandRow, DescendantRow, normalize_look_state};

fn shell_descendant_row(row: DescendantRow) -> super::look_contract::DescendantRow {
    super::look_contract::DescendantRow {
        id: row.id,
        layer: row.layer,
        parent: row.parent,
        state: row.state,
        tool: row.tool,
        elapsed_secs: row.elapsed_secs,
        state_secs: row.state_secs,
        secs_since_tool_call: row.secs_since_tool_call,
        last_line: row.last_line,
    }
}

fn shell_bg_command_row(row: BgCommandRow) -> super::look_contract::BgCommandRow {
    super::look_contract::BgCommandRow {
        owner: row.owner,
        command: row.command,
        elapsed_secs: row.elapsed_secs,
    }
}

fn summaries_need_wire_escape(turns: &[TurnSummary]) -> bool {
    turns
        .iter()
        .any(|turn| super::frames::wire_text_encode(&turn.summary) != turn.summary)
}

fn texts_need_wire_escape(turns: &[TranscriptTurn]) -> bool {
    turns
        .iter()
        .any(|turn| super::frames::wire_text_encode(&turn.text) != turn.text)
}

/// Bind inputs from XDG runtime dir and the L1 session id.
#[derive(Debug, Clone, Copy)]
pub struct BindRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub session_id: &'a str,
    pub layer: SessionLayer,
}

/// Bind / peer-cred failures named by the session-bus tests.
#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error(
        "session bus runtime dir {} is world-readable (mode {mode:o})",
        path.display()
    )]
    WorldReadableRuntimeDir { path: PathBuf, mode: u32 },
    #[error("session bus socket path {} is a symlink", path.display())]
    SymlinkedSocketPath { path: PathBuf },
    #[error("live session bus socket {} holds the file lock", path.display())]
    LiveSocketLockHeld { path: PathBuf },
    #[error("layer {layer:?} has no session bus socket")]
    LayerHasNoSocket { layer: SessionLayer },
    #[error("peer uid {peer_uid} is not the socket owner {owner_uid}")]
    PeerUidMismatch { peer_uid: u32, owner_uid: u32 },
    #[error("session bus bind is Unix-only")]
    NotUnix,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Ninth subscriber is rejected.
#[derive(Debug, thiserror::Error)]
pub enum SubscribeError {
    #[error("session bus already has {limit} subscribers")]
    TooManySubscribers { limit: usize },
}

/// Second-process `bus type` (and key/touch/scroll) over the live session socket.
#[derive(Debug, thiserror::Error)]
pub enum SendActError {
    #[error("{code}")]
    Refused { code: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl SendActError {
    #[must_use]
    pub fn code(&self) -> &str {
        match self {
            Self::Refused { code } => code.as_str(),
            Self::Io(_) => "io",
        }
    }
}

/// One accepted bus frame from the live session socket.
#[derive(Debug)]
pub enum AcceptedBus {
    /// Connect arms that session for that client. Client name is recorded on the live TUI.
    Connect {
        client: String,
        client_label: Option<String>,
        client_identity_file: Option<String>,
    },
    /// Typed act waiting for the TUI to check BusArm and reply.
    Act(PendingSocketAct),
    /// Read: fail unless the latest look contains every string.
    Expect(PendingSocketExpect),
    /// Nested `kind: screen.subagent` waiting for the TUI to snapshot that descendant.
    Screen(PendingSocketScreen),
    /// CLI look or Stream D already replied. Pager stamps chip activity.
    /// TUI disconnect-detect `query` is not this variant.
    Read,
}

/// Typed act accepted on the live session socket. Reply on this stream.
#[derive(Debug)]
pub struct PendingSocketAct {
    method: String,
    client: String,
    origin_id: String,
    text: String,
    client_label: Option<String>,
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
}

impl PendingSocketAct {
    #[must_use]
    pub fn method(&self) -> &str {
        &self.method
    }

    #[must_use]
    pub fn client(&self) -> &str {
        &self.client
    }

    #[must_use]
    pub fn client_label(&self) -> Option<&str> {
        self.client_label.as_deref()
    }

    #[must_use]
    pub fn origin_id(&self) -> &str {
        &self.origin_id
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn reply_ok(self) -> io::Result<()> {
        let bytes = super::frames::encode_act_ok_frame(&self.method);
        self.reply_bytes(&bytes)
    }

    /// Typed-act success with `effect:` and `complete:` (drain finished or not).
    pub fn reply_ok_with_status(self, effect: &str, complete: bool) -> io::Result<()> {
        let bytes = super::frames::encode_act_ok_frame_with_status(&self.method, effect, complete);
        self.reply_bytes(&bytes)
    }

    pub fn reply_error(self, code: &str) -> io::Result<()> {
        let bytes = super::frames::encode_act_error_frame(code);
        self.reply_bytes(&bytes)
    }

    fn reply_bytes(self, bytes: &[u8]) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::time::Duration;
            let mut stream = self.stream;
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            stream.write_all(bytes)?;
            let _ = stream.flush();
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = bytes;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "session bus act reply requires a Unix socket",
            ))
        }
    }
}

/// Queued `kind: expect` from a second-process `grok-oss bus expect`.
#[derive(Debug)]
pub struct PendingSocketExpect {
    needles: Vec<String>,
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
}

impl PendingSocketExpect {
    #[must_use]
    pub fn needles(&self) -> &[String] {
        &self.needles
    }

    pub fn reply_ok(self) -> io::Result<()> {
        self.reply_bytes(&super::frames::encode_expect_ok_frame())
    }

    pub fn reply_error(self, code: &str) -> io::Result<()> {
        self.reply_bytes(&super::frames::encode_act_error_frame(code))
    }

    fn reply_bytes(self, bytes: &[u8]) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::time::Duration;
            let mut stream = self.stream;
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            stream.write_all(bytes)?;
            let _ = stream.flush();
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = bytes;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "session bus expect reply requires a Unix socket",
            ))
        }
    }
}

/// Queued `kind: screen.subagent` from a second-process `grok-oss bus screen --subagent`.
#[derive(Debug)]
pub struct PendingSocketScreen {
    request: super::screen::ScreenRequest,
    #[cfg(unix)]
    stream: std::os::unix::net::UnixStream,
}

impl PendingSocketScreen {
    #[must_use]
    pub fn request(&self) -> &super::screen::ScreenRequest {
        &self.request
    }

    pub fn reply_ok(self, reply: &super::screen::ScreenReply) -> io::Result<()> {
        #[cfg(unix)]
        {
            let mut stream = self.stream;
            write_length_prefixed(&mut stream, &super::screen::encode_screen_ok_toon(reply));
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = reply;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "session bus screen reply requires a Unix socket",
            ))
        }
    }

    pub fn reply_error(self, code: &str) -> io::Result<()> {
        #[cfg(unix)]
        {
            let mut stream = self.stream;
            write_bus_error(&mut stream, code);
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = code;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "session bus screen reply requires a Unix socket",
            ))
        }
    }
}

/// Exclusive file lock on `$XDG_RUNTIME_DIR/grok-oss/<session>.lock`.
/// libc flock(2); this is the file lock.
#[derive(Debug)]
pub struct SessionFileLock {
    #[cfg(unix)]
    _file: std::fs::File,
}

/// Bound L1 session-bus listener. Dropping it releases the file lock and unlinks the socket.
#[derive(Debug)]
pub struct SessionListener {
    #[cfg(unix)]
    listener: std::os::unix::net::UnixListener,
    #[cfg(unix)]
    _lock: SessionFileLock,
    socket_path: PathBuf,
    session_id: String,
    owner_uid: u32,
    subscribers: usize,
    /// Stops the bound-socket serve thread on Drop.
    serve_stop: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub(crate) struct LiveMeta {
    pub title: Option<String>,
    pub act_armed: bool,
    /// Client recorded when the live TUI accepted connect. Connect arms that session for that client.
    /// Status-indicator display name (`query.ok` `connected_client:`).
    pub connected_client: Option<String>,
    /// Stable client id (`query.ok` `connected_client_id:` when present).
    pub connected_client_id: Option<String>,
    pub look_state: Option<SessionLookState>,
    pub transcript_turns: Option<Vec<TranscriptTurn>>,
    /// Nested-agent transcripts keyed by child session id. `bus transcript --child`.
    pub child_transcript_turns: HashMap<String, Vec<TranscriptTurn>>,
    pub write_paths: HashMap<String, SessionLayer>,
    pub binary_version: String,
    pub binary_built_at: String,
    /// Last 1024 bus events for this live L1. Shared across `LiveMeta` clones.
    pub event_ring: Arc<Mutex<EventRing>>,
    /// Last presented TUI grid for `kind: screen`. None until the TUI publishes.
    pub screen_viewport: Option<super::screen::ScreenViewport>,
}

fn live_map() -> &'static Mutex<HashMap<String, Arc<Mutex<LiveMeta>>>> {
    static LIVE: OnceLock<Mutex<HashMap<String, Arc<Mutex<LiveMeta>>>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Bound-session state that survives `unregister_live` until the listener drops.
/// The CLI process has an empty live map; the TUI process still serves this Arc
/// over the Unix socket.
fn bound_map() -> &'static Mutex<HashMap<String, Arc<Mutex<LiveMeta>>>> {
    static BOUND: OnceLock<Mutex<HashMap<String, Arc<Mutex<LiveMeta>>>>> = OnceLock::new();
    BOUND.get_or_init(|| Mutex::new(HashMap::new()))
}

type StoredTuiPngEncoder = fn(&str, &super::screen::ScreenViewport) -> Option<Vec<u8>>;
type StoredTuiOcrEncoder = fn(&str, &super::screen::ScreenViewport) -> Option<String>;
type SessionPngCacheEntry = (u64, Vec<u8>);
type SessionPngCache = HashMap<String, SessionPngCacheEntry>;

fn stored_tui_png_encoder() -> &'static Mutex<Option<StoredTuiPngEncoder>> {
    static ENCODER: OnceLock<Mutex<Option<StoredTuiPngEncoder>>> = OnceLock::new();
    ENCODER.get_or_init(|| Mutex::new(None))
}

fn stored_tui_ocr_encoder() -> &'static Mutex<Option<StoredTuiOcrEncoder>> {
    static ENCODER: OnceLock<Mutex<Option<StoredTuiOcrEncoder>>> = OnceLock::new();
    ENCODER.get_or_init(|| Mutex::new(None))
}

fn session_png_cache() -> &'static Mutex<SessionPngCache> {
    static CACHE: OnceLock<Mutex<SessionPngCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn session_png_encode_counts() -> &'static Mutex<HashMap<String, u64>> {
    static COUNTS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// TUI hook: `encode_ratatui_buffer_as_png` of the stored presented Buffer.
pub fn set_stored_tui_png_encoder(encoder: StoredTuiPngEncoder) {
    *stored_tui_png_encoder()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(encoder);
}

/// TUI hook: in-memory OCR of the stored presented Buffer. Paint never calls this.
pub fn set_stored_tui_ocr_encoder(encoder: StoredTuiOcrEncoder) {
    *stored_tui_ocr_encoder()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(encoder);
}

/// PNG encodes performed for `session_id`. Cache hits do not increment.
#[must_use]
pub fn session_png_encode_count(session_id: &str) -> u64 {
    session_png_encode_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .copied()
        .unwrap_or(0)
}

fn clear_session_png_state(session_id: &str) {
    session_png_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
    session_png_encode_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
}

fn process_binary_identity() -> &'static OnceLock<(String, String)> {
    static PROCESS_BINARY_IDENTITY: OnceLock<(String, String)> = OnceLock::new();
    &PROCESS_BINARY_IDENTITY
}

/// Pager-bin records compile-time identity before bind. `register_live` reads
/// this store so the sessions row over the socket carries that identity.
pub fn set_process_binary_identity(version: &str, built_at: &str) {
    let _ = process_binary_identity().set((version.to_owned(), built_at.to_owned()));
}

fn lock_live() -> std::sync::MutexGuard<'static, HashMap<String, Arc<Mutex<LiveMeta>>>> {
    live_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_bound() -> std::sync::MutexGuard<'static, HashMap<String, Arc<Mutex<LiveMeta>>>> {
    bound_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn clone_live_meta(arc: &Arc<Mutex<LiveMeta>>) -> LiveMeta {
    arc.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn session_meta_arc(session_id: &str) -> Option<Arc<Mutex<LiveMeta>>> {
    lock_bound()
        .get(session_id)
        .cloned()
        .or_else(|| lock_live().get(session_id).cloned())
}

fn with_session_meta(session_id: &str, f: impl FnOnce(&mut LiveMeta)) -> bool {
    let Some(arc) = session_meta_arc(session_id) else {
        return false;
    };
    let mut meta = arc
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut meta);
    true
}

pub(crate) fn live_meta(session_id: &str) -> Option<LiveMeta> {
    lock_live().get(session_id).map(clone_live_meta)
}

/// Listener-held meta after `unregister_live`. A shown plan stays bound;
/// `plan_ready` is still a live session.
pub(crate) fn bound_live_meta(session_id: &str) -> Option<LiveMeta> {
    lock_bound().get(session_id).map(clone_live_meta)
}

/// Listener-held look snapshot after `unregister_live`. `plan_ready` is live.
pub(crate) fn bound_look_state(session_id: &str) -> Option<SessionLookState> {
    bound_live_meta(session_id).and_then(|meta| meta.look_state)
}

pub(crate) fn live_event_ring(session_id: &str) -> Option<Arc<Mutex<EventRing>>> {
    let arc = lock_live().get(session_id).cloned()?;
    Some(Arc::clone(&clone_live_meta(&arc).event_ring))
}

pub(crate) fn register_live(session_id: &str) {
    let (binary_version, binary_built_at) = process_binary_identity()
        .get()
        .cloned()
        .unwrap_or_else(|| (default_binary_version(), default_binary_built_at()));
    let meta = Arc::new(Mutex::new(LiveMeta {
        binary_version,
        binary_built_at,
        ..LiveMeta::default()
    }));
    lock_live().insert(session_id.to_owned(), Arc::clone(&meta));
    lock_bound().insert(session_id.to_owned(), meta);
}

/// Flip `act_armed` on a live session by id. `bus connect` / `bus disconnect` use this.
pub fn set_session_act_armed(session_id: &str, armed: bool) -> anyhow::Result<()> {
    let _ = with_session_meta(session_id, |meta| {
        meta.act_armed = armed;
        if !armed {
            meta.connected_client = None;
            meta.connected_client_id = None;
        }
    });
    Ok(())
}

/// Persist the connected client on the live TUI. Connect arms that session for that client.
/// Sets both id and display name to `client`.
pub fn set_session_connected_client(session_id: &str, client: &str) -> anyhow::Result<()> {
    set_session_connected_identity(session_id, client, client)
}

/// Record connected client id and status-indicator display name. Connection stays active.
pub fn set_session_connected_identity(
    session_id: &str,
    client_id: &str,
    display_name: &str,
) -> anyhow::Result<()> {
    let _ = with_session_meta(session_id, |meta| {
        meta.act_armed = true;
        meta.connected_client_id = Some(client_id.to_owned());
        meta.connected_client = Some(display_name.to_owned());
    });
    Ok(())
}

/// Update the status-indicator display name when `client_id` matches. No-op otherwise.
/// Connection stays. Acts stay active.
pub fn update_session_connected_label(
    session_id: &str,
    client_id: &str,
    display_name: &str,
) -> anyhow::Result<()> {
    let _ = with_session_meta(session_id, |meta| {
        if meta.connected_client_id.as_deref() == Some(client_id) {
            meta.connected_client = Some(display_name.to_owned());
        }
    });
    Ok(())
}

#[cfg(unix)]
fn incoming_map() -> &'static Mutex<HashMap<String, VecDeque<AcceptedBus>>> {
    static INCOMING: OnceLock<Mutex<HashMap<String, VecDeque<AcceptedBus>>>> = OnceLock::new();
    INCOMING.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(unix)]
fn push_incoming(session_id: &str, accepted: AcceptedBus) {
    incoming_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(session_id.to_owned())
        .or_default()
        .push_back(accepted);
}

#[cfg(unix)]
fn pop_incoming(session_id: &str) -> Option<AcceptedBus> {
    incoming_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_mut(session_id)
        .and_then(VecDeque::pop_front)
}

#[cfg(unix)]
fn clear_incoming(session_id: &str) {
    incoming_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(session_id);
}

fn toon_line(value: &str) -> String {
    value.replace(['\n', '\r'], " ")
}

fn length_prefixed_payload(payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    frame.extend_from_slice(bytes);
    frame
}

fn toon_fields_from_frame(bytes: &[u8]) -> Option<BTreeMap<String, String>> {
    if bytes.len() < 4 {
        return None;
    }
    let length_bytes: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    let length = u32::from_be_bytes(length_bytes);
    if length as usize > super::frames::MAX_MESSAGE_BYTES {
        return None;
    }
    let payload = bytes.get(4..4 + length as usize)?;
    let text = std::str::from_utf8(payload).ok()?;
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            return None;
        }
        let (key, value) = line.split_once(':')?;
        fields.insert(key.trim().to_owned(), value.trim().to_owned());
    }
    Some(fields)
}

fn frame_kind_is(bytes: &[u8], want: &str) -> bool {
    toon_fields_from_frame(bytes)
        .and_then(|fields| fields.get("kind").cloned())
        .as_deref()
        == Some(want)
}

/// TUI disconnect-detect `query` is not a bus-client Stream D read.
fn is_tui_disconnect_detect_query(bytes: &[u8]) -> bool {
    frame_kind_is(bytes, "query")
        && toon_fields_from_frame(bytes)
            .and_then(|fields| fields.get("tui_disconnect_detect").cloned())
            .as_deref()
            == Some("true")
}

fn empty_to_none(value: Option<&String>) -> Option<String> {
    value
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn field_usize(fields: &BTreeMap<String, String>, key: &str) -> usize {
    fields
        .get(key)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn append_indexed_descendants(
    payload: &mut String,
    n_key: &str,
    prefix: &str,
    rows: &[DescendantRow],
) {
    payload.push_str(&format!("{n_key}: {}\n", rows.len()));
    for (i, row) in rows.iter().enumerate() {
        payload.push_str(&format!("{prefix}id{i}: {}\n", toon_line(&row.id)));
        payload.push_str(&format!("{prefix}layer{i}: {}\n", toon_line(&row.layer)));
        payload.push_str(&format!("{prefix}parent{i}: {}\n", toon_line(&row.parent)));
        payload.push_str(&format!("{prefix}state{i}: {}\n", toon_line(&row.state)));
        payload.push_str(&format!("{prefix}tool{i}: {}\n", toon_line(&row.tool)));
        payload.push_str(&format!("{prefix}elapsed{i}: {}\n", row.elapsed_secs));
        payload.push_str(&format!("{prefix}state_secs{i}: {}\n", row.state_secs));
        if let Some(secs) = row.secs_since_tool_call {
            payload.push_str(&format!("{prefix}secs_since_tool_call{i}: {secs}\n"));
        }
        let last_line = super::look_contract::clip_last_line(&row.last_line);
        if !last_line.is_empty() {
            payload.push_str(&format!(
                "{prefix}last_line{i}: {}\n",
                toon_line(&last_line)
            ));
        }
    }
}

fn append_bg_command_rows(payload: &mut String, rows: &[BgCommandRow]) {
    payload.push_str(&format!("bg_n: {}\n", rows.len()));
    for (i, row) in rows.iter().enumerate() {
        payload.push_str(&format!("bg_owner{i}: {}\n", toon_line(&row.owner)));
        payload.push_str(&format!("bg_command{i}: {}\n", toon_line(&row.command)));
        payload.push_str(&format!("bg_elapsed{i}: {}\n", row.elapsed_secs));
    }
}

fn descendants_from_fields(
    fields: &BTreeMap<String, String>,
    n_key: &str,
    prefix: &str,
) -> Option<Vec<DescendantRow>> {
    let n = field_usize(fields, n_key);
    let mut rows = Vec::new();
    for i in 0..n {
        rows.push(DescendantRow {
            id: fields.get(&format!("{prefix}id{i}"))?.clone(),
            layer: fields.get(&format!("{prefix}layer{i}"))?.clone(),
            parent: fields.get(&format!("{prefix}parent{i}"))?.clone(),
            state: fields.get(&format!("{prefix}state{i}"))?.clone(),
            tool: fields
                .get(&format!("{prefix}tool{i}"))
                .cloned()
                .unwrap_or_default(),
            elapsed_secs: fields
                .get(&format!("{prefix}elapsed{i}"))
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            state_secs: fields
                .get(&format!("{prefix}state_secs{i}"))
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            secs_since_tool_call: fields
                .get(&format!("{prefix}secs_since_tool_call{i}"))
                .and_then(|value| value.parse().ok()),
            last_line: super::look_contract::clip_last_line(
                fields
                    .get(&format!("{prefix}last_line{i}"))
                    .map(String::as_str)
                    .unwrap_or(""),
            ),
        });
    }
    Some(rows)
}

fn bg_commands_from_fields(fields: &BTreeMap<String, String>) -> Option<Vec<BgCommandRow>> {
    let n = field_usize(fields, "bg_n");
    let mut rows = Vec::new();
    for i in 0..n {
        rows.push(BgCommandRow {
            owner: fields.get(&format!("bg_owner{i}"))?.clone(),
            command: fields.get(&format!("bg_command{i}"))?.clone(),
            elapsed_secs: fields
                .get(&format!("bg_elapsed{i}"))
                .and_then(|value| value.parse().ok())?,
        });
    }
    Some(rows)
}

/// Look.ok TOON body. Last three real turns after reminder strip.
#[must_use]
pub fn encode_look_ok_payload(look: Option<&SessionLookState>) -> String {
    let mut payload = String::from("v: 1\nkind: look.ok\n");
    let Some(state) = look else {
        payload.push_str("state: idle\nn: 0\n");
        return payload;
    };
    if state.truncated {
        payload.push_str("truncated: true\n");
    }
    let turns = last_three_look_turns(&state.turns);
    let escape = summaries_need_wire_escape(&turns);
    if escape {
        payload.push_str("enc: esc1\n");
    }
    if let Some(goal) = &state.goal {
        payload.push_str("goal: ");
        payload.push_str(&toon_line(goal));
        payload.push('\n');
    }
    if let Some(plan) = &state.plan {
        payload.push_str("plan: ");
        payload.push_str(&toon_line(plan));
        payload.push('\n');
    }
    if let Some(pending) = &state.pending_approval {
        payload.push_str("pending_approval: ");
        payload.push_str(&toon_line(pending));
        payload.push('\n');
    }
    let activity = normalize_look_state(&state.state);
    payload.push_str("state: ");
    payload.push_str(&toon_line(activity));
    payload.push('\n');
    payload.push_str(&format!("state_secs: {}\n", state.state_secs));
    if let Some(secs) = state.secs_since_tool_call {
        payload.push_str(&format!("secs_since_tool_call: {secs}\n"));
    }
    if let Some(pool) = &state.pool_limits {
        let value = pool
            .strip_prefix("pool_limits:")
            .map(str::trim)
            .unwrap_or(pool.as_str());
        payload.push_str("pool_limits: ");
        payload.push_str(&toon_line(value));
        payload.push('\n');
    }
    payload.push_str(&format!("n: {}\n", turns.len()));
    for (i, turn) in turns.iter().enumerate() {
        payload.push_str(&format!("id{i}: {}\n", toon_line(&turn.id)));
        let summary = if escape {
            super::frames::wire_text_encode(&turn.summary)
        } else {
            toon_line(&turn.summary)
        };
        payload.push_str(&format!("summary{i}: {summary}\n"));
        if let Some(started_at) = turn.started_at.as_ref().filter(|value| !value.is_empty()) {
            payload.push_str(&format!("started_at{i}: {}\n", toon_line(started_at)));
        }
    }
    payload.push_str(&format!("tn: {}\n", state.todos.len()));
    for (i, todo) in state.todos.iter().enumerate() {
        payload.push_str(&format!("todo{i}: {}\n", toon_line(todo)));
    }
    payload.push_str(&format!("dn: {}\n", state.dirty_files.len()));
    for (i, path) in state.dirty_files.iter().enumerate() {
        payload.push_str(&format!("dirty{i}: {}\n", toon_line(path)));
    }
    append_indexed_descendants(&mut payload, "sa_n", "sa_", &state.descendants);
    append_bg_command_rows(&mut payload, &state.bg_commands);
    payload
}

fn shorten_utf8_bytes(s: &mut String, max_bytes: usize) -> bool {
    if s.len() <= max_bytes {
        return false;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    true
}

fn shorten_opt_utf8_bytes(value: &mut Option<String>, max_bytes: usize) -> bool {
    match value {
        Some(s) => shorten_utf8_bytes(s, max_bytes),
        None => false,
    }
}

fn shorten_oversized_look_strings(state: &mut SessionLookState) -> bool {
    let cap = super::frames::MAX_MESSAGE_BYTES;
    let mut changed = false;
    changed |= shorten_opt_utf8_bytes(&mut state.goal, cap);
    changed |= shorten_opt_utf8_bytes(&mut state.plan, cap);
    changed |= shorten_opt_utf8_bytes(&mut state.pending_approval, cap);
    changed |= shorten_opt_utf8_bytes(&mut state.pool_limits, cap);
    for turn in &mut state.turns {
        changed |= shorten_utf8_bytes(&mut turn.id, cap);
        changed |= shorten_utf8_bytes(&mut turn.summary, cap);
        changed |= shorten_opt_utf8_bytes(&mut turn.started_at, cap);
    }
    for todo in &mut state.todos {
        changed |= shorten_utf8_bytes(todo, cap);
    }
    for dirty in &mut state.dirty_files {
        changed |= shorten_utf8_bytes(dirty, cap);
    }
    for row in &mut state.descendants {
        changed |= shorten_utf8_bytes(&mut row.id, cap);
        changed |= shorten_utf8_bytes(&mut row.layer, cap);
        changed |= shorten_utf8_bytes(&mut row.parent, cap);
        changed |= shorten_utf8_bytes(&mut row.state, cap);
        changed |= shorten_utf8_bytes(&mut row.tool, cap);
        changed |= shorten_utf8_bytes(&mut row.last_line, cap);
    }
    for row in &mut state.bg_commands {
        changed |= shorten_utf8_bytes(&mut row.owner, cap);
        changed |= shorten_utf8_bytes(&mut row.command, cap);
    }
    changed
}

fn drop_one_look_list_row_from_end(state: &mut SessionLookState) -> bool {
    if state.bg_commands.pop().is_some() {
        return true;
    }
    if state.dirty_files.pop().is_some() {
        return true;
    }
    if state.todos.pop().is_some() {
        return true;
    }
    if state.descendants.pop().is_some() {
        return true;
    }
    false
}

/// Fit look.ok under `MAX_MESSAGE_BYTES`. `Err(())` means `error: look_too_large`.
fn encode_fitted_look_ok_payload(look: Option<&SessionLookState>) -> Result<String, ()> {
    let Some(src) = look else {
        return Ok(encode_look_ok_payload(None));
    };
    let mut fitted = src.clone();
    fitted.turns = last_three_look_turns(&fitted.turns);
    fitted.truncated = false;
    let mut payload = encode_look_ok_payload(Some(&fitted));
    if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
        return Ok(payload);
    }
    if shorten_oversized_look_strings(&mut fitted) {
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
        if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
            return Ok(payload);
        }
    }
    while payload.len() > super::frames::MAX_MESSAGE_BYTES {
        if !drop_one_look_list_row_from_end(&mut fitted) {
            break;
        }
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
    }
    if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
        return Ok(payload);
    }
    while payload.len() > super::frames::MAX_MESSAGE_BYTES && !fitted.turns.is_empty() {
        fitted.turns.remove(0);
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
    }
    if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
        return Ok(payload);
    }
    if fitted.pending_approval.take().is_some() {
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
        if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
            return Ok(payload);
        }
    }
    if fitted.plan.take().is_some() {
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
        if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
            return Ok(payload);
        }
    }
    if fitted.goal.take().is_some() {
        fitted.truncated = true;
        payload = encode_look_ok_payload(Some(&fitted));
        if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
            return Ok(payload);
        }
    }
    if payload.len() <= super::frames::MAX_MESSAGE_BYTES {
        Ok(payload)
    } else {
        Err(())
    }
}

fn encode_subagents_ok_payload(look: Option<&SessionLookState>) -> String {
    let mut payload = String::from("v: 1\nkind: subagents.ok\n");
    match look {
        Some(state) => {
            append_indexed_descendants(&mut payload, "n", "", &state.descendants);
            append_bg_command_rows(&mut payload, &state.bg_commands);
        }
        None => payload.push_str("n: 0\nbg_n: 0\n"),
    }
    payload
}

/// Decode a length-prefixed look.ok frame. `enc: esc1` unescapes summary{i} only.
#[must_use]
pub fn look_state_from_ok_frame(bytes: &[u8]) -> Option<SessionLookState> {
    let fields = toon_fields_from_frame(bytes)?;
    if fields.get("kind").map(String::as_str) != Some("look.ok") {
        return None;
    }
    let enc = fields.get("enc").map(String::as_str) == Some("esc1");
    let n = field_usize(&fields, "n");
    let mut turns = Vec::new();
    for i in 0..n {
        let id = fields.get(&format!("id{i}"))?.clone();
        let raw = fields.get(&format!("summary{i}"))?;
        let summary = if enc {
            super::frames::wire_text_decode(raw)
        } else {
            raw.clone()
        };
        let started_at = empty_to_none(fields.get(&format!("started_at{i}")));
        turns.push(TurnSummary {
            id,
            summary,
            started_at,
        });
    }
    let tn = field_usize(&fields, "tn");
    let mut todos = Vec::new();
    for i in 0..tn {
        todos.push(fields.get(&format!("todo{i}"))?.clone());
    }
    let dn = field_usize(&fields, "dn");
    let mut dirty_files = Vec::new();
    for i in 0..dn {
        dirty_files.push(fields.get(&format!("dirty{i}"))?.clone());
    }
    let descendants = descendants_from_fields(&fields, "sa_n", "sa_")?;
    let bg_commands = bg_commands_from_fields(&fields)?;
    let raw_state = empty_to_none(fields.get("state"));
    Some(SessionLookState {
        turns,
        goal: empty_to_none(fields.get("goal")),
        plan: empty_to_none(fields.get("plan")),
        pending_approval: empty_to_none(fields.get("pending_approval")),
        state: normalize_look_state(raw_state.as_deref().unwrap_or("")).to_owned(),
        state_secs: fields
            .get("state_secs")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        secs_since_tool_call: fields
            .get("secs_since_tool_call")
            .and_then(|value| value.parse().ok()),
        pool_limits: pool_limits_from_toon_value(empty_to_none(fields.get("pool_limits"))),
        todos,
        dirty_files,
        descendants,
        bg_commands,
        truncated: fields.get("truncated").map(String::as_str) == Some("true"),
    })
}

fn pool_limits_from_toon_value(value: Option<String>) -> Option<String> {
    let value = value?;
    if value.starts_with("pool_limits:") {
        Some(value)
    } else {
        Some(format!("pool_limits: {value}"))
    }
}

/// Shared SuperGrok pool look line. Snapshot-only: `limits_reply(..., false)` does not poll.
pub fn attach_pool_limits_from_snapshot(state: &mut SessionLookState, grok_home: &Path) {
    state.pool_limits = crate::auth::pool_usage_look_line(&super::limits_reply(grok_home, false));
}

fn encode_query_ok_payload(meta: Option<&LiveMeta>) -> String {
    let mut payload = String::from("v: 1\nkind: query.ok\n");
    let Some(meta) = meta else {
        payload.push_str("act_armed: false\n");
        return payload;
    };
    if let Some(title) = &meta.title {
        payload.push_str("title: ");
        payload.push_str(&toon_line(title));
        payload.push('\n');
    }
    payload.push_str("act_armed: ");
    payload.push_str(if meta.act_armed { "true" } else { "false" });
    payload.push('\n');
    if let Some(client) = &meta.connected_client {
        payload.push_str("connected_client: ");
        payload.push_str(&toon_line(client));
        payload.push('\n');
    }
    if let Some(client_id) = &meta.connected_client_id {
        payload.push_str("connected_client_id: ");
        payload.push_str(&toon_line(client_id));
        payload.push('\n');
    }
    payload.push_str("binary_version: ");
    payload.push_str(&toon_line(&meta.binary_version));
    payload.push('\n');
    payload.push_str("binary_built_at: ");
    payload.push_str(&toon_line(&meta.binary_built_at));
    payload.push('\n');
    payload
}

fn session_layer_name(layer: SessionLayer) -> &'static str {
    match layer {
        SessionLayer::L1 => "L1",
        SessionLayer::L2 => "L2",
        SessionLayer::L3 => "L3",
    }
}

fn session_layer_from_name(name: &str) -> Option<SessionLayer> {
    match name {
        "L1" => Some(SessionLayer::L1),
        "L2" => Some(SessionLayer::L2),
        "L3" => Some(SessionLayer::L3),
        _ => None,
    }
}

fn encode_transcript_ok_payload(turns: Option<&[TranscriptTurn]>) -> String {
    let mut payload = String::from("v: 1\nkind: transcript.ok\n");
    let Some(turns) = turns else {
        return payload;
    };
    let escape = texts_need_wire_escape(turns);
    if escape {
        payload.push_str("enc: esc1\n");
    }
    payload.push_str(&format!("n: {}\n", turns.len()));
    for (i, turn) in turns.iter().enumerate() {
        payload.push_str(&format!("id{i}: {}\n", toon_line(&turn.id)));
        let text = if escape {
            super::frames::wire_text_encode(&turn.text)
        } else {
            turn.text.clone()
        };
        payload.push_str(&format!("text{i}: {text}\n"));
        if let Some(started_at) = turn.started_at.as_ref().filter(|value| !value.is_empty()) {
            payload.push_str(&format!("started_at{i}: {}\n", toon_line(started_at)));
        }
    }
    payload
}

fn transcript_turns_from_ok_fields(
    fields: &BTreeMap<String, String>,
) -> Option<Vec<TranscriptTurn>> {
    let n = fields.get("n")?.parse::<usize>().ok()?;
    let enc = fields.get("enc").map(String::as_str) == Some("esc1");
    let mut turns = Vec::new();
    for i in 0..n {
        let id = fields.get(&format!("id{i}"))?.clone();
        let raw = fields.get(&format!("text{i}"))?;
        let text = if enc {
            super::frames::wire_text_decode(raw)
        } else {
            raw.clone()
        };
        let started_at = empty_to_none(fields.get(&format!("started_at{i}")));
        turns.push(TranscriptTurn {
            id,
            text,
            started_at,
        });
    }
    Some(turns)
}

fn transcript_error_from_code(
    session_id: &str,
    since: Option<&str>,
    code: &str,
) -> TranscriptError {
    match code {
        "no_session" => TranscriptError::NoSession {
            session_id: session_id.to_owned(),
        },
        "no_transcript" => TranscriptError::NoTranscript {
            session_id: session_id.to_owned(),
        },
        "unknown_turn" => TranscriptError::UnknownTurn {
            session_id: session_id.to_owned(),
            since_turn_id: since.unwrap_or("").to_owned(),
        },
        "transcript_too_large" => TranscriptError::TooLarge {
            session_id: session_id.to_owned(),
        },
        _ => TranscriptError::NoTranscript {
            session_id: session_id.to_owned(),
        },
    }
}

fn transcript_socket_missing(xdg_runtime_dir: &Path, session_id: &str) -> TranscriptError {
    if socket_path(xdg_runtime_dir, session_id).exists() {
        TranscriptError::NoTranscript {
            session_id: session_id.to_owned(),
        }
    } else {
        TranscriptError::NoSession {
            session_id: session_id.to_owned(),
        }
    }
}

fn encode_owns_ok_payload(write_paths: &HashMap<String, SessionLayer>) -> String {
    let mut payload = String::from("v: 1\nkind: owns.ok\n");
    payload.push_str(&format!("n: {}\n", write_paths.len()));
    for (i, (path, layer)) in write_paths.iter().enumerate() {
        payload.push_str(&format!("path{i}: {}\n", toon_line(path)));
        payload.push_str(&format!("layer{i}: {}\n", session_layer_name(*layer)));
    }
    payload
}

/// Live fields a second process reads over the session socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SocketSessionFields {
    pub title: Option<String>,
    pub act_armed: bool,
    pub connected_client: Option<String>,
    pub binary_version: String,
    pub binary_built_at: String,
}

fn send_kind_and_read_ok(
    xdg_runtime_dir: &Path,
    session_id: &str,
    kind: &str,
    ok_kind: &str,
) -> io::Result<BTreeMap<String, String>> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, kind, ok_kind);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus requires a Unix socket",
        ));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let payload = format!("v: 1\nkind: {kind}\n");
        stream.write_all(&length_prefixed_payload(&payload))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if frame_kind_is(&buf, ok_kind) {
                        break;
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        toon_fields_from_frame(&buf)
            .filter(|fields| fields.get("kind").map(String::as_str) == Some(ok_kind))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("session bus {kind} reply is not TOON {ok_kind}"),
                )
            })
    }
}

pub(crate) fn query_session_over_socket(
    xdg_runtime_dir: &Path,
    session_id: &str,
) -> io::Result<SocketSessionFields> {
    let fields = send_kind_and_read_ok(xdg_runtime_dir, session_id, "query", "query.ok")?;
    Ok(SocketSessionFields {
        title: empty_to_none(fields.get("title")),
        act_armed: fields
            .get("act_armed")
            .map(|s| s == "true")
            .unwrap_or(false),
        connected_client: empty_to_none(fields.get("connected_client")),
        binary_version: fields.get("binary_version").cloned().unwrap_or_default(),
        binary_built_at: fields.get("binary_built_at").cloned().unwrap_or_default(),
    })
}

pub(crate) fn score_over_socket(xdg_runtime_dir: &Path, session_id: &str) -> io::Result<i64> {
    let fields = send_kind_and_read_ok(xdg_runtime_dir, session_id, "score", "score.ok")?;
    Ok(fields
        .get("score")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0))
}

pub(crate) fn subagents_over_socket(
    xdg_runtime_dir: &Path,
    session_id: &str,
) -> io::Result<SubagentsSnapshot> {
    let fields = send_kind_and_read_ok(xdg_runtime_dir, session_id, "subagents", "subagents.ok")?;
    let descendants = descendants_from_fields(&fields, "n", "").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus subagents reply is missing descendant rows",
        )
    })?;
    let bg_commands = bg_commands_from_fields(&fields).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus subagents reply is missing background-command rows",
        )
    })?;
    Ok(SubagentsSnapshot {
        descendants: descendants.into_iter().map(shell_descendant_row).collect(),
        bg_commands: bg_commands.into_iter().map(shell_bg_command_row).collect(),
    })
}

/// Listener-held turns after `unregister_live`. Already cut to `since` (empty/None = every turn).
pub fn transcript_over_socket(
    xdg_runtime_dir: &Path,
    session_id: &str,
    since: Option<&str>,
) -> Result<Vec<TranscriptTurn>, TranscriptError> {
    let since = since.filter(|value| !value.is_empty());
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, since);
        return Err(TranscriptError::NoSession {
            session_id: session_id.to_owned(),
        });
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = match UnixStream::connect(&path) {
            Ok(stream) => stream,
            Err(_) => return Err(transcript_socket_missing(xdg_runtime_dir, session_id)),
        };
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        if stream
            .write_all(&super::frames::encode_transcript_frame(since))
            .is_err()
        {
            return Err(transcript_socket_missing(xdg_runtime_dir, session_id));
        }
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if frame_kind_is(&buf, "transcript.ok")
                        || super::frames::act_error_code_from_frame(&buf).is_some()
                    {
                        break;
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
            return Err(transcript_error_from_code(session_id, since, &code));
        }
        if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
            return Err(TranscriptError::TooLarge {
                session_id: session_id.to_owned(),
            });
        }
        let Some(fields) = toon_fields_from_frame(&buf) else {
            return Err(transcript_socket_missing(xdg_runtime_dir, session_id));
        };
        if fields.get("kind").map(String::as_str) != Some("transcript.ok") {
            return Err(transcript_socket_missing(xdg_runtime_dir, session_id));
        }
        transcript_turns_from_ok_fields(&fields).ok_or_else(|| TranscriptError::NoTranscript {
            session_id: session_id.to_owned(),
        })
    }
}

/// Listener-held write-paths after `unregister_live`.
pub(crate) fn owns_over_socket(
    xdg_runtime_dir: &Path,
    session_id: &str,
) -> io::Result<HashMap<String, SessionLayer>> {
    let fields = send_kind_and_read_ok(xdg_runtime_dir, session_id, "owns", "owns.ok")?;
    let n = fields
        .get("n")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut paths = HashMap::new();
    for i in 0..n {
        let path = fields.get(&format!("path{i}")).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "session bus owns reply is missing a path",
            )
        })?;
        let layer = fields
            .get(&format!("layer{i}"))
            .and_then(|name| session_layer_from_name(name.as_str()))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "session bus owns reply is missing a layer",
                )
            })?;
        paths.insert(path, layer);
    }
    Ok(paths)
}

/// Notify the live TUI that this client connected. Arm state lives in the
/// session process, not in a client lease file.
pub fn send_connect(xdg_runtime_dir: &Path, session_id: &str, client: &str) -> io::Result<()> {
    send_connect_identity(xdg_runtime_dir, session_id, client, None, None)
}

/// Connect with optional status-indicator label and identity-file path.
pub fn send_connect_identity(
    xdg_runtime_dir: &Path,
    session_id: &str,
    client_id: &str,
    client_label: Option<&str>,
    identity_file: Option<&str>,
) -> io::Result<()> {
    #[cfg(not(unix))]
    {
        let _ = (
            xdg_runtime_dir,
            session_id,
            client_id,
            client_label,
            identity_file,
        );
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus connect notify is Unix-only",
        ));
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        stream.write_all(&super::frames::encode_connect_identity(
            client_id,
            client_label,
            identity_file,
        ))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        Ok(())
    }
}

/// Read look over the live session socket. Same length-prefixed TOON as connect.
/// The live TUI replies `look.ok` on this stream. Connect arms that session for that client; look is the read.
pub fn send_look(xdg_runtime_dir: &Path, session_id: &str) -> io::Result<SessionLookState> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus look requires a Unix socket",
        ));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        // TUI poll_connects runs on the animation tick. Wait for look.ok.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&super::frames::encode_look_frame())?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if super::frames::is_look_ok_frame(&buf) {
                        return Ok(look_state_from_ok_frame(&buf).unwrap_or_default());
                    }
                    if super::frames::act_error_code_from_frame(&buf).as_deref()
                        == Some("look_too_large")
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::FileTooLarge,
                            "look_too_large",
                        ));
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        return Err(io::Error::new(
                            io::ErrorKind::FileTooLarge,
                            "look_too_large",
                        ));
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if super::frames::is_look_ok_frame(&buf) {
            return Ok(look_state_from_ok_frame(&buf).unwrap_or_default());
        }
        if super::frames::act_error_code_from_frame(&buf).as_deref() == Some("look_too_large") {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "look_too_large",
            ));
        }
        if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "look_too_large",
            ));
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus look reply is not TOON look.ok",
        ))
    }
}

/// Read screen over the live session socket. Same length-prefixed TOON as look.
/// The live TUI replies `screen.ok` on this stream. Screen is read-only and does
/// not need `[bus] allow_act`.
pub fn send_screen(
    xdg_runtime_dir: &Path,
    session_id: &str,
) -> io::Result<super::screen::ScreenReply> {
    send_screen_request(
        xdg_runtime_dir,
        session_id,
        &super::screen::ScreenRequest::default(),
    )
}

/// Screen with optional ANSI dump and PNG destination.
pub fn send_screen_request(
    xdg_runtime_dir: &Path,
    session_id: &str,
    request: &super::screen::ScreenRequest,
) -> io::Result<super::screen::ScreenReply> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, request);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus screen requires a Unix socket",
        ));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        // TUI poll_connects runs on the animation tick. Wait for screen.ok.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&length_prefixed_payload(
            &super::screen::encode_screen_request_toon(request),
        ))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if super::frames::is_screen_ok_frame(&buf) {
                        let fields = toon_fields_from_frame(&buf).unwrap_or_default();
                        return Ok(super::screen::screen_reply_from_toon_fields(&fields)
                            .unwrap_or_default());
                    }
                    if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, code));
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if super::frames::is_screen_ok_frame(&buf) {
            let fields = toon_fields_from_frame(&buf).unwrap_or_default();
            return Ok(super::screen::screen_reply_from_toon_fields(&fields).unwrap_or_default());
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus screen reply is not TOON screen.ok",
        ))
    }
}

/// Nested `kind: screen.subagent`. Fails unless the reply names the requested id.
pub fn send_screen_subagent_request(
    xdg_runtime_dir: &Path,
    session_id: &str,
    request: &crate::session_bus::screen::ScreenRequest,
) -> io::Result<crate::session_bus::screen::ScreenReply> {
    let Some(want) = request.subagent.as_deref() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid_subagent",
        ));
    };
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, request, want);
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus screen requires a Unix socket",
        ));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let unsupported =
            || io::Error::new(io::ErrorKind::InvalidData, "subagent_screen_unsupported");
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&length_prefixed_payload(
            &super::screen::encode_screen_request_toon(request),
        ))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if super::frames::is_screen_ok_frame(&buf) {
                        let fields = toon_fields_from_frame(&buf).unwrap_or_default();
                        let reply = super::screen::screen_reply_from_toon_fields(&fields)
                            .unwrap_or_default();
                        if reply.subagent.as_deref() != Some(want) {
                            return Err(unsupported());
                        }
                        return Ok(reply);
                    }
                    if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, code));
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        if super::frames::is_screen_ok_frame(&buf) {
            let fields = toon_fields_from_frame(&buf).unwrap_or_default();
            let reply = super::screen::screen_reply_from_toon_fields(&fields).unwrap_or_default();
            if reply.subagent.as_deref() != Some(want) {
                return Err(unsupported());
            }
            return Ok(reply);
        }
        Err(unsupported())
    }
}

/// Expect over the live session socket. Second process after connect sends
/// length-prefixed TOON `kind: expect`. The live TUI replies `expect.ok`.
pub fn send_expect(
    xdg_runtime_dir: &Path,
    session_id: &str,
    needles: &[String],
) -> Result<(), SendActError> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, needles);
        return Err(SendActError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus expect requires a Unix socket",
        )));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        // TUI poll_connects runs on the animation tick. Wait for expect.ok.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&super::frames::encode_expect_frame(needles))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if super::frames::is_expect_ok_frame(&buf) {
                        return Ok(());
                    }
                    if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
                        return Err(SendActError::Refused { code });
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(SendActError::Io(err)),
            }
        }
        if super::frames::is_expect_ok_frame(&buf) {
            return Ok(());
        }
        if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
            return Err(SendActError::Refused { code });
        }
        Err(SendActError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus expect reply is not TOON expect.ok",
        )))
    }
}

/// Type (and key/touch/scroll/interject/queue) over the live session socket. Connect arms that session for that client.
/// Same length-prefixed TOON as connect and look. The live TUI replies `{method}.ok`.
pub fn send_type(
    xdg_runtime_dir: &Path,
    session_id: &str,
    method: &str,
    client: &str,
    origin_id: &str,
    text: &str,
) -> Result<(), SendActError> {
    send_type_labeled(
        xdg_runtime_dir,
        session_id,
        method,
        client,
        None,
        origin_id,
        text,
    )
}

/// Typed act with optional status-indicator `client_label`.
pub fn send_type_labeled(
    xdg_runtime_dir: &Path,
    session_id: &str,
    method: &str,
    client_id: &str,
    client_label: Option<&str>,
    origin_id: &str,
    text: &str,
) -> Result<(), SendActError> {
    #[cfg(not(unix))]
    {
        let _ = (
            xdg_runtime_dir,
            session_id,
            method,
            client_id,
            client_label,
            origin_id,
            text,
        );
        return Err(SendActError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus type requires a Unix socket",
        )));
    }
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        let path = socket_path(xdg_runtime_dir, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        // TUI poll_connects runs on the animation tick. Wait for type.ok.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&super::frames::encode_act_frame_labeled(
            method,
            client_id,
            origin_id,
            text,
            client_label,
        ))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 512];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let Some(chunk) = tmp.get(..n) else {
                        break;
                    };
                    buf.extend_from_slice(chunk);
                    if super::frames::is_act_ok_frame(&buf, method) {
                        return Ok(());
                    }
                    if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
                        return Err(SendActError::Refused { code });
                    }
                    if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err.into()),
            }
        }
        if super::frames::is_act_ok_frame(&buf, method) {
            return Ok(());
        }
        if let Some(code) = super::frames::act_error_code_from_frame(&buf) {
            return Err(SendActError::Refused { code });
        }
        Err(SendActError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus type reply is not TOON type.ok",
        )))
    }
}

#[cfg(unix)]
fn write_length_prefixed(stream: &mut std::os::unix::net::UnixStream, payload: &str) {
    use std::io::Write;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(&length_prefixed_payload(payload));
    let _ = stream.flush();
}

#[cfg(unix)]
fn write_look_ok(stream: &mut std::os::unix::net::UnixStream, look: Option<&SessionLookState>) {
    match encode_fitted_look_ok_payload(look) {
        Ok(payload) => write_length_prefixed(stream, &payload),
        Err(()) => write_bus_error(stream, "look_too_large"),
    }
}

#[cfg(unix)]
fn write_screen_ok(
    stream: &mut std::os::unix::net::UnixStream,
    session_id: &str,
    request: &super::screen::ScreenRequest,
) {
    let Some(mut viewport) = snapshot_screen_viewport(session_id) else {
        write_bus_error(stream, "no_presented");
        return;
    };
    if request.png.is_some() {
        match ensure_session_png_bytes(session_id, &viewport) {
            Ok(bytes) => viewport.png_bytes = Some(bytes),
            Err(err) => {
                write_bus_error(stream, err.code());
                return;
            }
        }
    }
    if request.ocr
        && viewport
            .ocr
            .as_ref()
            .is_none_or(|text| text.trim().is_empty())
    {
        if let Some(text) = encode_session_ocr(session_id, &viewport) {
            viewport.ocr = Some(text);
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let repo = super::screen::git_working_tree_root(&cwd);
    match super::screen::screen_snapshot(&repo, request, &viewport) {
        Ok(reply) => write_length_prefixed(stream, &super::screen::encode_screen_ok_toon(&reply)),
        Err(err) => write_bus_error(stream, err.code()),
    }
}

fn ensure_session_png_bytes(
    session_id: &str,
    viewport: &super::screen::ScreenViewport,
) -> Result<Vec<u8>, super::screen::ScreenError> {
    let generation = super::screen::viewport_buffer_generation(viewport);
    {
        let cache = session_png_cache()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_gen, bytes)) = cache.get(session_id) {
            if *cached_gen == generation {
                return Ok(bytes.clone());
            }
        }
    }
    let from_tui = stored_tui_png_encoder()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .and_then(|encoder| encoder(session_id, viewport))
        .filter(|bytes| {
            bytes.starts_with(super::screen::PNG_MAGIC)
                && bytes.len() > super::screen::PNG_MAGIC.len()
        });
    let (bytes, encoded_now) = if let Some(bytes) = from_tui {
        (bytes, true)
    } else if let Some(bytes) = viewport.png_bytes.as_ref().filter(|bytes| {
        bytes.starts_with(super::screen::PNG_MAGIC) && bytes.len() > super::screen::PNG_MAGIC.len()
    }) {
        (bytes.clone(), false)
    } else {
        (super::screen::encode_viewport_rows_as_png(viewport)?, true)
    };
    if encoded_now {
        let mut counts = session_png_encode_counts()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = counts.entry(session_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
    }
    session_png_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id.to_owned(), (generation, bytes.clone()));
    Ok(bytes)
}

fn encode_session_ocr(
    session_id: &str,
    viewport: &super::screen::ScreenViewport,
) -> Option<String> {
    stored_tui_ocr_encoder()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .and_then(|encoder| encoder(session_id, viewport))
        .filter(|text| !text.trim().is_empty())
}

#[cfg(unix)]
fn write_query_ok(stream: &mut std::os::unix::net::UnixStream, meta: Option<&LiveMeta>) {
    write_length_prefixed(stream, &encode_query_ok_payload(meta));
}

#[cfg(unix)]
fn write_score_ok(stream: &mut std::os::unix::net::UnixStream) {
    write_length_prefixed(stream, "v: 1\nkind: score.ok\nscore: 0\n");
}

#[cfg(unix)]
fn write_subagents_ok(
    stream: &mut std::os::unix::net::UnixStream,
    look: Option<&SessionLookState>,
) {
    write_length_prefixed(stream, &encode_subagents_ok_payload(look));
}

#[cfg(unix)]
fn write_bus_error(stream: &mut std::os::unix::net::UnixStream, code: &str) {
    use std::io::Write;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(&super::frames::encode_act_error_frame(code));
    let _ = stream.flush();
}

#[cfg(unix)]
fn write_transcript_reply(
    stream: &mut std::os::unix::net::UnixStream,
    session_id: &str,
    request: &[u8],
) {
    let since = super::frames::transcript_since_from_frame(request);
    // Bound meta survives `unregister_live`; a shown plan is still live.
    let Some(meta) = snapshot_live_meta(session_id) else {
        write_bus_error(stream, "no_session");
        return;
    };
    // Live session with omitted turns is an empty list, not no_transcript.
    let stored = meta.transcript_turns.as_deref().unwrap_or(&[]);
    let sanitized = sanitize_transcript_turns(stored);
    match turns_after_since(&sanitized, since.as_deref().unwrap_or("")) {
        Err(()) => write_bus_error(stream, "unknown_turn"),
        Ok(cut) => {
            let payload = encode_transcript_ok_payload(Some(&cut));
            let reply = length_prefixed_payload(&payload);
            if reply.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                write_bus_error(stream, "transcript_too_large");
            } else {
                use std::io::Write;
                let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                let _ = stream.write_all(&reply);
                let _ = stream.flush();
            }
        }
    }
}

#[cfg(unix)]
fn write_owns_ok(
    stream: &mut std::os::unix::net::UnixStream,
    write_paths: &HashMap<String, SessionLayer>,
) {
    write_length_prefixed(stream, &encode_owns_ok_payload(write_paths));
}

#[cfg(unix)]
fn snapshot_look_state(session_id: &str) -> Option<SessionLookState> {
    bound_look_state(session_id).or_else(|| live_meta(session_id).and_then(|meta| meta.look_state))
}

#[cfg(unix)]
fn snapshot_live_meta(session_id: &str) -> Option<LiveMeta> {
    bound_live_meta(session_id).or_else(|| live_meta(session_id))
}

/// Store the last presented TUI grid for `kind: screen`. Read-only; does not drain acts.
/// Paint never stores PNG. Keep last OCR only when the grid generation is unchanged.
/// `bus screen --png` encodes lazily from the stored TUI buffer.
pub fn set_session_screen_viewport(session_id: &str, mut viewport: super::screen::ScreenViewport) {
    viewport.png_bytes = None;
    let generation = super::screen::viewport_buffer_generation(&viewport);
    let _ = with_session_meta(session_id, |meta| {
        let prev_generation = meta
            .screen_viewport
            .as_ref()
            .map(super::screen::viewport_buffer_generation);
        if prev_generation != Some(generation) {
            session_png_cache()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(session_id);
        }
        if let Some(prev) = meta.screen_viewport.as_mut() {
            if viewport.ocr.is_none() && prev_generation == Some(generation) {
                viewport.ocr = prev.ocr.take();
            }
            *prev = viewport;
        } else {
            meta.screen_viewport = Some(viewport);
        }
    });
}

fn snapshot_screen_viewport(session_id: &str) -> Option<super::screen::ScreenViewport> {
    bound_live_meta(session_id)
        .and_then(|meta| meta.screen_viewport.clone())
        .or_else(|| live_meta(session_id).and_then(|meta| meta.screen_viewport.clone()))
}

#[cfg(unix)]
fn serve_bound_socket(
    listener: std::os::unix::net::UnixListener,
    session_id: String,
    owner_uid: u32,
    stop: Arc<AtomicBool>,
) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(accepted) = handle_incoming_stream(&session_id, owner_uid, stream) {
                    push_incoming(&session_id, accepted);
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::Interrupted =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(unix)]
fn frame_is_complete_bus(buf: &[u8]) -> bool {
    super::frames::is_look_frame(buf)
        || super::frames::is_screen_frame(buf)
        || super::frames::is_screen_subagent_frame(buf)
        || super::frames::is_expect_frame(buf)
        || super::frames::connect_client_from_frame(buf).is_some()
        || super::frames::act_from_frame(buf).is_some()
        || frame_kind_is(buf, "disconnect")
        || frame_kind_is(buf, "query")
        || frame_kind_is(buf, "score")
        || frame_kind_is(buf, "subagents")
        || frame_kind_is(buf, "transcript")
        || frame_kind_is(buf, "owns")
}

#[cfg(unix)]
fn handle_incoming_stream(
    session_id: &str,
    owner_uid: u32,
    mut stream: std::os::unix::net::UnixStream,
) -> Option<AcceptedBus> {
    use std::io::Read;
    let uid = peer_uid_of(&stream)?;
    if uid != owner_uid {
        return None;
    }
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut buf = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let Some(chunk) = tmp.get(..n) else {
                    break;
                };
                buf.extend_from_slice(chunk);
                if frame_is_complete_bus(&buf) {
                    return dispatch_complete_frame(session_id, stream, &buf);
                }
                if buf.len() > super::frames::MAX_MESSAGE_BYTES.saturating_add(4) {
                    return None;
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut
                    || err.kind() == io::ErrorKind::Interrupted =>
            {
                break;
            }
            Err(_) => return None,
        }
    }
    dispatch_complete_frame(session_id, stream, &buf)
}

#[cfg(unix)]
fn dispatch_complete_frame(
    session_id: &str,
    mut stream: std::os::unix::net::UnixStream,
    buf: &[u8],
) -> Option<AcceptedBus> {
    if super::frames::is_look_frame(buf) {
        let look = snapshot_look_state(session_id);
        write_look_ok(&mut stream, look.as_ref());
        return Some(AcceptedBus::Read);
    }
    if super::frames::is_screen_frame(buf) {
        let fields = toon_fields_from_frame(buf).unwrap_or_default();
        let request = super::screen::ScreenRequest::from_toon_fields(&fields);
        write_screen_ok(&mut stream, session_id, &request);
        return Some(AcceptedBus::Read);
    }
    if super::frames::is_screen_subagent_frame(buf) {
        let fields = toon_fields_from_frame(buf).unwrap_or_default();
        let request = super::screen::ScreenRequest::from_toon_fields(&fields);
        return Some(AcceptedBus::Screen(PendingSocketScreen { request, stream }));
    }
    if frame_kind_is(buf, "disconnect") {
        let _ = set_session_act_armed(session_id, false);
        return None;
    }
    if frame_kind_is(buf, "query") {
        let meta = snapshot_live_meta(session_id);
        write_query_ok(&mut stream, meta.as_ref());
        if is_tui_disconnect_detect_query(buf) {
            return None;
        }
        return Some(AcceptedBus::Read);
    }
    if frame_kind_is(buf, "score") {
        write_score_ok(&mut stream);
        return Some(AcceptedBus::Read);
    }
    if frame_kind_is(buf, "subagents") {
        let look = snapshot_look_state(session_id);
        write_subagents_ok(&mut stream, look.as_ref());
        return Some(AcceptedBus::Read);
    }
    if frame_kind_is(buf, "transcript") {
        write_transcript_reply(&mut stream, session_id, buf);
        return Some(AcceptedBus::Read);
    }
    if frame_kind_is(buf, "owns") {
        let meta = snapshot_live_meta(session_id);
        let empty = HashMap::new();
        let paths = meta.as_ref().map(|m| &m.write_paths).unwrap_or(&empty);
        write_owns_ok(&mut stream, paths);
        return Some(AcceptedBus::Read);
    }
    if super::frames::is_expect_frame(buf) {
        let needles = super::frames::expect_needles_from_frame(buf).unwrap_or_default();
        return Some(AcceptedBus::Expect(PendingSocketExpect { needles, stream }));
    }
    if let Some(frame) = super::frames::connect_from_frame(buf) {
        let display = frame
            .client_label
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(frame.client.as_str());
        let _ = set_session_connected_identity(session_id, &frame.client, display);
        return Some(AcceptedBus::Connect {
            client: frame.client,
            client_label: frame.client_label,
            client_identity_file: frame.client_identity_file,
        });
    }
    if let Some(act) = super::frames::act_from_frame(buf) {
        if let Some(label) = act.client_label.as_deref() {
            let _ = update_session_connected_label(session_id, &act.client, label);
        }
        return Some(AcceptedBus::Act(PendingSocketAct {
            method: act.method,
            client: act.client,
            origin_id: act.origin_id,
            text: act.text,
            client_label: act.client_label,
            stream,
        }));
    }
    None
}

#[cfg(unix)]
fn peer_uid_of(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: `stream` is a connected Unix socket; SO_PEERCRED writes `ucred`.
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        (rc == 0).then_some(cred.uid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        // SAFETY: geteuid(2) has no preconditions.
        Some(unsafe { libc::geteuid() })
    }
}

fn default_binary_version() -> String {
    let full = xai_grok_version::full_version();
    if full.contains(" (") && full.contains(')') {
        return full.to_owned();
    }
    if let Some(stamped) = option_env!("VERSION_WITH_COMMIT") {
        if stamped.contains(" (") && stamped.contains(')') {
            return stamped.to_owned();
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    let hash = option_env!("GROK_GIT_SHA")
        .or(option_env!("GIT_HASH"))
        .unwrap_or("00000000");
    let short = hash.get(..8).unwrap_or(hash);
    format!("{version} ({short})")
}

fn default_binary_built_at() -> String {
    if let Some(stamp) = option_env!("BINARY_BUILT_AT").filter(|stamp| !stamp.is_empty()) {
        return stamp.to_owned();
    }
    let from_epoch = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|raw| raw.parse::<i64>().ok())
        .and_then(|secs| jiff::Timestamp::from_second(secs).ok())
        .map(|ts| ts.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
    match from_epoch {
        Some(stamp) if stamp.as_bytes().first() == Some(&b'2') && stamp.len() >= 20 => stamp,
        _ => jiff::Timestamp::now()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    }
}

pub(crate) fn unregister_live(session_id: &str) {
    lock_live().remove(session_id);
}

/// `$XDG_RUNTIME_DIR/grok-oss`.
#[must_use]
pub fn grok_oss_dir(xdg_runtime_dir: &Path) -> PathBuf {
    xdg_runtime_dir.join("grok-oss")
}

/// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
#[must_use]
pub fn socket_path(xdg_runtime_dir: &Path, session_id: &str) -> PathBuf {
    grok_oss_dir(xdg_runtime_dir).join(format!("{session_id}.sock"))
}

/// `$XDG_RUNTIME_DIR/grok-oss/<session>.lock`.
#[must_use]
pub fn lock_path(xdg_runtime_dir: &Path, session_id: &str) -> PathBuf {
    grok_oss_dir(xdg_runtime_dir).join(format!("{session_id}.lock"))
}

impl SessionFileLock {
    /// Non-blocking exclusive file lock (libc flock(2)).
    pub fn try_acquire(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::io::AsRawFd;
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            let perms = std::fs::Permissions::from_mode(0o600);
            let _ = std::fs::set_permissions(path, perms);
            loop {
                // libc flock(2); this is the file lock.
                // SAFETY: `file` is open; the file lock applies to this fd.
                let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                if rc == 0 {
                    return Ok(Self { _file: file });
                }
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "session file lock is Unix-only",
            ))
        }
    }
}

fn flock_is_held(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    {
        // Linux EAGAIN == EWOULDBLOCK; an or-pattern of both is unreachable.
        err.raw_os_error() == Some(libc::EAGAIN)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

impl SessionListener {
    /// Absolute socket path this listener owns.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// uid that owns the socket (the binder).
    #[must_use]
    pub fn socket_owner_uid(&self) -> u32 {
        self.owner_uid
    }

    /// SO_PEERCRED gate: other uids are rejected. Tests pass the peer uid.
    pub fn accept_peercred(&self, peer_uid: u32) -> Result<(), BindError> {
        if peer_uid != self.owner_uid {
            return Err(BindError::PeerUidMismatch {
                peer_uid,
                owner_uid: self.owner_uid,
            });
        }
        Ok(())
    }

    /// Accept one queued connect, look, expect, Stream D, or typed-act frame. None when empty.
    /// Connect arms that session for that client: the live TUI records the client here.
    /// Look writes `look.ok` then returns `AcceptedBus::Read` so the pager can pulse.
    /// Disconnect clears `connected_client` and `act_armed` and returns None.
    /// Stream D (query, score, subagents, transcript, owns) replies then returns
    /// `AcceptedBus::Read`, except TUI disconnect-detect `query`.
    /// Expect returns `AcceptedBus::Expect` so the TUI can check the latest look.
    /// Type/key/touch/scroll return `AcceptedBus::Act` so the TUI can check BusArm.
    #[cfg(unix)]
    pub fn try_accept_bus(&self) -> Option<AcceptedBus> {
        // The serve thread started at bind is the only acceptor, so frames come out in the order
        // they arrived. A second acceptor here could take a later type before the serve thread
        // had recorded the connect before it (issue #316).
        pop_incoming(&self.session_id)
    }

    #[cfg(not(unix))]
    pub fn try_accept_bus(&self) -> Option<AcceptedBus> {
        None
    }

    /// Accept one queued connect or look frame. None when the accept queue is empty.
    /// Connect arms that session for that client: the live TUI records the client name here.
    /// Look and Stream D already replied and return `AcceptedBus::Read` (not an arm).
    pub fn try_accept_connect(&self) -> Option<String> {
        match self.try_accept_bus()? {
            AcceptedBus::Connect { client, .. } => Some(client),
            AcceptedBus::Act(act) => {
                let _ = act.reply_error("not_armed");
                None
            }
            AcceptedBus::Expect(pending) => {
                let _ = pending.reply_error("expect_miss");
                None
            }
            AcceptedBus::Screen(pending) => {
                let _ = pending.reply_error("subagent_unavailable");
                None
            }
            AcceptedBus::Read => None,
        }
    }

    /// Register one subscriber. The ninth is rejected.
    pub fn subscribe(&mut self) -> Result<(), SubscribeError> {
        if self.subscribers >= MAX_SUBSCRIBERS {
            return Err(SubscribeError::TooManySubscribers {
                limit: MAX_SUBSCRIBERS,
            });
        }
        self.subscribers = self.subscribers.saturating_add(1);
        Ok(())
    }

    /// Title shown by `grok-oss bus sessions`.
    pub fn set_title(&mut self, title: &str) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.title = Some(title.to_owned());
        });
    }

    /// Act-armed flag shown by `grok-oss bus sessions`.
    pub fn set_act_armed(&mut self, armed: bool) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.act_armed = armed;
            if !armed {
                meta.connected_client = None;
                meta.connected_client_id = None;
            }
        });
    }

    /// Snapshot served by `grok-oss bus look`.
    pub fn set_look_state(&mut self, state: SessionLookState) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.look_state = Some(state);
        });
    }

    /// Last presented grid served by `grok-oss bus screen`.
    pub fn set_screen_viewport(&mut self, viewport: super::screen::ScreenViewport) {
        set_session_screen_viewport(&self.session_id, viewport);
    }

    /// Full turns served by `grok-oss bus transcript`. Deltas start after the cursor id.
    pub fn set_transcript_turns(&mut self, turns: Vec<TranscriptTurn>) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.transcript_turns = Some(turns);
        });
    }

    /// Nested-agent turns served by `grok-oss bus transcript --child`.
    pub fn set_child_transcript_turns(&mut self, child: &str, turns: Vec<TranscriptTurn>) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.child_transcript_turns.insert(child.to_owned(), turns);
        });
    }

    /// Running-binary identity for `grok-oss bus sessions`. Tests set an older stamp.
    pub fn set_binary_identity(&mut self, binary_version: &str, binary_built_at: &str) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.binary_version = binary_version.to_owned();
            meta.binary_built_at = binary_built_at.to_owned();
        });
    }

    /// Write-set map served by `grok-oss bus owns`. This is not look `dirty_files`.
    pub fn set_write_paths(&mut self, layer: SessionLayer, paths: &[&str]) {
        let _ = with_session_meta(&self.session_id, |meta| {
            meta.write_paths.retain(|_, owned| *owned != layer);
            for path in paths {
                meta.write_paths.insert((*path).to_owned(), layer);
            }
        });
    }
}

impl Drop for SessionListener {
    fn drop(&mut self) {
        self.serve_stop.store(true, Ordering::Relaxed);
        unregister_live(&self.session_id);
        lock_bound().remove(&self.session_id);
        clear_session_png_state(&self.session_id);
        #[cfg(unix)]
        clear_incoming(&self.session_id);
        super::act_inbox::clear(&self.session_id);
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

/// Bind an L1 session-bus socket. L2 and L3 get no socket.
#[cfg(unix)]
pub fn bind_session_socket(request: BindRequest<'_>) -> Result<SessionListener, BindError> {
    bind_session_socket_unix(request)
}

/// Bind an L1 session-bus socket. L2 and L3 get no socket.
#[cfg(not(unix))]
pub fn bind_session_socket(request: BindRequest<'_>) -> Result<SessionListener, BindError> {
    let _ = request;
    Err(BindError::NotUnix)
}

#[cfg(unix)]
fn bind_session_socket_unix(request: BindRequest<'_>) -> Result<SessionListener, BindError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::UnixListener;

    if request.layer != SessionLayer::L1 {
        return Err(BindError::LayerHasNoSocket {
            layer: request.layer,
        });
    }

    let dir = grok_oss_dir(request.xdg_runtime_dir);
    if !dir.exists() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        builder.mode(0o700);
        builder.create(&dir)?;
        let perms = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&dir, perms)?;
    }
    let dir_meta = std::fs::metadata(&dir)?;
    let dir_mode = dir_meta.permissions().mode() & 0o777;
    if dir_mode & 0o077 != 0 {
        return Err(BindError::WorldReadableRuntimeDir {
            path: dir,
            mode: dir_mode,
        });
    }

    let dest = socket_path(request.xdg_runtime_dir, request.session_id);
    match std::fs::symlink_metadata(&dest) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(BindError::SymlinkedSocketPath { path: dest });
        }
        Ok(_) | Err(_) => {}
    }

    let lock_file = lock_path(request.xdg_runtime_dir, request.session_id);
    let lock = match SessionFileLock::try_acquire(&lock_file) {
        Ok(lock) => lock,
        Err(err) if flock_is_held(&err) => {
            return Err(BindError::LiveSocketLockHeld { path: dest });
        }
        Err(err) => return Err(BindError::Io(err)),
    };

    // Stale socket: file lock was taken, so dest is not live. Do not unlink while the lock is held by another L1.
    if dest.exists() {
        std::fs::remove_file(&dest)?;
    }

    let temp = grok_oss_dir(request.xdg_runtime_dir).join(format!(
        "{}.sock.{}.tmp",
        request.session_id,
        std::process::id()
    ));
    if temp.exists() {
        let _ = std::fs::remove_file(&temp);
    }
    let listener = match UnixListener::bind(&temp) {
        Ok(listener) => listener,
        Err(err) => {
            let _ = std::fs::remove_file(&temp);
            return Err(BindError::Io(err));
        }
    };
    let sock_perms = std::fs::Permissions::from_mode(0o600);
    if let Err(err) = std::fs::set_permissions(&temp, sock_perms) {
        let _ = std::fs::remove_file(&temp);
        return Err(BindError::Io(err));
    }
    // SAFETY: `listener` is a bound Unix socket; listen(2) sets backlog 16.
    let _ = unsafe { libc::listen(listener.as_raw_fd(), 16) };
    if let Err(err) = std::fs::rename(&temp, &dest) {
        let _ = std::fs::remove_file(&temp);
        return Err(BindError::Io(err));
    }
    let dest_perms = std::fs::Permissions::from_mode(0o600);
    let _ = std::fs::set_permissions(&dest, dest_perms);
    if let Err(err) = listener.set_nonblocking(true) {
        let _ = std::fs::remove_file(&dest);
        return Err(BindError::Io(err));
    }

    // SAFETY: getuid(2) has no preconditions.
    let owner_uid = unsafe { libc::getuid() };
    register_live(request.session_id);
    let serve_stop = Arc::new(AtomicBool::new(false));
    let cloned = match listener.try_clone() {
        Ok(cloned) => cloned,
        Err(err) => {
            unregister_live(request.session_id);
            lock_bound().remove(request.session_id);
            let _ = std::fs::remove_file(&dest);
            return Err(BindError::Io(err));
        }
    };
    let stop_for_thread = Arc::clone(&serve_stop);
    let session_for_thread = request.session_id.to_owned();
    if let Err(err) = std::thread::Builder::new()
        .name("session-bus".to_owned())
        .spawn(move || {
            serve_bound_socket(cloned, session_for_thread, owner_uid, stop_for_thread);
        })
    {
        unregister_live(request.session_id);
        lock_bound().remove(request.session_id);
        let _ = std::fs::remove_file(&dest);
        return Err(BindError::Io(err));
    }
    Ok(SessionListener {
        listener,
        _lock: lock,
        socket_path: dest,
        session_id: request.session_id.to_owned(),
        owner_uid,
        subscribers: 0,
        serve_stop,
    })
}

#[cfg(all(test, unix))]
mod type_over_socket_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    fn unique_xdg() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-type-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let grok = grok_oss_dir(&dir);
        std::fs::create_dir_all(&grok).expect("mkdir grok-oss");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o700))
            .expect("chmod grok-oss");
        dir
    }

    #[test]
    fn connect_persists_arm_and_type_goes_over_the_socket() {
        let xdg = unique_xdg();
        let session_id = "sess-type-arm";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        let session_for_thread = session_id.to_owned();
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut got_type = false;
            while start.elapsed() < Duration::from_secs(5) {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Connect { .. }) => {}
                    Some(AcceptedBus::Act(pending)) => {
                        let meta = live_meta(&session_for_thread);
                        let armed = meta.as_ref().is_some_and(|m| m.act_armed);
                        let client_ok = meta.as_ref().and_then(|m| m.connected_client.as_deref())
                            == Some(pending.client());
                        if armed && client_ok {
                            pending.reply_ok().expect("type.ok");
                        } else {
                            pending.reply_error("not_armed").expect("not_armed");
                        }
                        got_type = true;
                        break;
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        pending
                            .reply_error("expect_miss")
                            .expect("expect not in this test");
                    }
                    Some(AcceptedBus::Screen(pending)) => {
                        pending
                            .reply_error("subagent_unavailable")
                            .expect("screen.subagent not in this test");
                    }
                    Some(AcceptedBus::Read) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got_type
        });
        send_connect(&xdg, session_id, "e2e").expect("connect");
        send_type(
            &xdg,
            session_id,
            "type",
            "e2e",
            "bus-type-1",
            "E2EBUSMARKER",
        )
        .expect("type after connect must succeed");
        assert!(
            handle.join().expect("acceptor"),
            "live listener accepted type"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    /// A connect frame still arriving must be recorded before a type sent after it is checked (issue #316).
    /// Two threads used to accept on one session socket: the serve thread (reading the connect frame) and
    /// the caller of `try_accept_bus`. The caller could take the later type connection first and see
    /// `act_armed: false`, so `bus type` right after `bus connect` was refused as `not_armed`.
    #[test]
    fn a_type_sent_while_connect_is_still_arriving_is_not_handed_out_before_the_connect() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let xdg = unique_xdg();
        let session_id = "sess-type-order";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        let frame = super::super::frames::encode_connect_frame("e2e");
        let (first, rest) = frame.split_at(frame.len() / 2);
        let mut connect = UnixStream::connect(socket_path(&xdg, session_id)).expect("connect");
        connect
            .write_all(first)
            .expect("first half of the connect frame");
        std::thread::sleep(Duration::from_millis(50));
        let xdg_for_type = xdg.clone();
        let typer = std::thread::spawn(move || {
            send_type(
                &xdg_for_type,
                session_id,
                "type",
                "e2e",
                "bus-type-1",
                "MARKER",
            )
        });
        let window = Instant::now();
        let mut early_act = false;
        while window.elapsed() < Duration::from_millis(120) {
            match listener.try_accept_bus() {
                Some(AcceptedBus::Act(pending)) => {
                    early_act = true;
                    let _ = pending.reply_error("not_armed");
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        connect.write_all(rest).expect("rest of the connect frame");
        let _ = connect.shutdown(std::net::Shutdown::Write);
        let drain = Instant::now();
        while drain.elapsed() < Duration::from_secs(5) {
            match listener.try_accept_bus() {
                Some(AcceptedBus::Act(pending)) => {
                    let _ = pending.reply_ok();
                    break;
                }
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        let _ = typer.join();
        assert!(
            !early_act,
            "a type was handed out while the connect before it was still arriving"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn expect_over_socket_gets_expect_ok_when_needles_match() {
        let xdg = unique_xdg();
        let session_id = "sess-expect";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut got_expect = false;
            while start.elapsed() < Duration::from_secs(5) {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Connect { .. }) => {}
                    Some(AcceptedBus::Act(pending)) => {
                        pending
                            .reply_error("not_armed")
                            .expect("act not in this test");
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        let match_ok = pending.needles().len() == 1
                            && pending.needles().first().map(String::as_str)
                                == Some("MOCKRESPONSE");
                        if match_ok {
                            pending.reply_ok().expect("expect.ok");
                        } else {
                            pending.reply_error("expect_miss").expect("expect_miss");
                        }
                        got_expect = true;
                        break;
                    }
                    Some(AcceptedBus::Screen(pending)) => {
                        pending
                            .reply_error("subagent_unavailable")
                            .expect("screen.subagent not in this test");
                    }
                    Some(AcceptedBus::Read) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got_expect
        });
        send_expect(&xdg, session_id, &["MOCKRESPONSE".to_owned()]).expect("expect");
        assert!(
            handle.join().expect("acceptor"),
            "live listener accepted expect"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    /// `send_look` currently returns `SessionLookState::default()` when it sees
    /// `look.ok` (listen.rs send_look discards the body). The live listener
    /// writes an empty `look.ok` stub (try_accept_bus).
    #[test]
    fn send_look_returns_session_look_state_body_not_empty_stub() {
        let xdg = unique_xdg();
        let session_id = "wave1-send-look";
        let mut listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        let expected = SessionLookState {
            turns: vec![
                TurnSummary {
                    id: "t1".into(),
                    summary: "keep-1".into(),
                    ..TurnSummary::default()
                },
                TurnSummary {
                    id: "t2".into(),
                    summary: "keep-2".into(),
                    ..TurnSummary::default()
                },
                TurnSummary {
                    id: "t3".into(),
                    summary: "keep-3 <withheld:SECRET>".into(),
                    ..TurnSummary::default()
                },
            ],
            goal: Some("wave1-goal".into()),
            plan: Some("wave1-plan".into()),
            pending_approval: Some("pending-wave1".into()),
            state: "idle".into(),
            ..SessionLookState::default()
        };
        listener.set_look_state(expected.clone());
        let handle = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                let _ = listener.try_accept_bus();
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let got = send_look(&xdg, session_id).expect("look over the socket");
        handle.join().expect("acceptor");
        assert_eq!(got.goal.as_deref(), Some("wave1-goal"));
        assert_eq!(got.plan.as_deref(), Some("wave1-plan"));
        assert_eq!(got.pending_approval.as_deref(), Some("pending-wave1"));
        assert_eq!(got.turns.len(), 3);
        assert!(
            got.turns
                .iter()
                .any(|turn| turn.summary.contains("<withheld:SECRET>")),
            "<withheld:CLASS> must stay intact on the look.ok body"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    /// `option_env!("BINARY_BUILT_AT")` is None in this crate. A second process
    /// must read the identity recorded by `set_binary_identity`, not `Timestamp::now()`.
    #[test]
    fn option_env_binary_built_at_is_none_in_xai_grok_shell() {
        assert!(
            option_env!("BINARY_BUILT_AT").is_none(),
            "xai-grok-shell must not stamp BINARY_BUILT_AT; pager-bin build.rs does"
        );
    }

    #[test]
    fn try_accept_bus_disconnect_clears_connected_client() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;

        let xdg = unique_xdg();
        let session_id = "sess-disconnect";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        set_session_connected_client(session_id, "e2e").expect("client");
        assert_eq!(
            live_meta(session_id)
                .and_then(|m| m.connected_client)
                .as_deref(),
            Some("e2e")
        );

        let path = socket_path(&xdg, session_id);
        let mut stream = UnixStream::connect(&path).expect("connect");
        let payload = b"v: 1\nkind: disconnect\n";
        stream
            .write_all(&(payload.len() as u32).to_be_bytes())
            .expect("len");
        stream.write_all(payload).expect("payload");
        stream.flush().expect("flush");

        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let _ = listener.try_accept_bus();
            if live_meta(session_id)
                .and_then(|m| m.connected_client)
                .is_none()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            live_meta(session_id)
                .and_then(|m| m.connected_client)
                .as_deref(),
            None,
            "Disconnect over the live socket must clear connected_client; try_accept_bus currently ignores kind disconnect"
        );
    }

    fn wait_connected_meta(session_id: &str) -> super::LiveMeta {
        let start = Instant::now();
        loop {
            if let Some(meta) = live_meta(session_id)
                && meta.connected_client.is_some()
            {
                return meta;
            }
            if start.elapsed() > Duration::from_secs(2) {
                panic!("live meta did not record a connected client");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn connect_frame_optional_client_label_updates_live_meta_display_only() {
        let xdg = unique_xdg();
        let session_id = "ident-conn";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        send_connect_identity(
            &xdg,
            session_id,
            "fixture-bot",
            Some("Fixture Bot"),
            Some("bus_client.json"),
        )
        .expect("connect identity");
        let meta = wait_connected_meta(session_id);
        assert_eq!(meta.connected_client_id.as_deref(), Some("fixture-bot"));
        assert_eq!(meta.connected_client.as_deref(), Some("Fixture Bot"));
        assert!(meta.act_armed);
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn act_frame_client_label_updates_live_meta_without_dropping_connection() {
        let xdg = unique_xdg();
        let session_id = "ident-act";
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        let keep = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let keep_thread = keep.clone();
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut got_type = false;
            while keep_thread.load(std::sync::atomic::Ordering::SeqCst)
                && start.elapsed() < Duration::from_secs(8)
            {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Connect { .. }) => {}
                    Some(AcceptedBus::Act(pending)) => {
                        pending.reply_ok().expect("type.ok");
                        got_type = true;
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        let _ = pending.reply_error("expect_miss");
                    }
                    Some(AcceptedBus::Screen(pending)) => {
                        let _ = pending.reply_error("subagent_unavailable");
                    }
                    Some(AcceptedBus::Read) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got_type
        });
        send_connect_identity(&xdg, session_id, "fixture-bot", Some("Fixture Bot"), None)
            .expect("connect identity");
        let meta = wait_connected_meta(session_id);
        assert_eq!(meta.connected_client_id.as_deref(), Some("fixture-bot"));
        assert_eq!(meta.connected_client.as_deref(), Some("Fixture Bot"));
        send_type_labeled(
            &xdg,
            session_id,
            "type",
            "fixture-bot",
            Some("Fixture Bot Renamed"),
            "bus-type-label-1",
            "hello",
        )
        .expect("type labeled");
        let start = Instant::now();
        let updated = loop {
            let meta = live_meta(session_id).expect("live meta");
            if meta.connected_client.as_deref() == Some("Fixture Bot Renamed") {
                break meta;
            }
            if start.elapsed() > Duration::from_secs(2) {
                break meta;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(updated.connected_client_id.as_deref(), Some("fixture-bot"));
        assert_eq!(
            updated.connected_client.as_deref(),
            Some("Fixture Bot Renamed")
        );
        assert!(
            updated.act_armed,
            "client_label on act must keep the connection and leave acts active"
        );
        keep.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            handle.join().expect("acceptor"),
            "live listener accepted type"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn query_over_socket_returns_identity_passed_to_set_binary_identity() {
        assert!(
            option_env!("BINARY_BUILT_AT").is_none(),
            "xai-grok-shell must not stamp BINARY_BUILT_AT; pager-bin passes it in"
        );
        let xdg = unique_xdg();
        let session_id = "wave1-identity";
        let mut listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        listener.set_binary_identity("1.0.45 (deadbeef)", "2026-12-11T00:00:00Z");
        unregister_live(session_id);
        let meta = live_meta(session_id);
        assert!(
            meta.is_none(),
            "process-local live_map is empty, as in a second process"
        );
        let rows = super::super::methods::bus_sessions(&super::super::methods::BusListContext {
            xdg_runtime_dir: &xdg,
            grok_home: &xdg,
        })
        .expect("list");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("socket row");
        assert_eq!(row.binary_version, "1.0.45 (deadbeef)");
        assert_eq!(row.binary_built_at, "2026-12-11T00:00:00Z");
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }
}

#[cfg(all(test, unix))]
mod look_ok_wire_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn unique_xdg() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-look-ok-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let grok = grok_oss_dir(&dir);
        std::fs::create_dir_all(&grok).expect("mkdir grok-oss");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o700))
            .expect("chmod grok-oss");
        dir
    }

    /// Short labels only. `unique_xdg` already unique-izes the runtime dir.
    /// pid + nanos in the session id overflowed Unix `SUN_LEN` on
    /// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
    fn unique_session(label: &str) -> String {
        label.to_string()
    }

    fn children_running_look(parent: &str) -> SessionLookState {
        SessionLookState {
            state: "children_running".into(),
            dirty_files: vec!["src/foo.rs".into()],
            descendants: vec![
                DescendantRow {
                    id: "l2-child".into(),
                    layer: "L2".into(),
                    parent: parent.into(),
                    state: "tool_running".into(),
                    tool: "run_terminal_command".into(),
                    elapsed_secs: 570,
                    ..DescendantRow::default()
                },
                DescendantRow {
                    id: "l3-child".into(),
                    layer: "L3".into(),
                    parent: "l2-child".into(),
                    state: "thinking".into(),
                    tool: String::new(),
                    elapsed_secs: 12,
                    ..DescendantRow::default()
                },
            ],
            bg_commands: vec![BgCommandRow {
                owner: "l2-child".into(),
                command: "just check-remote".into(),
                elapsed_secs: 570,
            }],
            ..SessionLookState::default()
        }
    }

    fn bind_with_look(xdg: &Path, session_id: &str, look: SessionLookState) -> SessionListener {
        let mut listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind L1");
        listener.set_look_state(look);
        listener
    }

    fn payload_fields(payload: &str) -> BTreeMap<String, String> {
        toon_fields_from_frame(&length_prefixed_payload(payload)).expect("look.ok fields")
    }

    #[test]
    fn look_ok_round_trips_children_running_and_descendant_rows() {
        assert_eq!(normalize_look_state("thinking"), "thinking");
        assert_eq!(normalize_look_state("tool_running"), "tool_running");
        assert_eq!(normalize_look_state("plan_ready"), "plan_ready");
        assert_eq!(
            normalize_look_state("children_running"),
            "children_running",
            "children_running must not be mapped to idle"
        );
        assert_eq!(normalize_look_state("idle"), "idle");
        assert_eq!(normalize_look_state("unknown"), "idle");
        assert_eq!(
            normalize_look_state(" children_running "),
            "children_running"
        );

        let none_payload = encode_look_ok_payload(None);
        assert!(
            none_payload.contains("state: idle"),
            "write_look_ok still takes Option<&SessionLookState>; None is idle"
        );

        let parent = unique_session("look-sa");
        let look = children_running_look(&parent);
        let payload = encode_look_ok_payload(Some(&look));
        assert!(
            payload.contains("state: children_running"),
            "look.ok must round-trip state: children_running and must not rewrite it to idle"
        );
        assert!(
            !payload.lines().any(|line| line.trim() == "state: idle"),
            "children_running must not be rewritten to idle"
        );
        let dn_at = payload.find("dn:").expect("dn / dirty*");
        let sa_at = payload.find("sa_n:").expect("sa_n after dn / dirty*");
        assert!(sa_at > dn_at, "sa_* fields come after dn / dirty*");

        let fields = payload_fields(&payload);
        assert_eq!(fields.get("sa_n").map(String::as_str), Some("2"));
        assert_eq!(fields.get("sa_id0").map(String::as_str), Some("l2-child"));
        assert_eq!(fields.get("sa_layer0").map(String::as_str), Some("L2"));
        assert_eq!(
            fields.get("sa_parent0").map(String::as_str),
            Some(parent.as_str())
        );
        assert_eq!(
            fields.get("sa_state0").map(String::as_str),
            Some("tool_running")
        );
        assert_eq!(
            fields.get("sa_tool0").map(String::as_str),
            Some("run_terminal_command")
        );
        let sa_elapsed: u64 = fields
            .get("sa_elapsed0")
            .expect("sa_elapsed0")
            .parse()
            .expect("sa_elapsed0 is whole seconds u64");
        assert_eq!(sa_elapsed, 570);
        assert_eq!(fields.get("sa_id1").map(String::as_str), Some("l3-child"));
        assert_eq!(fields.get("sa_layer1").map(String::as_str), Some("L3"));

        let decoded = look_state_from_ok_frame(&length_prefixed_payload(&payload)).expect("decode");
        assert_eq!(decoded.state, "children_running");
        assert_eq!(decoded.descendants, look.descendants);

        let xdg = unique_xdg();
        let listener = bind_with_look(&xdg, &parent, look.clone());
        let got = send_look(&xdg, &parent).expect("look over the socket");
        assert_eq!(got.state, "children_running");
        assert_eq!(got.descendants, look.descendants);
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn look_ok_round_trips_background_command_rows() {
        let parent = unique_session("look-bg");
        let look = children_running_look(&parent);
        let payload = encode_look_ok_payload(Some(&look));
        let sa_at = payload.find("sa_n:").expect("sa_n");
        let bg_at = payload.find("bg_n:").expect("bg_n after sa_*");
        assert!(bg_at > sa_at, "bg_* fields come after sa_*");
        let fields = payload_fields(&payload);
        assert_eq!(fields.get("bg_n").map(String::as_str), Some("1"));
        assert_eq!(
            fields.get("bg_owner0").map(String::as_str),
            Some("l2-child")
        );
        assert_eq!(
            fields.get("bg_command0").map(String::as_str),
            Some("just check-remote")
        );
        let bg_elapsed: u64 = fields
            .get("bg_elapsed0")
            .expect("bg_elapsed0")
            .parse()
            .expect("bg_elapsed0 is whole seconds u64");
        assert_eq!(bg_elapsed, 570);

        let decoded = look_state_from_ok_frame(&length_prefixed_payload(&payload)).expect("decode");
        assert_eq!(decoded.bg_commands, look.bg_commands);

        let xdg = unique_xdg();
        let listener = bind_with_look(&xdg, &parent, look.clone());
        let got = send_look(&xdg, &parent).expect("look over the socket");
        assert_eq!(got.bg_commands, look.bg_commands);
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn subagents_ok_encodes_the_same_descendant_rows_as_look() {
        let parent = unique_session("subagents-same");
        let look = children_running_look(&parent);
        let look_fields = payload_fields(&encode_look_ok_payload(Some(&look)));
        let xdg = unique_xdg();
        let listener = bind_with_look(&xdg, &parent, look);
        let sub_fields = send_kind_and_read_ok(&xdg, &parent, "subagents", "subagents.ok")
            .expect("subagents.ok");
        assert_eq!(sub_fields.get("v").map(String::as_str), Some("1"));
        assert_eq!(
            sub_fields.get("kind").map(String::as_str),
            Some("subagents.ok")
        );
        assert_eq!(sub_fields.get("n"), look_fields.get("sa_n"));
        let n: usize = look_fields
            .get("sa_n")
            .expect("sa_n")
            .parse()
            .expect("sa_n usize");
        for i in 0..n {
            assert_eq!(
                sub_fields.get(&format!("id{i}")),
                look_fields.get(&format!("sa_id{i}")),
                "subagents.ok id{i} must match look.ok sa_id{i} order"
            );
            assert_eq!(
                sub_fields.get(&format!("layer{i}")),
                look_fields.get(&format!("sa_layer{i}"))
            );
            assert_eq!(
                sub_fields.get(&format!("parent{i}")),
                look_fields.get(&format!("sa_parent{i}"))
            );
            assert_eq!(
                sub_fields.get(&format!("state{i}")),
                look_fields.get(&format!("sa_state{i}"))
            );
            assert_eq!(
                sub_fields.get(&format!("tool{i}")),
                look_fields.get(&format!("sa_tool{i}"))
            );
            assert_eq!(
                sub_fields.get(&format!("elapsed{i}")),
                look_fields.get(&format!("sa_elapsed{i}"))
            );
        }
        assert_eq!(sub_fields.get("layer0").map(String::as_str), Some("L2"));
        assert_eq!(
            sub_fields.get("state0").map(String::as_str),
            Some("tool_running")
        );
        let elapsed: u64 = sub_fields
            .get("elapsed0")
            .expect("elapsed0")
            .parse()
            .expect("elapsed0 is whole seconds u64");
        assert_eq!(elapsed, 570);
        assert_eq!(sub_fields.get("bg_n"), look_fields.get("bg_n"));
        let bg_n: usize = look_fields
            .get("bg_n")
            .expect("bg_n")
            .parse()
            .expect("bg_n usize");
        for i in 0..bg_n {
            assert_eq!(
                sub_fields.get(&format!("bg_owner{i}")),
                look_fields.get(&format!("bg_owner{i}")),
                "subagents.ok bg_owner{i} must match look.ok bg_owner{i} order"
            );
            assert_eq!(
                sub_fields.get(&format!("bg_command{i}")),
                look_fields.get(&format!("bg_command{i}"))
            );
            assert_eq!(
                sub_fields.get(&format!("bg_elapsed{i}")),
                look_fields.get(&format!("bg_elapsed{i}"))
            );
        }
        let bg_elapsed: u64 = sub_fields
            .get("bg_elapsed0")
            .expect("bg_elapsed0")
            .parse()
            .expect("bg_elapsed0 is whole seconds u64");
        assert_eq!(bg_elapsed, 570);
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn subagents_over_socket_reads_id_layer_parent_state_tool_elapsed() {
        let parent = unique_session("subagents-read");
        let look = children_running_look(&parent);
        let xdg = unique_xdg();
        let listener = bind_with_look(&xdg, &parent, look.clone());
        let snap: SubagentsSnapshot =
            subagents_over_socket(&xdg, &parent).expect("subagents snapshot");
        assert_eq!(
            snap.descendants,
            look.descendants
                .iter()
                .cloned()
                .map(shell_descendant_row)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            snap.bg_commands,
            look.bg_commands
                .iter()
                .cloned()
                .map(shell_bg_command_row)
                .collect::<Vec<_>>()
        );
        let row = snap.descendants.first().expect("id0 row");
        assert_eq!(row.id, "l2-child");
        assert_eq!(row.layer, "L2");
        assert_eq!(row.parent, parent);
        assert_eq!(row.state, "tool_running");
        assert_eq!(row.tool, "run_terminal_command");
        assert_eq!(row.elapsed_secs, 570);
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }
}

#[cfg(all(test, unix))]
mod screen_subagent_client_tests {
    use super::*;
    use crate::session_bus::screen::{ScreenReply, ScreenRequest, encode_screen_ok_toon};
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    fn unique_xdg() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-screen-sub-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let grok = grok_oss_dir(&dir);
        std::fs::create_dir_all(&grok).expect("mkdir grok-oss");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o700))
            .expect("chmod grok-oss");
        dir
    }

    fn bind_dummy(xdg: &Path, session_id: &str) -> UnixListener {
        UnixListener::bind(socket_path(xdg, session_id)).expect("bind dummy session socket")
    }

    fn request_l3() -> ScreenRequest {
        ScreenRequest {
            ansi: false,
            png: None,
            subagent: Some("l3-child".into()),
            ocr: false,
        }
    }

    #[test]
    fn send_screen_subagent_request_reports_unsupported_server() {
        let xdg = unique_xdg();
        let session_id = "sa-unsup";
        let listener = bind_dummy(&xdg, session_id);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
        });
        let err = send_screen_subagent_request(&xdg, session_id, &request_l3())
            .expect_err("older server must not yield an L1 dump");
        assert_eq!(
            err.to_string(),
            "subagent_screen_unsupported",
            "connection close without a valid subagent screen reply is subagent_screen_unsupported, not an L1 screen"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn send_screen_subagent_request_requires_matching_reply_id() {
        let xdg = unique_xdg();
        let session_id = "sa-mismatch";
        let listener = bind_dummy(&xdg, session_id);
        let l1 = ScreenReply {
            width: 8,
            height: 2,
            rows: vec!["L1 SCREEN".into()],
            ansi: None,
            png: None,
            subagent: None,
            ocr: None,
        };
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let payload = encode_screen_ok_toon(&l1);
            let _ = stream.write_all(&length_prefixed_payload(&payload));
            let _ = stream.flush();
        });
        let err = send_screen_subagent_request(&xdg, session_id, &request_l3())
            .expect_err("L1 screen.ok without matching subagent id must not succeed");
        assert_eq!(
            err.to_string(),
            "subagent_screen_unsupported",
            "missing or mismatched reply.subagent is subagent_screen_unsupported; never print the L1 screen"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&xdg);
    }
}

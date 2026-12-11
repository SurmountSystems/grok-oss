//! L1 session-bus Unix socket: 0600 socket, 0700 dir, file lock, bind temp then rename.

use super::events::EventRing;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Cap on concurrent bus subscribers for one L1 (0015).
pub const MAX_SUBSCRIBERS: usize = 8;

/// One turn in a look snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSummary {
    pub id: String,
    pub summary: String,
}

/// One full transcript turn. Not a look summary and not the whole session dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptTurn {
    pub id: String,
    pub text: String,
}

/// Look payload: last turns, goal, plan, pending approval, todos, dirty files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionLookState {
    pub turns: Vec<TurnSummary>,
    pub goal: Option<String>,
    pub plan: Option<String>,
    pub pending_approval: Option<String>,
    pub todos: Vec<String>,
    pub dirty_files: Vec<String>,
}

/// Which agent layer is requesting a bind. Only L1 owns a socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLayer {
    L1,
    L2,
    L3,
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
pub enum AcceptedBus {
    /// Connecting is the arm. Client name is recorded on the live TUI.
    Connect { client: String },
    /// Typed act waiting for the TUI to check BusArm and reply.
    Act(PendingSocketAct),
    /// Read: fail unless the latest look contains every string.
    Expect(PendingSocketExpect),
}

/// Typed act accepted on the live session socket. Reply on this stream.
pub struct PendingSocketAct {
    method: String,
    client: String,
    origin_id: String,
    text: String,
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
}

#[derive(Clone, Default)]
pub(crate) struct LiveMeta {
    pub title: Option<String>,
    pub act_armed: bool,
    /// Client recorded when the live TUI accepted connect. Connecting is the arm.
    pub connected_client: Option<String>,
    pub look_state: Option<SessionLookState>,
    pub transcript_turns: Option<Vec<TranscriptTurn>>,
    pub write_paths: HashMap<String, SessionLayer>,
    pub binary_version: String,
    pub binary_built_at: String,
    /// Last 1024 bus events for this live L1. Shared across `LiveMeta` clones.
    pub event_ring: Arc<Mutex<EventRing>>,
}

fn live_map() -> &'static Mutex<HashMap<String, LiveMeta>> {
    static LIVE: OnceLock<Mutex<HashMap<String, LiveMeta>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_live() -> std::sync::MutexGuard<'static, HashMap<String, LiveMeta>> {
    live_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn live_meta(session_id: &str) -> Option<LiveMeta> {
    lock_live().get(session_id).cloned()
}

pub(crate) fn live_event_ring(session_id: &str) -> Option<Arc<Mutex<EventRing>>> {
    lock_live()
        .get(session_id)
        .map(|meta| Arc::clone(&meta.event_ring))
}

pub(crate) fn register_live(session_id: &str) {
    lock_live().insert(
        session_id.to_owned(),
        LiveMeta {
            binary_version: default_binary_version(),
            binary_built_at: default_binary_built_at(),
            ..LiveMeta::default()
        },
    );
}

/// Flip `act_armed` on a live session by id. `bus connect` / `bus disconnect` use this.
pub fn set_session_act_armed(session_id: &str, armed: bool) -> anyhow::Result<()> {
    if let Some(meta) = lock_live().get_mut(session_id) {
        meta.act_armed = armed;
        if !armed {
            meta.connected_client = None;
        }
    }
    Ok(())
}

/// Persist the connected client on the live TUI. Connecting is the arm.
pub fn set_session_connected_client(session_id: &str, client: &str) -> anyhow::Result<()> {
    if let Some(meta) = lock_live().get_mut(session_id) {
        meta.act_armed = true;
        meta.connected_client = Some(client.to_owned());
    }
    Ok(())
}

/// Notify the live TUI that this client connected. Arm state lives in the
/// session process, not in a client lease file.
pub fn send_connect(xdg_runtime_dir: &Path, session_id: &str, client: &str) -> io::Result<()> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, client);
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
        stream.write_all(&super::frames::encode_connect_frame(client))?;
        let _ = stream.shutdown(std::net::Shutdown::Write);
        Ok(())
    }
}

/// Read look over the live session socket. Same length-prefixed TOON as connect.
/// The live TUI replies `look.ok` on this stream. Connecting is the arm; look is the read.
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
                        return Ok(SessionLookState::default());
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
        if super::frames::is_look_ok_frame(&buf) {
            return Ok(SessionLookState::default());
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus look reply is not TOON look.ok",
        ))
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

/// Type (and key/touch/scroll) over the live session socket. Connecting is the arm.
/// Same length-prefixed TOON as connect and look. The live TUI replies `{method}.ok`.
pub fn send_type(
    xdg_runtime_dir: &Path,
    session_id: &str,
    method: &str,
    client: &str,
    origin_id: &str,
    text: &str,
) -> Result<(), SendActError> {
    #[cfg(not(unix))]
    {
        let _ = (xdg_runtime_dir, session_id, method, client, origin_id, text);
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
        stream.write_all(&super::frames::encode_act_frame(
            method, client, origin_id, text,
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
fn write_look_ok(stream: &mut std::os::unix::net::UnixStream) {
    use std::io::Write;
    use std::time::Duration;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.write_all(&super::frames::encode_look_ok_frame());
    let _ = stream.flush();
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
                // SAFETY: `file` is open; flock applies to this fd.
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

    /// Accept one queued connect, look, expect, or typed-act frame. None when empty.
    /// Connecting is the arm: the live TUI records the client here.
    /// Look writes `look.ok` on the same stream and returns None (not an arm).
    /// Expect returns `AcceptedBus::Expect` so the TUI can check the latest look.
    /// Type/key/touch/scroll return `AcceptedBus::Act` so the TUI can check BusArm.
    #[cfg(unix)]
    pub fn try_accept_bus(&self) -> Option<AcceptedBus> {
        use std::io::Read;
        use std::time::Duration;
        let (mut stream, _) = match self.listener.accept() {
            Ok(pair) => pair,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return None,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => return None,
            Err(_) => return None,
        };
        let uid = peer_uid_of(&stream)?;
        self.accept_peercred(uid).ok()?;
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
                    if super::frames::is_look_frame(&buf) {
                        write_look_ok(&mut stream);
                        return None;
                    }
                    if super::frames::is_expect_frame(&buf) {
                        let needles =
                            super::frames::expect_needles_from_frame(&buf).unwrap_or_default();
                        return Some(AcceptedBus::Expect(PendingSocketExpect { needles, stream }));
                    }
                    if let Some(client) = super::frames::connect_client_from_frame(&buf) {
                        let _ = set_session_connected_client(&self.session_id, &client);
                        return Some(AcceptedBus::Connect { client });
                    }
                    if let Some(act) = super::frames::act_from_frame(&buf) {
                        return Some(AcceptedBus::Act(PendingSocketAct {
                            method: act.method,
                            client: act.client,
                            origin_id: act.origin_id,
                            text: act.text,
                            stream,
                        }));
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
        if super::frames::is_look_frame(&buf) {
            write_look_ok(&mut stream);
            return None;
        }
        if super::frames::is_expect_frame(&buf) {
            let needles = super::frames::expect_needles_from_frame(&buf).unwrap_or_default();
            return Some(AcceptedBus::Expect(PendingSocketExpect { needles, stream }));
        }
        if let Some(client) = super::frames::connect_client_from_frame(&buf) {
            let _ = set_session_connected_client(&self.session_id, &client);
            return Some(AcceptedBus::Connect { client });
        }
        let act = super::frames::act_from_frame(&buf)?;
        Some(AcceptedBus::Act(PendingSocketAct {
            method: act.method,
            client: act.client,
            origin_id: act.origin_id,
            text: act.text,
            stream,
        }))
    }

    #[cfg(not(unix))]
    pub fn try_accept_bus(&self) -> Option<AcceptedBus> {
        None
    }

    /// Accept one queued connect or look frame. None when the accept queue is empty.
    /// Connecting is the arm: the live TUI records the client name here.
    /// Look writes `look.ok` on the same stream and returns None (not an arm).
    pub fn try_accept_connect(&self) -> Option<String> {
        match self.try_accept_bus()? {
            AcceptedBus::Connect { client } => Some(client),
            AcceptedBus::Act(act) => {
                let _ = act.reply_error("not_armed");
                None
            }
            AcceptedBus::Expect(pending) => {
                let _ = pending.reply_error("expect_miss");
                None
            }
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
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.title = Some(title.to_owned());
        }
    }

    /// Act-armed flag shown by `grok-oss bus sessions`.
    pub fn set_act_armed(&mut self, armed: bool) {
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.act_armed = armed;
            if !armed {
                meta.connected_client = None;
            }
        }
    }

    /// Snapshot served by `grok-oss bus look`.
    pub fn set_look_state(&mut self, state: SessionLookState) {
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.look_state = Some(state);
        }
    }

    /// Full turns served by `grok-oss bus transcript`. Deltas start after the cursor id.
    pub fn set_transcript_turns(&mut self, turns: Vec<TranscriptTurn>) {
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.transcript_turns = Some(turns);
        }
    }

    /// Running-binary identity for `grok-oss bus sessions`. Tests set an older stamp.
    pub fn set_binary_identity(&mut self, binary_version: &str, binary_built_at: &str) {
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.binary_version = binary_version.to_owned();
            meta.binary_built_at = binary_built_at.to_owned();
        }
    }

    /// Write-set map served by `grok-oss bus owns`. This is not look `dirty_files`.
    pub fn set_write_paths(&mut self, layer: SessionLayer, paths: &[&str]) {
        if let Some(meta) = lock_live().get_mut(&self.session_id) {
            meta.write_paths.retain(|_, owned| *owned != layer);
            for path in paths {
                meta.write_paths.insert((*path).to_owned(), layer);
            }
        }
    }
}

impl Drop for SessionListener {
    fn drop(&mut self) {
        unregister_live(&self.session_id);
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
    Ok(SessionListener {
        listener,
        _lock: lock,
        socket_path: dest,
        session_id: request.session_id.to_owned(),
        owner_uid,
        subscribers: 0,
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
}

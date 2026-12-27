//! `/rebuild` TaskResult handling: report, persist, arm self re-exec.
//!
//! Peer TUIs (other live product windows) receive `SIGUSR1` **after** a
//! successful install and arm re-exec via
//! [`try_arm_peer_rebuild_relaunch_from_request`]. A failed `just install` /
//! verify must not signal peers.
//!
//! **Exit-path contract:** every event-loop exit that can race with peer
//! rebuild (SIGUSR1 quit notify, leader IPC disconnect) must call
//! [`arm_peer_rebuild_before_exit`] so the window re-execs onto the new binary
//! instead of only quitting.

use super::router::dispatch;
use crate::app::actions::{Action, Effect};
use crate::app::agent::AgentId;
use crate::app::app_view::{AppView, RebuildRelaunch};
use crate::scrollback::block::RenderBlock;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Compile start dir for TUI `/rebuild`: session workspace over process cwd.
pub(crate) fn rebuild_compile_start_dir(session_cwd: Option<&Path>, process_cwd: &Path) -> PathBuf {
    xai_grok_update::rebuild_compile_start_dir(session_cwd, process_cwd)
}

/// Unix epoch seconds when this TUI process started. Compared to a rebuild
/// request timestamp so a later `grok-oss --resume` is not treated as an
/// old peer that still needs force-arm.
static PROCESS_START_UNIX_SECS: OnceLock<u64> = OnceLock::new();

/// Record process start once (TUI `app::run`). Later calls are ignored.
pub(crate) fn note_process_start_unix_secs() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = PROCESS_START_UNIX_SECS.set(now);
}

pub(crate) fn process_start_unix_secs() -> Option<u64> {
    PROCESS_START_UNIX_SECS.get().copied()
}

/// Running-process identity used to decide whether a peer rebuild request is
/// newer than this binary (package version + optional git SHA).
fn running_binary_identity() -> String {
    xai_grok_update::format_build_id(
        env!("CARGO_PKG_VERSION"),
        option_env!("GROK_GIT_SHA").unwrap_or("unknown"),
    )
}

/// `oldsha` / `newsha` are not hex, so `leader_is_older_than` treats them as
/// the same semver. A distinct parenthetical at that semver still arms.
/// A newer self semver does not downgrade onto an older install.
fn same_semver_distinct_nonhex_identity(self_identity: &str, installed: &str) -> bool {
    if self_identity == installed {
        return false;
    }
    let Some(self_id) = xai_grok_shell::leader::parse_binary_identity(self_identity) else {
        return false;
    };
    let Some(installed_id) = xai_grok_shell::leader::parse_binary_identity(installed) else {
        return false;
    };
    self_id.version == installed_id.version
        && self_id.git_sha.is_none()
        && installed_id.git_sha.is_none()
}

/// Pure decision + path check for peer re-exec (unit-tested).
///
/// Returns the `RebuildRelaunch` to arm when the request is fresh, the installed
/// exe exists, and a session id is available.
///
/// - `signaled == false` (opportunistic): also requires older identity and/or
///   deleted/different running path (anti-thrash after a successful re-exec).
/// - `signaled == true` (`SIGUSR1` received): identity/path gates are skipped.
///   The signal is the operator intent; peers must re-exec, not only quit.
pub(crate) fn peer_rebuild_relaunch_if_applicable(
    self_identity: &str,
    request: &xai_grok_update::RebuildRelaunchRequest,
    now_secs: u64,
    session_id: Option<&str>,
    minimal: bool,
    current_exe: Option<&std::path::Path>,
    signaled: bool,
) -> Option<RebuildRelaunch> {
    if signaled {
        if !xai_grok_update::peer_rebuild_request_is_actionable(request, now_secs) {
            return None;
        }
    } else if (!xai_grok_update::should_peer_relaunch_for_request_with_current_exe(
        self_identity,
        request,
        now_secs,
        current_exe,
    ) && !same_semver_distinct_nonhex_identity(
        self_identity,
        &request.installed_identity,
    )) || !xai_grok_update::peer_rebuild_request_is_actionable(request, now_secs)
    {
        return None;
    }
    if !request.installed_exe.is_file() {
        return None;
    }
    let session_id = session_id?.to_string();
    if session_id.is_empty() {
        return None;
    }
    Some(RebuildRelaunch {
        session_id,
        installed_exe: request.installed_exe.clone(),
        minimal,
    })
}

/// Peer `SIGUSR1` sets this flag. `signal_handler` does not define the
/// peek/take helpers; dispatch owns the flag so rebuild arming compiles.
/// A handler that has not called [`mark_peer_rebuild_relaunch_from_sigusr1`]
/// leaves the flag clear.
static PEER_REBUILD_RELAUNCH_SIGNALED: AtomicBool = AtomicBool::new(false);

pub(crate) fn mark_peer_rebuild_relaunch_from_sigusr1() {
    PEER_REBUILD_RELAUNCH_SIGNALED.store(true, Ordering::Release);
}

pub(crate) fn peek_peer_rebuild_relaunch() -> bool {
    PEER_REBUILD_RELAUNCH_SIGNALED.load(Ordering::Acquire)
}

pub(crate) fn take_peer_rebuild_relaunch() -> bool {
    PEER_REBUILD_RELAUNCH_SIGNALED.swap(false, Ordering::AcqRel)
}

/// Flush unsent composer text and the pager queue before re-exec.
/// Keystroke persist is debounced; rebuild writes the files a disconnect
/// restore reads. Plan notes stay on the composer draft path.
fn persist_session_work_for_rebuild(app: &AppView) {
    for agent in app.agents.values() {
        let Some(sid) = agent.session.session_id.as_ref() else {
            agent.persist_unsent_composer_draft_now();
            continue;
        };
        let cwd = agent.session.cwd.to_string_lossy();
        let plan_notes = agent
            .plan_approval_view
            .as_ref()
            .map(|view| view.feedback_draft.text().to_string())
            .filter(|notes| !notes.trim().is_empty());
        if let Some(notes) = plan_notes.as_deref() {
            let _ = xai_grok_shell::session::unsent_prompt_draft::write_unsent_prompt_draft(
                cwd.as_ref(),
                sid.0.as_ref(),
                notes,
            );
            agent.append_prompt_wal(
                xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush,
                notes,
                &[],
            );
        } else {
            let draft = agent.prompt.text().to_string();
            agent.persist_unsent_composer_draft_now();
            if !draft.trim().is_empty() {
                agent.append_prompt_wal(
                    xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush,
                    &draft,
                    &agent.prompt.images,
                );
            }
        }
        let committed = agent.committed_human_turn_texts(true, true);
        let rows: Vec<_> = agent
            .session
            .pending_prompts
            .iter()
            .filter(|prompt| {
                prompt.continue_prior_work
                    || prompt.kind != crate::app::agent::QueueEntryKind::Prompt
                    || !crate::app::agent_view::AgentView::queue_text_matches_committed_human_turn(
                        &prompt.text,
                        &committed,
                    )
            })
            .map(|prompt| {
                xai_grok_shell::session::unsent_prompt_draft::pending_prompts::PersistedQueuedPrompt {
                    id: prompt.id,
                    text: prompt.text.clone(),
                    kind: prompt.kind.as_label().to_string(),
                }
            })
            .collect();
        for row in &rows {
            if row.text.trim().is_empty() {
                continue;
            }
            agent.append_prompt_wal(
                xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush,
                &row.text,
                &[],
            );
        }
        let _ =
            xai_grok_shell::session::unsent_prompt_draft::pending_prompts::write_pending_prompts(
                cwd.as_ref(),
                sid.0.as_ref(),
                &rows,
            );
    }
}

/// Resolve session id for peer re-exec (active agent first, then any agent).
fn peer_rebuild_session_id(app: &AppView) -> Option<String> {
    app.active_session_id()
        .map(|s| s.to_string())
        .or_else(|| {
            app.agents
                .values()
                .find_map(|a| a.session.session_id.as_ref().map(|s| s.0.to_string()))
        })
        .filter(|s| !s.is_empty())
}

/// After `SIGUSR1` (or opportunistic leader-disconnect recovery), arm re-exec
/// onto the newly installed binary for the active session when the request
/// applies.
///
/// `signaled`: true when this process received cooperative rebuild `SIGUSR1`
/// (force path: fresh request + exe + session is enough). Drafts, queue,
/// WAL, and plan notes are persisted here before quit. The parent turn is
/// not cancelled; exec is the interrupt, same as a TUI disconnect. Do not
/// write `canceled_turn_resume.json` for a still-live parent turn.
/// Returns `true` when `app.rebuild_relaunch` was set.
pub(crate) fn try_arm_peer_rebuild_relaunch_from_request(
    app: &mut AppView,
    signaled: bool,
) -> bool {
    if app.rebuild_relaunch.is_some() {
        return true;
    }
    let Some(request) = xai_grok_update::read_rebuild_relaunch_request() else {
        if signaled {
            tracing::warn!(
                "peer rebuild SIGUSR1 received but no rebuild_relaunch_request.json under grok home"
            );
        }
        return false;
    };
    let self_identity = running_binary_identity();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let session_id = peer_rebuild_session_id(app);
    let current_exe = std::env::current_exe().ok();
    // Production inode check lives in should_peer_relaunch_for_request
    // (`/proc/self/exe` vs the install). Path-only current_exe misses a
    // replaced cargo-bin that still readlinks to the same path.
    let opportunistic = !signaled
        && xai_grok_update::should_peer_relaunch_for_request(&self_identity, &request, now);
    let Some(relaunch) = peer_rebuild_relaunch_if_applicable(
        &self_identity,
        &request,
        now,
        session_id.as_deref(),
        app.screen_mode.is_minimal(),
        current_exe.as_deref(),
        signaled || opportunistic,
    ) else {
        if signaled {
            tracing::warn!(
                self_identity = %self_identity,
                installed = %request.installed_exe.display(),
                has_session = session_id.is_some(),
                "peer rebuild SIGUSR1: request present but re-exec not armed"
            );
        }
        return false;
    };
    if let crate::app::app_view::ActiveView::Agent(agent_id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&agent_id)
    {
        agent.show_toast("Rebuild on another window: relaunching on the new binary…");
    }
    persist_session_work_for_rebuild(app);
    app.rebuild_relaunch = Some(relaunch);
    true
}

/// Why the event loop is arming peer rebuild on the way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PeerRebuildExitReason {
    /// `SIGUSR1` quit-notify path, or final drain of a leftover flag.
    /// Only re-execs when the peer-rebuild flag was set (or already armed).
    SignalOrFlag,
    /// Leader IPC cancelled. Also tries identity/path gates without the flag
    /// so a leader `RelaunchForUpdate` race still picks up the request.
    LeaderDisconnect,
}

/// Env set on rebuild `exec` so a later leader-IPC drop does not re-exec loop.
pub(crate) const GROK_REBUILD_RELAUNCH_ENV: &str = "GROK_REBUILD_RELAUNCH";

/// True when this process is already the `/rebuild` re-exec onto the new binary.
pub(crate) fn is_rebuild_reexec_process() -> bool {
    std::env::var_os(GROK_REBUILD_RELAUNCH_ENV).is_some()
}

/// Env pairs written onto the rebuild `exec` (besides `GROK_SCREEN_MODE`).
pub(crate) fn rebuild_relaunch_process_env() -> [(&'static str, &'static str); 1] {
    [(GROK_REBUILD_RELAUNCH_ENV, "1")]
}

/// Operator-visible identity after `/rebuild` exec.
///
/// Unix `exec` keeps the same PID and `ps` fork time. That is not proof the
/// process is still the old image. Quote: operator ran rebuild and `ps`
/// still showed Monday; the product must show the new identity anyway.
pub(crate) fn rebuild_relaunch_identity_chrome(
    version_with_commit: &str,
    channel_label: &str,
) -> String {
    format!(
        "Running {}",
        crate::client_identity::product_version_line(version_with_commit, channel_label)
    )
}

/// Toast on the outgoing process before `exec` (same identity string).
pub(crate) fn rebuild_relaunch_in_progress_toast(
    version_with_commit: &str,
    channel_label: &str,
) -> String {
    format!(
        "Relaunching {}",
        crate::client_identity::product_version_line(version_with_commit, channel_label)
    )
}

/// Post-exec chrome on the new binary. Toast only when nothing else is
/// occupying the slot (continue-interrupted-turn must keep its toast).
pub(crate) fn announce_rebuild_relaunch_identity_with(
    agent: &mut crate::app::agent_view::AgentView,
    is_reexec: bool,
    version_with_commit: &str,
    channel_label: &str,
) {
    if !is_reexec {
        return;
    }
    let chrome = rebuild_relaunch_identity_chrome(version_with_commit, channel_label);
    if agent.toast.is_none() {
        agent.show_toast(&chrome);
    }
    agent.scrollback.push_block(RenderBlock::system(chrome));
}

/// Identity string painted after `/rebuild` exec.
///
/// pager-bin calls `set_full_version` at startup. This returns that stamp.
/// Unstamped library tests still see plain `VERSION`.
pub(crate) fn rebuild_relaunch_identity_source() -> &'static str {
    xai_grok_version::full_version()
}

/// Announce compile-time grok-oss version plus git SHA after rebuild exec.
pub(crate) fn announce_rebuild_relaunch_identity(agent: &mut crate::app::agent_view::AgentView) {
    announce_rebuild_relaunch_identity_with(
        agent,
        is_rebuild_reexec_process(),
        rebuild_relaunch_identity_source(),
        xai_grok_update::channel_label(),
    );
}

/// Surmount / grok-oss fork: leader IPC drop during `/rebuild` must still
/// force-arm re-exec for a peer that started before the rebuild request.
///
/// Operator report: the grok-build invoker came back; Surmount Server and
/// other live TUIs printed a resume hint and died. `RelaunchForUpdate`
/// cancels client IPC before SIGUSR1 is observed. Same-commit / unknown
/// SHA / no `(deleted)` marker then skips opportunistic arm. Last-session
/// on start is not the only survivor.
///
/// Do **not** force-arm when:
/// - this process is already the rebuild re-exec (`GROK_REBUILD_RELAUNCH`), or
/// - this process started after the request (operator typed
///   `grok-oss --resume <id>` onto the new binary). That attach must stay
///   in the TUI. Force-arm plus exec then a second leader drop is the
///   Resume-hint-then-Finishing-session miss.
pub(crate) fn leader_disconnect_retries_as_signaled(
    already_rebuild_reexec: bool,
    process_started_at_unix_secs: Option<u64>,
    request_requested_at_unix_secs: Option<u64>,
) -> bool {
    if already_rebuild_reexec {
        return false;
    }
    !matches!(
        (process_started_at_unix_secs, request_requested_at_unix_secs),
        (Some(started), Some(requested)) if started > requested
    )
}

/// Call on event-loop exits that can race with peer rebuild.
///
/// Named contract: a peer that received rebuild `SIGUSR1` must arm re-exec,
/// not only exit. Leader IPC cancel is higher priority in the biased select
/// than quit-notify; without arming there, peers quit and never come back.
///
/// Does **not** re-exec on ordinary SIGTERM/`/exit` / Ctrl-C when no rebuild
/// flag is set (avoids fighting a deliberate kill while a request file is
/// still fresh).
pub(crate) fn should_try_peer_rebuild_arm(reason: PeerRebuildExitReason, signaled: bool) -> bool {
    if signaled {
        return true;
    }
    matches!(reason, PeerRebuildExitReason::LeaderDisconnect)
}

pub(crate) fn arm_peer_rebuild_before_exit(
    app: &mut AppView,
    reason: PeerRebuildExitReason,
) -> bool {
    if app.rebuild_relaunch.is_some() {
        return true;
    }
    let signaled = peek_peer_rebuild_relaunch();
    if !should_try_peer_rebuild_arm(reason, signaled) {
        return false;
    }
    if try_arm_peer_rebuild_relaunch_from_request(app, signaled) {
        let _ = take_peer_rebuild_relaunch();
        return true;
    }
    // Leader may have drained for RelaunchForUpdate before SIGUSR1 was
    // observed. Force SIGUSR1 gates (fresh request + exe + session) so
    // same-commit / unknown SHA / no `(deleted)` still re-exec. Skip force
    // when this process is already the rebuild re-exec, or when it started
    // after the request (`grok-oss --resume` on the new binary). A later
    // install still opportunistic-arms below via inode/identity.
    let request_at =
        xai_grok_update::read_rebuild_relaunch_request().map(|r| r.requested_at_unix_secs);
    if matches!(reason, PeerRebuildExitReason::LeaderDisconnect)
        && leader_disconnect_retries_as_signaled(
            is_rebuild_reexec_process(),
            process_start_unix_secs(),
            request_at,
        )
        && try_arm_peer_rebuild_relaunch_from_request(app, true)
    {
        let _ = take_peer_rebuild_relaunch();
        return true;
    }
    // A prior `/rebuild` exec left GROK_REBUILD_RELAUNCH set. A later
    // install that replaced the mapped inode must still opportunistic-arm.
    // Force-arm of the same request would loop; inode/identity gates do not.
    if is_rebuild_reexec_process() && try_arm_peer_rebuild_relaunch_from_request(app, false) {
        let _ = take_peer_rebuild_relaunch();
        return true;
    }
    false
}

/// Handle [`crate::app::actions::TaskResult::RebuildDone`].
pub(super) fn handle_rebuild_done(
    app: &mut AppView,
    agent_id: AgentId,
    result: Result<Box<xai_grok_update::RebuildReport>, String>,
) -> Vec<Effect> {
    match result {
        Err(error) => {
            if let Some(agent) = app.agents.get_mut(&agent_id) {
                agent.rebuild_progress = None;
                agent.show_toast("Rebuild failed");
                agent.scrollback.push_block(RenderBlock::system(format!(
                    "Rebuild failed (no other sessions were asked to quit or re-exec):\n{error}"
                )));
            }
            vec![]
        }
        Ok(report) => {
            let summary = report.summary_lines.join("\n");
            if let Some(agent) = app.agents.get_mut(&agent_id) {
                agent.show_toast(&format!("Installed {}", report.installed_identity));
                agent.scrollback.push_block(RenderBlock::system(summary));
            }

            let mut effects = Vec::new();

            // Flush drafts, queue, WAL, and plan notes. Exec is the interrupt:
            // do not cancel the parent turn, and do not write
            // `canceled_turn_resume.json` for a still-live parent turn. The
            // new TUI `--resume` adopts `runningPromptId` the same way a TUI
            // disconnect does. Nested ids are not cancelled. `/rebuild` is
            // not a nested-work gate. Leader `RelaunchForUpdate` still waits
            // while nested or parent-busy, then AutoUpdate.
            persist_session_work_for_rebuild(app);

            // Arm self re-exec onto the new binary with the same session when possible.
            let session_id = app
                .agents
                .get(&agent_id)
                .and_then(|a| a.session.session_id.as_ref())
                .map(|s| s.0.to_string());
            if let Some(session_id) = session_id {
                app.rebuild_relaunch = Some(RebuildRelaunch {
                    session_id,
                    installed_exe: report.installed_path.clone(),
                    minimal: app.screen_mode.is_minimal(),
                });
                if let Some(agent) = app.agents.get_mut(&agent_id) {
                    agent.show_toast(&rebuild_relaunch_in_progress_toast(
                        &report.installed_identity,
                        "",
                    ));
                }
                effects.extend(unregister_and_quit(app));
            } else {
                if let Some(agent) = app.agents.get_mut(&agent_id) {
                    agent.scrollback.push_block(RenderBlock::system(format!(
                        "Binary installed at {}. No active session id to re-exec; \
                         restart with: {} --resume <session>",
                        report.installed_path.display(),
                        crate::client_identity::PRODUCT_CLI_NAME
                    )));
                }
            }
            effects
        }
    }
}

fn unregister_and_quit(app: &mut AppView) -> Vec<Effect> {
    // Reuse Quit path so active_sessions unregister runs.
    dispatch(Action::QuitConfirmed, app)
}

/// Whether a post-restore re-exec (rebuild or screen-mode) is allowed.
///
/// When `restore_terminal` reports failure, the writer drain may have failed
/// while teardown still ran, or modes may be only partially cleaned. Re-exec
/// onto a new binary in that state is the half-restored TUI glitch: raw mode
/// / alt-screen / mouse latched under a fresh process. Contract: fail loud
/// with a resume hint instead of `exec`.
pub(crate) fn may_exec_relaunch_after_restore(restore_succeeded: bool) -> bool {
    restore_succeeded
}

/// What the quit tail should do after `restore_terminal`.
///
/// Rebuild re-exec (new binary, same session) wins over screen-mode re-exec
/// when both are set. A failed `/rebuild` never arms rebuild, so this stays
/// `None` and the session remains invokable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostRestoreRelaunch {
    None,
    ExecRebuild,
    ExecScreenMode,
    BlockedRebuild,
    BlockedScreenMode,
}

/// Pure quit-tail decision used by `app::run` after restore.
pub(crate) fn post_restore_relaunch_action(
    restore_succeeded: bool,
    has_rebuild: bool,
    has_screen_mode: bool,
) -> PostRestoreRelaunch {
    if has_rebuild {
        if may_exec_relaunch_after_restore(restore_succeeded) {
            PostRestoreRelaunch::ExecRebuild
        } else {
            PostRestoreRelaunch::BlockedRebuild
        }
    } else if has_screen_mode {
        if may_exec_relaunch_after_restore(restore_succeeded) {
            PostRestoreRelaunch::ExecScreenMode
        } else {
            PostRestoreRelaunch::BlockedScreenMode
        }
    } else {
        PostRestoreRelaunch::None
    }
}

/// User-visible stderr line after restore, before rebuild `exec`.
///
/// Contract: **none**. Toast + scrollback already told the operator the
/// relaunch is coming. A line between leave-alt-screen and the new process
/// flashes on the primary screen (the classic post-`/rebuild` glitch).
/// Screen-mode relaunch keeps its mode-switch message; rebuild does not.
pub(crate) fn rebuild_relaunch_post_restore_user_message(
    _relaunch: &RebuildRelaunch,
) -> Option<String> {
    None
}

/// Pure rebuild re-exec plan: same argv rebuild + `GROK_SCREEN_MODE` as
/// `/minimal` ↔ `/fullscreen` ([`crate::app::screen_mode_relaunch`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebuildRelaunchPlan {
    pub exe: PathBuf,
    pub args: Vec<OsString>,
    pub screen_mode_env: &'static str,
}

/// Build argv + env for re-exec onto the installed binary (no process spawn).
pub(crate) fn plan_rebuild_relaunch(
    relaunch: &RebuildRelaunch,
    current_args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> RebuildRelaunchPlan {
    use crate::app::screen_mode_relaunch::{
        build_screen_mode_relaunch_args, screen_mode_env_value,
    };

    RebuildRelaunchPlan {
        exe: relaunch.installed_exe.clone(),
        args: build_screen_mode_relaunch_args(current_args, &relaunch.session_id, relaunch.minimal),
        screen_mode_env: screen_mode_env_value(relaunch.minimal),
    }
}

/// Re-exec the newly installed binary into `session_id` (after terminal restore).
///
/// Caller must only invoke this when [`may_exec_relaunch_after_restore`] is true.
pub(crate) fn exec_rebuild_relaunch(relaunch: &RebuildRelaunch) -> std::io::Result<()> {
    use crate::app::screen_mode_relaunch::GROK_SCREEN_MODE_ENV;
    use std::io::Write;

    let plan = plan_rebuild_relaunch(relaunch, std::env::args_os());
    let mut cmd = std::process::Command::new(&plan.exe);
    cmd.args(&plan.args);
    cmd.env(GROK_SCREEN_MODE_ENV, plan.screen_mode_env);
    for (key, value) in rebuild_relaunch_process_env() {
        cmd.env(key, value);
    }

    // No user-visible stderr after restore. Contract is unit-tested via
    // `rebuild_relaunch_post_restore_user_message` (must stay None).
    debug_assert!(
        rebuild_relaunch_post_restore_user_message(relaunch).is_none(),
        "rebuild must not flash stderr after leave-alt-screen"
    );
    tracing::info!(
        exe = %plan.exe.display(),
        session_id = %relaunch.session_id,
        screen_mode = plan.screen_mode_env,
        "rebuild relaunch: exec onto installed binary"
    );
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        Err(std::io::Error::other(format!(
            "failed to exec rebuild relaunch: {err}"
        )))
    }

    #[cfg(not(unix))]
    {
        cmd.stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        let _ = cmd.spawn()?;
        std::process::exit(0);
    }
}

/// Fail-loud lines when restore failed and rebuild re-exec is blocked.
pub(crate) fn print_rebuild_restore_blocked_hint(
    relaunch: &RebuildRelaunch,
    cleanup_error: &impl std::fmt::Display,
    w: &mut impl std::io::Write,
) {
    use crate::app::screen_mode_relaunch::screen_mode_relaunch_resume_hint;
    let _ = writeln!(
        w,
        "Terminal cleanup failed after /rebuild ({cleanup_error})."
    );
    let _ = writeln!(
        w,
        "Not relaunching on the new binary with terminal modes possibly latched."
    );
    let _ = writeln!(
        w,
        "Binary is installed at {}.",
        relaunch.installed_exe.display()
    );
    let _ = writeln!(w, "Resume this session with:");
    let _ = writeln!(
        w,
        "  {}",
        screen_mode_relaunch_resume_hint(&relaunch.session_id, relaunch.minimal)
    );
}

/// Fail-loud lines when rebuild `exec` itself fails (restore had succeeded).
pub(crate) fn print_rebuild_exec_failure_hint(
    relaunch: &RebuildRelaunch,
    error: &impl std::fmt::Display,
    w: &mut impl std::io::Write,
) {
    use crate::app::screen_mode_relaunch::screen_mode_relaunch_resume_hint;
    let _ = writeln!(w, "Failed to relaunch on new binary: {error}");
    let _ = writeln!(
        w,
        "Binary is installed at {}.",
        relaunch.installed_exe.display()
    );
    let _ = writeln!(w, "Resume this session with:");
    let _ = writeln!(
        w,
        "  {}",
        screen_mode_relaunch_resume_hint(&relaunch.session_id, relaunch.minimal)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::{Path, PathBuf};

    fn sample_relaunch(minimal: bool) -> RebuildRelaunch {
        RebuildRelaunch {
            session_id: "sess-1".into(),
            installed_exe: PathBuf::from("/tmp/grok-oss-new"),
            minimal,
        }
    }

    #[test]
    fn rebuild_relaunch_struct_holds_paths() {
        let r = sample_relaunch(false);
        assert_eq!(r.session_id, "sess-1");
        assert!(!r.minimal);
        assert_eq!(r.installed_exe, PathBuf::from("/tmp/grok-oss-new"));
    }

    /// Contract: Ctrl-C / SIGINT quit must not opportunistic-relaunch from a
    /// leftover request file. SIGUSR1 still arms. Leader disconnect still
    /// tries identity/path gates.
    #[test]
    fn sigint_quit_does_not_try_peer_rebuild_arm_without_flag() {
        assert!(
            !should_try_peer_rebuild_arm(PeerRebuildExitReason::SignalOrFlag, false),
            "SIGINT / Ctrl-C must quit and must not arm peer re-exec"
        );
        assert!(
            should_try_peer_rebuild_arm(PeerRebuildExitReason::SignalOrFlag, true),
            "SIGUSR1 flag must still arm peer rebuild"
        );
        assert!(should_try_peer_rebuild_arm(
            PeerRebuildExitReason::LeaderDisconnect,
            false
        ));
    }

    /// Surmount / grok-oss fork: `/rebuild` must resume a session that is
    /// not the invoker. Leader IPC drop without SIGUSR1 still force-arms
    /// unless this process is already the rebuild re-exec.
    #[test]
    fn leader_disconnect_retries_as_signaled_for_peer_not_already_reexec() {
        assert!(
            leader_disconnect_retries_as_signaled(false, Some(500), Some(1_000)),
            "a live peer TUI that started before the rebuild request must re-exec when the leader drains"
        );
        assert!(
            !leader_disconnect_retries_as_signaled(true, Some(500), Some(1_000)),
            "grok-oss --resume on the already-reexec binary must attach, not loop-quit"
        );
    }

    /// Operator report 2026-09-01: after `/rebuild`, `grok-oss --resume <id>`
    /// printed the resume hint and `Finishing session...` instead of attaching.
    /// A process that started after the request is operator resume, not an
    /// old peer. Force-arm would exec, then a second leader drop would quit.
    #[test]
    fn operator_resume_after_rebuild_does_not_force_arm_on_leader_disconnect() {
        assert!(
            !leader_disconnect_retries_as_signaled(false, Some(2_000), Some(1_000)),
            "grok-oss --resume started after /rebuild must attach, not force-arm re-exec"
        );
        assert!(
            leader_disconnect_retries_as_signaled(false, Some(500), Some(1_000)),
            "a peer that was already running when /rebuild wrote the request must still force-arm"
        );
        assert!(
            leader_disconnect_retries_as_signaled(false, None, Some(1_000)),
            "unknown process start still force-arms (peer-safe)"
        );
    }

    /// Surmount / grok-oss fork: rebuild exec marks the new process so a
    /// later leader drop does not treat it as an un-relaunched peer.
    #[test]
    fn rebuild_relaunch_process_env_marks_reexec() {
        let env = rebuild_relaunch_process_env();
        assert_eq!(env, [(GROK_REBUILD_RELAUNCH_ENV, "1")]);
        assert_ne!(GROK_REBUILD_RELAUNCH_ENV, "GROK_SCREEN_MODE");
    }

    /// Named contract: after `/rebuild` exec, operator-visible chrome includes
    /// grok-oss version plus git SHA. Quote: operator ran rebuild and `ps`
    /// still showed Monday; the product must show the new identity anyway.
    #[test]
    fn post_rebuild_relaunch_chrome_includes_grok_oss_version_and_git_sha() {
        let identity = "1.0.3 (825986fefeea)";
        let chrome = rebuild_relaunch_identity_chrome(identity, "");
        assert_eq!(chrome, "Running grok-oss 1.0.3 (825986fefeea)");
        assert!(
            chrome.contains("grok-oss"),
            "post-relaunch chrome must name grok-oss, not stock Grok Build; got {chrome:?}"
        );
        assert!(
            chrome.contains("1.0.3") && chrome.contains("825986fefeea"),
            "post-relaunch chrome must include package version plus git SHA; got {chrome:?}"
        );
        assert_ne!(
            chrome.split_whitespace().next(),
            Some("grok"),
            "must not print bare grok as the product token: {chrome:?}"
        );
        let in_progress = rebuild_relaunch_in_progress_toast(identity, "");
        assert_eq!(in_progress, "Relaunching grok-oss 1.0.3 (825986fefeea)");

        let leftover = "1.0.3 (157f1746)";
        assert!(
            !xai_grok_update::installed_identity_matches_workspace_git_sha(
                leftover,
                "825986fefeea"
            ),
            "leftover 157f1746 is not acceptable when workspace SHA differs; chrome after exec uses env!(VERSION_WITH_COMMIT) of the exec'd binary, so the gate is that we exec the workspace-built file"
        );
        let leftover_chrome = rebuild_relaunch_identity_chrome(leftover, "");
        assert!(
            leftover_chrome.contains("157f1746"),
            "if we wrongly exec leftover cargo-bin, chrome would still show 157f1746; got {leftover_chrome:?}"
        );
        assert!(
            !leftover_chrome.contains("825986fefeea"),
            "leftover chrome must not pretend to be the workspace SHA"
        );

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent = app.agents.get_mut(&crate::app::agent::AgentId(0)).unwrap();
        announce_rebuild_relaunch_identity_with(agent, false, identity, "");
        assert!(
            agent.toast.is_none(),
            "a process that is not the rebuild re-exec must not paint identity chrome"
        );
        announce_rebuild_relaunch_identity_with(agent, true, identity, "");
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert_eq!(toast, chrome);
        let system: Vec<String> = (0..agent.scrollback.len())
            .filter_map(|i| {
                let entry = agent.scrollback.entry(i)?;
                match &entry.block {
                    crate::scrollback::block::RenderBlock::System(s) => Some(s.text.clone()),
                    _ => None,
                }
            })
            .collect();
        assert!(
            system.iter().any(|t| t == &chrome),
            "post-exec scrollback must keep the identity string when ps fork time stays Monday; got {system:?}"
        );
    }

    /// Named contract: `rebuild_relaunch_identity_source` follows
    /// `set_full_version`. pager-bin stamps this at startup. A library
    /// test that skips `set_full_version` still sees plain VERSION.
    #[test]
    fn rebuild_relaunch_identity_source_contains_sha_form() {
        xai_grok_version::set_full_version("1.0.45 (27d8c2ea1a63)");
        let identity = rebuild_relaunch_identity_source();
        assert!(
            identity.contains(" (") && identity.contains(')'),
            "rebuild_relaunch_identity_source must return version plus SHA form after set_full_version; got {identity:?}"
        );
    }

    /// Named contract: announce and the identity source must not fall back
    /// to `CARGO_PKG_VERSION`. The source returns `full_version()`.
    #[test]
    fn announce_rebuild_relaunch_identity_does_not_fallback_to_cargo_pkg_version() {
        let src = include_str!("rebuild.rs");
        let announce = rust_fn_from_sig(src, "fn announce_rebuild_relaunch_identity(");
        let source = rust_fn_from_sig(src, "fn rebuild_relaunch_identity_source(");
        assert!(
            !announce.contains("CARGO_PKG_VERSION"),
            "announce_rebuild_relaunch_identity must not fall back to CARGO_PKG_VERSION; got {announce}"
        );
        assert!(
            !source.contains("CARGO_PKG_VERSION"),
            "rebuild_relaunch_identity_source must not fall back to CARGO_PKG_VERSION; got {source}"
        );
        assert!(
            source.contains("full_version()"),
            "rebuild_relaunch_identity_source must return full_version(); got {source}"
        );
    }

    fn rust_fn_from_sig<'a>(src: &'a str, sig: &str) -> &'a str {
        let start = src.find(sig).unwrap_or_else(|| panic!("missing {sig}"));
        let rest = &src[start..];
        let open = rest
            .find('{')
            .unwrap_or_else(|| panic!("no body for {sig}"));
        let mut depth = 0i32;
        for (i, ch) in rest[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &rest[..=open + i];
                    }
                }
                _ => {}
            }
        }
        panic!("unclosed {sig}");
    }

    /// Named contract: TUI peer re-exec paints `Running grok-oss <version> (sha) [stable]`.
    ///
    /// TUI SIGUSR1 (`signal_handler.rs:96` then `event_loop.rs:2252`) and
    /// leader-disconnect (`event_loop.rs:2242`) both arm
    /// `arm_peer_rebuild_before_exit`, then `app/mod.rs:1296`
    /// `exec_rebuild_relaunch` sets `GROK_REBUILD_RELAUNCH=1` and execs
    /// `--resume`. The new TUI `Action::LoadSession` (`event_loop.rs:1828`)
    /// reaches `handle_session_loaded` (`load.rs:1434`), which calls
    /// `announce_rebuild_relaunch_identity`. Headless/agent
    /// `exec_installed_binary_for_peer_rebuild` is not a TUI load.
    /// Session load after 1434 may drain a queued prompt or seed prompt
    /// history; it does not replace scrollback, so the Running line stays.
    #[test]
    fn peer_rebuild_reexec_announces_running_product_identity() {
        let identity = "1.0.45 (27d8c2ea1a63)";
        let expected = "Running grok-oss 1.0.45 (27d8c2ea1a63) [stable]";
        assert_eq!(
            rebuild_relaunch_identity_chrome(identity, " [stable]"),
            expected
        );

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent = app.agents.get_mut(&crate::app::agent::AgentId(0)).unwrap();
        announce_rebuild_relaunch_identity_with(agent, false, identity, " [stable]");
        assert!(
            agent.toast.is_none(),
            "is_reexec = false must not paint Running grok-oss identity chrome"
        );
        let system_before: Vec<String> = (0..agent.scrollback.len())
            .filter_map(|i| {
                let entry = agent.scrollback.entry(i)?;
                match &entry.block {
                    crate::scrollback::block::RenderBlock::System(s) => Some(s.text.clone()),
                    _ => None,
                }
            })
            .collect();
        assert!(
            !system_before.iter().any(|t| t == expected),
            "is_reexec = false must not push {expected:?}; got {system_before:?}"
        );

        announce_rebuild_relaunch_identity_with(agent, true, identity, " [stable]");
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert_eq!(toast, expected);
        let system: Vec<String> = (0..agent.scrollback.len())
            .filter_map(|i| {
                let entry = agent.scrollback.entry(i)?;
                match &entry.block {
                    crate::scrollback::block::RenderBlock::System(s) => Some(s.text.clone()),
                    _ => None,
                }
            })
            .collect();
        assert!(
            system.iter().any(|t| t == expected),
            "peer re-exec scrollback must keep {expected:?}; got {system:?}"
        );
    }

    /// Surmount / grok-oss fork: `grok-oss --resume` after install, already
    /// on the new binary, must not opportunistic-quit (that is the
    /// attach-then-Finishing-session miss).
    #[test]
    fn resume_attach_after_rebuild_does_not_immediate_quit_when_already_on_installed_binary() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::write(&exe, b"stub").unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (samesha)", 1_000);
        assert!(
            peer_rebuild_relaunch_if_applicable(
                "0.2.120 (samesha)",
                &req,
                1_000,
                Some("01a027e0-20ad-7a62-ab05-5d65b99e34b1"),
                false,
                Some(exe.as_path()),
                false,
            )
            .is_none(),
            "interactive grok-oss --resume on the installed binary must stay attached"
        );
    }

    /// Contract: peer of a rebuild arms re-exec when identity is older and the
    /// installed binary path exists (all live product windows, not only invoker).
    #[test]
    fn peer_rebuild_relaunch_if_applicable_arms_when_older_and_exe_exists() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::File::create(&exe)
            .unwrap()
            .write_all(b"stub")
            .unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (newsha)", 1_000);
        let armed = peer_rebuild_relaunch_if_applicable(
            "0.2.120 (oldsha)",
            &req,
            1_000,
            Some("sess-peer"),
            false,
            Some(exe.as_path()),
            false,
        )
        .expect("must arm peer re-exec");
        assert_eq!(armed.session_id, "sess-peer");
        assert_eq!(armed.installed_exe, exe);
        assert!(!armed.minimal);
    }

    #[test]
    fn peer_rebuild_relaunch_if_applicable_skips_equal_identity_same_path() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::write(&exe, b"stub").unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (samesha)", 1_000);
        assert!(
            peer_rebuild_relaunch_if_applicable(
                "0.2.120 (samesha)",
                &req,
                1_000,
                Some("sess"),
                false,
                Some(exe.as_path()),
                false,
            )
            .is_none()
        );
    }

    /// Contract (operator failure): peer received SIGUSR1 and must re-exec even
    /// when compile-time identity matches the install (same-commit rebuild) and
    /// the path looks equal. Without this, peers quit and never come back.
    #[test]
    fn peer_rebuild_signaled_arms_even_when_identity_and_path_equal() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::write(&exe, b"stub").unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (samesha)", 1_000);
        let armed = peer_rebuild_relaunch_if_applicable(
            "0.2.120 (samesha)",
            &req,
            1_000,
            Some("sess-peer"),
            false,
            Some(exe.as_path()),
            true, // SIGUSR1 received
        )
        .expect("signaled peer must re-exec, not only quit");
        assert_eq!(armed.session_id, "sess-peer");
        assert_eq!(armed.installed_exe, exe);
    }

    #[test]
    fn peer_rebuild_signaled_skips_stale_request() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::write(&exe, b"stub").unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (samesha)", 1_000);
        let now = 1_000 + 15 * 60 + 1;
        assert!(
            peer_rebuild_relaunch_if_applicable(
                "0.2.120 (samesha)",
                &req,
                now,
                Some("sess"),
                false,
                Some(exe.as_path()),
                true,
            )
            .is_none()
        );
    }

    #[test]
    fn peer_rebuild_relaunch_if_applicable_arms_deleted_inode() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("grok-oss");
        std::fs::write(&exe, b"stub").unwrap();
        let req =
            xai_grok_update::make_rebuild_relaunch_request(exe.clone(), "0.2.120 (samesha)", 1_000);
        let deleted = PathBuf::from(format!("{} (deleted)", exe.display()));
        let armed = peer_rebuild_relaunch_if_applicable(
            "0.2.120 (samesha)",
            &req,
            1_000,
            Some("sess-peer"),
            true,
            Some(deleted.as_path()),
            false,
        )
        .expect("deleted inode must arm re-exec");
        assert!(armed.minimal);
        assert_eq!(armed.session_id, "sess-peer");
    }

    #[test]
    fn peer_rebuild_relaunch_if_applicable_skips_missing_exe() {
        let req = xai_grok_update::make_rebuild_relaunch_request(
            PathBuf::from("/no/such/grok-oss-binary-for-test"),
            "0.2.120 (newsha)",
            1_000,
        );
        assert!(
            peer_rebuild_relaunch_if_applicable(
                "0.2.120 (oldsha)",
                &req,
                1_000,
                Some("sess"),
                false,
                Some(Path::new("/no/such/old")),
                false,
            )
            .is_none()
        );
        // Signaled path also requires the installed exe to exist.
        assert!(
            peer_rebuild_relaunch_if_applicable(
                "0.2.120 (oldsha)",
                &req,
                1_000,
                Some("sess"),
                false,
                Some(Path::new("/no/such/old")),
                true,
            )
            .is_none()
        );
    }

    /// Contract: failed restore must not re-exec (half-restored TUI glitch).
    #[test]
    fn may_exec_relaunch_blocked_when_restore_failed() {
        assert!(
            !may_exec_relaunch_after_restore(false),
            "restore failure must block rebuild/screen-mode re-exec"
        );
    }

    #[test]
    fn may_exec_relaunch_allowed_when_restore_ok() {
        assert!(may_exec_relaunch_after_restore(true));
    }

    /// Contract: no post-restore stderr chatter for rebuild (parity gap vs
    /// intentional screen-mode mode-switch message).
    #[test]
    fn rebuild_relaunch_has_no_post_restore_user_stderr() {
        let r = sample_relaunch(false);
        assert_eq!(
            rebuild_relaunch_post_restore_user_message(&r),
            None,
            "rebuild must not flash a line on the primary screen after leave-alt-screen"
        );
        let r_min = sample_relaunch(true);
        assert_eq!(rebuild_relaunch_post_restore_user_message(&r_min), None);
    }

    /// Argv + env parity with screen-mode relaunch for the same session/mode.
    #[test]
    fn plan_rebuild_relaunch_matches_screen_mode_args_and_env() {
        use crate::app::screen_mode_relaunch::{
            build_screen_mode_relaunch_args, screen_mode_env_value,
        };

        let current = ["grok-oss", "--no-leader", "--model", "grok-4", "do stuff"];
        let relaunch = sample_relaunch(false);
        let plan = plan_rebuild_relaunch(&relaunch, current.iter().copied());

        let expected_args =
            build_screen_mode_relaunch_args(current.iter().copied(), "sess-1", false);
        assert_eq!(plan.exe, PathBuf::from("/tmp/grok-oss-new"));
        assert_eq!(plan.args, expected_args);
        assert_eq!(plan.screen_mode_env, screen_mode_env_value(false));
        assert_eq!(plan.screen_mode_env, "fullscreen");

        // Args must resume the session and force fullscreen (not re-fire prompt).
        let as_str: Vec<String> = plan
            .args
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(
            as_str
                .windows(2)
                .any(|w| w[0] == "--resume" && w[1] == "sess-1")
        );
        assert!(as_str.iter().any(|s| s == "--fullscreen"));
        assert!(as_str.iter().any(|s| s == "--no-leader"));
        assert!(as_str.iter().any(|s| s == "--model"));
        assert!(!as_str.iter().any(|s| s.contains("do stuff")));
    }

    /// Surmount / grok-oss fork: peer re-exec argv resumes that peer's
    /// session id, not the `/rebuild` invoker's.
    #[test]
    fn plan_rebuild_relaunch_resumes_peer_session_id_not_invoker() {
        let peer = RebuildRelaunch {
            session_id: "01a027e0-20ad-7a62-ab05-5d65b99e34b1".into(),
            installed_exe: PathBuf::from("/tmp/grok-oss-new"),
            minimal: false,
        };
        let plan = plan_rebuild_relaunch(&peer, ["grok-oss"].iter().copied());
        let as_str: Vec<String> = plan
            .args
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(
            as_str
                .windows(2)
                .any(|w| w[0] == "--resume" && w[1] == "01a027e0-20ad-7a62-ab05-5d65b99e34b1"),
            "peer rebuild must --resume the interrupted session, got {as_str:?}"
        );
        assert!(
            !as_str.iter().any(|s| s.contains("do stuff")),
            "must not re-fire a positional prompt on resume"
        );
    }

    #[test]
    fn plan_rebuild_relaunch_minimal_sets_minimal_env_and_flag() {
        use crate::app::screen_mode_relaunch::screen_mode_env_value;

        let relaunch = sample_relaunch(true);
        let plan = plan_rebuild_relaunch(&relaunch, ["grok-oss"].iter().copied());
        assert_eq!(plan.screen_mode_env, "minimal");
        assert_eq!(plan.screen_mode_env, screen_mode_env_value(true));
        let as_str: Vec<String> = plan
            .args
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(as_str.iter().any(|s| s == "--minimal"));
        assert!(!as_str.iter().any(|s| s == "--fullscreen"));
    }

    #[test]
    fn restore_blocked_hint_mentions_cleanup_and_resume() {
        let r = sample_relaunch(true);
        let mut buf = Vec::new();
        print_rebuild_restore_blocked_hint(&r, &"drain failed", &mut buf);
        let out = String::from_utf8(buf).unwrap();
        assert!(out.contains("Terminal cleanup failed"), "{out}");
        assert!(out.contains("drain failed"), "{out}");
        assert!(out.contains("Not relaunching"), "{out}");
        assert!(out.contains("/tmp/grok-oss-new"), "{out}");
        assert!(out.contains("GROK_SCREEN_MODE=minimal"), "{out}");
        assert!(out.contains("--resume sess-1"), "{out}");
        assert!(out.contains("--minimal"), "{out}");
        assert!(
            out.contains("grok-oss"),
            "blocked-rebuild resume must name grok-oss:\n{out}"
        );
        assert!(
            !out.contains("grok --resume"),
            "must not tell operators to run upstream grok --resume:\n{out}"
        );
    }

    #[test]
    fn exec_failure_hint_uses_screen_mode_resume_hint() {
        let r = sample_relaunch(false);
        let mut buf = Vec::new();
        print_rebuild_exec_failure_hint(&r, &"exec denied", &mut buf);
        let out = String::from_utf8(buf).unwrap();
        assert!(
            out.contains("Failed to relaunch on new binary: exec denied"),
            "{out}"
        );
        assert!(out.contains("GROK_SCREEN_MODE=fullscreen"), "{out}");
        assert!(out.contains("--fullscreen"), "{out}");
        assert!(out.contains("--resume sess-1"), "{out}");
        assert!(
            out.contains("grok-oss"),
            "exec-failure resume must name grok-oss:\n{out}"
        );
        assert!(
            !out.contains("grok --resume"),
            "must not tell operators to run upstream grok --resume:\n{out}"
        );
        // Must not recommend bare upstream `grok` without product mode env.
        assert!(
            !out.contains("Resume with: grok-oss --resume"),
            "must use full screen-mode resume hint:\n{out}"
        );
    }

    /// Contract: failed `just install` / verify reports in this session and
    /// does not arm self re-exec (peers were not asked to quit).
    #[test]
    fn handle_rebuild_done_failure_reports_and_does_not_relaunch() {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = crate::app::agent::AgentId(0);
        if let Some(agent) = app.agents.get_mut(&agent_id) {
            agent.rebuild_progress = Some(crate::app::agent_view::RebuildUiProgress {
                fraction: 0.97,
                detail: "Verifying installed binary".into(),
            });
        }
        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Err("`just install` failed with status exit 1\nError: os error 6".into()),
        );
        assert!(
            effects.is_empty(),
            "failed rebuild must not quit: {effects:?}"
        );
        assert!(
            app.rebuild_relaunch.is_none(),
            "failed install must not arm self re-exec"
        );
        let agent = app.agents.get(&agent_id).expect("agent");
        assert!(
            agent.rebuild_progress.is_none(),
            "failed rebuild must clear the in-progress bar so /rebuild is invokable"
        );
        let scroll: Vec<&str> = agent
            .scrollback
            .iter_entries()
            .filter_map(|(_, e)| match &e.block {
                crate::scrollback::block::RenderBlock::System(s) => Some(s.text.as_str()),
                _ => None,
            })
            .collect();
        let joined = scroll.join("\n");
        assert!(
            joined.contains("Rebuild failed"),
            "failure must land in scrollback: {joined}"
        );
        assert!(
            joined.contains("asked to quit"),
            "failure copy must say the fleet was not signaled: {joined}"
        );
    }

    /// Surmount / grok-oss fork: no session id still names `grok-oss --resume`,
    /// never bare `grok --resume`.
    #[test]
    fn handle_rebuild_done_without_session_id_prints_grok_oss_resume_not_bare_grok() {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = crate::app::agent::AgentId(0);
        if let Some(agent) = app.agents.get_mut(&agent_id) {
            agent.session.session_id = None;
        }
        let installed = PathBuf::from("/tmp/grok-oss-installed");
        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        assert!(
            app.rebuild_relaunch.is_none(),
            "no session id cannot arm self re-exec"
        );
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::Quit)),
            "must stay in this TUI when there is no session to re-exec: {effects:?}"
        );
        let agent = app.agents.get(&agent_id).expect("agent");
        let joined: String = agent
            .scrollback
            .iter_entries()
            .filter_map(|(_, e)| match &e.block {
                crate::scrollback::block::RenderBlock::System(s) => Some(s.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("grok-oss --resume"),
            "must tell the operator grok-oss --resume, got: {joined}"
        );
        assert!(
            !joined.contains("grok --resume"),
            "must not tell operators to run upstream grok --resume:\n{joined}"
        );
    }

    /// Contract: after a failed rebuild, `/rebuild` still starts a new run.
    #[test]
    fn rebuild_still_invokable_after_failed_rebuild_done() {
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = crate::app::agent::AgentId(0);
        let _ = handle_rebuild_done(&mut app, agent_id, Err("just install failed".into()));
        let effects = super::super::dispatch(Action::RebuildAndRelaunch, &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::RunRebuild { .. })),
            "after a failed rebuild, /rebuild must still spawn RunRebuild: {effects:?}"
        );
    }

    /// Grok OSS Named contract: TUI `/rebuild` compiles this session's workspace, not
    /// a random process cwd. After rebuild exec of a workspace-matching
    /// identity, `/limits` parse is this tree's `limits_cmd.rs` words.
    /// Do not claim the live TUI already has them. This diverges from upstream xAI
    /// because FORK.md `/rebuild` SHA-aware extra and the catalog pin session workspace.
    #[test]
    fn tui_rebuild_starts_from_session_workspace_not_process_cwd() {
        use crate::app::actions::{Action, Effect};
        use crate::app::agent::AgentId;
        use crate::slash::command::SlashCommand;
        use std::fs;

        let tmp = tempfile::tempdir().unwrap();
        let session = tmp.path().join("grok-build-workspace");
        fs::create_dir_all(session.join("crates/codegen/xai-grok-pager-bin")).unwrap();
        fs::write(session.join("justfile"), "install:\n").unwrap();
        fs::write(
            session.join("crates/codegen/xai-grok-pager-bin/Cargo.toml"),
            "[package]\nname=\"xai-grok-pager-bin\"\n",
        )
        .unwrap();
        let process = tmp.path().join("other-cwd");
        fs::create_dir_all(&process).unwrap();
        assert_eq!(
            rebuild_compile_start_dir(Some(&session), &process),
            session,
            "rebuild compile start dir prefers session workspace over process cwd"
        );

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.cwd = session.clone();
        }
        let effects = super::super::dispatch(Action::RebuildAndRelaunch, &mut app);
        let start = effects.iter().find_map(|e| match e {
            Effect::RunRebuild { start_dir, .. } => Some(start_dir.clone()),
            _ => None,
        });
        assert_eq!(
            start.as_ref(),
            Some(&session),
            "Action::RebuildAndRelaunch must pass start_dir equal to agent.session.cwd when that cwd is a Grok OSS workspace, not process cwd; got {effects:?}"
        );

        let tree_limits = include_str!("../../limits_cmd.rs");
        assert!(
            tree_limits.contains("use-personal") && tree_limits.contains("use-business"),
            "this workspace limits_cmd.rs already has use-personal and use-business"
        );
        let usage = crate::slash::commands::limits::LimitsCommand.usage();
        assert!(
            usage.contains("use-personal") && usage.contains("use-business"),
            "after rebuild exec of a workspace-matching identity, /limits parse is this tree's limits_cmd.rs words; got {usage}"
        );
    }

    fn sample_success_report(installed: &std::path::Path) -> xai_grok_update::RebuildReport {
        xai_grok_update::RebuildReport {
            source_root: PathBuf::from("/src"),
            installed_path: installed.to_path_buf(),
            installed_identity: "0.2.120 (newsha)".into(),
            install_backend: xai_grok_update::InstallBackend::JustInstall,
            leader_outcomes: vec![],
            peer_outcomes: vec![],
            live_sessions: vec![],
            previous_binary_backup: None,
            summary_lines: vec!["Rebuild complete.".into()],
        }
    }

    fn write_session_chat_history(cwd: &str, sid: &str, jsonl: &str) {
        let path = xai_grok_shell::session::prompt_wal::chat_history_path(cwd, sid)
            .expect("chat_history.jsonl path");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, jsonl).unwrap();
    }

    /// Named contract: session load continues the turn. Mid-turn `/rebuild`
    /// does not cancel the parent and does not write `canceled_turn_resume.json`.
    /// The new TUI adopts `runningPromptId` like a disconnect. Do not re-queue
    /// a Human turn that is already in chat history.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_mid_turn_writes_cancel_resume_and_session_load_continues_the_turn() {
        use crate::app::actions::{Action, Effect, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-resume-mid-turn";
        let prompt = "finish the rebuild resume contract after first activity";
        let pid = "pid-rebuild-resume";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        app.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some(pid.into());
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            // First server activity cleared the rewind stash. Live mid-turn
            // after tools start looks like this.
            agent.session.in_flight_prompt = None;
        }

        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let relaunch = app
            .rebuild_relaunch
            .as_ref()
            .expect("successful rebuild must arm self re-exec so the session is not lost");
        assert_eq!(relaunch.session_id, sid);
        assert_eq!(relaunch.installed_exe, installed);
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Quit)),
            "successful rebuild must quit into re-exec, got {effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::CancelTurn { .. })),
            "mid-turn /rebuild must not cancel the parent; exec is the interrupt, got {effects:?}"
        );
        assert!(
            xai_grok_shell::session::canceled_turn_resume::load_canceled_turn_resume(&cwd_str, sid)
                .expect("load marker")
                .is_none(),
            "mid-turn /rebuild must not write canceled_turn_resume.json for a still-live parent turn"
        );

        // Re-exec equivalent: disconnect-shaped SessionLoaded of the same session.
        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        reopened.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::Idle;
            agent.session.loading_replay = true;
            agent.session.pending_prompts.clear();
        }
        let load_effects = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: Some(pid.into()),
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        let agent = reopened.agents.get(&agent_id).unwrap();
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert!(
            !toast.contains("Continuing interrupted turn"),
            "adopt like disconnect must not toast cancel-resume re-queue; got {toast:?}"
        );
        let resent = load_effects.iter().any(|e| {
            matches!(
                e,
                Effect::SendPrompt { text, .. } if text == prompt
            ) || matches!(
                e,
                Effect::SendPromptBlocks { .. } | Effect::SetModeThenPrompt { .. }
            )
        });
        assert!(
            !resent,
            "session load must continue the live turn without SendPrompt of that Human text, got {load_effects:?}"
        );
        assert!(
            agent.session.state.is_turn_running(),
            "after /rebuild exec, in-flight conversations must continue; they must not all stop; state={:?}",
            agent.session.state
        );
        assert_eq!(
            agent.session.current_prompt_id.as_deref(),
            Some(pid),
            "disconnect-shaped load must adopt runningPromptId"
        );

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();
    }

    /// After `/rebuild` exec, in-flight conversations, parent turns, and nested
    /// work must continue the same way a TUI disconnect / network interruption
    /// does. They must not all stop. Do not re-queue a Human turn that is
    /// already in chat history.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_must_not_cancel_parent_so_session_load_adopts_like_disconnect() {
        use crate::app::actions::{Action, Effect, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use crate::app::subagent::live_subagent_list;
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-adopt-like-disconnect";
        let prompt = "keep this mid-turn conversation after rebuild exec";
        let pid = "pid-rebuild-adopt";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        write_session_chat_history(
            &cwd_str,
            sid,
            &format!(
                "{}\n",
                serde_json::json!({
                    "type": "user",
                    "content": [{"type": "text", "text": prompt}],
                })
            ),
        );
        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        app.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some(pid.into());
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent.session.in_flight_prompt = None;
            agent.subagent_sessions.insert(
                "cs-rebuild-adopt".into(),
                running_l2_subagent("nested work still live after rebuild"),
            );
        }

        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        assert!(
            app.rebuild_relaunch.is_some(),
            "successful /rebuild must arm rebuild_relaunch into exec"
        );
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Quit)),
            "successful /rebuild must quit into exec, got {effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::CancelTurn { .. })),
            "after /rebuild exec, in-flight conversations, parent turns, and nested work must continue the same way a TUI disconnect / network interruption does. They must not all stop. handle_rebuild_done must not emit CancelTurn; got {effects:?}"
        );
        assert!(
            xai_grok_shell::session::canceled_turn_resume::load_canceled_turn_resume(&cwd_str, sid)
                .expect("load marker")
                .is_none(),
            "must not write canceled_turn_resume.json for a still-live parent turn"
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        reopened.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::Idle;
            agent.session.loading_replay = true;
            agent.session.pending_prompts.clear();
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent.subagent_sessions.insert(
                "cs-rebuild-adopt".into(),
                running_l2_subagent("nested work still live after rebuild"),
            );
        }
        let load_effects = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: Some(pid.into()),
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        let agent = reopened.agents.get(&agent_id).unwrap();
        let resent = load_effects.iter().any(|e| {
            matches!(
                e,
                Effect::SendPrompt { text, .. } if text == prompt
            ) || matches!(
                e,
                Effect::SendPromptBlocks { .. } | Effect::SetModeThenPrompt { .. }
            )
        });
        assert!(
            !resent,
            "Do not re-queue a Human turn that is already in chat history. SessionLoaded must not SendPrompt that text; got {load_effects:?}"
        );
        assert!(
            !agent
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text == prompt),
            "no queue Prompt row for a Human turn already in chat history; queue={:?}",
            agent
                .session
                .pending_prompts
                .iter()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            !agent.queue.entry_texts().iter().any(|t| t.trim() == prompt),
            "Operator-visible queue must not show that Human turn as a Prompt row"
        );
        assert!(
            agent.session.state.is_turn_running(),
            "SessionLoaded with running_prompt_id must adopt like disconnect; they must not all stop; state={:?}",
            agent.session.state
        );
        let nested = live_subagent_list(agent.subagent_sessions.values());
        assert!(
            !nested.is_empty() && !nested[0].finished,
            "nested list must not be emptied or finished-as-dead after adopt; nested={nested:?}"
        );

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();
    }

    /// Mid-turn leftover plan.md must continue the turn (adopt live
    /// runningPromptId) and must not auto-open the plan side panel.
    #[test]
    fn rebuild_or_resume_does_not_auto_open_plan_side_panel_when_turn_is_owed() {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use crate::views::plan_approval_view::PLAN_IDLE_REVIEW_STATUS;
        use agent_client_protocol::v1::schema as acp;

        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-resume-no-plan-dock";
        let prompt = "continue this turn without docking plan review";
        let pid = "pid-rebuild-no-dock";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        app.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some(pid.into());
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent.session.in_flight_prompt = None;
        }

        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        reopened.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::Idle;
            agent.session.loading_replay = true;
            agent.session.pending_prompts.clear();
            agent.plan_mode_active = true;
            agent.plan_mode_pending = None;
            agent.plan_decision_resolved = false;
        }
        let _ = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: Some(pid.into()),
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            assert!(
                agent.session.state.is_turn_running(),
                "rebuild/resume must keep the owed turn running via adopt; state={:?}",
                agent.session.state
            );
            agent.surface_idle_plan_review_if_needed();
            assert!(
                agent.line_viewer.is_none(),
                "rebuild/resume must not auto-open the plan side panel when a turn is owed"
            );
            assert_ne!(
                agent.plan_loop_status_label(),
                Some("Plan ready. Side panel open"),
                "must not paint Plan ready. Side panel open while the turn continues"
            );
            let _ = PLAN_IDLE_REVIEW_STATUS;
        }

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();
    }

    /// Named contract: `/rebuild` while the pane is idle after a completed
    /// user turn must not write `canceled_turn_resume.json` and must not
    /// auto re-fire that last prompt on re-exec session load. Mid-turn
    /// continue is a different contract.
    #[test]
    fn handle_rebuild_done_idle_completed_turn_does_not_write_cancel_resume_or_refire_last_prompt()
    {
        use crate::app::actions::{Action, Effect, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use crate::scrollback::blocks::SessionEvent;
        use agent_client_protocol::v1::schema as acp;

        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-idle-no-refire";
        let prompt = "already finished turn must not be sent again after rebuild";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        app.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::Idle;
            agent.session.current_prompt_id = None;
            agent.session.in_flight_prompt = None;
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::agent_message(
                    "done; nothing left to continue",
                ));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::session_event(
                    SessionEvent::TurnCompleted { elapsed: None },
                ));
        }

        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let relaunch = app
            .rebuild_relaunch
            .as_ref()
            .expect("idle /rebuild still arms self re-exec onto the new binary");
        assert_eq!(relaunch.session_id, sid);
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Quit)),
            "successful idle rebuild must quit into re-exec, got {effects:?}"
        );
        assert!(
            xai_grok_shell::session::canceled_turn_resume::load_canceled_turn_resume(&cwd_str, sid)
                .expect("load marker")
                .is_none(),
            "idle completed turn must not write canceled_turn_resume.json"
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        reopened.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::Idle;
            agent.session.loading_replay = true;
            agent.session.pending_prompts.clear();
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::agent_message(
                    "done; nothing left to continue",
                ));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::session_event(
                    SessionEvent::TurnCompleted { elapsed: None },
                ));
        }
        let load_effects = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        let agent = reopened.agents.get(&agent_id).unwrap();
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert!(
            !toast.contains("Continuing interrupted turn"),
            "idle completed reopen must not toast continue-interrupted-turn; got {toast:?}"
        );
        let refired = load_effects.iter().any(|e| {
            matches!(
                e,
                Effect::SendPrompt { text, .. } if text == prompt
            ) || matches!(
                e,
                Effect::SendPromptBlocks { .. } | Effect::SetModeThenPrompt { .. }
            )
        });
        assert!(
            !refired,
            "idle completed reopen must not auto re-fire the last prompt, got {load_effects:?}"
        );
        assert!(
            agent.session.state.is_idle(),
            "idle completed reopen must stay idle; state={:?}",
            agent.session.state
        );

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();
    }

    /// Grok OSS: successful `/rebuild` must exec-replace this grok-oss TUI onto the
    /// newly installed binary even while nested agents are running. This diverges from
    /// upstream xAI because FORK.md `/rebuild` SHA-aware extra pins a real restart.
    /// Operator: "Wait, that process hasn't restarted? I literally ran rebuild.
    /// Maybe the bug is in the rebuild command?"
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn operator_ran_rebuild_and_the_grok_oss_process_did_not_restart() {
        use crate::app::actions::Effect;
        use crate::app::agent::{AgentId, AgentState};

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some("01a068a5-dc26-7f20-947c-1cfe4a204b23".into());
            agent.session.cwd = proj.path().to_path_buf();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-rebuild-no-restart".into());
            agent.session.in_flight_prompt = None;
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                    "operator ran rebuild",
                ));
            agent.subagent_sessions.insert(
                "cs-rebuild-still-live".into(),
                running_l2_subagent("nested work still live"),
            );
        }

        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let relaunch = app.rebuild_relaunch.as_ref().expect(
            "operator ran rebuild and the grok-oss process did not restart: \
             successful /rebuild must arm exec-replace onto the installed binary",
        );
        assert_eq!(relaunch.installed_exe, installed);
        assert_eq!(relaunch.session_id, "01a068a5-dc26-7f20-947c-1cfe4a204b23");
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Quit)),
            "operator ran rebuild and the grok-oss process did not restart: \
             this TUI must quit into exec, got {effects:?}"
        );
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                Effect::CancelTurn {
                    cancel_subagents: true,
                    ..
                }
            )),
            "nested ids stay for resume; got {effects:?}"
        );
        let toast = app
            .agents
            .get(&agent_id)
            .unwrap()
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert!(
            toast.contains("grok-oss") && toast.contains("0.2.120") && toast.contains("newsha"),
            "outgoing /rebuild toast must name grok-oss version plus git SHA even when ps still shows Monday; got {toast:?}"
        );
    }

    fn running_l2_subagent(description: &str) -> crate::app::subagent::SubagentInfo {
        let now = std::time::Instant::now();
        crate::app::subagent::SubagentInfo {
            subagent_id: "sa-rebuild-nested".into(),
            child_session_id: "cs-rebuild-nested".into(),
            description: description.into(),
            subagent_type: "general-purpose".into(),
            finished: false,
            status: None,
            from_occupancy_restore: false,
            attempt: crate::app::subagent::SubagentAttemptInfo {
                lifecycle: crate::app::subagent::SubagentLifecycleState::running_legacy_for_test(),
                persona: None,
                role: Some("implementer".into()),
                model: None,
                context_source: None,
                resumed_from: None,
                capability_mode: None,
                workflow_run_id: None,
                context_normalized: false,
                parent_prompt_id: None,
                parent_session_id: Some("sess-parent".into()),
                depth: Some(1),
                started_at: now,
                last_progress_at: now,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                tokens_past: 0,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: Some("search_replace".into()),
                is_background: false,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id: None,
            },
            completed_attempt_tokens: 0,
            sealed_attempt_tokens: Default::default(),
            prompt: None,
            child_cwd: None,
            worktree_path: None,
            transcript: Default::default(),
        }
    }

    /// Grok OSS / Surmount fork; tests are contracts. This TUI persist path does not cancel nested subagent ids. The
    /// Subagents list must not go empty here. Leader `RelaunchForUpdate`
    /// keeps nested ids on that leader the same way a TUI disconnect does. This
    /// diverges from upstream xAI because FORK.md `/rebuild` persist extra pins nested ids.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_keeps_nested_subagents_for_resume() {
        use crate::app::actions::Effect;
        use crate::app::agent::{AgentId, AgentState};
        use crate::app::subagent::live_subagent_list;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some("sess-parent".into());
            agent.session.cwd = proj.path().to_path_buf();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-nested-rebuild".into());
            agent.session.in_flight_prompt = None;
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                    "keep nested work",
                ));
            agent.subagent_sessions.insert(
                "cs-rebuild-nested".into(),
                running_l2_subagent("Rebuild nested resume"),
            );
        }

        let before = {
            let agent = app.agents.get(&agent_id).unwrap();
            live_subagent_list(agent.subagent_sessions.values()).len()
        };
        assert!(
            before > 0,
            "fixture must have a live nested row before rebuild"
        );

        let effects = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let cancelled_nested = effects.iter().any(|e| {
            matches!(
                e,
                Effect::CancelTurn {
                    cancel_subagents: true,
                    ..
                }
            )
        });
        assert!(
            !cancelled_nested,
            "rebuild must not cancel nested subagents; got {effects:?}"
        );

        let agent = app.agents.get(&agent_id).unwrap();
        let after = live_subagent_list(agent.subagent_sessions.values());
        assert!(
            !after.is_empty(),
            "Subagents list must not go empty across rebuild re-exec"
        );
        assert!(!after[0].finished);
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert!(
            !toast.to_lowercase().contains("blocked")
                && !toast.to_lowercase().contains("until")
                && !toast.to_lowercase().contains("nested"),
            "rebuild must not tell the operator they are blocked until nested work finishes; got {toast:?}"
        );

        // After persist + session load: nested implementors must still be live
        // from occupancy / pending / WAL, not a fake re-insert into a new app.
        let reopened = reopen_after_rebuild_persist(
            agent_id,
            "sess-parent",
            proj.path().to_path_buf(),
            Some("pid-nested-rebuild".into()),
        );
        let restored = live_subagent_list(
            reopened
                .agents
                .get(&agent_id)
                .unwrap()
                .subagent_sessions
                .values(),
        );
        assert!(
            !restored.is_empty(),
            "after persist + session load the Subagents list must still show nested work from occupancy, not occupancy-dropped"
        );
        assert!(!restored[0].finished);
        assert_eq!(restored[0].subagent_id.as_ref(), "sa-rebuild-nested");
        assert_eq!(restored[0].child_session_id.as_ref(), "cs-rebuild-nested");
    }

    /// After `/rebuild`, nested implementors resume (stay running or restart
    /// from occupancy / pending / WAL), same as network-interruption resume.
    /// Two live nested rows plus a Lake-runner-class row must still be live
    /// after persist+load.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn after_rebuild_nested_implementors_resume_from_occupancy_pending_or_wal() {
        use crate::app::agent::{AgentId, AgentState};

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "rebuild-nested-occupancy-resume";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-nested-resume".into());
            agent.session.in_flight_prompt = None;
            agent.subagent_sessions.insert(
                "cs-impl-a".into(),
                running_nested_row(
                    "cs-impl-a",
                    "sa-impl-a",
                    "Isolated Preview writer",
                    Some("implementer"),
                ),
            );
            agent.subagent_sessions.insert(
                "cs-impl-b".into(),
                running_nested_row(
                    "cs-impl-b",
                    "sa-impl-b",
                    "naming-style refactor",
                    Some("implementer"),
                ),
            );
            agent.subagent_sessions.insert(
                "cs-lake-runner".into(),
                running_nested_row(
                    "cs-lake-runner",
                    "sa-lake-runner",
                    "Lake runner on surmount-1",
                    Some("lake-coord"),
                ),
            );
        }

        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let reopened =
            reopen_after_rebuild_persist(agent_id, sid, cwd, Some("pid-nested-resume".into()));
        let agent = reopened.agents.get(&agent_id).unwrap();
        let ids = live_nested_ids(agent);
        assert_eq!(
            ids,
            vec![
                "cs-impl-a".to_string(),
                "cs-impl-b".to_string(),
                "cs-lake-runner".to_string(),
            ],
            "after /rebuild, nested implementors resume from occupancy / pending / WAL the same way a network-interruption resume does; two live nested rows plus a Lake-runner-class row must still be live after persist+load, got {ids:?}"
        );
        for info in agent.subagent_sessions.values() {
            assert!(
                !info.finished,
                "nested occupancy restored after /rebuild must stay live, not occupancy-dropped; {:?}",
                info.child_session_id
            );
        }
    }

    /// Composer after `/rebuild` is the unsent draft (possibly empty), not a
    /// canned resume line, unless that exact text was the unsent draft.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn after_rebuild_composer_is_not_a_canned_apology_unless_that_was_the_unsent_draft() {
        use crate::app::agent::AgentId;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "rebuild-composer-not-canned-resume";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.prompt.set_text("");
        }
        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let reopened = reopen_after_rebuild_persist(agent_id, sid, cwd.clone(), None);
        assert_eq!(
            reopened.agents.get(&agent_id).unwrap().prompt.text(),
            "",
            "composer after /rebuild is the unsent draft (empty here), not a canned resume line"
        );

        let draft = "keep this unsent draft after rebuild";
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.prompt.set_text(draft);
        }
        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let reopened = reopen_after_rebuild_persist(agent_id, sid, cwd.clone(), None);
        assert_eq!(
            reopened.agents.get(&agent_id).unwrap().prompt.text(),
            draft,
            "composer after /rebuild must restore the unsent draft, not inject resume text"
        );

        let operator_typed_resume = "please continue the nested implementors";
        let mut app = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.prompt.set_text(operator_typed_resume);
        }
        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let reopened = reopen_after_rebuild_persist(agent_id, sid, cwd, None);
        assert_eq!(
            reopened.agents.get(&agent_id).unwrap().prompt.text(),
            operator_typed_resume,
            "composer is not a canned apology unless that exact text was the unsent draft"
        );
    }

    /// Occupancy drop after rebuild must not wipe still-running nested work.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn still_running_nested_work_is_not_occupancy_dropped_after_rebuild() {
        use crate::app::agent::{AgentId, AgentState};

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let sid = "rebuild-nested-not-occupancy-dropped";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-nested-drop".into());
            agent.subagent_sessions.insert(
                "cs-still-running".into(),
                running_nested_row(
                    "cs-still-running",
                    "sa-still-running",
                    "still running nested implementor",
                    Some("implementer"),
                ),
            );
        }
        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let mut reopened =
            reopen_after_rebuild_persist(agent_id, sid, cwd, Some("pid-nested-drop".into()));
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.drop_stale_queue_occupancy();
            agent.drop_stale_queue_occupancy_with_chat_history();
            let ids = live_nested_ids(agent);
            assert_eq!(
                ids,
                vec!["cs-still-running".to_string()],
                "occupancy drop after rebuild must not wipe still-running nested work; got {ids:?}"
            );
            let info = agent
                .subagent_sessions
                .get("cs-still-running")
                .expect("still-running nested occupancy");
            assert!(!info.finished);
            assert!(!info.attempt.pending_kill);
        }
    }

    /// Grok OSS Named contract: `/rebuild` starts while nested agents are running.
    /// Nested work is not a gate. This diverges from upstream xAI because FORK.md
    /// `/rebuild` is not a nested-work gate.
    #[test]
    fn rebuild_and_relaunch_starts_while_nested_subagents_are_running() {
        use crate::app::actions::{Action, Effect};
        use crate::app::agent::{AgentId, AgentState};

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some("sess-parent".into());
            agent.session.state = AgentState::TurnRunning;
            agent.subagent_sessions.insert(
                "cs-rebuild-nested".into(),
                running_l2_subagent("Rebuild nested resume"),
            );
        }
        let effects = super::super::dispatch(Action::RebuildAndRelaunch, &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::RunRebuild { .. })),
            "/rebuild must start while nested agents are running, got {effects:?}"
        );
        let agent = app.agents.get(&agent_id).unwrap();
        assert!(
            !agent.subagent_sessions.is_empty(),
            "starting /rebuild must not drop nested session ids"
        );
    }

    fn restore_session_work_after_rebuild_load(agent: &mut crate::app::agent_view::AgentView) {
        agent.restore_unsent_composer_draft_from_disk();
        agent.restore_pending_prompts_from_disk();
        agent.restore_prompt_wal_from_disk();
        agent.restore_nested_occupancy_from_disk();
    }

    fn running_nested_row(
        child_session_id: &str,
        subagent_id: &str,
        description: &str,
        role: Option<&str>,
    ) -> crate::app::subagent::SubagentInfo {
        let mut info = running_l2_subagent(description);
        info.child_session_id = child_session_id.into();
        info.subagent_id = subagent_id.into();
        info.attempt.role = role.map(Into::into);
        info
    }

    fn live_nested_ids(agent: &crate::app::agent_view::AgentView) -> Vec<String> {
        use crate::app::subagent::live_subagent_list;
        let mut ids: Vec<String> = live_subagent_list(agent.subagent_sessions.values())
            .into_iter()
            .map(|row| row.child_session_id.to_string())
            .collect();
        ids.sort();
        ids
    }

    fn reopen_after_rebuild_persist(
        agent_id: crate::app::agent::AgentId,
        sid: &str,
        cwd: std::path::PathBuf,
        running_prompt_id: Option<String>,
    ) -> crate::app::app_view::AppView {
        use crate::app::actions::{Action, TaskResult};
        use agent_client_protocol::v1::schema as acp;

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.to_string().into());
            agent.session.cwd = cwd;
            agent.prompt.set_text("");
            agent.session.pending_prompts.clear();
            agent.subagent_sessions.clear();
            agent.session.loading_replay = true;
        }
        let _ = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            restore_session_work_after_rebuild_load(agent);
        }
        reopened
    }

    /// Grok OSS / Surmount fork; tests are contracts. A WAL send that never made it into prompt_history or the queue is
    /// restored as a pending Human turn on session load. This diverges from upstream
    /// xAI because the catalog WAL table pins restore. Restore is a contract, not
    /// operator-verified known good from 2026-09-02.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn session_load_restores_wal_send_missing_from_prompt_history() {
        use crate::app::agent::AgentId;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-restore-missing-send";
        let body = "operator send that never reached prompt_history";
        let record = xai_grok_shell::session::prompt_wal::PromptWalRecord::new(
            sid,
            xai_grok_shell::session::prompt_wal::PromptWalKind::Send,
            body,
            Vec::new(),
        );
        xai_grok_shell::session::prompt_wal::append_prompt_wal(&cwd_str, sid, &record)
            .expect("write WAL");

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.prompt_history.clear();
            agent.session.pending_prompts.clear();
            agent.restore_prompt_wal_from_disk();
            assert!(
                agent.session.pending_prompts.iter().any(|p| p.text == body),
                "session load must restore a WAL send missing from prompt_history as a pending Human turn; history={:?} queue={:?}",
                agent.session.prompt_history,
                agent
                    .session
                    .pending_prompts
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
            );
        }
    }

    /// Grok OSS Named contract: an unsent composer draft survives `/rebuild` the same
    /// way it survives a disconnect. Reopen must not leave an empty composer
    /// when the draft was non-empty. This diverges from upstream xAI because FORK.md
    /// wasted-human-time and the catalog WAL table pin rebuild-flush. Operator-verified
    /// known good (2026-09-02) for live `rebuild-flush` WAL lines.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it() {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::agent::AgentId;
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-preserve-unsent-draft";
        let draft = "still typing this rebuild-preserve note";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.prompt.set_text(draft);
        }

        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let on_disk = xai_grok_shell::session::unsent_prompt_draft::load_unsent_prompt_draft(
            &cwd_str, sid,
        )
        .expect("load draft")
        .expect(
            "successful /rebuild must write unsent_prompt_draft when the composer was non-empty",
        );
        assert_eq!(on_disk, draft);
        let wal =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            wal.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush
                    && r.text == draft
            }),
            "successful /rebuild must append a rebuild-flush WAL line for the unsent draft, got {wal:?}"
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.prompt.set_text("");
            agent.session.loading_replay = true;
        }
        let _ = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            restore_session_work_after_rebuild_load(agent);
            assert_eq!(
                agent.prompt.text(),
                draft,
                "session load after /rebuild must restore a non-empty unsent composer draft"
            );
        }
    }

    /// Grok OSS Named contract: queued operator prompts, including mid-turn interject
    /// text, survive `/rebuild`. The operator must not retype them. This diverges from
    /// upstream xAI because FORK.md `/rebuild` persist extra and the catalog WAL table
    /// pin rebuild-flush. Operator-verified known good (2026-09-02) for live `rebuild-flush`.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them()
     {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-preserve-pending-queue";
        let queued = "also do this mid-turn interject after rebuild";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-running".into());
            agent.session.enqueue_prompt(queued.into());
        }

        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let rows =
            xai_grok_shell::session::unsent_prompt_draft::pending_prompts::load_pending_prompts(
                &cwd_str, sid,
            )
            .expect("load queue");
        assert!(
            rows.iter().any(|r| r.text == queued),
            "successful /rebuild must write pending_prompts.json with the queued body, got {rows:?}"
        );
        let wal =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            wal.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush
                    && r.text == queued
            }),
            "successful /rebuild must append a rebuild-flush WAL line for the queued body, got {wal:?}"
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.pending_prompts.clear();
            agent.session.loading_replay = true;
        }
        let _ = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            restore_session_work_after_rebuild_load(agent);
            assert!(
                agent
                    .session
                    .pending_prompts
                    .iter()
                    .any(|p| p.text == queued),
                "session load after /rebuild must restore queued prompts; got {:?}",
                agent
                    .session
                    .pending_prompts
                    .iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
            );
        }
    }

    /// Grok OSS Named contract: plan Human-box `feedback_draft` and session `plan.md`
    /// operator notes survive `/rebuild`. This diverges from upstream xAI because
    /// FORK.md `/rebuild` persist extra pins plan notes plus `plan.md`.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn handle_rebuild_done_persists_plan_feedback_draft_and_plan_md() {
        use crate::app::actions::{Action, TaskResult};
        use crate::app::agent::AgentId;
        use crate::views::plan_approval_view::PlanApprovalViewState;
        use agent_client_protocol::v1::schema as acp;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-preserve-plan-notes";
        let notes = "operator plan notes that must survive rebuild";
        let plan_body = "# Plan\n\nKeep these operator notes on disk\n";
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd.clone();
            agent.plan_mode_active = true;
            let mut pav = PlanApprovalViewState::for_idle_decision(Some(plan_body.into()));
            pav.feedback_draft.set_text(notes);
            agent.plan_approval_view = Some(pav);
            agent.prompt.set_text("/view-plan");
        }
        let plan_path =
            xai_grok_shell::session::unsent_prompt_draft::unsent_prompt_draft_path(&cwd_str, sid)
                .expect("draft path")
                .parent()
                .expect("session dir")
                .join("plan.md");
        std::fs::create_dir_all(plan_path.parent().unwrap()).unwrap();
        std::fs::write(&plan_path, plan_body).unwrap();

        let _ = handle_rebuild_done(
            &mut app,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        let on_disk =
            xai_grok_shell::session::unsent_prompt_draft::load_unsent_prompt_draft(&cwd_str, sid)
                .expect("load draft")
                .expect("plan Human-box notes must land in unsent_prompt_draft across /rebuild");
        assert_eq!(on_disk, notes);
        assert_eq!(
            std::fs::read_to_string(&plan_path).expect("plan.md"),
            plan_body,
            "/rebuild must not wipe session plan.md"
        );

        let mut reopened = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.prompt.set_text("");
            agent.plan_mode_active = true;
            agent.plan_approval_view = Some(PlanApprovalViewState::for_idle_decision(Some(
                plan_body.into(),
            )));
            agent.session.loading_replay = true;
        }
        let _ = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut reopened,
        );
        {
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            restore_session_work_after_rebuild_load(agent);
            assert_eq!(
                agent.prompt.text(),
                notes,
                "session load after /rebuild must restore plan Human-box notes into the composer"
            );
            assert_eq!(
                agent
                    .plan_approval_view
                    .as_ref()
                    .map(|p| p.feedback_draft.text())
                    .filter(|text| !text.trim().is_empty()),
                Some(notes),
                "session load after /rebuild must restore feedback_draft"
            );
            assert_eq!(
                std::fs::read_to_string(&plan_path).expect("plan.md after load"),
                plan_body
            );
        }
    }

    /// Named contract: a leftover `canceled_turn_resume.json` from an earlier
    /// interrupt must be dropped on session load when the primary user turn
    /// already finished successfully. Do not re-fire a completed prompt.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully() {
        use crate::app::actions::{Action, Effect, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use crate::scrollback::blocks::SessionEvent;
        use agent_client_protocol::v1::schema as acp;

        let _grok_home = crate::test_util::GrokHomeFixture::new();
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "rebuild-stale-marker-drop";
        let prompt = "stale leftover marker must not re-send this finished prompt";

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();

        let marker = xai_grok_shell::session::canceled_turn_resume::build_user_cancel_marker(
            prompt,
            Some("pid-stale-drop"),
            "2026-08-17T00:00:00Z",
        )
        .expect("marker");
        xai_grok_shell::session::canceled_turn_resume::write_canceled_turn_resume(
            &cwd_str, sid, &marker,
        )
        .expect("write leftover marker");

        let mut app = crate::app::app_view::tests::test_app_with_agent();
        let agent_id = AgentId(0);
        app.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = app.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::Idle;
            agent.session.loading_replay = true;
            agent.session.pending_prompts.clear();
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(prompt));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::agent_message(
                    "turn already finished after the earlier interrupt",
                ));
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::session_event(
                    SessionEvent::TurnCompleted { elapsed: None },
                ));
        }

        let load_effects = super::super::dispatch(
            Action::TaskComplete(TaskResult::SessionLoaded {
                agent_id,
                session_id: acp::SessionId::new(sid),
                models: None,
                code_restored: false,
                restore_summary: None,
                restore_degree: None,
                running_prompt_id: None,
                scheduler_background_loops: None,
                modes: None,
            }),
            &mut app,
        );
        let agent = app.agents.get(&agent_id).unwrap();
        let toast = agent
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
            .unwrap_or("");
        assert!(
            !toast.contains("Continuing interrupted turn"),
            "stale leftover marker must not toast continue; got {toast:?}"
        );
        let refired = load_effects.iter().any(|e| {
            matches!(
                e,
                Effect::SendPrompt { text, .. } if text == prompt
            ) || matches!(
                e,
                Effect::SendPromptBlocks { .. } | Effect::SetModeThenPrompt { .. }
            )
        });
        assert!(
            !refired,
            "stale leftover marker must not auto re-fire a finished turn, got {load_effects:?}"
        );
        assert!(
            agent.session.state.is_idle(),
            "stale leftover must stay idle; state={:?}",
            agent.session.state
        );
        assert!(
            xai_grok_shell::session::canceled_turn_resume::load_canceled_turn_resume(&cwd_str, sid)
                .expect("load marker")
                .is_none(),
            "stale leftover canceled_turn_resume.json must be dropped on load"
        );

        let _ = xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
            &cwd_str, sid,
        );
        xai_grok_shell::session::canceled_turn_resume::clear_process_shutdown_cancel_resume();
    }

    /// Contract: restore + rebuild_relaunch execs the new binary; a failed
    /// install never sets rebuild_relaunch so this stays None.
    #[test]
    fn post_restore_prefers_rebuild_relaunch_only_when_armed() {
        assert_eq!(
            post_restore_relaunch_action(true, false, false),
            PostRestoreRelaunch::None
        );
        assert_eq!(
            post_restore_relaunch_action(true, true, true),
            PostRestoreRelaunch::ExecRebuild
        );
        assert_eq!(
            post_restore_relaunch_action(false, true, false),
            PostRestoreRelaunch::BlockedRebuild
        );
        assert_eq!(
            post_restore_relaunch_action(true, false, true),
            PostRestoreRelaunch::ExecScreenMode
        );
        assert_eq!(
            post_restore_relaunch_action(false, false, true),
            PostRestoreRelaunch::BlockedScreenMode
        );
    }

    /// Owed outcome: `/rebuild` restarts every running grok-oss process, including
    /// peers that did not receive the command. Every in-flight task resumes the
    /// same way a network interruption resumes it. The relaunch continues that
    /// task. A session that prints "Session resumed • context restored" and then
    /// leaves "Fix the plan mode screen" stopped is a failure. The leader stays
    /// up while a turn is in flight so session load can continue. SIGINT still
    /// quits. The prompt write-ahead log, an unsent composer draft, and
    /// `pending_prompts.json` stay across that relaunch. Unstaged work is not
    /// the compile source.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn rebuild_restarts_every_running_grok_oss_process_and_resumes_in_flight_tasks_like_a_network_interruption()
     {
        // `/rebuild` gracefully restarts every running grok-oss process, and every
        // in-flight task resumes the same way a network interruption resumes it.
        // The relaunch is not a fresh idle session and it is not a kill that drops the turn.
        // A session that shows context restored still continues the task that was in flight.
        use crate::app::actions::{Action, Effect, TaskResult};
        use crate::app::agent::{AgentId, AgentState};
        use crate::signal_streams::{
            PEER_REBUILD_SIGNAL_CODE, claimed_lifecycle_signal_names, peer_rebuild_code_arms_reexec,
        };
        use agent_client_protocol::v1::schema as acp;

        const TASK: &str = "Fix the plan mode screen";
        const RESUME_LINE: &str = "Session resumed • context restored";
        const DRAFT: &str = "unsent composer draft that stays across rebuild";
        const QUEUED: &str = "queued prompt that stays across rebuild";

        assert!(
            claimed_lifecycle_signal_names().contains(&"SIGUSR1"),
            "every running grok-oss process must claim SIGUSR1 so /rebuild restarts it instead of killing it"
        );
        assert!(
            peer_rebuild_code_arms_reexec(PEER_REBUILD_SIGNAL_CODE),
            "SIGUSR1 must arm peer re-exec onto the new binary"
        );
        assert!(
            !peer_rebuild_code_arms_reexec(130),
            "SIGINT must quit and must not re-exec peers"
        );
        assert!(
            !xai_grok_shell::leader::leader_exits_after_last_client_disconnect(
                true, true, false, true, false,
            ),
            "a last-client disconnect during an in-flight turn must keep the leader, like a network interruption, so session load can continue the task"
        );
        assert!(
            !xai_grok_shell::leader::leader_exits_after_last_client_disconnect(
                true, true, false, false, true,
            ),
            "an accepted rebuild relaunch must keep the leader until the in-flight task can resume"
        );
        assert!(
            xai_grok_shell::leader::leader_exits_after_last_client_disconnect(
                true, true, false, false, false,
            ),
            "an idle last client still lets the leader shut down"
        );
        assert!(
            leader_disconnect_retries_as_signaled(false, Some(10), Some(20)),
            "a peer that did not receive /rebuild, and started before the request, still re-execs"
        );
        assert!(
            !leader_disconnect_retries_as_signaled(true, Some(10), Some(20)),
            "the process that already re-execed must not loop"
        );

        let sessions = vec![
            (100_u32, "sess-invoker".into(), true, true),
            (200, "sess-peer-did-not-receive-command".into(), true, true),
            (300, "sess-dead".into(), false, true),
            (400, "stock-grok".into(), true, false),
        ];
        let targets = xai_grok_update::peer_pids_to_signal_for_relaunch(&sessions, Some(100));
        assert!(
            targets
                .iter()
                .any(|(pid, sid)| { *pid == 200 && sid == "sess-peer-did-not-receive-command" }),
            "a peer that did not receive /rebuild is still restarted; got {targets:?}"
        );
        assert!(
            !targets
                .iter()
                .any(|(pid, _)| *pid == 100 || *pid == 300 || *pid == 400),
            "the invoker, a dead pid, and stock grok are not SIGUSR1 targets; got {targets:?}"
        );

        let git_root = tempfile::tempdir().unwrap();
        let root = git_root.path();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .expect("git");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init"]);
        std::fs::write(root.join("src.txt"), b"staged\n").unwrap();
        git(&["add", "src.txt"]);
        std::fs::write(root.join("src.txt"), b"unstaged-wip\n").unwrap();
        let exported_dir = root.join("staged-export");
        xai_grok_update::export_git_index_to(root, &exported_dir).expect("export index");
        let exported = std::fs::read_to_string(exported_dir.join("src.txt")).expect("exported");
        assert_eq!(
            exported, "staged\n",
            "unstaged work is not the compile source; the snapshot is the git index"
        );
        assert_ne!(exported, "unstaged-wip\n");

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let installed = proj.path().join("grok-oss-installed");
        std::fs::write(&installed, b"stub").unwrap();
        let request = xai_grok_update::make_rebuild_relaunch_request(
            installed.clone(),
            "0.2.120 (newsha)",
            xai_grok_update::rebuild::now_unix_secs(),
        );
        xai_grok_update::write_rebuild_relaunch_request(&request).expect("write request");

        let agent_id = AgentId(0);
        let peer_sid = "peer-did-not-receive-rebuild";
        let peer_pid = "pid-fix-plan-mode-peer";
        let mut peer = crate::app::app_view::tests::test_app_with_agent();
        {
            let agent = peer.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(peer_sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some(peer_pid.into());
            agent.session.in_flight_prompt = None;
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(TASK));
            agent
                .subagent_sessions
                .insert("cs-fix-plan-mode".into(), running_l2_subagent(TASK));
            agent.prompt.set_text(DRAFT);
            agent.session.enqueue_prompt(QUEUED.into());
        }
        let _ = take_peer_rebuild_relaunch();
        assert!(
            !peek_peer_rebuild_relaunch(),
            "this peer did not receive SIGUSR1 and did not receive /rebuild"
        );
        assert!(
            arm_peer_rebuild_before_exit(&mut peer, PeerRebuildExitReason::LeaderDisconnect),
            "a peer that did not receive the command still restarts onto the new binary"
        );
        assert_eq!(
            peer.rebuild_relaunch
                .as_ref()
                .map(|r| r.session_id.as_str()),
            Some(peer_sid),
            "the peer re-exec resumes its own session, not the invoker's"
        );
        assert!(
            peer.agents
                .get(&agent_id)
                .unwrap()
                .session
                .state
                .is_turn_running(),
            "arming peer re-exec must not stop {TASK} on the outgoing process"
        );
        let assert_files_stayed = |cwd: &str, sid: &str| {
            let draft =
                xai_grok_shell::session::unsent_prompt_draft::load_unsent_prompt_draft(cwd, sid)
                    .expect("load draft")
                    .unwrap_or_default();
            assert_eq!(
                draft, DRAFT,
                "the unsent composer draft stays across the relaunch"
            );
            let rows = xai_grok_shell::session::unsent_prompt_draft::pending_prompts::load_pending_prompts(
                cwd, sid,
            )
            .expect("load pending_prompts.json");
            assert!(
                rows.iter().any(|row| row.text == QUEUED),
                "pending_prompts.json stays across the relaunch, got {rows:?}"
            );
            let wal =
                xai_grok_shell::session::prompt_wal::load_prompt_wal(cwd, sid).expect("load WAL");
            assert!(
                wal.iter().any(|row| {
                    row.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush
                        && (row.text == DRAFT || row.text == QUEUED)
                }),
                "the prompt write-ahead log stays across the relaunch, got {wal:?}"
            );
        };
        let assert_resume_continues_the_task = |cwd: &std::path::Path, sid: &str, pid: &str| {
            let agent_id = AgentId(0);
            let mut reopened = crate::app::app_view::tests::test_app_with_agent();
            reopened.current_ui.resume_canceled_turn_on_restart = Some(true);
            {
                let agent = reopened.agents.get_mut(&agent_id).unwrap();
                agent.session.session_id = Some(acp::SessionId::new(sid.to_owned()));
                agent.session.cwd = cwd.to_path_buf();
                agent.session.state = AgentState::Idle;
                agent.session.loading_replay = true;
                agent.session.pending_prompts.clear();
                agent.prompt.set_text("");
                agent
                    .scrollback
                    .push_block(crate::scrollback::block::RenderBlock::user_prompt(TASK));
                agent
                    .subagent_sessions
                    .insert("cs-fix-plan-mode".into(), running_l2_subagent(TASK));
            }
            let load_effects = super::super::dispatch(
                Action::TaskComplete(TaskResult::SessionLoaded {
                    agent_id,
                    session_id: acp::SessionId::new(sid),
                    models: None,
                    code_restored: true,
                    restore_summary: Some(RESUME_LINE.into()),
                    restore_degree: None,
                    running_prompt_id: Some(pid.into()),
                    scheduler_background_loops: None,
                    modes: None,
                }),
                &mut reopened,
            );
            assert!(
                !load_effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::CancelTurn { .. })),
                "session load after relaunch must not cancel {TASK}, got {load_effects:?}"
            );
            let agent = reopened.agents.get_mut(&agent_id).unwrap();
            restore_session_work_after_rebuild_load(agent);
            let system: Vec<String> = (0..agent.scrollback.len())
                .filter_map(|index| {
                    let entry = agent.scrollback.entry(index)?;
                    match &entry.block {
                        crate::scrollback::block::RenderBlock::System(block) => {
                            Some(block.text.clone())
                        }
                        _ => None,
                    }
                })
                .collect();
            let printed_resume = system
                .iter()
                .any(|line| line.contains("Session resumed") && line.contains("context restored"));
            let task_running = agent.subagent_sessions.values().any(|info| {
                info.description.as_ref() == TASK && !info.finished && info.is_running()
            });
            let turn_running = agent.session.state.is_turn_running();
            assert!(
                printed_resume,
                "session load prints \"{RESUME_LINE}\" when context is restored, got {system:?}"
            );
            assert!(
                task_running && turn_running,
                "owed outcome: `/rebuild` restarts every running grok-oss process, including peers that did not receive the command. Every in-flight task resumes the same way a network interruption resumes it. The relaunch continues that task. A session that prints \"Session resumed • context restored\" and then leaves \"Fix the plan mode screen\" stopped is a failure. printed_resume={printed_resume} task_running={task_running} turn_running={turn_running} state={:?} prompt={:?} system={system:?}",
                agent.session.state,
                agent.session.current_prompt_id
            );
            assert_eq!(
                agent.session.current_prompt_id.as_deref(),
                Some(pid),
                "the relaunch adopts the in-flight prompt the way a network interruption does"
            );
            assert_eq!(
                agent.prompt.text(),
                DRAFT,
                "session load restores the unsent composer draft"
            );
            assert!(
                agent
                    .session
                    .pending_prompts
                    .iter()
                    .any(|prompt| prompt.text == QUEUED),
                "session load restores pending_prompts.json"
            );
        };
        assert_files_stayed(&cwd_str, peer_sid);

        let invoker_sid = "invoker-received-rebuild";
        let invoker_pid = "pid-fix-plan-mode-invoker";
        let mut invoker = crate::app::app_view::tests::test_app_with_agent();
        invoker.current_ui.resume_canceled_turn_on_restart = Some(true);
        {
            let agent = invoker.agents.get_mut(&agent_id).unwrap();
            agent.session.session_id = Some(invoker_sid.into());
            agent.session.cwd = cwd.clone();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some(invoker_pid.into());
            agent.session.in_flight_prompt = None;
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::user_prompt(TASK));
            agent
                .subagent_sessions
                .insert("cs-fix-plan-mode".into(), running_l2_subagent(TASK));
            agent.prompt.set_text(DRAFT);
            agent.session.enqueue_prompt(QUEUED.into());
        }
        let effects = handle_rebuild_done(
            &mut invoker,
            agent_id,
            Ok(Box::new(sample_success_report(&installed))),
        );
        assert!(
            invoker.rebuild_relaunch.is_some(),
            "the process that received /rebuild still re-execs"
        );
        assert!(
            effects.iter().any(|e| matches!(e, Effect::Quit)),
            "successful /rebuild quits into re-exec, got {effects:?}"
        );
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::CancelTurn { .. })),
            "relaunch must not cancel {TASK}; exec is the interrupt, got {effects:?}"
        );
        assert_files_stayed(&cwd_str, invoker_sid);

        assert_resume_continues_the_task(&cwd, peer_sid, peer_pid);
        assert_resume_continues_the_task(&cwd, invoker_sid, invoker_pid);
    }
}

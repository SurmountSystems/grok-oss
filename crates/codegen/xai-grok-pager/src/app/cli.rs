pub use crate::headless::OutputFormat;
use clap::{ArgAction, Parser, Subcommand, ValueHint};
use xai_grok_shell::session_bus::{OutputFormat as BusOutputFormat, Verbosity as BusVerbosity};

/// CLI `--permission-mode` values: agent camelCase plus TUI hyphenated names.
/// Do not add `context-only` to the agent `PermissionMode` EnumCount list.
const PERMISSION_MODE_CLI_VALUES: &[&str] = &[
    "default",
    "acceptEdits",
    "auto",
    "dontAsk",
    "bypassPermissions",
    "plan",
    "always-approve",
    "ask",
    "context-only",
];
/// Plan-panel touch labels remaining on `grok-oss eyes touch`. There is no `approve`.
const EYES_TOUCH_LABELS: &[&str] = &["revise", "comment", "exit"];
/// Plan-panel touch labels on `grok-oss bus touch`. Includes `approve`.
const BUS_TOUCH_LABELS: &[&str] = &["revise", "comment", "exit", "approve"];
use clap_complete::Shell;
use std::net::SocketAddr;
use std::path::PathBuf;
/// Top-level commands for the pager binary.
/// Large clap Args payloads are boxed so `PagerArgs` stays small on the pager-bin test stack.
#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Run Grok without the interactive UI
    Agent(Box<AgentArgs>),
    /// Show the configuration Grok discovers for this directory
    Inspect(Box<InspectArgs>),
    /// Check terminal, clipboard, color, and input support without starting Grok
    Doctor(Box<crate::doctor_cmd::DoctorArgs>),
    /// Show SuperGrok included period limits, SuperGrok dollar credits, and console team meters
    Limits(Box<crate::limits_cmd::LimitsArgs>),
    /// Manage running leader processes
    Leader(Box<LeaderMgmtArgs>),
    /// Sign out and clear cached credentials
    Logout(Box<LogoutArgs>),
    /// Sign in to Grok
    Login(Box<LoginArgs>),
    /// SuperGrok failover pool. `add-current-login` copies the single login as a peer.
    Pool(Box<super::pool_cmd::PoolArgs>),
    /// Manage MCP server configurations
    Mcp(Box<crate::mcp_cmd::McpArgs>),
    /// Manage plugins and marketplace sources
    Plugin(Box<crate::plugin_cmd::PluginArgs>),
    /// Manage cross-session memory
    Memory(Box<crate::memory_cmd::MemoryArgs>),
    /// List available models and exit
    Models,
    /// List, search, or restore sessions
    Sessions(Box<crate::sessions_cmd::SessionsArgs>),
    /// Print persisted token and cost usage for a session
    Usage(Box<crate::usage_cmd::UsageArgs>),
    /// List running grok-oss TUI windows on this machine
    Running(Box<RunningArgs>),
    /// Laptop L0 coordinator (not `/dashboard`, not `/running`)
    Gui(Box<GuiArgs>),
    /// Fetch and install managed configuration
    Setup(Box<SetupArgs>),
    /// Share a session and print the share URL
    #[command(hide = true)]
    Share(Box<crate::share_cmd::ShareArgs>),
    /// Run any command with local clipboard support (forwards OSC 52 to the system clipboard).
    #[cfg_attr(not(any(unix, windows)), command(hide = true))]
    #[command(long_about = "\
Run any command inside a local PTY that forwards its clipboard to yours.

Wraps an arbitrary command (for example `docker exec`, `kubectl exec`, or a
remote shell) in a local pseudo-terminal, intercepts OSC 52 clipboard escape
sequences from its output, and writes them to your local system clipboard. This
makes copy work when the program runs somewhere that cannot reach your
clipboard (containers, SSH) and your terminal does not handle OSC 52 itself
(for example Apple Terminal). The wrapped command's terminal is also kept in
sync with your window size.

Examples:
  grok wrap docker exec -it my-container bash
  grok wrap kubectl exec -it my-pod -- bash

See ~/.grok/README.md for more information.
")]
    Wrap(Box<WrapArgs>),
    /// Export a session transcript as Markdown
    Export(Box<crate::export_cmd::ExportArgs>),
    /// Export or upload session trace data
    Trace(Box<crate::trace_cmd::TraceArgs>),
    /// Rebuild this checkout's grok-oss binary and relaunch live instances
    Rebuild(Box<RebuildArgs>),
    /// Check for updates or install a specific version
    Update(Box<UpdateArgs>),
    /// Print version information
    #[command(visible_alias = "v")]
    Version(Box<VersionArgs>),
    /// Generate shell completion scripts (bash, zsh, fish, powershell, ...)
    Completions(Box<CompletionsArgs>),
    /// Manage git worktrees
    Worktree(Box<crate::worktree_cmd::WorktreeArgs>),
    /// Show what the grok home (~/.grok) uses on disk
    #[command(name = "du", visible_alias = "disk-usage")]
    DiskUsage(Box<crate::disk_usage_cmd::DiskUsageArgs>),
    /// Expose this workspace to the Computer Hub (via the leader).
    ///
    /// Disabled by default and enabled server-side per account; set `GROK_WORKSPACE_COMMAND=1` to enable it locally for testing.
    #[command(hide = true)]
    Workspace(Box<WorkspaceMgmtArgs>),
    /// Print a short text view of the already-open grok-oss session when a leader is running.
    /// Later eyes verbs use that same session. A pseudoterminal starts only when no session is open.
    /// This does not call the model.
    Eyes(Box<EyesArgs>),
    /// Session bus client: sessions, look, connect, disconnect, type, key, touch, scroll, expect, resolve, subagents, transcript, owns, score, subscribe, events-since, approve, deny, limits, cancel, queue-list, queue-cancel, queue-edit, queue-send-now, queue-move, queue-clear, pause, soft-stop, controls, press, quit.
    ///
    /// `bus quit` on one tab replies `effect: session_exiting`. Closing one tab
    /// while several tabs are open replies `effect: tab_closed`. `bus quit --all-tabs` and the
    /// quit keys ctrl+c, ctrl+shift+c and ctrl+q quit the session and reply
    /// `effect: session_exiting`. Composer `/new`, `/fork`, and `/resume` over type or
    /// key Enter reply `error: slash_blocked_over_bus`. `bus type` while the plan
    /// review screen has the plan focused replies `error: plan_review_open`; use
    /// `bus touch approve|revise|comment`.
    Bus(Box<BusArgs>),
    /// Stdio MCP serve over the live L1 session bus.
    #[command(name = "mcp-serve")]
    McpServe(Box<McpServeArgs>),
    /// Open the Agent Dashboard view at startup.
    /// The dashboard shows every session, top-level and subagents.
    /// Disabled when `[dashboard].enabled = false` in `~/.grok/config.toml` or when the `GROK_AGENT_DASHBOARD=0` env var is set.
    Dashboard,
}

/// `grok-oss inspect` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct InspectArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

/// `grok-oss logout` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct LogoutArgs {
    /// Clear only the stored OpenRouter API key (not the xAI session).
    #[cfg(feature = "openrouter")]
    #[arg(long = "openrouter")]
    pub openrouter: bool,
}

/// `grok-oss login` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct LoginArgs {
    /// Ignored (kept for backwards compatibility). OAuth2 is now the only auth method.
    #[arg(long, hide = true)]
    pub legacy: bool,
    /// Use Grok OAuth via auth.x.ai.
    #[arg(
        long = "oauth",
        alias = "oidc",
        conflicts_with_all = ["device_auth", "api_key"]
    )]
    #[cfg_attr(feature = "openrouter", arg(conflicts_with = "openrouter"))]
    pub oauth: bool,
    /// Use device-code authentication for headless/remote environments.
    #[arg(
        long = "device-auth",
        visible_alias = "device-code",
        conflicts_with_all = ["oauth", "api_key"]
    )]
    #[cfg_attr(feature = "openrouter", arg(conflicts_with = "openrouter"))]
    pub device_auth: bool,
    /// Store an OpenRouter API key. Does not replace xAI login.
    #[cfg(feature = "openrouter")]
    #[arg(long = "openrouter", conflicts_with_all = ["oauth", "device_auth"])]
    pub openrouter: bool,
    /// OpenRouter key material. Bare flag prompts. `-` reads non-TTY stdin.
    /// A non-empty argv value is refused by `materialize_cli_api_key`.
    #[arg(
        long = "api-key",
        num_args = 0..=1,
        default_missing_value = "",
        value_name = "VALUE",
        conflicts_with_all = ["oauth", "device_auth"]
    )]
    pub api_key: Option<String>,
    /// Authenticate for remote development environments (hidden).
    /// Field is always present so match arms stay feature-unification-safe; clap registers `--devbox` only when that feature is enabled (`arg(skip)` otherwise → always false).
    #[arg(skip)]
    pub devbox: bool,
    /// Store this SuperGrok account in the grok-oss failover pool.
    #[arg(long = "pool")]
    pub pool: bool,
}

impl LogoutArgs {
    /// Fail closed before OpenRouter logout CLI work. Never hops to xAI SuperGrok logout.
    pub fn require_openrouter_feature(
        &self,
    ) -> Result<(), xai_grok_config_types::NonSpaceXsiFeatureDisabled> {
        let _ = self;
        require_openrouter_cli_feature()
    }
}

impl LoginArgs {
    /// Fail closed before OpenRouter login CLI work. Never hops to xAI SuperGrok login.
    pub fn require_openrouter_feature(
        &self,
    ) -> Result<(), xai_grok_config_types::NonSpaceXsiFeatureDisabled> {
        let _ = self;
        require_openrouter_cli_feature()
    }
}

/// Fail closed before OpenRouter CLI work. Never hops to xAI SuperGrok login or logout.
pub fn require_openrouter_cli_feature()
-> Result<(), xai_grok_config_types::NonSpaceXsiFeatureDisabled> {
    xai_grok_config_types::require_non_spacexsi_feature(
        xai_grok_config_types::NonSpaceXsiFeature::OpenRouter,
    )
}

/// `grok-oss running` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct RunningArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

/// `grok-oss gui` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct GuiArgs {
    /// Tag rows as this remote host. Default is local.
    #[arg(long)]
    pub host: Option<String>,
    /// Fetch `/running --json` from this SSH target (`grok@surmount-1`).
    /// With `--session`, this same `user@host` string is the remote enqueue target.
    #[arg(long)]
    pub ssh: Option<String>,
    /// Enqueue this one session on the `--ssh` host.
    /// The prompt is read from stdin and is not printed.
    /// Does not write the laptop `l0-enqueue/` drop.
    #[arg(long, value_name = "SESSION_ID")]
    pub session: Option<String>,
}

/// `grok-oss setup` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct SetupArgs {
    /// Print the fetched configuration as JSON instead of installing it; writes nothing to ~/.grok.
    #[arg(long)]
    pub json: bool,
}

/// `grok-oss rebuild` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct RebuildArgs {
    /// Source tree (`justfile` plus `crates/codegen/xai-grok-pager-bin`).
    /// Default: current directory.
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub source: Option<PathBuf>,
}

/// `grok-oss update` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct UpdateArgs {
    /// Check for updates without installing.
    #[arg(long)]
    pub check: bool,
    /// Emit machine-readable JSON output (for --check).
    #[arg(long)]
    pub json: bool,
    /// Force re-download and install even if already up to date.
    #[arg(long)]
    pub force_reinstall: bool,
    /// Install a specific version (e.g. 0.1.150 or 0.1.151-alpha.2).
    #[arg(long)]
    pub version: Option<String>,
    /// Switch to the alpha release channel (faster updates, may have bugs).
    #[arg(long, conflicts_with_all = ["stable", "enterprise"])]
    pub alpha: bool,
    /// Switch to the stable release channel (default, weekly releases).
    #[arg(long, conflicts_with_all = ["alpha", "enterprise"])]
    pub stable: bool,
    /// Switch to the enterprise release channel.
    #[arg(long, conflicts_with_all = ["alpha", "stable"], hide = true)]
    pub enterprise: bool,
    /// Internal: what spawned this `grok update` (`user_command`, `auto_background`, `leader_converge`). Hidden.
    #[arg(long, hide = true)]
    pub trigger: Option<String>,
    /// Internal compat alias for `--trigger=auto_background` (older parents still spawn children with it).
    #[arg(long, hide = true)]
    pub auto: bool,
}

/// `grok-oss version` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct VersionArgs {
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

/// `grok-oss completions` flags. Boxed on `Command` so clap parse stays small.
#[derive(Debug, clap::Args, Clone)]
pub struct CompletionsArgs {
    /// Target shell
    #[arg(value_enum)]
    pub shell: Shell,
}

/// Interactive TUI (no subcommand) and Dashboard write the embedded user-guide.
/// Other subcommands must not rewrite `~/.grok/docs/user-guide/`.
pub fn should_extract_user_guide_docs(command: Option<&Command>) -> bool {
    matches!(command, None | Some(Command::Dashboard))
}

/// `grok-oss eyes` verbs. They share the already-open leader session when one is running.
#[derive(Debug, clap::Args, Clone)]
pub struct EyesArgs {
    #[command(subcommand)]
    pub command: EyesCommand,
}

/// `grok-oss bus` subcommands. Type, key, touch, and scroll call the same `act::*` as eyes.
/// Expect is a read: fail unless the latest look contains every string.
#[derive(Debug, clap::Args, Clone)]
pub struct BusArgs {
    /// Reply encoding. Default TOON.
    #[arg(long, value_enum, default_value_t = BusOutputFormat::Toon, global = true)]
    pub format: BusOutputFormat,
    /// How much of each reply to print. Default normal.
    #[arg(long, value_enum, default_value_t = BusVerbosity::Normal, global = true)]
    pub verbosity: BusVerbosity,
    #[command(subcommand)]
    pub command: BusCommand,
}

impl Command {
    /// Unbox `Command::Bus`.
    pub fn into_bus_args(self) -> Option<BusArgs> {
        match self {
            Self::Bus(args) => Some(*args),
            _ => None,
        }
    }
}

/// `grok-oss mcp-serve` subcommands. Bus is stdio JSON-RPC only.
#[derive(Debug, clap::Args, Clone)]
pub struct McpServeArgs {
    #[command(subcommand)]
    pub command: McpServeCommand,
}

/// Stdio MCP serve verbs. Bus stays on stdin and stdout.
#[derive(Debug, Subcommand, Clone)]
pub enum McpServeCommand {
    /// Stdio JSON-RPC over stdin and stdout. Does not bind a network port.
    Bus,
}

/// Session-bus verbs. `bus touch approve` parses; runtime gating is config/act.
#[derive(Debug, Subcommand, Clone)]
pub enum BusCommand {
    /// Print live L1 sockets: id, title, act_armed, binary_version, binary_built_at. Use resolve to pick one live id.
    Sessions,
    /// Print last three turns, goal, plan, pending approval, and look state.
    Look {
        /// Session id. Optional when exactly one L1 is live.
        session: Option<String>,
        /// Nested descendant and background-command tables. 0 omits them.
        #[arg(long, default_value_t = 0)]
        depth: u32,
    },
    /// Print the live TUI as ANSI and/or a PNG. `--format` and `--verbosity` are the bus rest-verb flags.
    Screen {
        /// Session id. Optional when exactly one L1 is live.
        session: Option<String>,
        /// Print ANSI for the live TUI.
        #[arg(long)]
        ansi: bool,
        /// Write a PNG to this path.
        #[arg(long, value_name = "PATH")]
        png: Option<PathBuf>,
        /// Render a specific descendant (L2/L3) child view offscreen by exact child session id.
        #[arg(long, value_name = "CHILD_SESSION_ID")]
        subagent: Option<String>,
        /// OCR the live TUI in memory (tesseract-rs). Combines with --png, --ansi, and --subagent.
        #[arg(long)]
        ocr: bool,
    },
    /// Attach to a named live L1. Connect arms that session for that client. Waits for TUI TOON with act_armed true.
    Connect {
        /// Live L1 name or session id.
        name: String,
        /// Optional client id. When omitted, identity file then `GROK_BUS_CLIENT`.
        #[arg(long)]
        client: Option<String>,
    },
    /// Detach a named client. Sends the disconnect frame and prints act_armed false.
    Disconnect {
        /// Live L1 name or session id.
        name: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`. Optional on disconnect.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: Option<String>,
    },
    /// Insert text into the live composer. Does not press Enter unless `--submit`.
    ///
    /// While the plan review screen has the plan focused, type is refused with
    /// `error: plan_review_open` and `--submit` does not press Enter. Use
    /// `bus touch approve|revise|comment`. Revise and comment focus the plan text
    /// box, and then type works. Composer `/new`, `/fork`, and `/resume` over type
    /// or key Enter reply `error: slash_blocked_over_bus`. `--submit` refuses when
    /// a sibling workspace already has a live turn unless
    /// `--allow-concurrent-workspace`.
    Type {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Read the typed text from stdin instead of TEXT.
        #[arg(long)]
        stdin: bool,
        /// Send key Enter after type.
        #[arg(long)]
        submit: bool,
        /// Send `--submit` even when a sibling workspace already has a live turn.
        #[arg(long)]
        allow_concurrent_workspace: bool,
        /// Text to insert. `enter` is the five letters e-n-t-e-r and does not submit.
        /// Not a trailing vararg: `--client` after the text must stay a flag.
        #[arg(
            num_args = 1..,
            value_name = "TEXT",
            required_unless_present = "stdin"
        )]
        text: Vec<String>,
    },
    /// Inject a follow-up into a live L1 or a watched L2.
    Interject {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Follow-up text.
        /// Not a trailing vararg: `--client` after the text must stay a flag.
        #[arg(required = true, num_args = 1.., value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Queue a prompt on that session.
    Queue {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Prompt text to queue.
        /// Not a trailing vararg: `--client` after the text must stay a flag.
        #[arg(required = true, num_args = 1.., value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Quit the live L1 gracefully, the same as the pager's own quit.
    ///
    /// Gated like every act: `[bus] allow_act`, `[bus] readonly`, and the connected
    /// client. One tab replies `ok: quit` with `effect: session_exiting`. Closing
    /// one tab while several tabs are open replies `effect: tab_closed`. `--all-tabs`
    /// replies `effect: session_exiting`, then the process exits and its socket
    /// goes away.
    Quit {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Close every tab and exit the process (`text: all-tabs`, `effect: session_exiting`).
        #[arg(long = "all-tabs")]
        all_tabs: bool,
    },
    /// Send one named key. Enter submits.
    ///
    /// Quit keys: ctrl+c, ctrl+shift+c and ctrl+q quit the session like
    /// `bus quit --all-tabs` and reply `effect: session_exiting`. Composer `/new`,
    /// `/fork`, and `/resume` on key Enter reply `error: slash_blocked_over_bus`.
    Key {
        /// Live L1 name or session id.
        session: String,
        /// One key. Enter submits. Tab moves focus.
        #[arg(value_name = "KEY")]
        key: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Drive Isolated Preview by visible label. `approve` is a bus touch label.
    Touch {
        /// Live L1 name or session id.
        session: String,
        /// Visible label. `revise`, `comment`, `exit`, and `approve` are the plan targets.
        #[arg(
            value_name = "LABEL",
            value_parser = clap::builder::PossibleValuesParser::new(BUS_TOUCH_LABELS)
        )]
        label: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Move the transcript and the plan body by a signed line count.
    Scroll {
        /// Live L1 name or session id.
        session: String,
        /// Positive moves toward the end.
        #[arg(
            allow_hyphen_values = true,
            allow_negative_numbers = true,
            value_name = "LINES"
        )]
        lines: i64,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Fail unless the latest look contains every string.
    Expect {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`. Optional on this read.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: Option<String>,
        /// Each string must appear. Repeated strings all have to match.
        /// Not a trailing vararg: `--client` after the text must stay a flag.
        #[arg(required = true, num_args = 1.., value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Block until the next matching event, or until look state matches `--state`.
    Wait {
        /// Live L1 name or session id.
        session: String,
        /// Look state token. Same idle rule as `bus look`.
        #[arg(long)]
        state: Option<String>,
        /// Seconds to wait. Default 60.
        #[arg(long)]
        timeout: Option<u64>,
    },
    /// Print TOON ok, the canonical session plan.md path, a blank line, then the raw markdown.
    Plan {
        /// Live L1 name or session id.
        session: String,
    },
    /// Resolve a live L1 name to one session id. Exact session id always wins.
    Resolve {
        /// Live L1 name or session id.
        name: String,
    },
    /// List nested L2 and L3 agents for a live L1.
    Subagents {
        /// Live L1 name or session id.
        session: String,
        /// Nested descendant and background-command tables. Default 2 is L2 and L3.
        #[arg(long, default_value_t = 2)]
        depth: u32,
    },
    /// Transcript deltas after a turn id.
    Transcript {
        /// Live L1 name or session id.
        session: String,
        /// Turn id to start after.
        #[arg(long)]
        since: Option<String>,
        /// Nested session id. Reads that agent's turns through the L1 socket.
        #[arg(long)]
        child: Option<String>,
    },
    /// Report which layer owns a write-set path.
    Owns {
        /// Live L1 name or session id.
        session: String,
        /// Path in the write set.
        path: String,
    },
    /// Judge the latest look and change nothing.
    Score {
        /// Live L1 name or session id.
        session: String,
    },
    /// Subscribe to session-bus events.
    Subscribe {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`. Optional on subscribe.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: Option<String>,
        /// Token budget per minute.
        #[arg(long)]
        max_tokens_per_min: Option<u32>,
        /// Start after this sequence number.
        #[arg(long)]
        since_seq: Option<u64>,
    },
    /// Events after a sequence number.
    #[command(name = "events-since", alias = "events_since")]
    EventsSince {
        /// Live L1 name or session id.
        session: String,
        /// Sequence number to start after.
        since_seq: String,
    },
    /// Tool-permission approve over the live socket.
    Approve {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Tool-permission deny over the live socket.
    Deny {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// SuperGrok pool printout. Read: no `[bus] allow_act`.
    Limits {
        /// Live L1 name or session id.
        session: String,
        /// Ask the limits leader to poll now. Without this flag, no network.
        #[arg(long)]
        refresh: bool,
    },
    /// Stop the L1 turn in one call, or kill a nested agent with `--child`.
    Cancel {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Nested session id. Without this flag, cancel stops the L1 turn.
        #[arg(long)]
        child: Option<String>,
    },
    /// Print every queued row, local and shared, in display order.
    #[command(name = "queue-list")]
    QueueList {
        /// Live L1 name or session id.
        session: String,
    },
    /// Remove the displayed queue row, like the cancel button.
    #[command(name = "queue-cancel")]
    QueueCancel {
        /// Live L1 name or session id.
        session: String,
        /// Displayed 1-based queue index.
        #[arg(value_name = "INDEX")]
        index: usize,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Replace that row's text, like the edit button.
    #[command(name = "queue-edit")]
    QueueEdit {
        /// Live L1 name or session id.
        session: String,
        /// Displayed 1-based queue index.
        #[arg(value_name = "INDEX")]
        index: usize,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// Replacement text.
        /// Not a trailing vararg: `--client` after the text must stay a flag.
        #[arg(required = true, num_args = 1.., value_name = "TEXT")]
        text: Vec<String>,
    },
    /// Interject that row now, like the send-now button.
    #[command(name = "queue-send-now")]
    QueueSendNow {
        /// Live L1 name or session id.
        session: String,
        /// Displayed 1-based queue index.
        #[arg(value_name = "INDEX")]
        index: usize,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Reorder rows by displayed index.
    #[command(name = "queue-move")]
    QueueMove {
        /// Live L1 name or session id.
        session: String,
        /// Displayed 1-based source index.
        #[arg(value_name = "FROM")]
        from: usize,
        /// Displayed 1-based destination index.
        #[arg(value_name = "TO")]
        to: usize,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Empty the queue.
    #[command(name = "queue-clear")]
    QueueClear {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
    /// Set pause. Does not toggle. `on` twice leaves pause on.
    Pause {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// `on` or `off`.
        #[arg(
            value_name = "STATE",
            value_parser = clap::builder::PossibleValuesParser::new(["on", "off"])
        )]
        state: String,
    },
    /// Set soft-stop. Does not toggle. Look shows `off`, `on`, or `holding`.
    #[command(name = "soft-stop")]
    SoftStop {
        /// Live L1 name or session id.
        session: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
        /// `on` or `off`.
        #[arg(
            value_name = "STATE",
            value_parser = clap::builder::PossibleValuesParser::new(["on", "off"])
        )]
        state: String,
    },
    /// List every control the TUI shows right now.
    Controls {
        /// Live L1 name or session id.
        session: String,
    },
    /// Dispatch the same Action as a click on that control.
    Press {
        /// Live L1 name or session id.
        session: String,
        /// Control id from `bus controls`.
        #[arg(value_name = "ID")]
        id: String,
        /// Client name. Falls back to `GROK_BUS_CLIENT`.
        #[arg(long, env = "GROK_BUS_CLIENT")]
        client: String,
    },
}

/// `grok-oss eyes` subcommands. `grok-oss eyes` with no verb is `status`.
#[derive(Debug, Subcommand, Clone)]
pub enum EyesCommand {
    /// Print at most ten lines from the already-open session when a leader is running.
    /// Otherwise start a pseudoterminal. This does not call the model.
    Look,
    /// Print the live TUI as ANSI and/or a PNG.
    Screen {
        /// Print ANSI for the live TUI.
        #[arg(long)]
        ansi: bool,
        /// Write a PNG to this path.
        #[arg(long, value_name = "PATH")]
        png: Option<PathBuf>,
        /// OCR the live TUI in memory (tesseract-rs). Combines with --png and --ansi.
        #[arg(long)]
        ocr: bool,
    },
    /// Insert text into the composer. Does not press Enter.
    Type {
        /// Text to insert. `enter` is the five letters e-n-t-e-r and does not submit.
        #[arg(
            required = true,
            trailing_var_arg = true,
            allow_hyphen_values = true,
            num_args = 1..,
            value_name = "TEXT"
        )]
        text: Vec<String>,
    },
    /// Send one named key. Enter submits. Escape goes back. Tab moves focus.
    Key {
        /// One key. A single letter inserts that letter when the composer is focused.
        #[arg(value_name = "KEY")]
        key: String,
    },
    /// Activate one control by its visible label.
    Touch {
        /// Visible label. `revise`, `comment`, and `exit` are the plan targets.
        #[arg(
            value_name = "LABEL",
            value_parser = clap::builder::PossibleValuesParser::new(EYES_TOUCH_LABELS)
        )]
        label: String,
    },
    /// Move the plan body or the transcript by a signed line count.
    Scroll {
        /// Positive moves toward the end.
        #[arg(
            allow_hyphen_values = true,
            allow_negative_numbers = true,
            value_name = "LINES"
        )]
        lines: i64,
    },
    /// Fail unless the latest look contains every string.
    Expect {
        /// Each string must appear. Repeated strings all have to match.
        #[arg(
            required = true,
            num_args = 1..,
            allow_hyphen_values = true,
            value_name = "TEXT"
        )]
        text: Vec<String>,
    },
    /// Judge the latest look and change nothing.
    Score,
}
/// Arguments for the `wrap` subcommand: the command to run, then its args.
#[derive(Debug, clap::Args, Clone)]
pub struct WrapArgs {
    /// Command to run, followed by its arguments (e.g. `docker exec -it my-container bash`).
    /// On Unix a single quoted string or an aliased command runs via `$SHELL -i -c`.
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "CMD"
    )]
    pub command: Vec<String>,
}
/// Targets a running leader process by PID (used by `grok leader` / `grok workspace`).
#[derive(Debug, clap::Args, Clone, Default)]
pub struct LeaderTargetArgs {
    /// Leader process ID from `grok leader list`.
    #[arg(long)]
    pub pid: Option<u32>,
}
#[derive(Debug, clap::Args, Clone)]
pub struct LeaderMgmtArgs {
    #[command(subcommand)]
    pub command: LeaderMgmtCommand,
}
#[derive(Debug, Subcommand, Clone)]
pub enum LeaderMgmtCommand {
    /// List running leader processes
    List {
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Show details for a leader process
    Info {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Stop all running leader processes
    Kill,
}
#[derive(Debug, clap::Args, Clone)]
pub struct WorkspaceMgmtArgs {
    #[command(subcommand)]
    pub command: WorkspaceMgmtCommand,
}
#[derive(Debug, Subcommand, Clone)]
pub enum WorkspaceMgmtCommand {
    /// Start (or update) the workspace-to-hub exposure.
    Start(WorkspaceStartArgs),
    /// Drain and disconnect from the hub, keeping the exposure warm.
    Pause {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Reconnect a paused exposure to the hub.
    Resume {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Stop exposing the workspace (the leader keeps running).
    Stop {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Restart the exposure (stop, then start with the given options).
    Restart(WorkspaceStartArgs),
    /// Show the current workspace-exposure status.
    #[command(visible_alias = "list")]
    Status {
        #[command(flatten)]
        target: LeaderTargetArgs,
        /// Emit machine-readable JSON output.
        #[arg(long)]
        json: bool,
    },
}
#[derive(Debug, clap::Args, Clone)]
pub struct WorkspaceStartArgs {
    /// Computer Hub WebSocket URL (default: `[hub].url`, then the prod hub).
    #[arg(long, value_name = "URL")]
    pub hub_url: Option<String>,
    /// Workspace root directory to expose. Defaults to the current directory.
    #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub cwd: Option<PathBuf>,
    /// Force leader mode for this command, overriding config.
    #[arg(long, conflicts_with = "no_leader")]
    pub leader: bool,
    /// Refuse to start even when config enables leader mode.
    #[arg(long, conflicts_with = "leader")]
    pub no_leader: bool,
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}
/// Arguments for the `agent` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct AgentArgs {
    /// Run authentication before starting the agent
    #[arg(
        long = "reauth",
        visible_alias = "--reauthenticate",
        default_value = "false"
    )]
    pub reauthenticate: bool,
    /// Model ID to use
    #[arg(short = 'm', long = "model", value_name = "MODEL")]
    pub model: Option<String>,
    /// Reasoning effort for reasoning models
    #[clap(
        long = "reasoning-effort",
        visible_alias = "effort",
        value_name = "EFFORT",
        overrides_with = "reasoning_effort"
    )]
    pub reasoning_effort: Option<String>,
    /// Auto-approve all tool executions
    #[arg(long = "always-approve", alias = "yolo")]
    pub yolo: bool,
    /// Path to an agent profile file.
    #[arg(long = "agent-profile", value_name = "PATH")]
    pub agent_profile: Option<PathBuf>,
    /// Load a plugin from this directory for this process only (repeatable).
    /// Highest-priority plugin scope; always trusted: hooks and MCP servers activate without a prompt.
    /// Used by the Agent SDKs to inject per-connection plugins.
    #[arg(long = "plugin-dir", value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub plugin_dirs: Vec<PathBuf>,
    /// Connect to a shared leader process instead of starting a new agent.
    /// Allows multiple clients to share one backend.
    /// Defaults to [cli] use_leader in config.toml.
    #[arg(long, conflicts_with = "no_leader")]
    pub leader: bool,
    /// Start a new agent even when config enables leader mode.
    #[arg(long, conflicts_with = "leader")]
    pub no_leader: bool,
    #[command(flatten)]
    pub headless: HeadlessArgs,
    /// Override the CLI chat proxy base URL.
    #[arg(long = "cli-chat-proxy-base-url")]
    pub cli_chat_proxy_base_url: Option<String>,
    /// Override the public xAI API base URL.
    #[arg(long = "xai-api-base-url")]
    pub xai_api_base_url: Option<String>,
    /// Agent runtime mode
    #[command(subcommand)]
    pub mode: Option<AgentCmd>,
}
impl AgentArgs {
    /// Canonicalized `--plugin-dir` paths, warning to stderr and skipping anything that isn't an existing directory.
    /// stderr is safe: JSON-RPC uses stdout.
    pub fn canonical_plugin_dirs(&self) -> Vec<PathBuf> {
        self.plugin_dirs
            .iter()
            .filter_map(|p| match dunce::canonicalize(p) {
                Ok(canonical) if canonical.is_dir() => Some(canonical),
                Ok(_) => {
                    eprintln!(
                        "grok: --plugin-dir {}: not a directory; skipping",
                        p.display()
                    );
                    None
                }
                Err(e) => {
                    eprintln!("grok: --plugin-dir {}: {e}; skipping", p.display());
                    None
                }
            })
            .collect()
    }
}
/// Agent sub-subcommands.
#[derive(Debug, Subcommand, Clone)]
pub enum AgentCmd {
    /// Run the agent over stdio
    Stdio,
    /// Run the agent headlessly over the Grok WebSocket relay
    Headless(HeadlessArgs),
    /// Run the agent as a WebSocket server
    Serve(ServeArgs),
    /// Run as the shared leader process for other clients
    Leader(LeaderArgs),
}
/// WebSocket URL override arguments, used by headless / leader / serve modes.
#[derive(Debug, clap::Args, Clone, Default)]
pub struct HeadlessArgs {
    #[arg(long = "grok-ws-origin")]
    pub grok_ws_origin: Option<String>,
    #[arg(long = "grok-ws-url")]
    pub grok_ws_url: Option<String>,
}
/// Arguments for the `agent serve` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct ServeArgs {
    /// Address for the server to listen on
    #[arg(long, default_value = "127.0.0.1:2419")]
    pub bind: SocketAddr,
    /// Secret token for client authentication (auto-generated if not provided)
    #[arg(long, env = "GROK_AGENT_SECRET")]
    pub secret: Option<String>,
    /// Remote agent URL for proxy mode
    #[arg(long)]
    pub remote: Option<String>,
    /// Authentication and WebSocket URL overrides
    #[command(flatten)]
    pub headless: HeadlessArgs,
}
impl ServeArgs {
    /// Get the secret, generating a random one if not provided.
    pub fn get_secret(&self) -> String {
        self.secret
            .clone()
            .unwrap_or_else(|| generate_random_key(12))
    }
}
/// Generate a random alphanumeric key of the given length.
fn generate_random_key(len: usize) -> String {
    let raw = uuid::Uuid::new_v4().to_string().replace('-', "");
    raw.chars().cycle().take(len).collect()
}
/// Arguments for the `agent leader` subcommand.
#[derive(Debug, clap::Args, Clone)]
pub struct LeaderArgs {
    /// Keep the leader running after the last client disconnects.
    #[arg(long)]
    pub no_exit_on_disconnect: bool,
    /// Defer the grok.com relay WebSocket until the first headless IPC client registers.
    /// Without this flag the leader connects the relay eagerly at startup.
    /// Passed by leaders auto-spawned from interactive clients (TUI/IDE), which only need the relay if a headless client appears.
    #[arg(long)]
    pub relay_on_demand: bool,
    /// Disable periodic auto-update checks for the leader.
    #[arg(long)]
    pub no_auto_update: bool,
    /// All environment URL overrides (passed from follower process)
    #[command(flatten)]
    pub headless: HeadlessArgs,
}
#[derive(Debug, Clone, Parser)]
#[command(
    name = "grok-oss",
    version = xai_grok_version::full_version(),
    about = "Grok OSS TUI",
    disable_version_flag = true,
    next_display_order = None,
    help_template = "\
{before-help}{about-with-newline}
{usage-heading} {usage}

Arguments:
{positionals}

Options:
{options}

Commands:
{subcommands}{after-help}\
"
)]
pub struct PagerArgs {
    /// Print version
    #[arg(short = 'v', short_alias = 'V', long = "version", action = ArgAction::SetTrue)]
    pub version: bool,
    /// Working directory.
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Use a custom leader socket path instead of the default `~/.grok/leader.sock`.
    /// A local/branch build can thus run an isolated leader without colliding with the default one already running on the machine
    /// Name it `~/.grok/leader-*.sock` to keep `grok leader list/kill` able to find it; any other location works but won't be auto-discovered
    #[arg(
        long = "leader-socket",
        value_name = "PATH",
        global = true,
        value_hint = ValueHint::FilePath
    )]
    pub leader_socket: Option<PathBuf>,
    /// Enable debug logging.
    #[arg(long = "debug", global = true)]
    pub debug: bool,
    /// Write debug logs to FILE.
    #[arg(
        long = "debug-file",
        value_name = "FILE",
        global = true,
        value_hint = ValueHint::FilePath
    )]
    pub debug_file: Option<PathBuf>,
    /// Auto-approve all tool executions.
    #[clap(
        long = "always-approve",
        alias = "yolo",
        alias = "dangerously-skip-permissions"
    )]
    pub yolo: bool,
    /// Trust this folder and persist the decision to the trust store.
    #[arg(long = "trust", alias = "trust-folder", hide = true)]
    pub trust: bool,
    /// Permission allow rule (compat alias: --allowedTools).
    #[arg(
        long = "allow",
        alias = "allowedTools",
        value_name = "RULE",
        value_delimiter = ','
    )]
    pub allow_rules: Vec<String>,
    /// Permission deny rule (compat alias: --disallowedTools).
    #[arg(
        long = "deny",
        alias = "disallowedTools",
        value_name = "RULE",
        value_delimiter = ','
    )]
    pub deny_rules: Vec<String>,
    /// Single-turn prompt. Prints the response to stdout and exits.
    #[clap(
        short = 'p',
        long = "single",
        alias = "print",
        value_name = "PROMPT",
        conflicts_with_all = &["prompt_json",
        "prompt_file"]
    )]
    pub single: Option<String>,
    /// Single-turn prompt as JSON content blocks.
    #[clap(
        long = "prompt-json",
        value_name = "JSON",
        conflicts_with_all = &["single",
        "prompt_file"]
    )]
    pub prompt_json: Option<String>,
    /// Single-turn prompt from a file.
    #[clap(
        long = "prompt-file",
        value_name = "PATH",
        conflicts_with_all = &["single",
        "prompt_json"],
        value_hint = ValueHint::FilePath
    )]
    pub prompt_file: Option<PathBuf>,
    /// Send the prompt exactly as given.
    #[clap(long)]
    pub verbatim: bool,
    /// Output format for headless mode.
    #[clap(long = "output-format", value_enum, default_value = "plain")]
    pub output_format: OutputFormat,
    /// Emit incremental `stream_event` lines (text/thinking deltas) alongside whole messages.
    /// Only affects `--output-format streaming-messages-json`.
    #[clap(long = "include-partial-messages")]
    pub include_partial_messages: bool,
    /// JSON Schema for structured output. When set, the model is constrained to produce JSON matching this schema.
    /// Implies --output-format json.
    /// Example: --json-schema '{"type":"object","properties":{"name":{"type":"string"}}}'
    #[clap(long = "json-schema", value_name = "SCHEMA")]
    pub json_schema: Option<String>,
    /// Model ID to use.
    #[clap(short = 'm', long = "model", value_name = "MODEL")]
    pub model: Option<String>,
    /// Reasoning effort for reasoning models
    #[clap(
        long = "reasoning-effort",
        visible_alias = "effort",
        value_name = "EFFORT",
        overrides_with = "reasoning_effort"
    )]
    pub reasoning_effort: Option<String>,
    /// Extra rules to append to the system prompt.
    #[clap(long = "rules", alias = "append-system-prompt")]
    pub rules: Option<String>,
    /// Compaction mode [summary|transcript|segments].
    /// `summary` adds no pointer; `transcript` points at the raw transcript; `segments` (default) persists per-segment markdown to grep.
    /// Sets `GROK_COMPACTION_MODE`.
    #[clap(long = "compaction-mode", value_name = "MODE", hide = true)]
    pub compaction_mode: Option<String>,
    /// Segments verbatim detail [none|minimal|balanced|verbose] (default `verbose`).
    /// Only affects `--compaction-mode segments`. Sets `GROK_COMPACTION_DETAIL`.
    #[clap(long = "compaction-detail", value_name = "DETAIL", hide = true)]
    pub compaction_detail: Option<String>,
    /// Override the agent's system prompt (compat alias: --system-prompt).
    #[clap(
        long = "system-prompt-override",
        alias = "system-prompt",
        value_name = "PROMPT"
    )]
    pub system_prompt_override: Option<String>,
    /// Resume a session by ID or title, or the most recent if omitted.
    /// Non-ID values match session titles for the current directory, ignoring letter case; UUID-shaped values always mean IDs.
    /// Among duplicate titles a sole renamed match wins; otherwise the resume fails as ambiguous.
    #[arg(
        long = "resume",
        short = 'r',
        value_name = "SESSION_ID_OR_TITLE",
        num_args = 0..= 1,
        default_missing_value = "",
        conflicts_with_all = ["continue_last_session"]
    )]
    pub resume_session: Option<String>,
    /// Resume a previous session by session ID (alias for --resume).
    #[arg(
        long = "load",
        value_name = "SESSION_ID",
        hide = true,
        conflicts_with_all = ["continue_last_session"]
    )]
    pub load_session: Option<String>,
    /// Set by [`Self::pin_local_resume_target`]: the resume target was resolved (or definitively missed) before the OS sandbox.
    /// Materialization must therefore not re-run local title selection.
    #[clap(skip)]
    pub resume_target_pinned: bool,
    /// Sandbox profile of the title-pinned session, captured at pin time from the selected summary (outer `None` means no title pin happened).
    /// The id-based peek cannot re-derive it: a legacy id duplicated across cwd dirs makes that lookup ambiguous.
    #[clap(skip)]
    pub(crate) pinned_resume_profile: Option<Option<String>>,
    /// Continue the most recent session for the current working directory.
    #[arg(
        short = 'c',
        long = "continue",
        conflicts_with_all = ["resume_session",
        "load_session"]
    )]
    pub continue_last_session: bool,
    /// Use a specific session UUID for a **new** conversation (must be a valid UUID and must not already exist under the target session directory).
    /// With `--resume`/`--continue`, only valid together with `--fork-session` (names the forked session).
    /// Does not resume existing sessions, use `--resume` / `--continue` instead.
    #[arg(short = 's', long = "session-id", value_name = "SESSION_ID")]
    pub session_id: Option<String>,
    /// When resuming (`--resume` / `--continue`), create a new session ID instead of reusing the original (optionally set via `--session-id`).
    #[arg(long = "fork-session")]
    pub fork_session: bool,
    /// Start the session in a new git worktree, optionally named.
    /// With `--resume` of a remote session, pass `--restore-code` to apply the snapshot codebase (conversation is restored either way).
    #[arg(short = 'w', long = "worktree", num_args = 0..= 1, default_missing_value = "")]
    pub worktree: Option<String>,
    /// Branch, tag, or commit to base the worktree on (with `--worktree`).
    /// Defaults to the current HEAD of the source checkout when omitted.
    #[arg(long = "worktree-ref", visible_alias = "ref", requires = "worktree")]
    pub worktree_ref: Option<String>,
    /// Restore the original session's repository snapshot when resuming.
    /// Remote sessions require `--worktree` (never checks out into the current directory).
    /// Without this flag, resume restores conversation only.
    #[arg(long = "restore-code", requires = "resume_session")]
    pub restore_code: bool,
    /// Disable plan mode.
    #[arg(long = "no-plan")]
    pub no_plan: bool,
    /// Own a local `workspace_server` (replaces remote sandbox). Requires `--chat`.
    ///
    /// Compiled only with `--features local-workspace` (not implied by `chat`).
    #[cfg(feature = "local-workspace")]
    #[arg(
        long = "local-workspace",
        num_args = 0..= 1,
        value_name = "CWD",
        conflicts_with = "local_workspace_attach",
        requires = "chat"
    )]
    pub local_workspace: Option<Option<PathBuf>>,
    /// Attach an existing local `workspace_server` by `server_id`, replacing the chat sandbox (ExistingWorkspace only). Requires `--chat`.
    #[cfg(feature = "local-workspace")]
    #[arg(
        long = "local-workspace-attach",
        value_name = "SERVER_ID",
        conflicts_with = "local_workspace",
        requires = "chat"
    )]
    pub local_workspace_attach: Option<String>,
    /// Cwd override for local-workspace attach/own. Requires `--chat`.
    #[cfg(feature = "local-workspace")]
    #[arg(long = "local-workspace-cwd", value_name = "PATH", requires = "chat")]
    pub local_workspace_cwd: Option<PathBuf>,
    /// Disable subagent spawning.
    #[arg(long = "no-subagents")]
    pub no_subagents: bool,
    /// Disable structured question prompts from the agent.
    #[arg(long = "no-ask-user", hide = true)]
    pub no_ask_user: bool,
    /// Legacy compatibility flag for enabling cross-session memory.
    #[arg(
        long = "experimental-memory",
        conflicts_with = "no_memory",
        hide = true
    )]
    pub experimental_memory: bool,
    /// Legacy compatibility flag for disabling cross-session memory.
    #[arg(
        long = "no-memory",
        conflicts_with = "experimental_memory",
        hide = true
    )]
    pub no_memory: bool,
    /// Run a memory flush after the headless turn (or instead of a prompt when resuming). Calls `x.ai/memory/flush` and waits for the flush LLM.
    /// resuming). Calls `x.ai/memory/flush` and waits for the flush LLM.
    /// Headless only: `/flush` as `-p` text is not a reliable flush trigger.
    #[arg(long = "memory-flush", hide = true)]
    pub memory_flush: bool,
    /// Agent name or definition file path.
    #[arg(long = "agent", value_name = "NAME")]
    pub agent: Option<String>,
    /// Inline subagent definitions as JSON.
    #[arg(long = "agents", value_name = "JSON")]
    pub agents_json: Option<String>,
    /// Built-in tools to allow (comma-separated).
    #[arg(long = "tools", value_name = "TOOLS")]
    pub cli_tools: Option<String>,
    /// Built-in tools to remove (comma-separated).
    #[arg(long = "disallowed-tools", value_name = "TOOLS")]
    pub cli_disallowed_tools: Option<String>,
    /// Maximum number of agent turns.
    #[arg(
        long = "max-turns",
        value_name = "N",
        value_parser = clap::value_parser!(u32).range(1..)
    )]
    pub max_turns: Option<u32>,
    /// Permission mode (`always-approve`, `auto`, `ask`, `context-only`,
    /// plus Claude-compatible names such as `bypassPermissions`).
    #[arg(
        long = "permission-mode",
        value_name = "MODE",
        value_parser = clap::builder::PossibleValuesParser::new(
            PERMISSION_MODE_CLI_VALUES
        )
    )]
    pub permission_mode_flag: Option<String>,
    /// Disable web search and web fetch tools.
    #[arg(long = "disable-web-search")]
    pub disable_web_search: bool,
    /// Exit as soon as the first agent turn ends, without waiting for pending background bash/monitor tasks or background subagents (headless only).
    /// Use this for fast scripts that only need the first turn's text.
    /// Does not wait for server-side auto-wake output or persistent monitors (those hit the timeout).
    #[arg(long = "no-wait-for-background", hide = true)]
    pub no_wait_for_background: bool,
    /// Max seconds to wait for background work after the first turn ends (headless only).
    /// Applies to bash/monitor `task_completed`, background subagents (`SubagentFinished`), and any still-running non-persistent work.
    /// Persistent `monitor(persistent:true)` never completes and always waits the full timeout.
    #[arg(
        long = "background-wait-timeout",
        value_name = "SECS",
        default_value = "600",
        conflicts_with = "no_wait_for_background",
        hide = true,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    pub background_wait_timeout_secs: u64,
    /// Sandbox profile for filesystem and network access.
    #[arg(long, env = "GROK_SANDBOX", value_name = "PROFILE")]
    pub sandbox: Option<String>,
    /// Session storage mode: local or writeback.
    #[arg(long = "storage-mode", value_name = "MODE", hide = true)]
    pub storage_mode: Option<String>,
    /// Override the client identifier sent to the agent.
    #[arg(long = "client-identifier", value_name = "ID", hide = true)]
    pub client_identifier: Option<String>,
    /// Hunk tracker mode: agent_only, all_dirty, or off ("disabled" is an alias for off, which turns the hunk tracker off entirely).
    #[arg(long = "hunk-tracker-mode", value_name = "MODE", hide = true)]
    pub hunk_tracker_mode: Option<String>,
    /// Enable terminal support for the agent.
    #[arg(long = "terminal", hide = true)]
    pub terminal: bool,
    /// Enable client-side file reads.
    #[arg(long = "fs-read", hide = true)]
    pub fs_read: bool,
    /// Enable client-side file writes.
    #[arg(long = "fs-write", hide = true)]
    pub fs_write: bool,
    /// Disable automatic updates for this session.
    #[arg(long = "no-auto-update", hide = true)]
    pub no_auto_update: bool,
    /// Enable the runtime turn-end TodoGate for this session.
    /// Session-scoped (not persisted).
    /// Highest precedence: overrides remote `todo_gate_enabled` and the built-in default (which is `false`).
    #[arg(long = "todo-gate", hide = true)]
    pub todo_gate: bool,
    /// Set the installer field in config.toml.
    #[arg(long = "installer", value_name = "VALUE", hide = true)]
    pub installer: Option<String>,
    /// Run inline instead of using the terminal alternate screen.
    #[arg(long = "no-alt-screen")]
    pub no_alt_screen: bool,
    /// Experimental: scrollback-native rendering.
    /// Finalized blocks are printed into the terminal's native scrollback (use the terminal's own scroll / selection).
    /// Session-scoped only, does not write config.
    #[arg(long = "minimal")]
    pub minimal: bool,
    /// Open in the standard fullscreen TUI for this session, overriding a config `[ui] screen_mode = "minimal"` preference.
    /// Session-scoped only, does not write config.
    /// Fullscreen-vs-inline still follows the alt-screen policy (--no-alt-screen, [terminal] alt_screen, terminal auto-detection).
    #[arg(long = "fullscreen", conflicts_with = "minimal")]
    pub fullscreen: bool,
    /// Write sampling events to ~/.grok/logs/sampling.jsonl.
    #[arg(long = "log-sampling", env = "GROK_LOG_SAMPLING", hide = true)]
    pub log_sampling: bool,
    /// Show the login screen even when credentials are already available.
    #[arg(long = "force-login", hide = true)]
    pub force_login: bool,
    /// Use OAuth when the welcome screen starts authentication.
    #[arg(long = "oauth")]
    pub oauth: bool,
    /// Connect to a shared leader process.
    #[arg(long, conflicts_with = "no_leader", hide = true)]
    pub leader: bool,
    /// Run standalone even when leader mode is configured.
    #[arg(long, conflicts_with = "leader", hide = true)]
    pub no_leader: bool,
    /// Initial prompt for the interactive session, e.g. `grok "fix the bug"` or `grok --worktree=feat "create this feature"`.
    #[arg(
        value_name = "PROMPT",
        conflicts_with_all = &["single",
        "prompt_json",
        "prompt_file"]
    )]
    pub prompt: Option<String>,
    /// Subcommand (e.g., `agent`).
    #[command(subcommand, next_display_order = 0)]
    pub command: Option<Command>,
}
/// Outcome of resolving the startup sandbox profile for a (possibly resumed) session. See [`PagerArgs::startup_sandbox_profile`].
#[derive(Debug, PartialEq, Eq)]
pub enum SandboxStartup {
    /// Apply this profile. `None` means fall through to config/`off`.
    Apply(Option<String>),
    /// Resume requested a profile that differs from the one the session was created with.
    /// Refused so resuming can't silently change the sandbox.
    Conflict { requested: String, saved: String },
}
/// How resume-selection flags resolve for sandbox profile lookup.
/// Derived from [`PagerArgs::session_startup_intent`]; new-with-id is not a resume.
#[derive(Debug, PartialEq, Eq)]
pub enum ResumeTarget {
    /// Resume (or fork-from) a specific session id.
    SessionId(String),
    /// Resume (or fork-from) the most recent session for the current directory.
    MostRecentForCwd,
    /// Not resuming an existing session (new auto or new-with-id).
    None,
}
fn anchor_to_launch_dir(path: PathBuf, launch_dir: Option<&std::path::Path>) -> PathBuf {
    if path.is_absolute() {
        strip_cur_dir(path)
    } else if let Some(launch_dir) = launch_dir {
        strip_cur_dir(launch_dir.join(path))
    } else {
        strip_cur_dir(path)
    }
}
fn strip_cur_dir(path: PathBuf) -> PathBuf {
    path.components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect()
}
impl PagerArgs {
    pub fn memory_enabled_override(&self) -> Option<bool> {
        if self.experimental_memory {
            Some(true)
        } else if self.no_memory {
            Some(false)
        } else {
            None
        }
    }
    pub(crate) fn memory_override_flag(&self) -> Option<&'static str> {
        if self.experimental_memory {
            Some("--experimental-memory")
        } else if self.no_memory {
            Some("--no-memory")
        } else {
            None
        }
    }
    /// `Some(false)` is plain `grok-oss --version` / `version`.
    /// `Some(true)` is `version --json`.
    /// `None` is every other argv, including `update --version <semver>`.
    pub fn version_only_json(&self) -> Option<bool> {
        if self.version && self.command.is_none() {
            return Some(false);
        }
        match &self.command {
            Some(Command::Version(args)) => Some(args.json),
            _ => None,
        }
    }
    /// Parse CLI arguments without applying side effects.
    pub fn parse_cli() -> Self {
        let bin_name = std::env::args()
            .next()
            .as_deref()
            .map(std::path::Path::new)
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|n| *n == crate::client_identity::PRODUCT_CLI_NAME || *n == "agent")
            .unwrap_or(crate::client_identity::PRODUCT_CLI_NAME)
            .to_owned();
        Self::parse_from(std::iter::once(bin_name).chain(std::env::args().skip(1)))
    }
    /// Apply launch-directory path anchoring and `--cwd` after early commands have been dispatched without filesystem or process initialization.
    pub fn apply_cwd(self) -> anyhow::Result<Self> {
        let launch_dir = std::env::current_dir().ok();
        self.apply_cwd_from(launch_dir.as_deref())
    }
    fn apply_cwd_from(mut self, launch_dir: Option<&std::path::Path>) -> anyhow::Result<Self> {
        if let Some(socket) = self.leader_socket.take() {
            self.leader_socket = Some(anchor_to_launch_dir(socket, launch_dir));
        }
        if let Some(file) = self.debug_file.take() {
            self.debug_file = Some(anchor_to_launch_dir(file, launch_dir));
        }
        if let Some(ref cwd) = self.cwd {
            std::env::set_current_dir(cwd).map_err(|e| {
                anyhow::anyhow!("Failed to set working directory to {:?}: {}", cwd, e)
            })?;
        }
        Ok(self)
    }
    /// Optional-flag accessor; always `false` in builds without the optional feature, so call sites need no `cfg` of their own.
    pub fn chat(&self) -> bool {
        false
    }
    /// `--local-workspace[=cwd]` own-mode flag.
    #[cfg(feature = "local-workspace")]
    pub fn local_workspace(&self) -> Option<Option<&std::path::Path>> {
        self.local_workspace.as_ref().map(|inner| inner.as_deref())
    }
    /// `--local-workspace-attach=<server_id>`.
    #[cfg(feature = "local-workspace")]
    pub fn local_workspace_attach(&self) -> Option<&str> {
        self.local_workspace_attach.as_deref()
    }
    /// `--local-workspace-cwd=<path>`.
    #[cfg(feature = "local-workspace")]
    pub fn local_workspace_cwd(&self) -> Option<&std::path::Path> {
        self.local_workspace_cwd.as_deref()
    }
    /// Get the session ID to resume, from either --resume or --load (hidden alias).
    /// Returns `None` when `--resume` was used without a value (the empty-string sentinel).
    /// Use [`resume_most_recent`] to detect that case.
    pub fn session_to_resume(&self) -> Option<&str> {
        self.resume_session
            .as_deref()
            .or(self.load_session.as_deref())
            .filter(|s| !s.is_empty())
    }
    /// Whether `--resume` was used without a session ID (meaning "resume most recent").
    pub fn resume_most_recent(&self) -> bool {
        self.resume_session.as_deref() == Some("")
    }
    pub(crate) fn local_resume_selection(
        &self,
    ) -> xai_grok_shell::session::persistence::RecentSessionSelection {
        use xai_grok_shell::session::unified_list::HeadlessPolicy;
        let policy = if self.single.is_some()
            || self.prompt_json.is_some()
            || self.prompt_file.is_some()
            || self.memory_flush
        {
            HeadlessPolicy::Include
        } else {
            HeadlessPolicy::Exclude
        };
        xai_grok_shell::session::persistence::RecentSessionSelection::from_headless_policy(policy)
    }
    /// Classify flags for sandbox profile lookup on an existing session.
    ///
    /// Uses [`Self::session_startup_intent`]; invalid combos fall through to `None` (caller should have rejected intent errors earlier at startup).
    pub fn resume_target(&self) -> ResumeTarget {
        use crate::app::session_startup::SessionStartupIntent;
        match self.session_startup_intent() {
            Ok(SessionStartupIntent::Resume {
                session_id: Some(id),
                ..
            })
            | Ok(SessionStartupIntent::ForkFrom {
                source_session_id: Some(id),
                ..
            }) => ResumeTarget::SessionId(id),
            Ok(SessionStartupIntent::Resume {
                most_recent_for_cwd: true,
                ..
            })
            | Ok(SessionStartupIntent::ForkFrom {
                most_recent_for_cwd: true,
                ..
            }) => ResumeTarget::MostRecentForCwd,
            _ => ResumeTarget::None,
        }
    }
    /// Resolve the sandbox profile to apply at startup, accounting for the profile the resumed session was created with.
    /// `saved` is the resumed session's persisted profile (read once via [`Self::saved_resume_profile`]).
    /// An explicit `--sandbox`/`GROK_SANDBOX` that differs from the saved profile is refused: changing a session's sandbox on resume would be unsafe.
    pub fn startup_sandbox_profile(&self, saved: Option<&str>) -> SandboxStartup {
        let explicit = self.sandbox.as_deref().filter(|s| !s.is_empty());
        Self::resolve_startup_sandbox(explicit, saved.map(String::from))
    }
    /// `resume_target_pinned` records the pin so materialization never re-runs local title selection.
    /// Re-selecting after the sandbox would race a concurrent rename/create.
    /// Listing failures and ambiguity are hard errors here, reported before the sandbox (fail closed).
    pub fn pin_local_resume_target(&mut self) -> anyhow::Result<()> {
        let cwd_buf = std::env::current_dir().ok();
        let cwd_str = cwd_buf.as_deref().map(|p| p.to_string_lossy());
        self.pin_local_resume_target_for_cwd(cwd_str.as_deref())
    }
    /// Same as [`Self::pin_local_resume_target`] with an explicit cwd, so tests never mutate the process cwd.
    pub fn pin_local_resume_target_for_cwd(&mut self, cwd: Option<&str>) -> anyhow::Result<()> {
        if self.chat() {
            return Ok(());
        }
        let Some(target) = self.session_to_resume().map(str::to_owned) else {
            return Ok(());
        };
        use crate::app::session_title_resolve::{PinnedResumeTarget, presandbox_resume_target};
        let pinned = presandbox_resume_target(&target, cwd, self.local_resume_selection())?;
        self.resume_target_pinned = true;
        if let PinnedResumeTarget::Title {
            ref id,
            ref sandbox_profile,
        } = pinned
        {
            eprintln!("Resuming session {} (matched by title)", id);
            self.pinned_resume_profile = Some(sandbox_profile.clone());
        }
        let Some(id) = pinned.id() else {
            return Ok(());
        };
        if self
            .resume_session
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        {
            self.resume_session = Some(id);
        } else if self.load_session.as_deref().is_some_and(|s| !s.is_empty()) {
            self.load_session = Some(id);
        }
        Ok(())
    }
    /// The sandbox profile persisted with the session being resumed, if any.
    /// Local, best-effort; `None` when not resuming or nothing is found.
    /// Read once for the profile resume resolution.
    pub fn saved_resume_profile(&self) -> Option<String> {
        let cwd_buf = std::env::current_dir().ok();
        let cwd_str = cwd_buf.as_deref().map(|p| p.to_string_lossy());
        self.saved_resume_profile_for_cwd(cwd_str.as_deref())
    }
    /// Same as [`Self::saved_resume_profile`] with an explicit cwd, so tests never mutate the process cwd.
    pub fn saved_resume_profile_for_cwd(&self, cwd: Option<&str>) -> Option<String> {
        if let Some(pinned) = &self.pinned_resume_profile {
            return pinned.clone();
        }
        match self.resume_target() {
            ResumeTarget::SessionId(id) => {
                xai_grok_shell::session::persistence::resumed_session_sandbox_profile(
                    Some(&id),
                    cwd,
                )
            }
            ResumeTarget::MostRecentForCwd => {
                xai_grok_shell::session::persistence::resolve_recent_session_sandbox_profile(
                    cwd,
                    self.local_resume_selection(),
                )
            }
            ResumeTarget::None => None,
        }
    }
    /// Pure resolution of the explicit flag against the resumed session's saved profile.
    /// Separated from disk access so it can be unit-tested.
    fn resolve_startup_sandbox(explicit: Option<&str>, saved: Option<String>) -> SandboxStartup {
        match (explicit, saved) {
            (Some(x), Some(s))
                if x.parse::<xai_grok_sandbox::ProfileName>().ok()
                    != s.parse::<xai_grok_sandbox::ProfileName>().ok() =>
            {
                SandboxStartup::Conflict {
                    requested: x.to_owned(),
                    saved: s,
                }
            }
            (Some(x), _) => SandboxStartup::Apply(Some(x.to_owned())),
            (None, saved) => SandboxStartup::Apply(saved),
        }
    }
    /// The initial interactive prompt from the positional argument, trimmed.
    /// Returns `None` when no positional prompt was given or it is only whitespace.
    /// This is the `grok "<prompt>"` launch form; the headless `-p`/`--single` path is handled separately.
    pub fn initial_prompt(&self) -> Option<&str> {
        self.prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// What `grok-oss gui` does with its argv.
///
/// Laptop `CoordinatorApp::enqueue_selected` is not a variant. A session id
/// with `--ssh` selects [`GuiEnqueueDispatch::RemoteEnqueue`], which calls
/// `enqueue_selected_on_remote`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiEnqueueDispatch {
    /// List windows. Does not enqueue.
    List {
        host: Option<String>,
        ssh: Option<String>,
    },
    /// One remote session. Calls `enqueue_selected_on_remote`.
    RemoteEnqueue {
        user_at_host: String,
        session_id: String,
        host_label: String,
    },
}

impl GuiEnqueueDispatch {
    /// Method this command calls when it enqueues.
    /// `None` when it only lists. Never `enqueue_selected`.
    pub fn enqueue_method(&self) -> Option<&'static str> {
        match self {
            Self::List { .. } => None,
            Self::RemoteEnqueue { .. } => Some("enqueue_selected_on_remote"),
        }
    }
}

/// Choose list versus remote enqueue. Does not open a socket and does not
/// write a drop file.
pub fn gui_enqueue_dispatch(
    host: Option<String>,
    ssh: Option<String>,
    session: Option<String>,
) -> Result<GuiEnqueueDispatch, String> {
    let Some(raw_session) = session else {
        return Ok(GuiEnqueueDispatch::List { host, ssh });
    };
    let session_id = raw_session.trim();
    if session_id.is_empty() {
        return Err("grok-oss gui --session needs a session id".to_string());
    }
    let Some(raw_ssh) = ssh else {
        return Err(
            "grok-oss gui --session needs --ssh USER@HOST; this command does not write the laptop l0-enqueue drop"
                .to_string(),
        );
    };
    let user_at_host = raw_ssh.trim();
    if user_at_host.is_empty()
        || !user_at_host.contains('@')
        || user_at_host.contains(' ')
        || user_at_host.contains('\0')
    {
        return Err("SSH target must look like user@host".to_string());
    }
    let host_part = user_at_host
        .split_once('@')
        .map(|(_, name)| name.trim())
        .unwrap_or("");
    if host_part.is_empty() {
        return Err("SSH target must look like user@host".to_string());
    }
    let host_label = remote_host_label(host.as_deref(), host_part);
    Ok(GuiEnqueueDispatch::RemoteEnqueue {
        user_at_host: user_at_host.to_string(),
        session_id: session_id.to_string(),
        host_label,
    })
}

fn remote_host_label(host: Option<&str>, host_part: &str) -> String {
    if let Some(name) = host.map(str::trim).filter(|name| !name.is_empty()) {
        if !name.eq_ignore_ascii_case("local") {
            return name.to_string();
        }
    }
    host_part.to_string()
}

/// Read the prompt from stdin and call `enqueue_selected_on_remote`.
/// Does not call `enqueue_selected`. Does not print the prompt.
pub fn run_gui_remote_enqueue(
    host_label: &str,
    user_at_host: &str,
    session_id: &str,
) -> anyhow::Result<()> {
    use std::io::{Read, Write};

    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .map_err(|err| anyhow::anyhow!("could not read the enqueue prompt from stdin: {err}"))?;
    let prompt = raw.trim();
    if prompt.is_empty() {
        anyhow::bail!("enqueue prompt is empty");
    }
    let remote_json = serde_json::to_string(&serde_json::json!([{
        "pid": 1,
        "session_id": session_id,
        "cwd": ".",
    }]))
    .map_err(|err| anyhow::anyhow!("could not encode the remote session row: {err}"))?;
    let mut app = surmount_coordinator_gui::CoordinatorApp::load(
        xai_grok_config::grok_home(),
        "[]",
        Some((host_label, remote_json.as_str())),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))?;
    app.select(0);
    if !matches!(
        app.selected().map(|row| &row.host),
        Some(surmount_coordinator_gui::SessionHost::Remote(_))
    ) {
        anyhow::bail!(
            "session is not on the remote host; this command does not write the laptop l0-enqueue drop"
        );
    }
    let spec = surmount_coordinator_gui::SshInstallSpec {
        user_at_host: user_at_host.to_string(),
        remote_grok_home: std::path::PathBuf::from(
            surmount_coordinator_gui::DEFAULT_GUEST_GROK_HOME,
        ),
    };
    let installer = surmount_coordinator_gui::SshDeployInstall;
    let report = app
        .enqueue_selected_on_remote(prompt, &spec, &installer)
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    let line = format!(
        "enqueued session {} at {}",
        report.session_id, report.remote_dest
    );
    let written = writeln!(std::io::stdout(), "{line}");
    Ok(crate::util::ignore_broken_pipe(written)?)
}

/// Operator grok home used by `grok-oss login` (respects `GROK_HOME`).
pub fn grok_home_for_login() -> std::path::PathBuf {
    xai_grok_shell::util::grok_home::grok_home()
}

/// `[bus] refused_sign_in_emails` from `$GROK_HOME/config.toml`. Missing/empty refuses nothing.
pub fn refused_sign_in_emails_from_bus(grok_home: &std::path::Path) -> Vec<String> {
    xai_grok_shell::session_bus::config::load_bus_config(grok_home).refused_sign_in_emails
}

/// Store a completed `grok-oss login --pool` account. Listed emails are refused.
pub fn store_pool_login(
    grok_home: &std::path::Path,
    auth: &xai_grok_login::GrokAuth,
    refused: &[String],
) -> Result<xai_grok_login::PoolSlot, xai_grok_login::PoolError> {
    xai_grok_login::SuperGrokPool::open(grok_home).add_account(auth, refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_flags_parse_as_early_intent_without_exiting() {
        for flag in ["--version", "-v", "-V"] {
            let args = PagerArgs::try_parse_from(["grok", flag]).expect("version flag parses");
            assert!(args.version, "{flag} must set the early version intent");
            assert!(args.command.is_none());
            assert_eq!(
                args.version_only_json(),
                Some(false),
                "{flag} must be version-only (plain text, not JSON)"
            );
        }
    }
    #[test]
    fn version_subcommand_is_version_only() {
        let plain = PagerArgs::try_parse_from(["grok", "version"]).unwrap();
        assert_eq!(plain.version_only_json(), Some(false));
        let json = PagerArgs::try_parse_from(["grok", "version", "--json"]).unwrap();
        assert_eq!(json.version_only_json(), Some(true));
    }
    #[test]
    fn rebuild_subcommand_parses() {
        let bare = PagerArgs::try_parse_from(["grok-oss", "rebuild"])
            .expect("grok-oss rebuild must parse");
        assert!(
            matches!(bare.command, Some(Command::Rebuild(ref args)) if args.source.is_none()),
            "bare rebuild must be Command::Rebuild with default source, got {:?}",
            bare.command
        );
        let with_source =
            PagerArgs::try_parse_from(["grok-oss", "rebuild", "--source", "/tmp/grok-oss-tree"])
                .expect("grok-oss rebuild --source must parse");
        match with_source.command {
            Some(Command::Rebuild(args)) => {
                assert_eq!(args.source, Some(PathBuf::from("/tmp/grok-oss-tree")));
            }
            other => panic!("expected Rebuild with source, got {other:?}"),
        }
    }
    #[test]
    fn update_semver_flag_is_not_version_only() {
        let args = PagerArgs::try_parse_from(["grok", "update", "--version", "1.0.0"]).unwrap();
        assert_eq!(
            args.version_only_json(),
            None,
            "update --version <semver> installs that release; it is not `grok-oss --version`"
        );
    }
    #[test]
    fn ordinary_and_doctor_parsing_do_not_set_version_intent() {
        assert!(!PagerArgs::try_parse_from(["grok"]).unwrap().version);
        assert_eq!(
            PagerArgs::try_parse_from(["grok"])
                .unwrap()
                .version_only_json(),
            None
        );
        assert!(
            !PagerArgs::try_parse_from(["grok", "doctor"])
                .unwrap()
                .version
        );
        assert!(matches!(
            PagerArgs::try_parse_from(["grok", "version"])
                .unwrap()
                .command,
            Some(Command::Version(args)) if !args.json
        ));
    }
    #[test]
    fn doctor_accepts_report_and_explicit_fix_forms() {
        let bare = PagerArgs::try_parse_from(["grok", "doctor"]).expect("bare doctor parses");
        assert!(matches!(
            bare.command,
            Some(Command::Doctor(args)) if !args.json && args.command.is_none()
        ));
        let json =
            PagerArgs::try_parse_from(["grok", "doctor", "--json"]).expect("doctor --json parses");
        assert!(matches!(
            json.command,
            Some(Command::Doctor(args)) if args.json && args.command.is_none()
        ));
        for id in [
            "terminal.ssh-wrap",
            "tmux-clipboard",
            "terminal.dcs-passthrough",
            "tmux-extended-keys",
        ] {
            let fix = PagerArgs::try_parse_from(["grok", "doctor", "fix", id, "--yes"])
                .expect("doctor fix parses");
            assert!(matches!(
                fix.command,
                Some(Command::Doctor(args))
                    if !args.json
                        && matches!(
                            &args.command,
                            Some(crate::doctor_cmd::DoctorCommand::Fix(
                                crate::doctor_cmd::FixArgs {
                                    id: Some(parsed),
                                    yes: true
                                }
                            )) if parsed == id
                        )
            ));
        }
        let list = PagerArgs::try_parse_from(["grok", "doctor", "fix"])
            .expect("doctor fix without an ID lists applicable fixes");
        assert!(matches!(
            list.command,
            Some(Command::Doctor(args))
                if !args.json
                    && matches!(
                        &args.command,
                        Some(crate::doctor_cmd::DoctorCommand::Fix(
                            crate::doctor_cmd::FixArgs {
                                id: None,
                                yes: false
                            }
                        ))
                    )
        ));
        for unsupported in [
            vec!["grok", "doctor", "all"],
            vec!["grok", "doctor", "fix", "ssh-wrap", "extra"],
            vec!["grok", "doctor", "fix", "--yes"],
            vec!["grok", "doctor", "--json", "fix", "terminal.ssh-wrap"],
        ] {
            let error = PagerArgs::try_parse_from(unsupported)
                .expect_err("unsupported doctor form must fail");
            assert_eq!(error.exit_code(), 2);
        }
    }
    #[test]
    fn limits_subcommand_parses_bare_json_and_multipoll() {
        let bare = PagerArgs::try_parse_from(["grok", "limits"]).expect("bare limits parses");
        assert!(
            matches!(
                bare.command,
                Some(Command::Limits(ref args)) if !args.json && args.command.is_none()
            ),
            "grok limits must be Command::Limits, got {:?}",
            bare.command
        );
        let json =
            PagerArgs::try_parse_from(["grok", "limits", "--json"]).expect("limits --json parses");
        assert!(
            matches!(
                json.command,
                Some(Command::Limits(ref args)) if args.json && args.command.is_none()
            ),
            "grok limits --json must be Command::Limits, got {:?}",
            json.command
        );
        let multipoll = PagerArgs::try_parse_from(["grok", "limits", "multipoll"])
            .expect("limits multipoll parses");
        assert!(
            matches!(
                multipoll.command,
                Some(Command::Limits(ref args))
                    if !args.json
                        && matches!(
                            &args.command,
                            Some(crate::limits_cmd::LimitsCommand::Multipoll(_))
                        )
            ),
            "grok limits multipoll must be Command::Limits, got {:?}",
            multipoll.command
        );
    }
    #[test]
    fn resume_target_classifies_flags() {
        assert_eq!(
            PagerArgs::try_parse_from(["grok"]).unwrap().resume_target(),
            ResumeTarget::None
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "-c"])
                .unwrap()
                .resume_target(),
            ResumeTarget::MostRecentForCwd
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "--resume"])
                .unwrap()
                .resume_target(),
            ResumeTarget::MostRecentForCwd
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "--resume", "sess-1"])
                .unwrap()
                .resume_target(),
            ResumeTarget::SessionId("sess-1".to_string())
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "-s", "sess-2"])
                .unwrap()
                .resume_target(),
            ResumeTarget::None
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "-r", "old", "--fork-session"])
                .unwrap()
                .resume_target(),
            ResumeTarget::SessionId("old".to_string())
        );
    }
    /// The screen-mode flags are mutually exclusive.
    /// The pair exists so one can override the other's sticky config value; accepting both in one invocation would be ambiguous.
    #[test]
    fn minimal_and_fullscreen_flags_conflict() {
        let args = PagerArgs::try_parse_from(["grok", "--minimal"]).unwrap();
        assert!(args.minimal && !args.fullscreen);
        let args = PagerArgs::try_parse_from(["grok", "--fullscreen"]).unwrap();
        assert!(args.fullscreen && !args.minimal);
        let err = PagerArgs::try_parse_from(["grok", "--minimal", "--fullscreen"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
    #[test]
    fn agent_plugin_dir_repeatable_and_canonicalized() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("plugin");
        std::fs::create_dir(&dir).unwrap();
        let file = tmp.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        let missing = tmp.path().join("missing");
        let args = PagerArgs::try_parse_from([
            "grok".as_ref(),
            "agent".as_ref(),
            "--no-leader".as_ref(),
            "--plugin-dir".as_ref(),
            dir.as_os_str(),
            "--plugin-dir".as_ref(),
            file.as_os_str(),
            "--plugin-dir".as_ref(),
            missing.as_os_str(),
            "stdio".as_ref(),
        ])
        .unwrap();
        let Some(Command::Agent(agent)) = args.command else {
            panic!("expected agent subcommand");
        };
        assert_eq!(agent.plugin_dirs, vec![dir.clone(), file, missing]);
        assert!(matches!(agent.mode, Some(AgentCmd::Stdio)));
        assert!(agent.no_leader);
        assert_eq!(
            agent.canonical_plugin_dirs(),
            vec![dunce::canonicalize(&dir).unwrap()]
        );
    }
    #[test]
    fn resolve_startup_sandbox_cases() {
        use SandboxStartup::{Apply, Conflict};
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("strict"), None),
            Apply(Some("strict".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("workspace"), Some("workspace".to_string())),
            Apply(Some("workspace".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("read-only"), Some("workspace".to_string())),
            Conflict {
                requested: "read-only".to_string(),
                saved: "workspace".to_string(),
            }
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(None, Some("workspace".to_string())),
            Apply(Some("workspace".to_string()))
        );
        assert_eq!(PagerArgs::resolve_startup_sandbox(None, None), Apply(None));
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("readonly"), Some("read-only".to_string())),
            Apply(Some("readonly".to_string()))
        );
        assert_eq!(
            PagerArgs::resolve_startup_sandbox(Some("none"), Some("off".to_string())),
            Apply(Some("none".to_string()))
        );
    }
    #[test]
    fn startup_sandbox_profile_no_resume() {
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "--sandbox", "strict"])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(Some("strict".to_string()))
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok", "--sandbox", ""])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(None)
        );
        assert_eq!(
            PagerArgs::try_parse_from(["grok"])
                .unwrap()
                .startup_sandbox_profile(None),
            SandboxStartup::Apply(None)
        );
    }
    #[test]
    fn launch_directory_anchoring_precedes_cwd_change() {
        let args = PagerArgs::try_parse_from([
            "grok",
            "--leader-socket",
            "relative.sock",
            "--debug-file",
            "relative.log",
        ])
        .unwrap()
        .apply_cwd_from(Some(std::path::Path::new("/launch")))
        .unwrap();
        assert_eq!(
            args.leader_socket.as_deref(),
            Some(std::path::Path::new("/launch/relative.sock"))
        );
        assert_eq!(
            args.debug_file.as_deref(),
            Some(std::path::Path::new("/launch/relative.log"))
        );
    }
    #[test]
    fn launch_directory_anchoring_normalizes_dot_components() {
        for (input, expected) in [
            ("./leader.sock", "/launch/leader.sock"),
            ("logs/../debug.log", "/launch/logs/../debug.log"),
            ("../leader.sock", "/launch/../leader.sock"),
        ] {
            assert_eq!(
                anchor_to_launch_dir(PathBuf::from(input), Some(std::path::Path::new("/launch"))),
                PathBuf::from(expected),
                "input: {input}"
            );
        }
    }
    #[test]
    fn leader_socket_flag_parses_at_root() {
        let args = PagerArgs::try_parse_from(["grok", "--leader-socket", "/tmp/leader-x.sock"])
            .expect("--leader-socket parses at the root");
        assert_eq!(
            args.leader_socket.as_deref(),
            Some(std::path::Path::new("/tmp/leader-x.sock"))
        );
    }
    #[test]
    fn leader_socket_flag_is_global_for_subcommands() {
        let args = PagerArgs::try_parse_from([
            "grok",
            "agent",
            "leader",
            "--leader-socket",
            "/tmp/leader-y.sock",
        ])
        .expect("--leader-socket parses after a subcommand (global)");
        assert_eq!(
            args.leader_socket.as_deref(),
            Some(std::path::Path::new("/tmp/leader-y.sock"))
        );
    }
    #[test]
    fn leader_socket_flag_defaults_to_none() {
        let args = PagerArgs::try_parse_from(["grok"]).expect("bare grok parses");
        assert!(args.leader_socket.is_none());
    }
    #[test]
    fn leader_mgmt_list_info_kill_parse() {
        let list = PagerArgs::try_parse_from(["grok", "leader", "list", "--json"])
            .expect("grok leader list --json");
        assert!(matches!(
            list.command,
            Some(Command::Leader(args))
                if matches!(args.command, LeaderMgmtCommand::List { json: true })
        ));
        let info = PagerArgs::try_parse_from(["grok", "leader", "info", "--pid", "42"])
            .expect("grok leader info --pid");
        assert!(matches!(
            info.command,
            Some(Command::Leader(args)) if matches!(
                args.command,
                LeaderMgmtCommand::Info {
                    target: LeaderTargetArgs { pid: Some(42) },
                    json: false,
                }
            )
        ));
        let kill = PagerArgs::try_parse_from(["grok", "leader", "kill"]).expect("grok leader kill");
        assert!(matches!(
            kill.command,
            Some(Command::Leader(args))
                if matches!(args.command, LeaderMgmtCommand::Kill)
        ));
        assert!(PagerArgs::try_parse_from(["grok", "leader", "profile"]).is_err());
    }
    #[test]
    fn debug_file_flag_parses_and_is_global() {
        let root = PagerArgs::try_parse_from(["grok", "--debug-file", "/tmp/fire.txt"])
            .expect("--debug-file parses at the root");
        assert_eq!(
            root.debug_file.as_deref(),
            Some(std::path::Path::new("/tmp/fire.txt"))
        );
        let sub =
            PagerArgs::try_parse_from(["grok", "agent", "stdio", "--debug-file", "/tmp/f.txt"])
                .expect("--debug-file parses after a subcommand (global)");
        assert_eq!(
            sub.debug_file.as_deref(),
            Some(std::path::Path::new("/tmp/f.txt"))
        );
    }
    #[test]
    fn debug_file_flag_defaults_to_none() {
        let args = PagerArgs::try_parse_from(["grok"]).expect("bare grok parses");
        assert!(args.debug_file.is_none());
    }
    #[test]
    fn positional_prompt_seeds_interactive_session() {
        let args =
            PagerArgs::try_parse_from(["grok", "fix the bug"]).expect("positional prompt parses");
        assert_eq!(args.initial_prompt(), Some("fix the bug"));
        assert!(args.command.is_none());
        assert!(args.single.is_none());
    }
    #[test]
    fn bare_grok_has_no_initial_prompt() {
        let args = PagerArgs::try_parse_from(["grok"]).expect("bare grok parses");
        assert_eq!(args.initial_prompt(), None);
    }
    #[test]
    fn initial_prompt_trims_and_ignores_whitespace_only() {
        let args = PagerArgs::try_parse_from(["grok", "  spaced  "]).expect("padded prompt parses");
        assert_eq!(args.initial_prompt(), Some("spaced"));
        let blank = PagerArgs::try_parse_from(["grok", "   "]).expect("blank prompt parses");
        assert_eq!(blank.initial_prompt(), None);
    }
    #[test]
    fn subcommand_takes_precedence_over_positional_prompt() {
        let args = PagerArgs::try_parse_from(["grok", "logout"]).expect("subcommand parses");
        #[cfg(feature = "openrouter")]
        assert!(matches!(
            args.command,
            Some(Command::Logout(args)) if !args.openrouter
        ));
        #[cfg(not(feature = "openrouter"))]
        assert!(matches!(args.command, Some(Command::Logout(_))));
        assert!(args.prompt.is_none());
    }
    #[test]
    fn openrouter_cli_require_never_hops_to_xai() {
        let login_args = PagerArgs::try_parse_from(["grok", "login"]).expect("login parses");
        let Some(Command::Login(login)) = login_args.command else {
            panic!("expected login command");
        };
        match login.require_openrouter_feature() {
            Ok(()) => {}
            Err(err) => {
                assert!(
                    err.silent_fallback_provider().is_none(),
                    "OpenRouter CLI require must not hop to xAI"
                );
            }
        }
        let logout_args = PagerArgs::try_parse_from(["grok", "logout"]).expect("logout parses");
        let Some(Command::Logout(logout)) = logout_args.command else {
            panic!("expected logout command");
        };
        match logout.require_openrouter_feature() {
            Ok(()) => {}
            Err(err) => {
                assert!(
                    err.silent_fallback_provider().is_none(),
                    "OpenRouter CLI require must not hop to xAI"
                );
            }
        }
    }
    #[test]
    fn usage_command_parses_session_and_optional_turn() {
        let session_only = PagerArgs::try_parse_from(["grok", "usage", "sess-1"])
            .expect("grok usage <session-id>");
        assert!(matches!(
            session_only.command,
            Some(Command::Usage(args)) if args.session_id == "sess-1" && args.turn.is_none()
        ));
        let with_turn = PagerArgs::try_parse_from(["grok", "usage", "sess-1", "3"])
            .expect("grok usage <session-id> <turn>");
        assert!(matches!(
            with_turn.command,
            Some(Command::Usage(args)) if args.session_id == "sess-1" && args.turn == Some(3)
        ));
    }
    #[test]
    fn positional_prompt_conflicts_with_headless_single() {
        let err = PagerArgs::try_parse_from(["grok", "-p", "headless", "interactive"])
            .expect_err("positional prompt + --single must conflict");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
    #[test]
    fn worktree_flag_and_initial_prompt_combine() {
        let a = PagerArgs::try_parse_from(["grok", "do the thing", "-w"])
            .expect("prompt then bare -w parses");
        assert_eq!(a.initial_prompt(), Some("do the thing"));
        assert_eq!(a.worktree.as_deref(), Some(""));
        let b = PagerArgs::try_parse_from(["grok", "--worktree=feat", "do the thing"])
            .expect("--worktree=name + positional parses");
        assert_eq!(b.initial_prompt(), Some("do the thing"));
        assert_eq!(b.worktree.as_deref(), Some("feat"));
        let c = PagerArgs::try_parse_from(["grok", "-w", "x"]).expect("-w x parses");
        assert_eq!(c.worktree.as_deref(), Some("x"));
        assert_eq!(c.initial_prompt(), None);
    }
    #[test]
    fn trust_flag_parses_on_pager_and_alias() {
        let bare = PagerArgs::try_parse_from(["grok"]).expect("bare grok parses");
        assert!(!bare.trust);
        let long = PagerArgs::try_parse_from(["grok", "--trust"]).expect("--trust parses");
        assert!(long.trust);
        let alias =
            PagerArgs::try_parse_from(["grok", "--trust-folder"]).expect("--trust-folder parses");
        assert!(alias.trust);
    }
    #[test]
    fn reasoning_effort_and_effort_alias_parse_same_field() {
        let long = PagerArgs::try_parse_from(["grok", "--reasoning-effort", "high"])
            .expect("--reasoning-effort parses");
        assert_eq!(long.reasoning_effort.as_deref(), Some("high"));
        let alias =
            PagerArgs::try_parse_from(["grok", "--effort", "high"]).expect("--effort alias parses");
        assert_eq!(alias.reasoning_effort.as_deref(), Some("high"));
    }
    #[test]
    fn reasoning_effort_accepts_max_and_remapped_ids() {
        let max = PagerArgs::try_parse_from(["grok", "--effort", "max"]).expect("max parses");
        assert_eq!(max.reasoning_effort.as_deref(), Some("max"));
        let deep =
            PagerArgs::try_parse_from(["grok", "--reasoning-effort", "deep"]).expect("deep parses");
        assert_eq!(deep.reasoning_effort.as_deref(), Some("deep"));
    }
    #[test]
    fn reasoning_effort_last_flag_wins_when_both_names_set() {
        let args =
            PagerArgs::try_parse_from(["grok", "--reasoning-effort", "low", "--effort", "high"])
                .expect("both effort flag names parse");
        assert_eq!(args.reasoning_effort.as_deref(), Some("high"));
        let reverse =
            PagerArgs::try_parse_from(["grok", "--effort", "high", "--reasoning-effort", "low"])
                .expect("both effort flag names parse (reverse order)");
        assert_eq!(reverse.reasoning_effort.as_deref(), Some("low"));
    }
    #[test]
    fn agent_args_effort_alias_parses() {
        let args = PagerArgs::try_parse_from(["grok", "agent", "--effort", "max", "stdio"])
            .expect("agent --effort parses");
        let Command::Agent(agent) = args.command.expect("agent subcommand") else {
            panic!("expected agent subcommand");
        };
        assert_eq!(agent.reasoning_effort.as_deref(), Some("max"));
    }

    /// Named contract: `grok-oss gui --ssh USER@HOST --session ID` selects
    /// remote enqueue (`enqueue_selected_on_remote`) and not laptop
    /// `enqueue_selected`.
    #[test]
    fn gui_ssh_session_argv_dispatches_remote_enqueue_not_laptop_enqueue_selected() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "gui",
            "--ssh",
            "nixbuilder@surmount-1",
            "--session",
            "sess-remote",
        ])
        .expect("gui --ssh --session parses");
        let Some(Command::Gui(gui)) = parsed.command else {
            panic!("expected gui");
        };
        let dispatch =
            gui_enqueue_dispatch(gui.host, gui.ssh, gui.session).expect("remote dispatch");
        let method = dispatch
            .enqueue_method()
            .expect("remote enqueue selects a method");
        assert_eq!(method, "enqueue_selected_on_remote");
        assert_ne!(method, "enqueue_selected");
        assert!(
            matches!(
                dispatch,
                GuiEnqueueDispatch::RemoteEnqueue {
                    ref user_at_host,
                    ref session_id,
                    ref host_label,
                } if user_at_host == "nixbuilder@surmount-1"
                    && session_id == "sess-remote"
                    && host_label == "surmount-1"
            ),
            "argv must select remote enqueue, got {dispatch:?}"
        );

        let listed =
            PagerArgs::try_parse_from(["grok-oss", "gui", "--ssh", "nixbuilder@surmount-1"])
                .expect("gui --ssh lists");
        let Some(Command::Gui(gui)) = listed.command else {
            panic!("expected gui list");
        };
        let list = gui_enqueue_dispatch(gui.host, gui.ssh, gui.session).expect("list");
        assert_eq!(list.enqueue_method(), None);
        assert!(
            matches!(list, GuiEnqueueDispatch::List { .. }),
            "ssh without --session must not enqueue"
        );

        let err = gui_enqueue_dispatch(None, None, Some("sess-remote".into()))
            .expect_err("session without ssh must not select laptop enqueue");
        assert!(
            !err.contains("enqueue_selected"),
            "refusing --session without --ssh must not name laptop enqueue_selected; got {err}"
        );
        assert!(
            err.contains("does not write the laptop l0-enqueue drop"),
            "{err}"
        );
    }

    /// `grok-oss eyes touch approve` fails. The CLI does not list approve.
    #[test]
    fn eyes_touch_approve_is_rejected() {
        use clap::CommandFactory;

        let error = PagerArgs::try_parse_from(["grok-oss", "eyes", "touch", "approve"])
            .expect_err("grok-oss eyes touch approve must fail");
        assert_ne!(
            error.kind(),
            clap::error::ErrorKind::DisplayHelp,
            "touch approve must be a value reject, not help: {error}"
        );

        let comment = PagerArgs::try_parse_from(["grok-oss", "eyes", "touch", "comment"])
            .expect("touch comment must still parse");
        match comment.command {
            Some(Command::Eyes(eyes)) => match eyes.command {
                EyesCommand::Touch { label } => assert_eq!(label, "comment"),
                other => panic!("expected Touch, got {other:?}"),
            },
            other => panic!("expected Eyes, got {other:?}"),
        }

        let mut cmd = PagerArgs::command();
        let eyes = cmd.find_subcommand_mut("eyes").expect("eyes subcommand");
        let touch = eyes.find_subcommand_mut("touch").expect("touch subcommand");
        let mut help = Vec::new();
        touch.write_long_help(&mut help).expect("touch help");
        let help = String::from_utf8(help).expect("utf8 help");
        assert!(
            !help.contains("approve"),
            "CLI must not list approve as a touch label: {help}"
        );
        for label in EYES_TOUCH_LABELS {
            assert!(help.contains(label), "touch help must list {label}: {help}");
        }
    }

    /// Eyes clap rejects `approve`. Bus clap accepts `approve`. Runtime
    /// `touch("approve")` with `allow_plan_approve` false is `PlanApproveHasNoBusPath`.
    #[test]
    fn bus_touch_approve_is_rejected_when_allow_plan_approve_is_false() {
        use xai_grok_shell::session_bus::act::{self, ActError, ActRequest};
        use xai_grok_shell::session_bus::config::load_bus_config;
        use xai_grok_shell::session_bus::listen::SessionLayer;

        let eyes_error = PagerArgs::try_parse_from(["grok-oss", "eyes", "touch", "approve"])
            .expect_err("grok-oss eyes touch approve must fail");
        assert_ne!(
            eyes_error.kind(),
            clap::error::ErrorKind::DisplayHelp,
            "eyes touch approve must be a value reject, not help: {eyes_error}"
        );

        let bus = PagerArgs::try_parse_from([
            "grok-oss", "bus", "touch", "sess", "approve", "--client", "e2e",
        ])
        .expect("bus touch approve must parse");
        match bus.command.and_then(Command::into_bus_args) {
            Some(args) => match args.command {
                BusCommand::Touch { label, .. } => assert_eq!(label, "approve"),
                other => panic!("expected Bus Touch, got {other:?}"),
            },
            other => panic!("expected Bus, got {other:?}"),
        }

        assert!(
            !EYES_TOUCH_LABELS.contains(&"approve"),
            "EYES_TOUCH_LABELS must stay without approve"
        );
        for label in BUS_TOUCH_LABELS {
            let parsed = PagerArgs::try_parse_from([
                "grok-oss", "bus", "touch", "sess", label, "--client", "e2e",
            ])
            .unwrap_or_else(|err| panic!("bus touch {label} must parse: {err}"));
            match parsed.command.and_then(Command::into_bus_args) {
                Some(args) => match args.command {
                    BusCommand::Touch { label: got, .. } => assert_eq!(&got, label),
                    other => panic!("expected Bus Touch, got {other:?}"),
                },
                other => panic!("expected Bus, got {other:?}"),
            }
        }

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let grok_home = std::env::temp_dir().join(format!(
            "grok-plan-approve-false-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&grok_home).expect("plan-approve-false home");
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nallow_act = true\nallow_plan_approve = false\n",
        )
        .expect("plan-approve-false config");
        assert!(
            !load_bus_config(&grok_home).allow_plan_approve,
            "allow_plan_approve false is the runtime gate"
        );
        let err = act::touch(ActRequest {
            xdg_runtime_dir: &grok_home,
            grok_home: &grok_home,
            xdg_state_home: &grok_home,
            session_id: "sess",
            client: "e2e",
            origin_id: "origin-plan-approve-false",
            text: "approve",
            target_layer: SessionLayer::L1,
        })
        .expect_err("touch approve with allow_plan_approve false must fail");
        assert!(
            matches!(err, ActError::PlanApproveHasNoBusPath),
            "runtime touch approve with flag false must be PlanApproveHasNoBusPath, got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&grok_home);
    }

    fn bus_arg_matches(argv: &[&str]) -> clap::ArgMatches {
        use clap::CommandFactory;
        PagerArgs::command()
            .try_get_matches_from(argv)
            .unwrap_or_else(|err| panic!("expected clap parse of {argv:?}, got {err}"))
    }

    fn bus_verb<'a>(matches: &'a clap::ArgMatches) -> (&'a str, &'a clap::ArgMatches) {
        matches
            .subcommand_matches("bus")
            .expect("bus")
            .subcommand()
            .expect("bus verb")
    }

    fn bus_verb_long_help(verb: &str) -> String {
        use clap::CommandFactory;
        let mut cmd = PagerArgs::command();
        let bus = cmd.find_subcommand_mut("bus").expect("bus");
        let sub = bus
            .find_subcommand_mut(verb)
            .unwrap_or_else(|| panic!("bus {verb} must be a clap verb"));
        let mut help = Vec::new();
        sub.write_long_help(&mut help)
            .unwrap_or_else(|err| panic!("bus {verb} --help: {err}"));
        String::from_utf8(help).expect("utf8 help")
    }

    #[test]
    fn bus_interject_parses_session_text_and_client() {
        let matches = bus_arg_matches(&[
            "grok-oss",
            "bus",
            "interject",
            "sess",
            "hello",
            "--client",
            "e2e",
        ]);
        let (verb, verb_matches) = bus_verb(&matches);
        assert_eq!(verb, "interject");
        assert_eq!(
            verb_matches.get_one::<String>("client").map(String::as_str),
            Some("e2e")
        );
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "interject",
            "sess",
            "hello",
            "--client",
            "e2e",
        ])
        .expect("bus interject must parse");
        let command = match parsed.command.and_then(Command::into_bus_args) {
            Some(args) => args.command,
            other => panic!("expected bus interject, got {other:?}"),
        };
        assert!(
            format!("{command:?}").starts_with("Interject"),
            "expected Interject, got {command:?}"
        );
    }

    #[test]
    fn bus_queue_parses_session_text_and_client() {
        let matches = bus_arg_matches(&[
            "grok-oss", "bus", "queue", "sess", "queued", "--client", "e2e",
        ]);
        let (verb, verb_matches) = bus_verb(&matches);
        assert_eq!(verb, "queue");
        assert_eq!(
            verb_matches.get_one::<String>("client").map(String::as_str),
            Some("e2e")
        );
        let parsed = PagerArgs::try_parse_from([
            "grok-oss", "bus", "queue", "sess", "queued", "--client", "e2e",
        ])
        .expect("bus queue must parse");
        let command = match parsed.command.and_then(Command::into_bus_args) {
            Some(args) => args.command,
            other => panic!("expected bus queue, got {other:?}"),
        };
        assert!(
            format!("{command:?}").starts_with("Queue"),
            "expected Queue, got {command:?}"
        );
    }

    #[test]
    fn bus_wait_parses_session() {
        let matches = bus_arg_matches(&["grok-oss", "bus", "wait", "sess"]);
        let (verb, _) = bus_verb(&matches);
        assert_eq!(verb, "wait");
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "wait", "sess"])
            .expect("bus wait must parse");
        let command = match parsed.command.and_then(Command::into_bus_args) {
            Some(args) => args.command,
            other => panic!("expected bus wait, got {other:?}"),
        };
        assert!(
            format!("{command:?}").starts_with("Wait"),
            "expected Wait, got {command:?}"
        );
    }

    #[test]
    fn bus_look_parses_depth_flag() {
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "look", "sess", "--depth", "2"])
            .expect("bus look --depth 2 must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Look { session, .. },
                ..
            }) => {
                assert_eq!(session.as_deref(), Some("sess"));
            }
            other => panic!("expected bus look, got {other:?}"),
        }
        let matches = bus_arg_matches(&["grok-oss", "bus", "look", "sess", "--depth", "2"]);
        let (verb, verb_matches) = bus_verb(&matches);
        assert_eq!(verb, "look");
        assert_eq!(
            verb_matches.get_one::<u32>("depth").copied(),
            Some(2),
            "look --depth 2 stores depth as u32 2"
        );

        let depth_one = bus_arg_matches(&["grok-oss", "bus", "look", "sess", "--depth", "1"]);
        let (_, depth_one_matches) = bus_verb(&depth_one);
        assert_eq!(
            depth_one_matches.get_one::<u32>("depth").copied(),
            Some(1),
            "look --depth 1 stores depth as u32 1"
        );

        let default_matches = bus_arg_matches(&["grok-oss", "bus", "look", "sess"]);
        let (_, default_verb_matches) = bus_verb(&default_matches);
        assert_eq!(
            default_verb_matches.get_one::<u32>("depth").copied(),
            Some(0),
            "look without --depth defaults to 0"
        );
    }

    #[test]
    fn bus_screen_clap_parses_session_ansi_and_png() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "screen",
            "SESSION",
            "--ansi",
            "--png",
            "/tmp/grok-oss-screen-test.png",
        ])
        .expect("bus screen SESSION --ansi --png PATH must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Screen {
                        session,
                        ansi,
                        png,
                        subagent,
                        ocr,
                    },
                ..
            }) => {
                assert_eq!(session.as_deref(), Some("SESSION"));
                assert!(ansi, "expected --ansi");
                assert_eq!(
                    png.as_deref(),
                    Some(std::path::Path::new("/tmp/grok-oss-screen-test.png"))
                );
                assert!(subagent.is_none(), "expected --subagent to default to None");
                assert!(!ocr, "expected --ocr to default false");
            }
            other => panic!("expected BusCommand::Screen, got {other:?}"),
        }
    }

    #[test]
    fn bus_screen_clap_parses_ocr() {
        use clap::CommandFactory;
        let mut cmd = PagerArgs::command();
        let bus = cmd.find_subcommand_mut("bus").expect("bus subcommand");
        let screen = bus
            .find_subcommand_mut("screen")
            .expect("bus screen subcommand");
        let mut help = Vec::new();
        screen.write_long_help(&mut help).expect("bus screen help");
        let help = String::from_utf8(help).expect("utf8 help");
        assert!(
            help.contains("--ocr"),
            "bus screen help must list --ocr: {help}"
        );

        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "screen", "SESSION", "--ocr"])
            .expect("bus screen SESSION --ocr must parse");
        let dump = format!("{parsed:?}");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Screen {
                        session,
                        ansi,
                        png,
                        subagent,
                        ocr,
                    },
                ..
            }) => {
                assert_eq!(session.as_deref(), Some("SESSION"));
                assert!(!ansi, "expected --ansi to default false");
                assert!(png.is_none(), "expected --png to default None");
                assert!(subagent.is_none(), "expected --subagent to default None");
                assert!(ocr, "bus screen --ocr must set ocr true");
                assert!(
                    dump.contains("ocr: true") || dump.contains("ocr:true"),
                    "bus screen --ocr must set ocr true, got {dump}"
                );
            }
            other => panic!("expected BusCommand::Screen, got {other:?}"),
        }
    }

    #[test]
    fn eyes_screen_clap_parses_ocr() {
        use clap::CommandFactory;
        let mut cmd = PagerArgs::command();
        let eyes = cmd.find_subcommand_mut("eyes").expect("eyes subcommand");
        let screen = eyes
            .find_subcommand_mut("screen")
            .expect("eyes screen subcommand");
        let mut help = Vec::new();
        screen.write_long_help(&mut help).expect("eyes screen help");
        let help = String::from_utf8(help).expect("utf8 help");
        assert!(
            help.contains("--ocr"),
            "eyes screen help must list --ocr: {help}"
        );

        let parsed = PagerArgs::try_parse_from(["grok-oss", "eyes", "screen", "--ocr"])
            .expect("eyes screen --ocr must parse");
        match parsed.command {
            Some(Command::Eyes(eyes)) => {
                let dump = format!("{:?}", eyes.command);
                assert!(
                    matches!(eyes.command, EyesCommand::Screen { ocr: true, .. }),
                    "expected EyesCommand::Screen with ocr true, got {:?}",
                    eyes.command
                );
                assert!(
                    dump.contains("ocr: true") || dump.contains("ocr:true"),
                    "eyes screen --ocr must set ocr true, got {dump}"
                );
            }
            other => panic!("expected Eyes, got {other:?}"),
        }
    }

    #[test]
    fn bus_screen_clap_parses_ocr_with_png_ansi_and_subagent() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "screen",
            "SESSION",
            "--ocr",
            "--ansi",
            "--png",
            "/tmp/grok-oss-screen-ocr.png",
            "--subagent",
            "l3-child",
        ])
        .expect("bus screen --ocr --png --ansi --subagent must parse together");
        let dump = format!("{parsed:?}");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Screen {
                        session,
                        ansi,
                        png,
                        subagent,
                        ocr,
                    },
                ..
            }) => {
                assert_eq!(session.as_deref(), Some("SESSION"));
                assert!(ansi, "expected --ansi");
                assert_eq!(
                    png.as_deref(),
                    Some(std::path::Path::new("/tmp/grok-oss-screen-ocr.png"))
                );
                assert_eq!(subagent.as_deref(), Some("l3-child"));
                assert!(ocr, "combined flags must keep ocr true");
                assert!(
                    dump.contains("ocr: true") || dump.contains("ocr:true"),
                    "combined flags must keep ocr true, got {dump}"
                );
            }
            other => panic!("expected BusCommand::Screen, got {other:?}"),
        }
    }

    #[test]
    fn bus_parses_format_and_verbosity_on_every_verb() {
        let verbs: &[(&str, &[&str])] = &[
            ("sessions", &[]),
            ("look", &["sess"]),
            ("screen", &["sess"]),
            ("connect", &["sess", "--client", "e2e"]),
            ("disconnect", &["sess"]),
            ("type", &["sess", "hello", "--client", "e2e"]),
            ("interject", &["sess", "hello", "--client", "e2e"]),
            ("queue", &["sess", "hello", "--client", "e2e"]),
            ("key", &["sess", "Enter", "--client", "e2e"]),
            ("touch", &["sess", "revise", "--client", "e2e"]),
            ("scroll", &["sess", "1", "--client", "e2e"]),
            ("expect", &["sess", "needle"]),
            ("wait", &["sess"]),
            ("plan", &["sess"]),
            ("resolve", &["sess"]),
            ("subagents", &["sess"]),
            ("transcript", &["sess"]),
            ("owns", &["sess", "src/lib.rs"]),
            ("score", &["sess"]),
            ("subscribe", &["sess"]),
            ("events-since", &["sess", "0"]),
            ("approve", &["sess", "--client", "e2e"]),
            ("deny", &["sess", "--client", "e2e"]),
            ("limits", &["sess"]),
            ("cancel", &["sess", "--client", "e2e"]),
            ("queue-list", &["sess"]),
            ("queue-cancel", &["sess", "1", "--client", "e2e"]),
            ("queue-edit", &["sess", "1", "hello", "--client", "e2e"]),
            ("queue-send-now", &["sess", "1", "--client", "e2e"]),
            ("queue-move", &["sess", "1", "2", "--client", "e2e"]),
            ("queue-clear", &["sess", "--client", "e2e"]),
            ("pause", &["sess", "on", "--client", "e2e"]),
            ("soft-stop", &["sess", "off", "--client", "e2e"]),
            ("controls", &["sess"]),
            ("press", &["sess", "pause.on", "--client", "e2e"]),
        ];
        for (verb, rest) in verbs {
            for flags in [
                ["--format", "json", "--verbosity", "quiet"],
                ["--format", "toon", "--verbosity", "full"],
            ] {
                let mut after_bus = vec!["grok-oss", "bus"];
                after_bus.extend_from_slice(&flags);
                after_bus.push(verb);
                after_bus.extend_from_slice(rest);
                let parsed = PagerArgs::try_parse_from(&after_bus).unwrap_or_else(|err| {
                    panic!("bus {verb} must parse format/verbosity before the verb {after_bus:?}: {err}")
                });
                match parsed.command.and_then(Command::into_bus_args) {
                    Some(BusArgs {
                        format,
                        verbosity,
                        command,
                    }) => {
                        assert_eq!(format.to_string(), flags[1], "format before {verb}");
                        assert_eq!(verbosity.to_string(), flags[3], "verbosity before {verb}");
                        let debug = format!("{command:?}").to_ascii_lowercase();
                        let token = verb.replace('-', "");
                        assert!(
                            debug.contains(&token),
                            "verb {verb} parsed, got {command:?}"
                        );
                    }
                    other => panic!("expected bus {verb}, got {other:?}"),
                }

                let mut after_verb = vec!["grok-oss", "bus", verb];
                after_verb.extend_from_slice(rest);
                after_verb.extend_from_slice(&flags);
                let parsed = PagerArgs::try_parse_from(&after_verb).unwrap_or_else(|err| {
                    panic!("bus {verb} must parse format/verbosity after the verb {after_verb:?}: {err}")
                });
                match parsed.command.and_then(Command::into_bus_args) {
                    Some(BusArgs {
                        format, verbosity, ..
                    }) => {
                        assert_eq!(format.to_string(), flags[1], "format after {verb}");
                        assert_eq!(verbosity.to_string(), flags[3], "verbosity after {verb}");
                    }
                    other => panic!("expected bus {verb}, got {other:?}"),
                }
            }
        }
        let parsed =
            PagerArgs::try_parse_from(["grok-oss", "bus", "look", "sess"]).expect("look defaults");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                format, verbosity, ..
            }) => {
                assert_eq!(format, BusOutputFormat::Toon);
                assert_eq!(verbosity, BusVerbosity::Normal);
            }
            other => panic!("expected bus look, got {other:?}"),
        }
    }

    #[test]
    fn bus_cancel_transcript_child_limits_and_stream_f_parse() {
        let cancel = PagerArgs::try_parse_from([
            "grok-oss", "bus", "cancel", "sess", "--client", "e2e", "--child", "l2-id",
        ])
        .expect("bus cancel --child must parse");
        match cancel.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Cancel {
                        session,
                        client,
                        child,
                    },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(client, "e2e");
                assert_eq!(child.as_deref(), Some("l2-id"));
            }
            other => panic!("expected bus cancel --child, got {other:?}"),
        }
        let cancel_l1 =
            PagerArgs::try_parse_from(["grok-oss", "bus", "cancel", "sess", "--client", "e2e"])
                .expect("bus cancel without --child must parse");
        match cancel_l1.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Cancel { child, .. },
                ..
            }) => {
                assert_eq!(child, None, "without --child, cancel stops the L1 turn");
            }
            other => panic!("expected bus cancel L1, got {other:?}"),
        }
        let transcript = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "transcript",
            "sess",
            "--child",
            "l2-id",
        ])
        .expect("bus transcript --child must parse");
        match transcript.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Transcript { session, child, .. },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(child.as_deref(), Some("l2-id"));
            }
            other => panic!("expected bus transcript --child, got {other:?}"),
        }
        let limits = PagerArgs::try_parse_from(["grok-oss", "bus", "limits", "sess", "--refresh"])
            .expect("bus limits --refresh must parse");
        match limits.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Limits { session, refresh },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert!(refresh);
            }
            other => panic!("expected bus limits, got {other:?}"),
        }
        let queue_list = PagerArgs::try_parse_from(["grok-oss", "bus", "queue-list", "sess"])
            .expect("bus queue-list must parse");
        match queue_list.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::QueueList { session },
                ..
            }) => assert_eq!(session, "sess"),
            other => panic!("expected bus queue-list, got {other:?}"),
        }
        let press = PagerArgs::try_parse_from([
            "grok-oss", "bus", "press", "sess", "pause.on", "--client", "e2e",
        ])
        .expect("bus press must parse");
        match press.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Press {
                        session,
                        id,
                        client,
                    },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(id, "pause.on");
                assert_eq!(client, "e2e");
            }
            other => panic!("expected bus press, got {other:?}"),
        }
    }

    #[test]
    fn bus_look_and_subagents_parse_depth() {
        let look_default = PagerArgs::try_parse_from(["grok-oss", "bus", "look", "sess"])
            .expect("look default depth");
        match look_default.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Look { depth, .. },
                ..
            }) => assert_eq!(depth, 0, "look default depth is 0"),
            other => panic!("expected look, got {other:?}"),
        }
        let look_two =
            PagerArgs::try_parse_from(["grok-oss", "bus", "look", "sess", "--depth", "2"])
                .expect("look --depth 2");
        match look_two.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Look { depth, .. },
                ..
            }) => assert_eq!(depth, 2),
            other => panic!("expected look, got {other:?}"),
        }
        let sub_default = PagerArgs::try_parse_from(["grok-oss", "bus", "subagents", "sess"])
            .expect("subagents default depth");
        match sub_default.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Subagents { depth, .. },
                ..
            }) => assert_eq!(depth, 2, "subagents default depth is 2"),
            other => panic!("expected subagents, got {other:?}"),
        }
        let sub_one =
            PagerArgs::try_parse_from(["grok-oss", "bus", "subagents", "sess", "--depth", "1"])
                .expect("subagents --depth 1");
        match sub_one.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Subagents { depth, .. },
                ..
            }) => assert_eq!(depth, 1),
            other => panic!("expected subagents, got {other:?}"),
        }
        for argv in [
            ["grok-oss", "bus", "wait", "sess", "--depth", "1"].as_slice(),
            ["grok-oss", "bus", "score", "sess", "--depth", "1"].as_slice(),
            [
                "grok-oss", "bus", "expect", "sess", "needle", "--depth", "1",
            ]
            .as_slice(),
        ] {
            PagerArgs::try_parse_from(argv).expect_err(&format!("{argv:?} must reject --depth"));
        }
    }

    #[test]
    fn bus_wait_parses_state_and_timeout_flags() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "wait",
            "sess",
            "--state",
            "idle",
            "--timeout",
            "5",
        ])
        .expect("bus wait --state idle --timeout 5 must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Wait { session, .. },
                ..
            }) => {
                assert_eq!(session, "sess");
            }
            other => panic!("expected bus wait, got {other:?}"),
        }
        let matches = bus_arg_matches(&[
            "grok-oss",
            "bus",
            "wait",
            "sess",
            "--state",
            "idle",
            "--timeout",
            "5",
        ]);
        let (verb, verb_matches) = bus_verb(&matches);
        assert_eq!(verb, "wait");
        assert_eq!(
            verb_matches.get_one::<String>("state").map(String::as_str),
            Some("idle"),
            "wait --state idle stores the look state token"
        );
        assert_eq!(
            verb_matches.get_one::<u64>("timeout").copied(),
            Some(5),
            "wait --timeout 5 stores seconds as u64"
        );

        let bare = bus_arg_matches(&["grok-oss", "bus", "wait", "sess"]);
        let (_, bare_matches) = bus_verb(&bare);
        assert_eq!(
            bare_matches.get_one::<String>("state"),
            None,
            "wait without --state has no state filter"
        );
        assert_eq!(
            bare_matches.get_one::<u64>("timeout"),
            None,
            "wait without --timeout keeps the 60 second default in run_wait"
        );
    }

    #[test]
    fn bus_plan_parses_session() {
        let matches = bus_arg_matches(&["grok-oss", "bus", "plan", "sess"]);
        let (verb, _) = bus_verb(&matches);
        assert_eq!(verb, "plan");
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "plan", "sess"])
            .expect("bus plan must parse");
        let command = match parsed.command.and_then(Command::into_bus_args) {
            Some(args) => args.command,
            other => panic!("expected bus plan, got {other:?}"),
        };
        assert!(
            format!("{command:?}").starts_with("Plan"),
            "expected Plan, got {command:?}"
        );
    }

    #[test]
    fn bus_type_parses_stdin_and_submit_flags() {
        let stdin_matches = bus_arg_matches(&[
            "grok-oss", "bus", "type", "sess", "--stdin", "--client", "e2e",
        ]);
        let (stdin_verb, stdin_verb_matches) = bus_verb(&stdin_matches);
        assert_eq!(stdin_verb, "type");
        assert!(
            stdin_verb_matches.get_flag("stdin"),
            "type --stdin must set the stdin flag"
        );

        let submit_matches = bus_arg_matches(&[
            "grok-oss", "bus", "type", "sess", "hello", "--submit", "--client", "e2e",
        ]);
        let (submit_verb, submit_verb_matches) = bus_verb(&submit_matches);
        assert_eq!(submit_verb, "type");
        assert!(
            submit_verb_matches.get_flag("submit"),
            "type --submit must set the submit flag"
        );

        let both_matches = bus_arg_matches(&[
            "grok-oss", "bus", "type", "sess", "--stdin", "--submit", "--client", "e2e",
        ]);
        let (both_verb, both_verb_matches) = bus_verb(&both_matches);
        assert_eq!(both_verb, "type");
        assert!(
            both_verb_matches.get_flag("stdin") && both_verb_matches.get_flag("submit"),
            "type --stdin --submit must set both flags"
        );

        let parsed = PagerArgs::try_parse_from([
            "grok-oss", "bus", "type", "sess", "--stdin", "--submit", "--client", "e2e",
        ])
        .expect("type --stdin --submit must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Type {
                        session,
                        client,
                        allow_concurrent_workspace,
                        ..
                    },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(client, "e2e");
                assert!(
                    !allow_concurrent_workspace,
                    "type without --allow-concurrent-workspace keeps the flag false"
                );
            }
            other => panic!("expected bus type, got {other:?}"),
        }

        let concurrent_matches = bus_arg_matches(&[
            "grok-oss",
            "bus",
            "type",
            "sess",
            "hello",
            "--submit",
            "--allow-concurrent-workspace",
            "--client",
            "e2e",
        ]);
        let (concurrent_verb, concurrent_verb_matches) = bus_verb(&concurrent_matches);
        assert_eq!(concurrent_verb, "type");
        assert!(
            concurrent_verb_matches.get_flag("allow_concurrent_workspace"),
            "type --allow-concurrent-workspace must set the clap flag"
        );
        let concurrent = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "type",
            "sess",
            "hello",
            "--submit",
            "--allow-concurrent-workspace",
            "--client",
            "e2e",
        ])
        .expect("type --allow-concurrent-workspace must parse");
        match concurrent.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Type {
                        allow_concurrent_workspace,
                        submit,
                        ..
                    },
                ..
            }) => {
                assert!(submit, "type --submit stays set with the workspace flag");
                assert!(
                    allow_concurrent_workspace,
                    "type --allow-concurrent-workspace sets BusCommand::Type"
                );
            }
            other => panic!("expected bus type with workspace flag, got {other:?}"),
        }
    }

    /// #312 and #314: `bus quit` parses, and the help names the quit keys,
    /// the session_exiting reply, and the plan_review_open refusal.
    #[test]
    fn bus_quit_parses_and_help_names_quit_keys_and_plan_review_open() {
        let parsed =
            PagerArgs::try_parse_from(["grok-oss", "bus", "quit", "sess", "--client", "e2e"])
                .expect("bus quit must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Quit {
                        session,
                        client,
                        all_tabs,
                    },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(client, "e2e");
                assert!(!all_tabs, "bare bus quit must not set --all-tabs");
            }
            other => panic!("expected bus quit, got {other:?}"),
        }
        let quit_help = bus_verb_long_help("quit");
        assert!(
            quit_help.contains("tab_closed") && quit_help.contains("session_exiting"),
            "bus quit --help must name tab_closed and session_exiting, got {quit_help}"
        );
        let key_help = bus_verb_long_help("key");
        for key in ["ctrl+c", "ctrl+shift+c", "ctrl+q"] {
            assert!(
                key_help.contains(key),
                "bus key --help must name the quit key {key}, got {key_help}"
            );
        }
        let type_help = bus_verb_long_help("type");
        assert!(
            type_help.contains("plan_review_open")
                && type_help.contains("touch")
                && type_help.contains("slash_blocked_over_bus"),
            "bus type --help must document plan_review_open, slash_blocked_over_bus, and bus touch, got {type_help}"
        );
        let bus_help = {
            use clap::CommandFactory;
            let mut cmd = PagerArgs::command();
            let bus = cmd.find_subcommand_mut("bus").expect("bus");
            let mut help = Vec::new();
            bus.write_long_help(&mut help).expect("bus --help");
            String::from_utf8(help).expect("utf8 help")
        };
        assert!(
            bus_help.contains("quit")
                && bus_help.contains("plan_review_open")
                && bus_help.contains("tab_closed")
                && bus_help.contains("session_exiting")
                && bus_help.contains("slash_blocked_over_bus"),
            "bus --help must list quit and document tab_closed, session_exiting, slash_blocked_over_bus, and plan_review_open, got {bus_help}"
        );
    }

    #[test]
    fn bus_quit_parses_all_tabs_flag() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "quit",
            "sess",
            "--client",
            "e2e",
            "--all-tabs",
        ])
        .expect("bus quit --all-tabs must parse");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Quit {
                        session,
                        client,
                        all_tabs,
                    },
                ..
            }) => {
                assert_eq!(session, "sess");
                assert_eq!(client, "e2e");
                assert!(all_tabs, "quit --all-tabs must set all_tabs");
            }
            other => panic!("expected bus quit --all-tabs, got {other:?}"),
        }
        let bare =
            PagerArgs::try_parse_from(["grok-oss", "bus", "quit", "sess", "--client", "e2e"])
                .expect("bus quit without --all-tabs must parse");
        match bare.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Quit { all_tabs, .. },
                ..
            }) => {
                assert!(
                    !all_tabs,
                    "quit without --all-tabs must leave all_tabs false"
                );
            }
            other => panic!("expected bus quit, got {other:?}"),
        }
        let flag_before_client = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "quit",
            "sess",
            "--all-tabs",
            "--client",
            "e2e",
        ])
        .expect("bus quit --all-tabs before --client must parse");
        match flag_before_client.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Quit { all_tabs, .. },
                ..
            }) => {
                assert!(
                    all_tabs,
                    "quit --all-tabs before --client must set all_tabs"
                );
            }
            other => panic!("expected bus quit --all-tabs, got {other:?}"),
        }
        let matches = bus_arg_matches(&[
            "grok-oss",
            "bus",
            "quit",
            "sess",
            "--client",
            "e2e",
            "--all-tabs",
        ]);
        let (verb, verb_matches) = bus_verb(&matches);
        assert_eq!(verb, "quit");
        assert!(
            verb_matches.get_flag("all_tabs"),
            "quit --all-tabs must set the all_tabs flag"
        );
        let quit_help = bus_verb_long_help("quit");
        assert!(
            quit_help.contains("--all-tabs")
                && quit_help.contains("tab_closed")
                && quit_help.contains("session_exiting"),
            "bus quit --help must document --all-tabs, tab_closed, and session_exiting, got {quit_help}"
        );
    }

    #[test]
    fn bus_interject_queue_wait_plan_and_type_help() {
        for verb in ["interject", "queue", "wait", "plan"] {
            let help = bus_verb_long_help(verb);
            assert!(
                help.to_lowercase().contains(verb),
                "bus {verb} --help must mention {verb}, got {help}"
            );
        }
        let type_help = bus_verb_long_help("type");
        assert!(
            type_help.contains("--stdin"),
            "bus type --help must document --stdin, got {type_help}"
        );
        assert!(
            type_help.contains("--submit"),
            "bus type --help must document --submit, got {type_help}"
        );
        let interject_help = bus_verb_long_help("interject");
        assert!(
            interject_help.contains("--client"),
            "bus interject --help must document --client, got {interject_help}"
        );
        let queue_help = bus_verb_long_help("queue");
        assert!(
            queue_help.contains("--client"),
            "bus queue --help must document --client, got {queue_help}"
        );
    }

    #[test]
    fn bus_connect_help_does_not_say_connecting_is_the_arm() {
        let help = bus_verb_long_help("connect");
        assert!(
            !help.contains("Connecting is the arm"),
            "bus connect --help must not say Connecting is the arm, got {help}"
        );
    }

    #[test]
    fn refused_list_reaches_login_through_caller_without_login_depending_on_shell() {
        let dir = tempfile::tempdir().expect("temp grok home");
        let grok_home = dir.path();
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nrefused_sign_in_emails = [\"user@example.com\"]\n",
        )
        .expect("write config.toml");

        let refused = refused_sign_in_emails_from_bus(grok_home);
        assert!(
            xai_grok_login::email_is_refused("user@example.com", &refused),
            "bus list from the pager caller must refuse the listed example.com address"
        );
        assert!(
            !xai_grok_login::email_is_refused("other@example.com", &refused),
            "unlisted example.com is not refused"
        );

        let listed = xai_grok_login::GrokAuth {
            email: Some("user@example.com".into()),
            user_id: "listed-user".into(),
            key: "test-session-token".into(),
            ..xai_grok_login::GrokAuth::default()
        };
        assert!(
            xai_grok_login::flow::refuse_completed_login(&listed, &refused).is_err(),
            "ordinary login must refuse the listed address"
        );
        let pool_err = store_pool_login(grok_home, &listed, &refused)
            .expect_err("pool login must refuse the listed address");
        assert!(
            matches!(pool_err, xai_grok_login::PoolError::Refused),
            "pool add must be PoolError::Refused, got {pool_err:?}"
        );

        let empty_home = tempfile::tempdir().expect("empty config home");
        let empty = refused_sign_in_emails_from_bus(empty_home.path());
        assert!(empty.is_empty(), "missing list refuses nothing");
        xai_grok_login::flow::refuse_completed_login(&listed, &empty)
            .expect("empty list must not refuse ordinary login");

        let parsed = PagerArgs::try_parse_from(["grok-oss", "login", "--pool"])
            .expect("login --pool must parse");
        match parsed.command {
            Some(Command::Login(login)) => {
                assert!(login.pool, "login --pool must set pool");
            }
            other => panic!("expected Login, got {other:?}"),
        }

        let parsed = PagerArgs::try_parse_from(["grok-oss", "pool", "add-current-login"])
            .expect("pool add-current-login must parse");
        match parsed.command {
            Some(Command::Pool(args)) => {
                assert!(
                    matches!(
                        args.command,
                        crate::app::pool_cmd::PoolCommand::AddCurrentLogin
                    ),
                    "pool add-current-login must select AddCurrentLogin"
                );
            }
            other => panic!("expected Pool, got {other:?}"),
        }

        let login_cargo =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../xai-grok-login/Cargo.toml");
        let cargo = std::fs::read_to_string(&login_cargo).expect("read login Cargo.toml");
        let has_shell_package = cargo.lines().any(|line| {
            let t = line.trim();
            t.starts_with("xai-grok-shell =") || t == "[dependencies.xai-grok-shell]"
        });
        assert!(
            !has_shell_package,
            "xai-grok-login must not depend on the xai-grok-shell package"
        );
    }

    #[test]
    fn refused_email_list_comes_from_config_and_empty_list_refuses_nothing() {
        use xai_grok_shell::session_bus::config::{load_bus_config, parse_bus_config};

        let dir = tempfile::tempdir().expect("temp grok home");
        std::fs::write(
            dir.path().join("config.toml"),
            "[bus]\nrefused_sign_in_emails = [\"user@example.com\"]\n",
        )
        .expect("write config.toml");
        let loaded = load_bus_config(dir.path());
        assert!(
            xai_grok_login::email_is_refused("user@example.com", &loaded.refused_sign_in_emails),
            "config.toml list must refuse the listed example.com address"
        );
        assert!(
            !xai_grok_login::email_is_refused("other@example.com", &loaded.refused_sign_in_emails),
            "unlisted example.com is not refused"
        );

        let missing_home = tempfile::tempdir().expect("missing config home");
        let missing = load_bus_config(missing_home.path());
        assert!(
            missing.refused_sign_in_emails.is_empty(),
            "missing config.toml refuses nothing"
        );
        assert!(
            !xai_grok_login::email_is_refused("user@example.com", &missing.refused_sign_in_emails),
            "missing list refuses nothing"
        );

        let empty_parsed = parse_bus_config("");
        assert!(empty_parsed.refused_sign_in_emails.is_empty());
        assert!(
            !xai_grok_login::email_is_refused(
                "user@example.com",
                &empty_parsed.refused_sign_in_emails
            ),
            "empty parse refuses nothing"
        );
        let empty_arr = parse_bus_config("[bus]\nrefused_sign_in_emails = []\n");
        assert!(empty_arr.refused_sign_in_emails.is_empty());
        assert!(
            !xai_grok_login::email_is_refused(
                "user@example.com",
                &empty_arr.refused_sign_in_emails
            ),
            "empty array refuses nothing"
        );
    }
}

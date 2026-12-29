//! In-app how-to documentation data (embedded markdown).
//!
//! Single source of truth: two static arrays (`USER_GUIDE`, `REFERENCE_DOCS`) hold every doc.
//! All lookups are zero-allocation; `DocEntry` exists only for backward compatibility with the TUI doc picker.

/// A compile-time document entry. All fields are `&'static str`.
#[derive(Debug)]
pub struct Doc {
    pub filename: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub content: &'static str,
}

/// Owned variant for the TUI doc picker (backward compat).
#[derive(Debug, Clone)]
pub struct DocEntry {
    pub title: String,
    pub description: String,
    /// Embedded markdown content.
    pub content: &'static str,
}

impl From<&Doc> for DocEntry {
    fn from(d: &Doc) -> Self {
        Self {
            title: d.title.into(),
            description: d.description.into(),
            content: d.content,
        }
    }
}

// ── Static doc tables ────────────────────────────────────────────────────────

macro_rules! guide {
    ($file:literal, $title:literal, $desc:literal) => {
        Doc {
            filename: $file,
            title: $title,
            description: $desc,
            content: include_str!(concat!("../docs/user-guide/", $file)),
        }
    };
}

pub static USER_GUIDE: &[Doc] = &[
    guide!(
        "01-getting-started.md",
        "Getting Started",
        "Installation, first launch, and basic interaction"
    ),
    guide!(
        "02-authentication.md",
        "Authentication",
        "Browser login, API keys, OIDC, external auth providers"
    ),
    guide!(
        "03-keyboard-shortcuts.md",
        "Keyboard Shortcuts",
        "Complete reference for all TUI key bindings"
    ),
    guide!(
        "04-slash-commands.md",
        "Slash Commands",
        "All / commands, including goals, research, and workflow management"
    ),
    guide!(
        "05-configuration.md",
        "Configuration",
        "config.toml, pager.toml, environment variables, file locations"
    ),
    guide!(
        "06-theming.md",
        "Theming and Appearance",
        "Themes, color support, pager.toml customization"
    ),
    guide!(
        "07-mcp-servers.md",
        "MCP Servers",
        "Setting up external tool integrations via MCP"
    ),
    guide!(
        "08-skills.md",
        "Skills",
        "Creating and using reusable prompt packages"
    ),
    guide!(
        "09-plugins.md",
        "Plugins and Marketplace",
        "Installing, managing, and creating plugin packages"
    ),
    guide!(
        "10-hooks.md",
        "Hooks",
        "Project lifecycle scripts for pre/post tool-use events"
    ),
    guide!(
        "11-custom-models.md",
        "Custom Models",
        "BYOK, Ollama, OpenAI-compatible endpoints"
    ),
    guide!(
        "12-project-rules.md",
        "Project Rules (AGENTS.md)",
        "Per-directory instructions and precedence rules"
    ),
    guide!(
        "13-memory.md",
        "Memory",
        "Cross-session knowledge persistence and search"
    ),
    guide!(
        "14-headless-mode.md",
        "Headless Mode and Scripting",
        "Non-interactive CLI for automation and CI/CD"
    ),
    guide!(
        "15-agent-mode.md",
        "Agent Mode and IDE Integration",
        "ACP stdio transport, WebSocket relay, SDK integration"
    ),
    guide!(
        "16-subagents.md",
        "Subagents and Personas",
        "Spawning parallel child agents with specialized roles"
    ),
    guide!(
        "17-sessions.md",
        "Session Management",
        "Save, load, resume, rewind, and compact sessions"
    ),
    guide!(
        "18-sandbox.md",
        "Sandbox Mode",
        "OS-level filesystem and network isolation"
    ),
    guide!(
        "19-plan-mode.md",
        "Plan Mode",
        "Structured planning with approval dialogs"
    ),
    guide!(
        "20-background-tasks.md",
        "Background Tasks and Monitoring",
        "Background commands, /loop, monitor, scheduler"
    ),
    guide!(
        "21-terminal-support.md",
        "Terminal Support and Troubleshooting",
        "tmux, Byobu, Zellij, SSH, truecolor, clipboard, and diagnostics"
    ),
    guide!(
        "22-permissions-and-safety.md",
        "Permissions and Safety",
        "Modes, authorization order, allow/ask/deny rules, matching, and hooks"
    ),
    guide!(
        "23-dashboard.md",
        "Agent Dashboard",
        "Live multi-session roster: peek, dispatch, pin, stop, and search"
    ),
    guide!(
        "24-monitoring-usage.md",
        "Monitoring Usage (External OpenTelemetry)",
        "Export usage metrics to a customer OpenTelemetry collector"
    ),
    guide!(
        "25-status-line.md",
        "Status Line",
        "A bottom row of live session context, or the output of your own script"
    ),
    guide!(
        "26-config-reference.md",
        "Configuration Reference",
        "Field list for config.toml, managed_config.toml, and requirements.toml"
    ),
    // Direct include_str! so gazelle can put this file in compile_data.
    // `guide!` hides the path inside concat!($file) and gazelle cannot see it.
    Doc {
        filename: "27-grok-clone.md",
        title: "grok clone",
        description: "Depth-1 Grove clone, --full-history, and safe deepen/switch commands",
        content: include_str!("../docs/user-guide/27-grok-clone.md"),
    },
    // Direct include_str! so gazelle can put this file in compile_data.
    Doc {
        filename: "28-session-bus.md",
        title: "Session Bus TOON command reference",
        description: "grok-oss bus verbs, TOON replies, error codes, and Connect an elephant",
        content: include_str!("../docs/user-guide/28-session-bus.md"),
    },
];

/// Non-user-guide reference docs. Bundled via `include_str!` so they are available at runtime without a docs path.
static REFERENCE_DOCS: &[Doc] = &[
    Doc {
        filename: "hooks-and-plugins.md",
        title: "Hooks & Plugins Guide",
        description: "Using hooks, plugins, and marketplace",
        content: include_str!("../docs/hooks-and-plugins.md"),
    },
    Doc {
        filename: "custom-hooks.md",
        title: "Creating Custom Hooks",
        description: "Writing your own hooks and matchers",
        content: include_str!("../docs/custom-hooks.md"),
    },
];

// ── Public API ───────────────────────────────────────────────────────────────

/// Find a doc by title (case-insensitive). Returns the static entry.
pub fn find_doc(title: &str) -> Option<&'static Doc> {
    USER_GUIDE
        .iter()
        .chain(REFERENCE_DOCS.iter())
        .find(|d| d.title.eq_ignore_ascii_case(title))
}

/// All doc titles, zero allocation.
pub fn all_titles() -> impl Iterator<Item = &'static str> {
    USER_GUIDE
        .iter()
        .chain(REFERENCE_DOCS.iter())
        .map(|d| d.title)
}

/// Returns the content of a how-to document by exact title match (case-insensitive).
pub fn get_howto_doc(title: &str) -> Option<&'static str> {
    find_doc(title).map(|d| d.content)
}

/// Returns a list of available how-to titles for the model to choose from.
pub fn list_howto_titles() -> Vec<String> {
    all_titles().map(String::from).collect()
}

/// Returns all docs as owned `DocEntry` values for the TUI doc picker.
pub fn default_howto_entries() -> Vec<DocEntry> {
    USER_GUIDE
        .iter()
        .chain(REFERENCE_DOCS.iter())
        .map(DocEntry::from)
        .collect()
}

/// Extract user-guide docs to `<grok_home>/docs/user-guide/` when this process
/// is the interactive TUI or Dashboard. Subcommands must not rewrite that tree.
pub fn extract_user_guide_docs_for_command(
    grok_home: &std::path::Path,
    command: Option<&crate::app::cli::Command>,
) {
    if crate::app::cli::should_extract_user_guide_docs(command) {
        extract_user_guide_docs(grok_home);
    }
}

/// Extract user-guide docs to `<grok_home>/docs/user-guide/`.
///
/// Called from the pager binary startup so the model can read them from disk.
pub fn extract_user_guide_docs(grok_home: &std::path::Path) {
    let docs_dir = grok_home.join("docs").join("user-guide");
    if let Err(e) = std::fs::create_dir_all(&docs_dir) {
        tracing::warn!(error = %e, "Failed to create user-guide docs directory");
        return;
    }
    for doc in USER_GUIDE {
        if let Err(e) = std::fs::write(docs_dir.join(doc.filename), doc.content) {
            tracing::debug!(error = %e, filename = doc.filename, "Failed to extract user-guide doc");
        }
    }
    // Clean up stale managed docs (files removed from USER_GUIDE since last run).
    // Only remove files matching the managed naming pattern (NN-*.md).
    if let Ok(entries) = std::fs::read_dir(&docs_dir) {
        let valid: std::collections::HashSet<&str> =
            USER_GUIDE.iter().map(|d| d.filename).collect();
        for dir_entry in entries.flatten() {
            if let Some(name) = dir_entry.file_name().to_str() {
                let bytes = name.as_bytes();
                let is_managed = name.len() > 3
                    && bytes.first().is_some_and(|b| b.is_ascii_digit())
                    && bytes.get(1).is_some_and(|b| b.is_ascii_digit())
                    && bytes.get(2) == Some(&b'-')
                    && name.ends_with(".md");
                if is_managed
                    && !valid.contains(name)
                    && let Err(e) = std::fs::remove_file(dir_entry.path())
                {
                    tracing::debug!(error = %e, filename = name, "Failed to remove stale user-guide doc");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_guide_entries_are_valid() {
        for doc in USER_GUIDE {
            assert!(!doc.content.is_empty(), "Doc {} is empty", doc.filename);
            assert!(
                !doc.title.is_empty(),
                "Doc {} has empty title",
                doc.filename
            );
            assert!(
                !doc.description.is_empty(),
                "Doc {} has empty description",
                doc.filename
            );
            assert!(
                doc.content.starts_with('#'),
                "Doc {} should start with a markdown header",
                doc.filename
            );
        }
    }

    #[test]
    fn user_guide_entries_have_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for doc in USER_GUIDE {
            assert!(
                seen.insert(doc.filename),
                "Duplicate doc in list: {}",
                doc.filename
            );
        }
    }

    #[test]
    fn default_howto_entries_includes_all_user_guide_docs() {
        let entries = default_howto_entries();
        assert_eq!(entries.len(), USER_GUIDE.len() + REFERENCE_DOCS.len());
        for (i, (entry, doc)) in entries.iter().zip(USER_GUIDE.iter()).enumerate() {
            assert_eq!(entry.title, doc.title, "Entry {} title mismatch", i);
        }
    }

    #[test]
    fn find_doc_is_case_insensitive() {
        let doc = find_doc("getting started").expect("should find Getting Started");
        assert_eq!(doc.title, "Getting Started");
        assert!(find_doc("nonexistent guide").is_none());
    }

    #[test]
    fn all_titles_covers_both_tables() {
        let titles: Vec<_> = all_titles().collect();
        assert_eq!(titles.len(), USER_GUIDE.len() + REFERENCE_DOCS.len());
    }

    #[test]
    fn get_howto_doc_delegates_to_find_doc() {
        assert!(get_howto_doc("Getting Started").is_some());
        assert!(get_howto_doc("Hooks & Plugins Guide").is_some());
        assert!(get_howto_doc("no such doc").is_none());
    }

    #[test]
    fn list_howto_titles_returns_all() {
        let titles = list_howto_titles();
        assert_eq!(titles.len(), USER_GUIDE.len() + REFERENCE_DOCS.len());
    }

    #[test]
    fn extract_writes_docs_and_cleans_stale() {
        let tmp = tempfile::tempdir().unwrap();
        let docs_dir = tmp.path().join("docs").join("user-guide");

        std::fs::create_dir_all(&docs_dir).unwrap();
        std::fs::write(docs_dir.join("99-removed.md"), "stale").unwrap();
        std::fs::write(docs_dir.join("notes.md"), "user notes").unwrap();

        extract_user_guide_docs(tmp.path());

        for doc in USER_GUIDE {
            let path = docs_dir.join(doc.filename);
            assert!(path.exists(), "Expected doc {} to exist", doc.filename);
            let got = std::fs::read_to_string(&path).unwrap();
            assert_eq!(got, doc.content, "Content mismatch for {}", doc.filename);
        }
        assert!(
            !docs_dir.join("99-removed.md").exists(),
            "Stale doc should be cleaned up"
        );
        assert!(
            docs_dir.join("notes.md").exists(),
            "User file should not be deleted"
        );
    }

    fn managed_guide_files(home: &std::path::Path) -> Vec<String> {
        let dir = home.join("docs").join("user-guide");
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let bytes = name.as_bytes();
                let is_managed = name.len() > 3
                    && bytes.first().is_some_and(|b| b.is_ascii_digit())
                    && bytes.get(1).is_some_and(|b| b.is_ascii_digit())
                    && bytes.get(2) == Some(&b'-')
                    && name.ends_with(".md");
                is_managed.then_some(name)
            })
            .collect();
        names.sort();
        names
    }

    /// Subcommands must not rewrite `NN-*.md` under a grok home.
    /// Interactive TUI and Dashboard still extract.
    #[test]
    fn extract_user_guide_docs_is_skipped_for_running_subcommand() {
        use crate::app::cli::{Command, PagerArgs};
        use clap::Parser;

        fn command_of(argv: &[&str]) -> Option<Command> {
            PagerArgs::try_parse_from(argv)
                .unwrap_or_else(|e| panic!("{argv:?} must parse: {e}"))
                .command
        }

        let running_home = tempfile::tempdir().unwrap();
        extract_user_guide_docs_for_command(
            running_home.path(),
            command_of(&["grok-oss", "running"]).as_ref(),
        );
        assert!(
            managed_guide_files(running_home.path()).is_empty(),
            "Command::Running must not write NN-*.md under the grok home"
        );

        let limits_home = tempfile::tempdir().unwrap();
        extract_user_guide_docs_for_command(
            limits_home.path(),
            command_of(&["grok-oss", "limits"]).as_ref(),
        );
        assert!(
            managed_guide_files(limits_home.path()).is_empty(),
            "Command::Limits must not write NN-*.md under the grok home"
        );

        let sessions_home = tempfile::tempdir().unwrap();
        extract_user_guide_docs_for_command(
            sessions_home.path(),
            command_of(&["grok-oss", "sessions", "list"]).as_ref(),
        );
        assert!(
            managed_guide_files(sessions_home.path()).is_empty(),
            "Command::Sessions must not write NN-*.md under the grok home"
        );

        let tui_home = tempfile::tempdir().unwrap();
        extract_user_guide_docs_for_command(tui_home.path(), command_of(&["grok-oss"]).as_ref());
        assert!(
            managed_guide_files(tui_home.path())
                .iter()
                .any(|name| name == "17-sessions.md"),
            "interactive TUI must extract user-guide docs"
        );

        let dashboard_home = tempfile::tempdir().unwrap();
        extract_user_guide_docs_for_command(
            dashboard_home.path(),
            command_of(&["grok-oss", "dashboard"]).as_ref(),
        );
        assert!(
            managed_guide_files(dashboard_home.path())
                .iter()
                .any(|name| name == "17-sessions.md"),
            "Dashboard must extract user-guide docs"
        );
    }

    /// Live look and act verbs go over the Session Bus.
    #[test]
    fn user_guide_sessions_eyes_does_not_say_first_verb_starts_a_pty_and_does_not_attach() {
        let sessions = USER_GUIDE
            .iter()
            .find(|d| d.filename == "17-sessions.md")
            .expect("17-sessions.md is embedded");
        let content = sessions.content;
        assert!(
            !content.contains("The first verb starts a pseudoterminal")
                && !content.contains("The first verb starts a PTY"),
            "17-sessions.md must not say the first verb starts a PTY"
        );
        assert!(
            !content.contains("do not attach to a grok-oss window that is already open")
                && !content.contains("does not attach to an already-open window")
                && !content.contains(
                    "The session does not attach to the window the Operator already has open"
                ),
            "17-sessions.md must not say eyes does not attach"
        );
        assert!(
            !content.contains("grok-oss eyes touch approve"),
            "17-sessions.md must not list grok-oss eyes touch approve"
        );
        assert!(
            content.contains("Session Bus"),
            "17-sessions.md must say live look and act verbs go over the Session Bus"
        );
        assert!(
            content.contains("type and key do not reach the TUI except composer text"),
            "17-sessions.md must say type/key do not reach the TUI except composer text"
        );
        assert!(
            content.contains("touch revise")
                && content.contains("touch comment")
                && content.contains("touch exit"),
            "17-sessions.md touch list must be revise, comment, exit"
        );
    }

    /// Grok OSS Named contract: after included SuperGrok period limits are full, dual-auth
    /// hop is shipped (SuperGrok dollar credits, then console failover). The
    /// embedded user-guide must not say that hop is unshipped. This diverges from
    /// upstream xAI because FORK.md land class 5 and the catalog user-guide fork pins.
    #[test]
    fn user_guide_does_not_claim_automatic_host_hop_is_unshipped() {
        for doc in USER_GUIDE {
            let claims_unshipped = doc.content.contains("not a shipped automatic hop")
                || doc.content.contains("**not** a shipped automatic hop")
                || doc.content.contains("is **not** shipped on this restack")
                || (doc.content.contains("Automatic hop")
                    && doc.content.contains("**not** shipped"))
                || (doc.content.contains("Automatic host hop")
                    && doc.content.contains("**not** shipped"));
            assert!(
                !claims_unshipped,
                "{} still claims automatic host hop after included SuperGrok period limits are full is unshipped",
                doc.filename
            );
        }

        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        for (name, content) in [
            ("02-authentication.md", auth.content),
            ("04-slash-commands.md", slash.content),
        ] {
            assert!(
                content.contains("while included SuperGrok period limits still have room")
                    || content.contains("While included SuperGrok period limits still have room"),
                "{name} must say stay on SuperGrok while included SuperGrok period limits have room"
            );
            assert!(
                content.contains("After those included SuperGrok period limits are full"),
                "{name} must describe hop after included SuperGrok period limits are full"
            );
            assert!(
                content.contains("SuperGrok dollar credits") && content.contains("console"),
                "{name} must name SuperGrok dollar credits then console failover"
            );
            assert!(
                !content.contains("free SuperGrok"),
                "{name} must not call SuperGrok free"
            );
        }
    }

    /// Grok OSS Named contract: user-guide spend-order sentences match source
    /// (personal SuperGrok paying JWT first, Team JWT omitted while personal
    /// exists, combined remaining, one fetcher). This diverges from upstream xAI
    /// because FORK.md and catalog class 5 name those three meters and that order.
    #[test]
    fn user_guide_names_token_economy_spend_order() {
        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        for (name, content) in [
            ("02-authentication.md", auth.content),
            ("04-slash-commands.md", slash.content),
        ] {
            assert!(
                content.contains(
                    "spend included SuperGrok period limits on a stored personal SuperGrok login first"
                ),
                "{name} must spend personal included SuperGrok period limits first"
            );
            assert!(
                content.contains("A Team / Business SuperGrok JWT is not the paying source"),
                "{name} must say a Team / Business SuperGrok JWT is not the paying source while a personal login exists"
            );
            assert!(
                content.contains("SuperGrok dollar credits that never expire"),
                "{name} must name SuperGrok dollar credits that never expire"
            );
            assert!(
                content.contains("console team prepaid / console API credits"),
                "{name} must put console team prepaid / console API credits last"
            );
            assert!(
                content.contains(
                    "Remaining included SuperGrok period limits across distinct stored plans are added together"
                ),
                "{name} must say remaining included SuperGrok period limits are added together"
            );
            assert!(
                content.contains("That sum is the real remaining included quota"),
                "{name} must say the sum is the real remaining included quota"
            );
            assert!(
                content.contains("unified pool") && content.contains("counts once"),
                "{name} must say a unified pool counts once"
            );
            assert!(
                content.contains("Only one `grok-oss` process fetches"),
                "{name} must say only one grok-oss process fetches billing and limits"
            );
            assert!(
                content.contains("snapshot under `$GROK_HOME`"),
                "{name} must say other live TUIs read a snapshot under $GROK_HOME"
            );
            assert!(
                content.contains("limits_snapshot.json")
                    && content.contains("HonorTtl")
                    && content.contains("once an hour"),
                "{name} must say automatic HonorTtl is at most once an hour on limits_snapshot.json"
            );
            assert!(
                content.contains("not leftover business credits"),
                "{name} must say grok-oss uses personal SuperGrok, not leftover business credits, when personal included SuperGrok period limits have room again"
            );
            assert!(
                content.contains("There is no extra daemon"),
                "{name} must say there is no extra daemon"
            );
            assert!(
                content.contains("Rebuild SIGUSR1 is not this"),
                "{name} must say rebuild SIGUSR1 is not the limits snapshot"
            );
            assert!(
                content.contains("second `grok-oss login` that stores the Team principal"),
                "{name} must say a second SuperGrok plan needs a second grok-oss login"
            );
            assert!(
                content.contains("grok.com's account switcher is a different product"),
                "{name} must say grok.com's account switcher is a different product"
            );
            assert!(
                !content.contains("free SuperGrok"),
                "{name} must not call SuperGrok free"
            );
        }
    }

    /// Grok OSS contract B: user-guide screenshots of the compact bar must not paint
    /// the long string `included SuperGrok period limits`. Short human chrome
    /// is `SuperGrok period · N%`. SuperGrok is paid. grok-oss limits is not
    /// xAI billing truth. This diverges from upstream xAI because FORK.md class 4
    /// and catalog class 5b pin compact included SuperGrok period limits chrome.
    #[test]
    fn user_guide_compact_chip_must_not_paint_included_supergrok_period_limits() {
        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        assert!(
            auth.content.contains("`SuperGrok period · N%`"),
            "02-authentication.md must screenshot SuperGrok period · N% on the compact bar"
        );
        assert!(
            !auth
                .content
                .contains("`included SuperGrok period limits · N%`"),
            "02-authentication.md must not screenshot included SuperGrok period limits as the compact chip"
        );
        assert!(
            !auth.content.contains("free SuperGrok"),
            "02-authentication.md must not call SuperGrok free"
        );
    }

    /// Grok OSS Named contract: `/limits` user-guide keeps fail-open plus named
    /// commands. grok-oss limits is a client printout, not xAI billing truth.
    /// This diverges from upstream xAI because FORK.md and the catalog fail-open
    /// extra pin stay-supergrok, use-console, and named meter commands.
    #[test]
    fn user_guide_limits_names_fail_open_and_named_commands() {
        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        for (name, content) in [
            ("02-authentication.md", auth.content),
            ("04-slash-commands.md", slash.content),
        ] {
            assert!(
                content.contains("stay-supergrok"),
                "{name} must name stay-supergrok"
            );
            assert!(
                content.contains("use-console"),
                "{name} must name use-console"
            );
            assert!(
                content.contains("use-personal"),
                "{name} must name use-personal"
            );
            assert!(
                content.contains("use-business"),
                "{name} must name use-business"
            );
            assert!(
                content.contains("supergrok_identity"),
                "{name} must name the limits_pins.json field supergrok_identity"
            );
            assert!(
                content.contains("limits_pins.json"),
                "{name} must name the limits_pins.json sidecar"
            );
            assert!(
                content.contains("not xAI billing truth"),
                "{name} must say grok-oss limits is not xAI billing truth"
            );
            assert!(
                content.contains("must not mark SuperGrok used up"),
                "{name} must say a client 100% / remaining 0 / $0 printout must not mark SuperGrok used up"
            );
            assert!(
                !content.contains("free SuperGrok"),
                "{name} must not call SuperGrok free"
            );
        }
        assert!(
            slash.content.contains("meter included")
                && slash.content.contains("dollar-credits")
                && slash.content.contains("refresh")
                && slash.content.contains("--help")
                && slash.content.contains("--use-credits"),
            "04-slash-commands.md must name meter included|dollar-credits|console|combined, refresh, --help, and --use-credits"
        );
        assert!(
            slash.content.contains("preferred_method") && slash.content.contains("api_key"),
            "04-slash-commands.md must say stock preferred_method = api_key still pins console"
        );
        assert!(
            slash.content.contains("does not require console credits"),
            "04-slash-commands.md must say hop-back does not require console credits"
        );
        let auth_lower = auth.content.to_ascii_lowercase();
        assert!(
            auth_lower.contains("fetches the console.x.ai billing credits card")
                && auth_lower.contains("prepaidcredits")
                && auth_lower.contains("prepaidcreditsused")
                && auth_lower.contains("postpaid/invoice/preview"),
            "02-authentication.md must say grok-oss fetches GetAmountToPay remaining"
        );
        assert!(
            auth_lower.contains("total.val")
                && auth_lower.contains("prepaidbalance.val")
                && auth_lower.contains("does not hop sampling from this card"),
            "02-authentication.md must keep total.val / prepaidBalance.val distinct and not hop from the card"
        );
        assert!(
            !auth_lower.contains("does not fetch the console.x.ai billing credits card"),
            "02-authentication.md must not claim grok-oss never fetches the Billing Credits card"
        );
        assert!(
            !auth_lower.contains("billing credits card is console team prepaid")
                && !auth_lower.contains("billing credits card is supergrok dollar credits"),
            "02-authentication.md must not classify the Billing Credits card as another meter"
        );
        assert!(
            auth.content.contains("postpaid preview defaultCredits")
                && auth.content.contains("not Credits remaining")
                && auth.content.contains("not the prepaid wallet"),
            "02-authentication.md must say team default credits are postpaid preview defaultCredits, not Credits remaining, and not the prepaid wallet"
        );
        assert!(
            !auth_lower.contains("dashboard allotment"),
            "02-authentication.md must not call postpaid preview defaultCredits a dashboard allotment"
        );
        assert!(
            auth.content
                .contains("default credits issued on this invoice preview")
                && auth
                    .content
                    .contains("the issued amount was not in the preview"),
            "02-authentication.md must name default credits issued and the absent preview sentence"
        );
        assert!(
            auth.content.contains(
                "30-day dashboard Credits remaining and Credits usage were not in the management bodies"
            ),
            "02-authentication.md must say those dashboard figures were not parsed"
        );
        assert!(
            auth.content.contains("does not print a guessed sum"),
            "02-authentication.md must say grok-oss does not print a guessed sum as a dashboard figure"
        );
    }

    /// Grok OSS Named contract: product skills are not a Python runtime. Restack must
    /// not drop this from user-guide `08-skills.md`. This diverges from upstream xAI
    /// because FORK.md land class 7 and catalog § 7 require that sentence.
    #[test]
    fn user_guide_skills_are_not_a_python_runtime() {
        let skills = USER_GUIDE
            .iter()
            .find(|d| d.filename == "08-skills.md")
            .expect("08-skills.md is embedded");
        assert!(
            skills.content.contains("not a Python runtime"),
            "08-skills.md must say product skills are not a Python runtime"
        );
        assert!(
            skills.content.contains("must not add `.py` helpers")
                || skills.content.contains("must not add .py helpers"),
            "08-skills.md must tell agents not to add .py helpers"
        );
        assert!(
            skills.content.contains("implement/scripts/memory.py")
                && skills.content.contains("validate-plan.py")
                && skills.content.contains("session_reader.py")
                && skills.content.contains("grok-oss-implement-memory")
                && skills.content.contains("grok-oss-plan-validate")
                && skills.content.contains("grok-oss-session-reader"),
            "08-skills.md must name the allowlisted intercept CLI forms and CLI bins"
        );
        assert!(
            skills
                .content
                .contains("must not generate arbitrary Python or Bash")
                || skills.content.contains("must not generate Python or Bash"),
            "08-skills.md must say skills must not generate Python or Bash and exec it"
        );
        assert!(
            skills.content.contains("docx")
                && skills.content.contains("pptx")
                && skills.content.contains("xlsx")
                && skills.content.contains("pdf"),
            "08-skills.md must name the office/PDF exception"
        );
        assert!(
            skills.content.contains("default Grok OSS skill")
                || skills.content.contains("default product skills"),
            "08-skills.md must say polish/subagent/what are default Grok OSS skills"
        );
        assert!(
            skills
                .content
                .contains("crates/codegen/xai-grok-bundle/skills/")
                && skills.content.contains("/polish")
                && skills.content.contains("/subagent")
                && skills.content.contains("/what")
                && skills.content.contains("/pull-remote-tree"),
            "08-skills.md must name the in-tree default skill source and /polish /subagent /what /pull-remote-tree"
        );
        assert!(
            skills
                .content
                .contains("not project packs at `.agents/skills/polish/`")
                || skills
                    .content
                    .contains("Do not ship them as project `.agents/skills/polish`"),
            "08-skills.md must not treat polish/subagent as project-only packs"
        );
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            slash.content.contains("default Grok OSS skill")
                && slash
                    .content
                    .contains("crates/codegen/xai-grok-bundle/skills/polish/")
                && slash
                    .content
                    .contains("crates/codegen/xai-grok-bundle/skills/subagent/")
                && slash
                    .content
                    .contains("crates/codegen/xai-grok-bundle/skills/what")
                && slash
                    .content
                    .contains("crates/codegen/xai-grok-bundle/skills/pull-remote-tree/"),
            "04-slash-commands.md must describe /polish /subagent /what /pull-remote-tree as default Grok OSS skills"
        );
        assert!(
            !slash
                .content
                .contains("version-controlled **repo skill** at `.agents/skills/polish"),
            "04-slash-commands.md must not call /polish a project repo skill"
        );
    }

    /// Grok OSS: `/rebuild` documents sibling grok-oss.prev rollback and staged-only
    /// compile in complete sentences. This diverges from upstream xAI because FORK.md
    /// `/rebuild` extras and the catalog user-guide pin require that copy.
    #[test]
    fn user_guide_rebuild_documents_prev_binary_rollback_and_staged_index() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            slash.content.contains("grok-oss.prev"),
            "04-slash-commands.md must name the sibling grok-oss.prev rollback file"
        );
        assert!(
            slash.content.contains("copy") && slash.content.contains("roll back"),
            "04-slash-commands.md must say how to roll back by copying grok-oss.prev over grok-oss"
        );
        assert!(
            slash.content.contains("git index") || slash.content.contains("staged files"),
            "04-slash-commands.md must say /rebuild compiles staged files"
        );
        assert!(
            slash.content.contains("Stock `grok` is not signaled"),
            "04-slash-commands.md must say stock grok is not SIGUSR1'd"
        );
        assert!(
            slash.content.contains("unsent composer draft")
                && slash.content.contains("queued prompts"),
            "04-slash-commands.md must say /rebuild keeps the unsent draft and queued prompts"
        );
        assert!(
            slash.content.contains("/proc/<pid>/exe") && slash.content.contains("inode"),
            "04-slash-commands.md must say Unix exec keeps PID and ps start time, so inode is how you tell the live image restarted"
        );
        assert!(
            slash.content.contains("identity chrome")
                && slash.content.contains("ps` fork time is not the signal"),
            "04-slash-commands.md must say the grok-oss version plus git SHA is the relaunch signal, not ps fork time"
        );
        assert!(
            slash
                .content
                .contains("Stock Grok Build is a different binary"),
            "04-slash-commands.md must say stock Grok Build is not updated by grok-oss /rebuild"
        );
        assert!(
            slash
                .content
                .contains("This TUI still exec-replaces while nested work is live"),
            "04-slash-commands.md must say this TUI exec-replaces even while nested work is live"
        );
    }

    /// Grok OSS Named contract: operator-facing resume / `--version` examples use
    /// `grok-oss`, never upstream `grok`. This diverges from upstream xAI because
    /// FORK.md and catalog class 1 pin CLI identity in the user-guide.
    #[test]
    fn user_guide_resume_and_version_examples_use_grok_oss() {
        let getting_started = USER_GUIDE
            .iter()
            .find(|d| d.filename == "01-getting-started.md")
            .expect("01-getting-started.md is embedded");
        assert!(
            getting_started.content.contains("grok-oss --resume"),
            "01-getting-started must show grok-oss --resume"
        );
        assert!(
            getting_started.content.contains("grok-oss --version"),
            "01-getting-started must show grok-oss --version"
        );
        assert!(
            getting_started.content.contains("grok-oss --yolo"),
            "01-getting-started must not tell operators to run grok --yolo"
        );
        for doc in USER_GUIDE {
            assert!(
                !doc.content.contains("grok --resume"),
                "{} must not tell operators to run grok --resume",
                doc.filename
            );
            assert!(
                !doc.content.contains("grok --version"),
                "{} must not tell operators to run grok --version",
                doc.filename
            );
            assert!(
                !doc.content.contains("grok --yolo"),
                "{} must not tell operators to run grok --yolo",
                doc.filename
            );
            assert!(
                !doc.content.contains("grok --continue"),
                "{} must not tell operators to run grok --continue",
                doc.filename
            );
        }
    }

    /// Grok OSS Named contract: `/metadata` documents serving-path fingerprints
    /// (Chat Completions `system_fingerprint` and language-models fields).
    /// Fingerprint is not a SHA of the weights and is not on the status bar.
    /// This diverges from upstream xAI because FORK.md and the catalog official
    /// serving-path fingerprints extra pin Surmount persist and guide copy.
    #[test]
    fn user_guide_metadata_documents_serving_fingerprints() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            slash.content.contains("### `/metadata`"),
            "04-slash-commands must document /metadata"
        );
        assert!(
            slash.content.contains("system_fingerprint")
                && slash.content.contains("language-models"),
            "04-slash-commands /metadata must name system_fingerprint and language-models fields"
        );
        assert!(
            slash.content.contains("not a SHA of the weights"),
            "04-slash-commands must say fingerprint is not a SHA of the weights"
        );
        assert!(
            slash.content.contains("not on the status bar"),
            "04-slash-commands must say serving fingerprints are not on the status bar"
        );
        assert!(
            slash.content.contains("grok-4.6-20260812"),
            "04-slash-commands must warn not to invent dated slugs"
        );
    }

    /// Owed outcome: the product and user-guide must not teach `/unstick` as
    /// `/resume`. `/unstick` resends the last parent prompt; `/resume` opens
    /// the session picker; `/start` continues mill / interrupted work.
    /// Speaker labels are Operator / Agent. Keep the stronger assert.
    #[test]
    fn user_guide_unstick_is_not_resume() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            slash.content.contains("### `/unstick`"),
            "04-slash-commands must document /unstick"
        );
        assert!(
            slash.content.contains("`/unstick` is not `/resume`"),
            "04-slash-commands must keep /unstick distinct from /resume"
        );
        assert!(
            !slash.content.contains("`/unstick` is `/resume`")
                && !slash.content.contains("`/unstick` as `/resume`"),
            "04-slash-commands must not teach /unstick as /resume"
        );
        assert!(
            slash.content.contains("second Operator line"),
            "04-slash-commands must say /unstick does not paint a second Operator line"
        );
        assert!(
            slash.content.contains("orphans that hung prompt"),
            "04-slash-commands must say /unstick orphans a hung in-flight prompt"
        );
        assert!(
            slash.content.contains("leader.response.orphaned")
                && slash.content.contains("pager stays connected"),
            "04-slash-commands must say the leader drops a hung session/prompt like a disconnected client while the pager stays connected"
        );
        assert!(
            slash.content.contains("resource links")
                && slash.content.contains("never re-inlines data URLs"),
            "04-slash-commands must say WAL images resend as resource links, never data URLs"
        );
    }

    /// Operator: Ctrl+Enter should only act like Shift+Enter if interjection
    /// is not appropriate. Guide and FORK must say when it interjects.
    #[test]
    fn user_guide_ctrl_enter_interjects_when_appropriate() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let content = keys.content;
        assert!(
            content.contains("interjects when interjection is appropriate")
                && content.contains("otherwise inserts a newline"),
            "03-keyboard-shortcuts.md must define when Ctrl+Enter interjects: {content}"
        );
        assert!(
            content.contains("L3 specialist overlay")
                && content.contains("idle")
                && content.contains("composer is empty"),
            "03-keyboard-shortcuts.md must say when interject is not appropriate"
        );
    }

    /// Enter on `[Pasted: 15 lines]` sends or interjects; it does not only expand the chip.
    #[test]
    fn user_guide_paste_chip_enter_sends_not_only_expands() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let content = keys.content;
        assert!(
            content.contains("[Pasted: N lines]")
                && content.contains("Enter sends or interjects that body")
                && content.contains("does not only expand the chip")
                && content.contains("paste-again or double-click"),
            "03-keyboard-shortcuts.md must say paste-chip Enter sends, not only expands: {content}"
        );
    }

    /// Operator: first Ctrl+C with a draft clears; Isolated Preview stays.
    /// Second empty Ctrl+C then exits.
    #[test]
    fn user_guide_ctrl_c_two_stage_clears_then_exits() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let content = keys.content;
        assert!(
            content.contains("Clears the Isolated Preview / mill composer draft")
                && content.contains("Isolated Preview stays")
                && content.contains("Second press: Isolated Preview Exit"),
            "03-keyboard-shortcuts.md must document two-stage Ctrl+C: {content}"
        );
    }

    /// Operator: last Tab on a unique /model row switches now, no Operator chat.
    #[test]
    fn user_guide_unique_model_tab_switches_now() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            keys.content
                .contains("exactly one model row is highlighted")
                && keys.content.contains("does not send Operator chat"),
            "03-keyboard-shortcuts.md must say unique /model Tab switches now: {}",
            keys.content
        );
        assert!(
            slash
                .content
                .contains("exactly one model row is highlighted")
                && slash.content.contains("apply the switch immediately")
                && slash.content.contains("That is not Operator chat")
                && slash
                    .content
                    .contains("`Ctrl+M` still opens the model picker"),
            "04-slash-commands.md must say unique /model Tab/Enter SwitchModel now: {}",
            slash.content
        );
    }

    /// Isolated Preview magnifying-glass search next to copy and enlarge.
    #[test]
    fn user_guide_isolated_preview_search_glass() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let content = keys.content;
        assert!(
            content.contains("magnifying-glass search")
                && content.contains("immediately left of copy")
                && content.contains("`plan` matches `Plan` and `PLAN`")
                && content.contains("composer `/` stays slash"),
            "03-keyboard-shortcuts.md must document Isolated Preview glass search: {content}"
        );
    }

    /// GNOME All Markup Copy is an image, not the dialog title.
    #[test]
    fn user_guide_gnome_all_markup_copy_is_image() {
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        let content = keys.content;
        assert!(
            content.contains("GNOME All Markup Copy is an image")
                && content.contains("not the dialog title")
                && content.contains("must not put that paste into line-viewer search"),
            "03-keyboard-shortcuts.md must say GNOME All Markup Copy is an image chip: {content}"
        );
    }

    /// Grok OSS Named contract (G1): user-guide 19 idle CTAs are Approve / Comment /
    /// Revise / Exit. Clarify is the comment-flow action. Letter A types.
    /// Notes (`A`) is gone. Empty `a` does not Approve. This diverges from upstream
    /// xAI because FORK.md class 4 and the catalog four idle plan CTAs pin Clarify
    /// only after Comment.
    #[test]
    fn user_guide_plan_mode_idle_ctas_are_approve_comment_revise_exit() {
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        let content = plan.content;
        assert!(
            content.contains("**Approve**")
                && content.contains("**Comment**")
                && content.contains("**Clarify**")
                && content.contains("**Revise**")
                && content.contains("**Exit**"),
            "19-plan-mode.md must name Approve, Comment, Clarify, Revise, and Exit"
        );
        assert!(
            content.contains("comment composer") || content.contains("Comment**"),
            "19-plan-mode.md must teach Comment as the idle notes entry"
        );
        assert!(
            !content.contains("Approve with notes") && !content.contains("Notes (`A`)"),
            "19-plan-mode.md must not keep Notes (`A`) as a CTA"
        );
        assert!(
            !content.contains("empty-prompt `a`") && !content.contains("empty-prompt a"),
            "19-plan-mode.md must not say empty-prompt a Approves"
        );
        assert!(
            content.contains("also") || content.contains("type"),
            "19-plan-mode.md must say letters type into the prompt while review is open"
        );
        assert!(
            content.contains("--legacy"),
            "19-plan-mode.md must keep the questionnaire on --legacy only"
        );
        assert!(
            content.contains("Empty `Enter`") || content.contains("Empty Enter"),
            "19-plan-mode.md must still say empty Enter never Approves"
        );
        assert!(
            content.contains("copy") && (content.contains("`y`") || content.contains("y copies")),
            "19-plan-mode.md must teach the copy control and y"
        );
        assert!(
            content.contains("selected") && content.contains("Enter submits"),
            "19-plan-mode.md must say the selected CTA is marked and Enter submits it"
        );
        assert!(
            content.contains("While the plan comment composer is focused, y inserts"),
            "19-plan-mode.md must say y inserts while the plan comment composer is focused"
        );
        assert!(
            !content.contains("including while a line-comment overlay is open")
                && !content.contains("y also copies while the line-comment overlay is open"),
            "19-plan-mode.md must not say bare y copies while the plan comment composer is focused"
        );
        assert!(
            content.contains("Ctrl+Z") || content.contains("ctrl+z"),
            "19-plan-mode.md must say Ctrl+Z restores the Operator box"
        );
        assert!(
            content.contains("Operator box") || content.contains("Operator-box"),
            "19-plan-mode.md must call the composer the Operator box"
        );
        assert!(
            !content.contains("Human box") && !content.contains("Human-box"),
            "19-plan-mode.md must not teach Human box as the composer name"
        );
    }

    /// Operator: stop calling the composer Human. Speaker labels are Operator
    /// and Agent. Painted user-guide chrome must not teach Human, User, or Grok
    /// as the speaker for the operator or the machine. Identifiers may stay.
    /// Keep Isolated Preview leftover-present, Comment then Approve, `/plan`
    /// extra text, and empty Enter never Approves.
    #[test]
    fn user_guide_operator_agent_speaker_labels_not_human_user_grok() {
        let theme = USER_GUIDE
            .iter()
            .find(|d| d.filename == "06-theming.md")
            .expect("06-theming.md is embedded");
        assert!(
            theme.content.contains("Operator: composer caret")
                && theme.content.contains("Operator green"),
            "06-theming.md must paint Operator green for the composer caret, not Human"
        );
        assert!(
            !theme.content.contains("Human: composer caret")
                && !theme.content.contains("(human green)"),
            "06-theming.md must not teach Human as the composer speaker"
        );
        let keys = USER_GUIDE
            .iter()
            .find(|d| d.filename == "03-keyboard-shortcuts.md")
            .expect("03-keyboard-shortcuts.md is embedded");
        assert!(
            keys.content.contains("Operator box"),
            "03-keyboard-shortcuts.md must name the Operator box"
        );
        assert!(
            !keys.content.contains("Human box"),
            "03-keyboard-shortcuts.md must not name a Human box"
        );
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        assert!(
            slash.content.contains("Operator box")
                && plan.content.contains("Operator box")
                && slash.content.contains("extra Operator text")
                && plan.content.contains("extra Operator text")
                && slash.content.contains("plan-update turn")
                && plan.content.contains("Comment then Approve")
                && plan
                    .content
                    .contains("Isolated Preview does not close when nested implementers continue")
                && slash.content.contains("Empty Enter never Approves")
                && plan.content.contains("Empty Enter never Approves")
                && plan.content.contains("Clickable Approve only")
                && slash.content.contains("Clickable Approve only"),
            "user-guide must keep Isolated Preview stay, Comment then Approve, \
             `/plan` extra Operator text, empty Enter never Approves, and clickable Approve only"
        );
        assert!(
            !slash.content.contains("Human box")
                && !plan.content.contains("Human box")
                && !slash.content.contains("Human turn")
                && !plan.content.contains("Human turn"),
            "slash and plan guides must not teach Human as the composer speaker"
        );
        assert!(
            slash
                .content
                .contains("Speaker labels are Operator not You or Human")
                && slash.content.contains("Agent not Me or Grok"),
            "04-slash-commands.md /what must keep Operator and Agent speaker labels"
        );
    }

    /// Named contract: leftover remaining-work said This debugger is Grok
    /// Build 1.0.13 and that line was treated as this window's grok-oss
    /// version. Isolated Preview and plan chrome are grok-oss unless this
    /// process was launched as grok from downloads. Probe this turn.
    #[test]
    fn user_guide_what_does_not_mix_grok_build_version_with_grok_oss() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        assert!(
            slash
                .content
                .contains("Never mix Grok Build version with grok-oss product version"),
            "04-slash-commands.md /what must keep grok-oss and Grok Build versions distinct"
        );
        assert!(
            slash.content.contains("grok-oss --version")
                && slash.content.contains("Grok Build is the `grok` binary")
                && slash.content.contains("`--version`"),
            "04-slash-commands.md must name grok-oss --version and Grok Build as the grok binary --version, not as an operator grok -- CLI example"
        );
        assert!(
            slash
                .content
                .contains("Isolated Preview and plan chrome are grok-oss")
                && slash.content.contains("probe this turn"),
            "04-slash-commands.md must name Isolated Preview chrome as grok-oss and probe this turn"
        );
        assert!(
            !slash.content.contains("This debugger is Grok Build 1.0.13"),
            "04-slash-commands.md must not teach leftover Grok Build 1.0.13 as grok-oss"
        );
    }

    /// Grok OSS Named contract: `/plan --soft` docks Isolated Preview for a new
    /// feature. It does not enter plan mode. It does not park L1. It does
    /// not enqueue the description as a Prompt. Present is not Approve.
    /// Nested implementers stay Working. Exclusive `/plan` exclusive-blocks
    /// nested implementers. Isolated Preview stays until Esc, Exit, or Approve.
    /// Isolated Preview is not a Plan Exit timer. `--soft` is not the queue hold
    /// token. Empty Enter never Approves. Clickable Approve only (GitHub #122).
    /// Grok OSS: This diverges from upstream xAI because FORK.md and catalog `/plan --soft`
    /// pin Isolated Preview, not exclusive `/plan`.
    #[test]
    fn user_guide_plan_soft_docks_isolated_preview() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        assert!(
            slash.content.contains("/plan --soft"),
            "04-slash-commands.md must document /plan --soft"
        );
        assert!(
            slash.content.contains("Isolated Preview"),
            "04-slash-commands.md must say /plan --soft docks Isolated Preview"
        );
        assert!(
            slash.content.contains("does not enter plan mode"),
            "04-slash-commands.md must say /plan --soft does not enter plan mode"
        );
        assert!(
            slash.content.contains("not the queue hold token"),
            "04-slash-commands.md must say --soft is not the queue hold token"
        );
        assert!(
            slash.content.contains("Present is not Approve"),
            "04-slash-commands.md must keep present is not Approve"
        );
        assert!(
            slash.content.contains("Empty Enter never Approves"),
            "04-slash-commands.md must keep empty Enter never Approves"
        );
        assert!(
            slash.content.contains("Nested implementers stay Working"),
            "04-slash-commands.md must say nested implementers stay Working under /plan --soft"
        );
        assert!(
            slash
                .content
                .contains("exclusive-blocks nested implementers")
                && plan
                    .content
                    .contains("exclusive-blocks nested implementers"),
            "user-guide must say exclusive /plan exclusive-blocks nested implementers"
        );
        assert!(
            slash
                .content
                .contains("Isolated Preview does not close when nested implementers continue")
                && plan
                    .content
                    .contains("Isolated Preview does not close when nested implementers continue")
                && slash
                    .content
                    .contains("Isolated Preview stays until Esc, Exit, or Approve")
                && plan
                    .content
                    .contains("Isolated Preview stays until Esc, Exit, or Approve")
                && slash.content.contains("not a Plan Exit timer")
                && plan.content.contains("not a Plan Exit timer"),
            "user-guide must say Isolated Preview stays until Esc, Exit, or Approve and is not a Plan Exit timer"
        );
        assert!(
            slash.content.contains("Clickable Approve only")
                && plan.content.contains("Clickable Approve only")
                && slash.content.contains("#122")
                && plan.content.contains("#122"),
            "user-guide must say clickable Approve only and name GitHub #122"
        );
        assert!(
            !slash.content.contains("mill work")
                && !plan.content.contains("mill work")
                && !plan.content.contains("if mill")
                && !plan.content.contains("After mill"),
            "user-guide must not say mill; say nested implementers, Isolated Preview, exclusive /plan"
        );
        assert!(
            slash.content.contains("/plan --soft add feature"),
            "04-slash-commands.md must show /plan --soft add feature"
        );
        assert!(
            !slash.content.contains("still enters plan mode"),
            "04-slash-commands.md must not say /plan --soft still enters plan mode"
        );
        assert!(
            plan.content.contains("/plan --soft"),
            "19-plan-mode.md must document /plan --soft"
        );
        assert!(
            plan.content.contains("/plan --soft add feature"),
            "19-plan-mode.md must show /plan --soft add feature"
        );
        assert!(
            plan.content.contains("does not enter plan mode"),
            "19-plan-mode.md must say /plan --soft does not enter plan mode"
        );
        assert!(
            plan.content.contains("not the queue hold token"),
            "19-plan-mode.md must say --soft is not the queue hold token"
        );
        assert!(
            !plan.content.contains("also enters plan mode"),
            "19-plan-mode.md must not say /plan --soft add feature also enters plan mode"
        );
        assert!(
            plan.content.contains("re-reads session")
                && plan.content.contains("plan.md")
                && plan.content.contains("first-draft snapshot"),
            "19-plan-mode.md must say Isolated Preview re-reads session plan.md after Revise, \
             not the first-draft snapshot"
        );
        assert!(
            slash.content.contains("does not reset the primary plan")
                && slash.content.contains("makes a secondary plan")
                && slash
                    .content
                    .contains("does not immediately pull up leftover current")
                && plan.content.contains("does not reset the primary plan")
                && plan.content.contains("makes a secondary plan")
                && plan
                    .content
                    .contains("does not immediately pull up leftover current"),
            "user-guide must say soft planning does not reset the primary plan; it makes a \
             secondary plan; Isolated Preview does not immediately pull up leftover current plan.md"
        );
        assert!(
            slash
                .content
                .contains("does not collapse exclusive covering")
                && plan
                    .content
                    .contains("does not collapse exclusive covering")
                && slash.content.contains("plan-<ULID>.md")
                && plan.content.contains("plan-<ULID>.md")
                && slash
                    .content
                    .contains("does not overwrite the first secondary body")
                && plan
                    .content
                    .contains("does not overwrite the first secondary body"),
            "user-guide must say a second /plan --soft mints plan-<ULID>.md, keeps the first \
             secondary body, and does not collapse exclusive covering"
        );
        assert!(
            slash.content.contains("does not dock leftover primary")
                && plan.content.contains("does not dock leftover primary"),
            "user-guide must say Isolated Preview does not dock leftover primary plan.md"
        );
        assert!(
            plan.content.contains("Approves with those notes")
                && plan.content.contains("does not Plan-Exit")
                && slash.content.contains("Approves with those notes"),
            "user-guide must say Isolated Preview idle plus a non-empty Operator paste plus Enter Approves with those notes"
        );
        assert!(
            plan.content.contains("After Plan Exit")
                && plan.content.contains("Esc:close")
                && plan.content.contains("`/start`")
                && plan.content.contains("`/unstick`")
                && plan.content.contains("leave parked Isolated Preview"),
            "19-plan-mode.md must say after Plan Exit, Esc:close /start /unstick leave parked Isolated Preview"
        );
        assert!(
            slash.content.contains("After Plan Exit")
                && slash.content.contains("leaves parked Isolated Preview")
                && slash.content.contains("`/start` is not `/resume`"),
            "04-slash-commands.md must say after Plan Exit, /start leaves Isolated Preview and is not /resume"
        );
        assert!(
            plan.content.contains("Empty Enter never Approves")
                && slash.content.contains("Empty Enter never Approves"),
            "user-guide must keep empty Enter never Approves after Plan Exit"
        );
        assert!(
            slash.content.contains("plan-update turn")
                && plan.content.contains("plan-update turn")
                && slash.content.contains("why the agent stopped"),
            "user-guide must say `/plan` with extra Operator text submits a plan-update turn \
             and does not only dock leftover Isolated Preview"
        );
    }

    fn comment_immediately_above(src: &str, fn_name: &str) -> String {
        let needle = format!("fn {fn_name}(");
        let lines: Vec<&str> = src.lines().collect();
        let fn_idx = lines
            .iter()
            .position(|line| line.trim_start().starts_with(&needle))
            .unwrap_or_else(|| panic!("expected `{needle}` in source"));

        let mut last_comment = fn_idx;
        while last_comment > 0 {
            last_comment -= 1;
            let trimmed = lines[last_comment].trim();
            if trimmed.is_empty() || trimmed.starts_with("#[") {
                continue;
            }
            break;
        }
        assert!(
            lines[last_comment].trim_start().starts_with("//"),
            "expected a comment immediately above `{needle}`, found: {}",
            lines[last_comment].trim()
        );

        let mut first_comment = last_comment;
        while first_comment > 0 {
            let prev = lines[first_comment - 1].trim_start();
            if prev.starts_with("//") {
                first_comment -= 1;
                continue;
            }
            break;
        }
        lines[first_comment..=last_comment].join("\n")
    }

    /// Grok OSS Named contract: comments immediately above the three named
    /// functions include `Grok OSS`.
    #[test]
    fn named_diverges_from_upstream_comments_are_labeled_grok_oss() {
        const DOCS_RS: &str = include_str!("docs.rs");
        const PLAN_APPROVE_LOST_PROMPT: &str =
            include_str!("app/acp_handler/tests/plan_approve_lost_prompt.rs");
        let sites = [
            (
                "docs.rs",
                DOCS_RS,
                "user_guide_plan_soft_docks_isolated_preview",
            ),
            (
                "plan_approve_lost_prompt.rs",
                PLAN_APPROVE_LOST_PROMPT,
                "isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt",
            ),
            (
                "plan_approve_lost_prompt.rs",
                PLAN_APPROVE_LOST_PROMPT,
                "isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit",
            ),
        ];
        for (file, src, fn_name) in sites {
            let comment = comment_immediately_above(src, fn_name);
            assert!(
                comment.contains("Grok OSS"),
                "{file} comment immediately above {fn_name} must include Grok OSS; got:\n{comment}"
            );
        }
    }

    /// Operator: "/plan never submits, it just pulls up the stale plan."
    /// User-guide must say `/plan` with extra Operator text submits a plan-update
    /// turn. Exclusive `/plan` exclusive-blocks nested implementers. Isolated
    /// Preview is `/plan --soft`.
    #[test]
    fn user_guide_plan_slash_with_body_submits_plan_update() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        assert!(
            slash.content.contains("plan-update turn")
                && slash.content.contains(
                    "update the plan with what was accomplished and all that remains please"
                ),
            "04-slash-commands.md must say `/plan` with extra Operator text submits a plan-update turn"
        );
        assert!(
            plan.content.contains("plan-update turn")
                && plan.content.contains("does not only pull up a stale plan"),
            "19-plan-mode.md must say `/plan` with extra Operator text submits a plan-update turn"
        );
        assert!(
            plan.content.contains("rewriting-wait")
                && plan.content.contains("quotes the Operator's second prompt")
                && plan.content.contains("leftover stale"),
            "19-plan-mode.md must document Isolated Preview rewriting-wait on a second plan prompt"
        );
        assert!(
            slash.content.contains("rewriting-wait")
                && slash.content.contains("quotes that Operator prompt"),
            "04-slash-commands.md must document Isolated Preview rewriting-wait on a plan-update turn"
        );
        assert!(
            slash.content.contains("prompt write-ahead log")
                && plan.content.contains("prompt write-ahead log"),
            "user-guide must say the plan-update submit writes the prompt write-ahead log"
        );
        assert!(
            slash.content.contains("Empty Enter never Approves")
                && plan.content.contains("Empty Enter never Approves"),
            "user-guide must keep empty Enter never Approves"
        );
    }

    /// Isolated Preview rewriting-wait: a second plan prompt must not paint
    /// leftover stale plan.md as a live present. Empty Enter never Approves.
    #[test]
    fn user_guide_isolated_preview_rewrite_wait_on_second_plan_prompt() {
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        assert!(
            plan.content.contains("rewriting-wait")
                && plan.content.contains("quotes the Operator's second prompt")
                && plan.content.contains("leftover stale")
                && plan.content.contains("Empty Enter never Approves"),
            "19-plan-mode.md must document Isolated Preview rewriting-wait on a second plan prompt"
        );
        assert!(
            plan.content.contains("`/unstick`") && plan.content.contains("It is not `/resume`"),
            "19-plan-mode.md must not teach /unstick as /resume"
        );
    }

    /// Operator: after Plan Exit, Isolated Preview must not wedge. `/start`
    /// continues interrupted work. Esc:close / `/start` / `/unstick` leave
    /// the pane. Painted body is this session's disk plan.md.
    #[test]
    fn user_guide_plan_exit_start_leaves_isolated_preview() {
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        let plan = USER_GUIDE
            .iter()
            .find(|d| d.filename == "19-plan-mode.md")
            .expect("19-plan-mode.md is embedded");
        assert!(
            slash.content.contains("After Plan Exit")
                && slash.content.contains("leaves parked Isolated Preview")
                && slash.content.contains("paused or interrupted work"),
            "04-slash-commands.md must say /start after Plan Exit leaves Isolated Preview and continues interrupted work"
        );
        assert!(
            slash.content.contains("`/start` is not `/resume`"),
            "04-slash-commands.md must keep /start distinct from /resume"
        );
        assert!(
            plan.content.contains("Esc:close")
                && plan.content.contains("leave parked Isolated Preview")
                && plan.content.contains("TECH.md snapshot"),
            "19-plan-mode.md must say Esc:close leaves Isolated Preview and must not keep a leftover TECH.md snapshot"
        );
        assert!(
            plan.content.contains("Empty Enter never Approves"),
            "19-plan-mode.md must keep empty Enter never Approves"
        );
        assert!(
            plan.content.contains("chrome must not stay plan")
                && slash.content.contains("chrome must not stay plan"),
            "user-guide must say after Plan Exit with Isolated Preview closed, chrome must not stay plan"
        );
        assert!(
            plan.content
                .contains("exclusive-blocks nested implementers")
                && slash
                    .content
                    .contains("exclusive-blocks nested implementers")
                && plan.content.contains("must not swallow `/plan`")
                && slash.content.contains("must not swallow `/plan`"),
            "user-guide must say exclusive /plan exclusive-blocks nested implementers and compact must not swallow /plan"
        );
        assert!(
            plan.content
                .contains("Isolated Preview does not close when nested implementers continue")
                && plan
                    .content
                    .contains("Isolated Preview stays until Esc, Exit, or Approve")
                && plan.content.contains("not a Plan Exit timer")
                && plan.content.contains("does not dock leftover primary")
                && plan.content.contains("TECH.md persist overwrite")
                && !plan.content.contains("if mill")
                && !plan.content.contains("mill work"),
            "19-plan-mode.md must say Isolated Preview stays until Esc, Exit, or Approve when nested implementers continue"
        );
    }

    /// Grok OSS Named contract: implement-loop effort in user-guide `05-configuration`
    /// is thoroughness. It is not reviewer fan-out and not how many Review
    /// rows to launch. This diverges from upstream xAI because FORK.md and AGENTS.md
    /// one-review-job-per-slice pin effort as thoroughness, not reviewer count.
    #[test]
    fn user_guide_implement_effort_is_thoroughness_not_reviewer_fan_out() {
        let config = USER_GUIDE
            .iter()
            .find(|d| d.filename == "05-configuration.md")
            .expect("05-configuration.md is embedded");
        assert!(
            !config.content.contains("reviewer fan-out"),
            "05-configuration.md must not say reviewer fan-out"
        );
        assert!(
            !config.content.contains("always-a-reviewer"),
            "05-configuration.md must not say always-a-reviewer"
        );
        assert!(
            config
                .content
                .contains("not how many Review rows to launch"),
            "05-configuration.md must say implement effort is not how many Review rows to launch"
        );
    }

    /// Grok OSS Named contract: leftover operator-facing CLI examples for this tree
    /// use `grok-oss`, not bare `grok sessions` / `grok login` / `grok mcp add`
    /// and similar operator commands. Official xAI `grok` product mentions and
    /// `~/.grok` paths are not this contract. This diverges from upstream xAI
    /// because catalog class 1 requires grok-oss in operator CLI examples.
    #[test]
    fn user_guide_operator_cli_examples_use_grok_oss() {
        const FORBIDDEN: &[&str] = &[
            "grok sessions",
            "grok login",
            "grok logout",
            "grok mcp ",
            "grok mcp`",
            "grok inspect",
            "grok doctor",
            "grok plugin ",
            "grok plugin`",
            "grok memory",
            "grok dashboard",
            "grok wrap",
            "grok agent",
            "grok models",
            "grok workspace",
            "grok worktree",
            "grok setup",
            "grok du",
            "grok disk-usage",
            "grok -p",
            "grok -w",
            "grok --",
        ];
        for doc in USER_GUIDE {
            for stem in FORBIDDEN {
                assert!(
                    !doc.content.contains(stem),
                    "{} must not tell operators to run `{stem}`; use grok-oss for this tree",
                    doc.filename
                );
            }
        }

        let sessions = USER_GUIDE
            .iter()
            .find(|d| d.filename == "17-sessions.md")
            .expect("17-sessions.md is embedded");
        assert!(
            sessions.content.contains("grok-oss sessions"),
            "17-sessions must show grok-oss sessions"
        );

        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        assert!(
            auth.content.contains("grok-oss login"),
            "02-authentication must show grok-oss login"
        );

        let mcp = USER_GUIDE
            .iter()
            .find(|d| d.filename == "07-mcp-servers.md")
            .expect("07-mcp-servers.md is embedded");
        assert!(
            mcp.content.contains("grok-oss mcp add"),
            "07-mcp-servers must show grok-oss mcp add"
        );
    }

    /// Grok OSS Named contract: user-guide describes a machine console API key for
    /// host surmount-1, install under that host grok home, no guest git,
    /// GPG sign on the laptop, attach SSH + tmux as user grok, and L0 as
    /// a different product from pager /dashboard. This diverges from upstream
    /// xAI because FORK.md `/running` vs L0 and the catalog L0 machine console
    /// API key extra pin that host key.
    #[test]
    fn user_guide_machine_console_api_key_for_surmount_1() {
        let auth = USER_GUIDE
            .iter()
            .find(|d| d.filename == "02-authentication.md")
            .expect("02-authentication.md is embedded");
        let slash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "04-slash-commands.md")
            .expect("04-slash-commands.md is embedded");
        let dash = USER_GUIDE
            .iter()
            .find(|d| d.filename == "23-dashboard.md")
            .expect("23-dashboard.md is embedded");
        let content = auth.content;
        assert!(
            content.contains("surmount-1"),
            "02-authentication.md must name host surmount-1"
        );
        assert!(
            content.contains("console API credits") && content.contains("console team prepaid"),
            "02-authentication.md must name console API credits / console team prepaid"
        );
        assert!(
            content.contains("not included SuperGrok period limits")
                && content.contains("not SuperGrok dollar credits"),
            "02-authentication.md must say the machine key is not included SuperGrok period limits and not SuperGrok dollar credits"
        );
        assert!(
            content.contains("$GROK_HOME") && content.contains("~/.grok"),
            "02-authentication.md must name grok home as $GROK_HOME or ~/.grok"
        );
        assert!(
            content.contains("/home/grok/.grok"),
            "02-authentication.md must document typical grok home for user grok"
        );
        assert!(
            content.contains("Never commit the key"),
            "02-authentication.md must say never commit the key"
        );
        assert!(
            content.contains("must not git push") && content.contains("unconfigured"),
            "02-authentication.md must say git stays unconfigured and the guest must not git push"
        );
        assert!(
            content.contains("Do not `git init`, `git remote`, or `ssh-keygen`"),
            "02-authentication.md must forbid git init, git remote, and ssh-keygen on the guest"
        );
        assert!(
            !content.contains("git remote add origin"),
            "02-authentication.md must not instruct adding a guest git remote"
        );
        assert!(
            content.contains("GPG-signed on the laptop"),
            "02-authentication.md must say commits are GPG-signed on the laptop"
        );
        assert!(
            content.contains("SSH + tmux as user grok") && content.contains("no boot TUI"),
            "02-authentication.md must keep attach as SSH + tmux as user grok with no boot TUI"
        );
        assert!(
            content.contains("set remote host console API key"),
            "02-authentication.md must name the L0 action"
        );
        assert!(
            content.contains("not a website on the mail host :443")
                && content.contains("not pager `/dashboard`")
                && content.contains("not `/running`"),
            "02-authentication.md must say L0 is not mail-host :443, not /dashboard, not /running"
        );
        assert!(
            content.contains("Do not copy a laptop SuperGrok OAuth"),
            "02-authentication.md must forbid copying laptop SuperGrok OAuth onto the guest"
        );
        assert!(
            slash.content.contains("set remote host console API key")
                && slash
                    .content
                    .contains("not a website on the mail host :443"),
            "04-slash-commands.md must name the L0 machine-key action and keep L0 off /dashboard"
        );
        assert!(
            dash.content.contains("set remote host console API key")
                && dash.content.contains("not `/dashboard`")
                && dash.content.contains("not `/running`"),
            "23-dashboard.md must keep L0 as a different product from /dashboard and /running"
        );
        assert!(
            !content.contains("xai-FAKE-MACHINE-CONSOLE-KEY"),
            "user-guide must not include a fake key token"
        );
    }
}

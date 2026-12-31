//! Concise variant of the `run_terminal_cmd` (bash) tool.

use strip_ansi_escapes::strip_str;

use crate::implementations::grok_build::bash::{
    BashTool, BashToolInput, BashToolOutput, KillReason,
};
use crate::types::output::BashOutput;
use crate::types::requirements::{Expr, ToolParamsRequirement, ToolRequirement};
use crate::types::tool::{ToolKind, ToolNamespace};

use crate::util::truncate::format_bytes;

fn annotations(bash: &BashOutput) -> String {
    let mut s = String::new();
    if bash.truncated {
        let shown = format_bytes(bash.output.len() as u64);
        let total = format_bytes(bash.total_bytes as u64);
        s.push_str(&format!(
            " [truncated: showing last {} of {} - full output at: {}]",
            shown, total, bash.output_file
        ));
    }
    if let Some(signal) = &bash.signal {
        // Synthetic kill reasons are conveyed by the `Exit code: killed (reason)`
        // header — suppress the redundant `[signal=…]` / `[timeout]` here.
        if signal.parse::<KillReason>().is_err() {
            s.push_str(&format!(" [signal={}]", signal));
        }
    }
    s
}

/// CONCISE foreground format: `Exit code: N [annotations]\n\nCommand output:\n\n```...```\n\nCommand completed.\n...`
/// When the process was killed by the harness or a kernel signal (see [`KillReason`]), the header reads `Exit code:
/// killed (reason)` instead of `Exit code: -1 [signal=…]`.
fn format_concise_foreground_prompt(bash: &BashOutput) -> String {
    let raw = String::from_utf8_lossy(&bash.output);
    let output_str = strip_str(&raw).to_string();
    let header = match bash
        .signal
        .as_deref()
        .and_then(|s| s.parse::<KillReason>().ok())
    {
        Some(reason) => format!("Exit code: killed ({}){}", reason, annotations(bash)),
        None => format!("Exit code: {}{}", bash.exit_code, annotations(bash)),
    };
    format!(
        "{}\n\n\
         Command output:\n\n\
         ```\n{}\n```\n\n\
         Command completed.\n\n\
         The previous shell command ended, so on the next invocation of this tool, \
         you will be using a new shell session.\n\n\
         On the next terminal tool call, the directory of the shell will be {}.",
        header, output_str, bash.current_dir
    )
}

/// CONCISE backgrounded format: same as DEFAULT backgrounded (code-fenced partial output).
fn format_concise_background_prompt(bash: &BashOutput) -> String {
    let raw = String::from_utf8_lossy(&bash.output);
    let output_str = strip_str(&raw).to_string();
    let shown = format_bytes(bash.output.len() as u64);
    let total = format_bytes(bash.total_bytes as u64);
    format!(
        "[Command moved to background]\n\n\
         Partial output ({} of {} total):\n\n\
         ```\n{}\n```\n\n\
         The command is still running in the background. You can continue with other tasks.\n\
         Full output is being written to: {}\n\n\
         On the next terminal tool call, the directory of the shell will be {}.",
        shown, total, output_str, bash.output_file, bash.current_dir
    )
}

/// Concise variant of `BashTool`. Delegates to `BashTool::run()`, then overwrites
/// `output_for_prompt` with the concise format. The `concise` concept lives entirely in this file.
#[derive(Debug, Default)]
pub struct BashConciseTool;

impl crate::types::tool_metadata::ToolMetadata for BashConciseTool {
    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }

    fn tool_namespace(&self) -> ToolNamespace {
        ToolNamespace::GrokBuildConcise
    }

    fn description_template(&self) -> &str {
        crate::types::tool_metadata::ToolMetadata::description_template(&BashTool)
    }

    fn emitted_notifications(&self) -> &'static [&'static str] {
        crate::types::tool_metadata::ToolMetadata::emitted_notifications(&BashTool)
    }

    fn advertised_input_schema(
        &self,
        contract_version: Option<&str>,
        input_schema: &serde_json::Value,
        effective_params: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::types::tool_metadata::ToolMetadata::advertised_input_schema(
            &BashTool,
            contract_version,
            input_schema,
            effective_params,
        )
    }

    fn versioned_definition(
        &self,
        contract_version: Option<&str>,
        client_name: &str,
        description_override: Option<&str>,
        renderer: &crate::types::template_renderer::TemplateRenderer,
        param_map: &std::collections::HashMap<String, String>,
        input_schema: &serde_json::Value,
        effective_params: &serde_json::Value,
    ) -> crate::types::ToolDefinition {
        crate::types::tool_metadata::ToolMetadata::versioned_definition(
            &BashTool,
            contract_version,
            client_name,
            description_override,
            renderer,
            param_map,
            input_schema,
            effective_params,
        )
    }

    fn requires_expr(&self) -> Expr<ToolRequirement> {
        Expr::And(vec![
            Expr::Value(ToolRequirement::if_params(
                ToolParamsRequirement::new("enabled_background", true),
                ToolRequirement::tool_kind(ToolKind::BackgroundTaskAction),
            )),
            Expr::Value(ToolRequirement::if_params(
                ToolParamsRequirement::new("enabled_background", true),
                ToolRequirement::tool_kind(ToolKind::KillTaskAction),
            )),
        ])
    }
}

impl xai_tool_runtime::Tool for BashConciseTool {
    type Args = BashToolInput;
    type Output = BashToolOutput;

    fn id(&self) -> xai_tool_protocol::ToolId {
        xai_tool_protocol::ToolId::new("run_terminal_cmd").expect("valid tool id")
    }

    fn description(
        &self,
        _ctx: &::xai_tool_runtime::ListToolsContext,
    ) -> xai_tool_types::ToolDescription {
        xai_tool_types::ToolDescription::new(
            "run_terminal_cmd",
            crate::types::tool_metadata::ToolMetadata::sanitized_description_template(self),
        )
    }

    fn capabilities(&self) -> xai_tool_protocol::ToolCapabilities {
        xai_tool_protocol::ToolCapabilities {
            is_read_only: false,
            tool_scope: Some(xai_tool_protocol::ToolScope::Write),
            ..Default::default()
        }
    }

    #[tracing::instrument(name = "tool.run_terminal_cmd_concise", skip_all)]
    async fn run(
        &self,
        ctx: xai_tool_runtime::ToolCallContext,
        input: BashToolInput,
    ) -> Result<BashToolOutput, xai_tool_runtime::ToolError> {
        let result = xai_tool_runtime::Tool::run(&BashTool, ctx, input).await?;

        match result {
            // TODO: Add different concise message for auto backgrounded terminal task
            BashToolOutput::Foreground(mut bash) => {
                apply_concise_output_for_prompt(&mut bash);
                Ok(BashToolOutput::Foreground(bash))
            }
            bg @ BashToolOutput::Background(_) => Ok(bg),
        }
    }
}

const UNTRACKED_ROOT_NOTICE_PREFIX: &str =
    "Newly created untracked files at the git working tree root:";
const WRITE_SET_NOTICE_PREFIX: &str = "Subagent shell cannot write outside the assigned write set";
const READ_ONLY_WORKTREE_NOTICE_PREFIX: &str =
    "Read-only subagent shell cannot modify the git worktree:";

/// Notices grok_build appends after `format_default_prompt`. Concise must keep them.
const GROK_BUILD_NOTICE_MARKERS: &[&str] = &[
    UNTRACKED_ROOT_NOTICE_PREFIX,
    WRITE_SET_NOTICE_PREFIX,
    READ_ONLY_WORKTREE_NOTICE_PREFIX,
];

/// Replace grok_build's DEFAULT `output_for_prompt` with the concise format.
/// GitHub #367: keep grok_build stray-file and write-set notices after the overwrite.
fn apply_concise_output_for_prompt(bash: &mut BashOutput) {
    let grok_prompt = bash.output_for_prompt.clone();
    let is_backgrounded = bash.signal.as_deref() == Some("backgrounded");
    let mut concise = if is_backgrounded {
        format_concise_background_prompt(bash)
    } else {
        format_concise_foreground_prompt(bash)
    };
    preserve_grok_build_notices(&grok_prompt, &mut concise);
    bash.output_for_prompt = concise;
}

fn preserve_grok_build_notices(original_prompt: &str, concise: &mut String) {
    let mut earliest: Option<usize> = None;
    for marker in GROK_BUILD_NOTICE_MARKERS {
        if let Some(idx) = original_prompt.find(marker) {
            earliest = Some(earliest.map_or(idx, |e| e.min(idx)));
        }
    }
    let Some(idx) = earliest else {
        return;
    };
    let notice = original_prompt[idx..].trim_end();
    if notice.is_empty() || concise.contains(notice) {
        return;
    }
    concise.push('\n');
    concise.push_str(notice);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_bash(exit_code: i32, output: &str) -> BashOutput {
        BashOutput {
            output: output.as_bytes().to_vec(),
            output_for_prompt: BashOutput::make_output_for_prompt(output),
            exit_code,
            command: "echo test".to_string(),
            truncated: false,
            signal: None,
            timed_out: false,
            description: None,
            current_dir: "/tmp".to_string(),
            output_file: String::new(),
            total_bytes: output.len(),
            output_delta: None,
            was_bare_echo: false,
        }
    }

    #[test]
    fn concise_prompt_starts_with_exit_code() {
        let bash = make_bash(0, "hello world\n");
        let prompt = format_concise_foreground_prompt(&bash);
        assert!(
            prompt.starts_with("Exit code: 0"),
            "CONCISE should start with 'Exit code: 0', got: {prompt}"
        );
        assert!(prompt.contains("```"), "CONCISE should have code fences");
        assert!(prompt.contains("Command completed."));
        assert!(!prompt.contains("exit: 0"));
    }

    #[test]
    fn concise_prompt_no_double_header() {
        let bash = make_bash(0, "hello\n");
        let prompt = format_concise_foreground_prompt(&bash);
        assert_eq!(
            prompt.matches("Exit code:").count(),
            1,
            "Should have exactly one 'Exit code:' header, got: {prompt}"
        );
        assert!(
            !prompt.contains("exit: "),
            "Should NOT contain DEFAULT 'exit: ' header, got: {prompt}"
        );
    }

    #[test]
    fn concise_timeout_annotations() {
        let mut bash = make_bash(-1, "partial\n");
        bash.signal = Some("timeout".to_string());
        bash.timed_out = true;
        let prompt = format_concise_foreground_prompt(&bash);
        // Synthetic kill reasons render as `Exit code: killed (reason)` —
        // no redundant `[signal=…]` / `[timeout]` annotation.
        assert!(
            prompt.starts_with("Exit code: killed (timeout)"),
            "expected `Exit code: killed (timeout)` header, got: {prompt}"
        );
        assert!(!prompt.contains("[signal=timeout]"));
        assert!(!prompt.contains("[timeout]"));
        assert!(!prompt.starts_with("Exit code: -1"));
    }

    #[test]
    fn concise_killed_reasons() {
        for reason in ["timeout", "max_runtime", "cancelled", "killed", "signal 15"] {
            let mut bash = make_bash(-1, "partial\n");
            bash.signal = Some(reason.to_string());
            let prompt = format_concise_foreground_prompt(&bash);
            let expected = format!("Exit code: killed ({})", reason);
            assert!(
                prompt.starts_with(&expected),
                "expected header `{expected}`, got: {prompt}"
            );
            assert!(!prompt.contains("[signal="));
        }
    }

    #[test]
    fn concise_backgrounded() {
        let mut bash = make_bash(0, "partial output\n");
        bash.signal = Some("backgrounded".to_string());
        bash.output_file = "/tmp/bg.log".to_string();
        bash.total_bytes = 10000;
        let prompt = format_concise_background_prompt(&bash);
        assert!(prompt.starts_with("[Command moved to background]"));
        assert!(prompt.contains("```"));
        assert!(prompt.contains("still running in the background"));
    }

    #[test]
    fn no_double_header_after_default_prebake() {
        // Simulate the real flow: BashTool pre-bakes DEFAULT prompt into
        // output_for_prompt, then BashConciseTool overwrites with concise.
        // to_prompt_format() is a passthrough — it must NOT add another header.
        let mut bash = make_bash(0, "hello world\n");
        // Pre-bake DEFAULT (what BashTool::run() does)
        bash.output_for_prompt = crate::implementations::grok_build::bash::format_default_prompt(
            &bash, /* append_noop_reminder */ false,
        );
        assert!(bash.output_for_prompt.starts_with("exit: 0"));

        // Concise post-processing (what BashConciseTool::run() does)
        bash.output_for_prompt = format_concise_foreground_prompt(&bash);

        // to_prompt_format() is a passthrough
        let prompt = crate::types::output::ToolOutput::Bash(bash).to_prompt_format();
        assert!(
            prompt.starts_with("Exit code: 0"),
            "Should start with concise header, got: {prompt}"
        );
        assert_eq!(
            prompt.matches("exit:").count() + prompt.matches("Exit code:").count(),
            1,
            "Should have exactly one header, got: {prompt}"
        );
    }

    fn default_prompt_with_notices(bash: &BashOutput, notices: &str) -> String {
        format!(
            "{}\n{notices}",
            crate::implementations::grok_build::bash::format_default_prompt(
                bash, /* append_noop_reminder */ false,
            ),
        )
    }

    // GitHub #367: grok_build appends a stray-file notice to output_for_prompt.
    // Concise overwrites that field; this test fails if the overwrite drops it.
    #[test]
    fn concise_overwrite_preserves_untracked_root_notice() {
        let mut bash = make_bash(1, "failed\n");
        bash.output_for_prompt = default_prompt_with_notices(
            &bash,
            "Newly created untracked files at the git working tree root: then",
        );
        apply_concise_output_for_prompt(&mut bash);
        let prompt = &bash.output_for_prompt;
        assert!(
            prompt.starts_with("Exit code: 1"),
            "concise header must remain, got: {prompt}"
        );
        assert!(
            prompt.contains("Newly created untracked files at the git working tree root: then"),
            "concise overwrite must keep grok_build stray-file notice; got: {prompt}"
        );
    }

    // Write-set / read-only notices can land with no untracked-root line (tracked edits).
    #[test]
    fn concise_overwrite_preserves_write_set_notice() {
        let notices = [
            "Subagent shell cannot write outside the assigned write set: then (allowed: src/allowed.rs). The files were left on disk.",
            "Read-only subagent shell cannot modify the git worktree: then. The files were left on disk.",
        ];
        for notice in notices {
            let mut bash = make_bash(1, "failed\n");
            bash.output_for_prompt = default_prompt_with_notices(&bash, notice);
            apply_concise_output_for_prompt(&mut bash);
            let prompt = &bash.output_for_prompt;
            assert!(
                prompt.starts_with("Exit code: 1"),
                "concise header must remain, got: {prompt}"
            );
            assert!(
                prompt.contains(notice),
                "concise overwrite must keep grok_build write-set notice; got: {prompt}"
            );
        }
    }

    #[test]
    fn concise_overwrite_preserves_untracked_and_write_set_notices() {
        let mut bash = make_bash(1, "failed\n");
        bash.output_for_prompt = default_prompt_with_notices(
            &bash,
            "Newly created untracked files at the git working tree root: then\n\
             Subagent shell cannot write outside the assigned write set: then (allowed: src/allowed.rs). The files were left on disk.",
        );
        apply_concise_output_for_prompt(&mut bash);
        let prompt = &bash.output_for_prompt;
        assert!(
            prompt.starts_with("Exit code: 1"),
            "concise header must remain, got: {prompt}"
        );
        assert!(
            prompt.contains("Newly created untracked files at the git working tree root: then"),
            "concise overwrite must keep grok_build stray-file notice; got: {prompt}"
        );
        assert!(
            prompt.contains(
                "Subagent shell cannot write outside the assigned write set: then (allowed: src/allowed.rs). The files were left on disk."
            ),
            "concise overwrite must keep grok_build write-set notice; got: {prompt}"
        );
    }
}

//! Subagent role and persona configuration types.

use std::path::PathBuf;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;

const MAX_DESCRIPTION_LEN: usize = 1024;

fn cap_string(s: String, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        return s;
    }
    s.chars().take(max_len).collect()
}

fn extract_first_paragraph(body: &str) -> Option<String> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;

    let mut skip_depth = 0usize;
    let mut image_depth = 0usize;
    let mut capturing = false;
    let mut buf = String::new();

    for event in Parser::new_ext(body, options) {
        match event {
            Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => skip_depth += 1,
            Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => {
                skip_depth = skip_depth.saturating_sub(1);
            }
            Event::Start(Tag::Paragraph) if skip_depth == 0 => {
                capturing = true;
                buf.clear();
            }
            Event::End(TagEnd::Paragraph) if capturing => {
                let text = buf.split_whitespace().collect::<Vec<_>>().join(" ");
                if !text.is_empty() {
                    return Some(cap_string(text, MAX_DESCRIPTION_LEN));
                }
                capturing = false;
            }
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => image_depth = image_depth.saturating_sub(1),
            Event::Text(t) | Event::Code(t) if capturing && image_depth == 0 => buf.push_str(&t),
            Event::SoftBreak | Event::HardBreak if capturing => buf.push(' '),
            _ => {}
        }
    }
    None
}

/// A declarative subagent role definition from config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SubagentRole {
    pub description: String,
    #[serde(default)]
    pub default_capability_mode: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub prompt_file: Option<String>,
    #[serde(default)]
    pub default_isolation: Option<String>,
    #[serde(skip)]
    pub source_dir: Option<PathBuf>,
}

/// A named persona/SOUL definition controlling tone, style, and behavior.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SubagentPersona {
    pub instructions: Option<String>,
    pub description: Option<String>,
    pub instructions_file: Option<String>,
    #[serde(default)]
    pub inputs: Vec<PersonaIOField>,
    #[serde(default)]
    pub outputs: Vec<PersonaIOField>,
    #[serde(default)]
    pub default_isolation: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(skip)]
    pub source_dir: Option<PathBuf>,
    #[serde(skip)]
    pub source_path: Option<String>,
}

/// A declared input or output for a persona.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PersonaIOField {
    pub name: String,
    #[serde(default = "PersonaIOField::default_io_type")]
    pub io_type: String,
    #[serde(default)]
    pub required: bool,
    pub description: String,
}

impl PersonaIOField {
    fn default_io_type() -> String {
        "file".to_string()
    }
}

impl SubagentPersona {
    /// Render a human-readable summary of this persona's IO contract.
    pub fn render_io_summary(&self, name: &str) -> String {
        let fallback;
        let desc = if let Some(d) = self.description.as_deref().filter(|s| !s.trim().is_empty()) {
            d
        } else {
            fallback = self
                .instructions
                .as_deref()
                .and_then(extract_first_paragraph);
            fallback.as_deref().unwrap_or("Custom persona")
        };
        let scope = match self.source_path.as_deref() {
            Some(path) if path.contains("/bundled/") => "[bundled]",
            Some(_) => "[user]",
            None => "[local]",
        };
        let mut lines = vec![format!("- **{name}** {scope}: {desc}")];
        if let Some(ref path) = self.source_path {
            lines.push(format!("  Path: {path}"));
        }
        if !self.inputs.is_empty() {
            lines.push("    Expects in prompt:".to_string());
            for io in &self.inputs {
                let req = if io.required { "REQUIRED" } else { "optional" };
                lines.push(format!(
                    "      - `{}` ({}, {}): {}",
                    io.name, io.io_type, req, io.description
                ));
            }
        }
        if !self.outputs.is_empty() {
            lines.push("    Produces:".to_string());
            for io in &self.outputs {
                let req = if io.required { "REQUIRED" } else { "optional" };
                lines.push(format!(
                    "      - `{}` ({}, {}): {}",
                    io.name, io.io_type, req, io.description
                ));
            }
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_and_persona_deserialize_and_render_summary() {
        let role: SubagentRole = toml::from_str(
            r#"
description = "Research agent"
default_capability_mode = "read-only"
"#,
        )
        .expect("role");
        assert_eq!(role.description, "Research agent");
        assert_eq!(role.default_capability_mode.as_deref(), Some("read-only"));

        let persona = SubagentPersona {
            instructions: Some("# Heading\n\nReviews diffs strictly.\n\nSecond para.".into()),
            ..Default::default()
        };
        let summary = persona.render_io_summary("reviewer");
        assert!(summary.contains("Reviews diffs strictly."));
    }
}

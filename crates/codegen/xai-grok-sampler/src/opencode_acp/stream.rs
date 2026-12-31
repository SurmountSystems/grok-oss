//! Map ACP `session/update` notifications into [`SamplingEvent`] deltas as they arrive.
//!
//! Text chunks become [`SamplingChannel::Text`]. Thought chunks become
//! [`SamplingChannel::Reasoning`]. Tool-call payloads are ignored here; see
//! [`super::tools`]. GitHub #373.

use serde::{Deserialize, Serialize};

use crate::events::{SamplingChannel, SamplingEvent};
use crate::types::RequestId;

/// ACP `session/update` params wrapper (`sessionId` + `update`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpSessionUpdateParams {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub update: AcpSessionUpdate,
}

/// ACP `session/update` body. Own types so this crate does not take
/// `agent-client-protocol` this wave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum AcpSessionUpdate {
    AgentMessageChunk {
        content: AcpContentBlock,
    },
    AgentThoughtChunk {
        content: AcpContentBlock,
    },
    UserMessageChunk {
        content: AcpContentBlock,
    },
    ToolCall {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default, rename = "rawInput")]
        raw_input: Option<serde_json::Value>,
        /// Present when ACP repeats `tool_call` with a terminal status.
        #[serde(default, rename = "rawOutput")]
        raw_output: Option<serde_json::Value>,
    },
    ToolCallUpdate {
        #[serde(rename = "toolCallId")]
        tool_call_id: String,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default, rename = "rawOutput")]
        raw_output: Option<serde_json::Value>,
    },
    #[serde(other)]
    Other,
}

impl AcpSessionUpdate {
    pub fn agent_text(text: impl Into<String>) -> Self {
        Self::AgentMessageChunk {
            content: AcpContentBlock::text(text),
        }
    }

    pub fn agent_thought(text: impl Into<String>) -> Self {
        Self::AgentThoughtChunk {
            content: AcpContentBlock::text(text),
        }
    }

    pub fn tool_call(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        raw_input: serde_json::Value,
    ) -> Self {
        Self::ToolCall {
            tool_call_id: tool_call_id.into(),
            title: Some(name.into()),
            kind: None,
            status: Some("pending".to_string()),
            raw_input: Some(raw_input),
            raw_output: None,
        }
    }

    /// Second `sessionUpdate: tool_call` with a terminal status (stdio mock path).
    pub fn tool_call_completed(tool_call_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::ToolCall {
            tool_call_id: tool_call_id.into(),
            title: Some(name.into()),
            kind: None,
            status: Some("completed".to_string()),
            raw_input: None,
            raw_output: None,
        }
    }

    pub fn tool_result(tool_call_id: impl Into<String>, raw_output: serde_json::Value) -> Self {
        Self::ToolCallUpdate {
            tool_call_id: tool_call_id.into(),
            status: Some("completed".to_string()),
            title: None,
            raw_output: Some(raw_output),
        }
    }

    fn content_delta(&self) -> Option<(SamplingChannel, &str)> {
        match self {
            Self::AgentMessageChunk { content } => {
                content.as_text().map(|t| (SamplingChannel::Text, t))
            }
            Self::AgentThoughtChunk { content } => {
                content.as_text().map(|t| (SamplingChannel::Reasoning, t))
            }
            Self::UserMessageChunk { .. }
            | Self::ToolCall { .. }
            | Self::ToolCallUpdate { .. }
            | Self::Other => None,
        }
    }
}

/// ACP content block. Only `type: text` becomes a delta this wave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AcpContentBlock {
    Text {
        text: String,
    },
    #[serde(other)]
    Other,
}

impl AcpContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text } => Some(text.as_str()),
            Self::Other => None,
        }
    }
}

/// Incremental mapper from ACP session updates into sampler events.
#[derive(Debug, Clone)]
pub struct AcpStreamMapper {
    request_id: RequestId,
    chunk_index: u64,
    started: bool,
    first_token: bool,
}

impl AcpStreamMapper {
    pub fn new(request_id: impl Into<RequestId>) -> Self {
        Self {
            request_id: request_id.into(),
            chunk_index: 0,
            started: false,
            first_token: false,
        }
    }

    pub fn request_id(&self) -> &RequestId {
        &self.request_id
    }

    /// Map one `session/update` as it arrives. Non-text updates yield nothing.
    pub fn push_update(&mut self, update: &AcpSessionUpdate) -> Vec<SamplingEvent> {
        let Some((channel, text)) = update.content_delta() else {
            return Vec::new();
        };
        if text.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.started {
            self.started = true;
            out.push(SamplingEvent::StreamStarted {
                request_id: self.request_id.clone(),
                timestamp_ms: jiff::Timestamp::now().as_millisecond(),
            });
        }
        if !self.first_token {
            self.first_token = true;
            out.push(SamplingEvent::FirstToken {
                request_id: self.request_id.clone(),
            });
        }
        let chunk_index = self.chunk_index;
        self.chunk_index = self.chunk_index.saturating_add(1);
        out.push(SamplingEvent::ChannelToken {
            request_id: self.request_id.clone(),
            channel,
            text: text.to_string(),
            chunk_index,
        });
        out
    }

    pub fn push_json(
        &mut self,
        value: &serde_json::Value,
    ) -> Result<Vec<SamplingEvent>, serde_json::Error> {
        let update = if value.get("update").is_some() {
            serde_json::from_value::<AcpSessionUpdateParams>(value.clone())?.update
        } else {
            serde_json::from_value::<AcpSessionUpdate>(value.clone())?
        };
        Ok(self.push_update(&update))
    }
}

/// Map a batch of updates in arrival order.
pub fn map_session_updates(
    request_id: impl Into<RequestId>,
    updates: impl IntoIterator<Item = AcpSessionUpdate>,
) -> Vec<SamplingEvent> {
    let mut mapper = AcpStreamMapper::new(request_id);
    let mut events = Vec::new();
    for update in updates {
        events.extend(mapper.push_update(&update));
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel_texts(events: &[SamplingEvent], want: SamplingChannel) -> Vec<&str> {
        events
            .iter()
            .filter_map(|ev| match ev {
                SamplingEvent::ChannelToken { channel, text, .. } if *channel == want => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn opencode_acp_streams_text_and_thinking_deltas() {
        let request_id = RequestId::from("opencode-stream-1");
        let events = map_session_updates(
            request_id.clone(),
            [
                AcpSessionUpdate::agent_thought("planning the reply"),
                AcpSessionUpdate::agent_text("hello "),
                AcpSessionUpdate::agent_text("from gemini"),
            ],
        );

        assert!(
            events.iter().any(|ev| matches!(
                ev,
                SamplingEvent::StreamStarted { request_id: id, .. } if id.as_str() == "opencode-stream-1"
            )),
            "first content must open the stream, got {events:?}"
        );
        assert!(
            events.iter().any(|ev| matches!(
                ev,
                SamplingEvent::FirstToken { request_id: id } if id.as_str() == "opencode-stream-1"
            )),
            "first content must emit FirstToken, got {events:?}"
        );
        assert_eq!(
            channel_texts(&events, SamplingChannel::Reasoning),
            vec!["planning the reply"],
            "thought chunks must land on Reasoning as they arrive"
        );
        assert_eq!(
            channel_texts(&events, SamplingChannel::Text),
            vec!["hello ", "from gemini"],
            "message chunks must land on Text as they arrive"
        );

        let mut mapper = AcpStreamMapper::new(request_id);
        let thought_json = serde_json::json!({
            "sessionId": "s-opencode",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": "still thinking" }
            }
        });
        let text_json = serde_json::json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "done" }
        });
        let from_json: Vec<SamplingEvent> = mapper
            .push_json(&thought_json)
            .expect("thought json")
            .into_iter()
            .chain(mapper.push_json(&text_json).expect("text json"))
            .collect();
        assert_eq!(
            channel_texts(&from_json, SamplingChannel::Reasoning),
            vec!["still thinking"]
        );
        assert_eq!(
            channel_texts(&from_json, SamplingChannel::Text),
            vec!["done"]
        );

        let ignored = mapper.push_update(&AcpSessionUpdate::tool_call(
            "tc-ignored",
            "read",
            serde_json::json!({"path": "/tmp/x"}),
        ));
        assert!(
            ignored.is_empty(),
            "tool calls are bridged in tools.rs, not as text deltas: {ignored:?}"
        );
    }
}

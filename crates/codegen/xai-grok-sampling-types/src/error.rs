//! TODO: Move from xai-grok-shell/src/sampling/error.rs

use std::fmt;

use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use xai_circuit_breaker::RetryPolicy;

use crate::provider_error::{parse_provider_error, parse_provider_error_str};

pub type Result<T> = std::result::Result<T, SamplingError>;

/// Why the model's response was classified as "empty" by [`ConversationResponse::empty_reason`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::AsRefStr, strum::IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum EmptyReason {
    /// The model emitted reasoning tokens but produced no visible content and no tool calls.
    /// The stream completed normally (has `finish_reason`).
    ReasoningOnly,
    /// The stream carried at least one `choice` but the final assistant message has empty `content` and no tool calls (and no reasoning).
    NoVisibleContent,
}
impl fmt::Display for EmptyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_ref())
    }
}

/// Structured context captured at L2 stream completion time when the response is classified as empty.
/// Carries everything needed to root-cause the issue from a single log line or error payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmptyResponseContext {
    pub reason: EmptyReason,
    /// Whether the response contained reasoning tokens.
    pub had_reasoning: bool,
    /// Byte length of the accumulated `content` string (0 for truly empty).
    pub content_len: usize,
    /// Number of tool calls in the final response.
    pub tool_call_count: usize,
    /// The `finish_reason` from the stream, if any.
    pub finish_reason: Option<String>,
    /// Token usage from the response (when available).
    pub completion_tokens: Option<u32>,
    pub reasoning_tokens: Option<u32>,
    pub prompt_tokens: Option<u32>,
    /// Model that produced the response.
    pub model: String,
    /// Whether at least one `choice` was seen in the stream.
    pub first_choice_seen: bool,
}

impl EmptyResponseContext {
    pub fn finish_reason_str(&self) -> &str {
        self.finish_reason.as_deref().unwrap_or("none")
    }
}

/// Model metadata from response headers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResponseModelMetadata {
    pub context_window: Option<u64>,
    pub max_completion_tokens: Option<u32>,
    /// `x-models-etag`: triggers model catalog refresh when changed.
    pub models_etag: Option<String>,
}

/// Wire-credential provenance of a request that failed authentication. A 401 for a request that went out with no
/// credential header is not evidence against the credential itself. Such a send is fail-closed: the bearer resolver had
/// nothing wire-valid. Retry policies use this to avoid charging credential-rejection budgets for such sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SentCredential {
    /// The request carried a credential; the server rejected it.
    Sent,
    /// The request went out with no credential header.
    Missing,
    /// Provenance unknown (synthesized or legacy errors).
    /// Retry policies treat this like [`SentCredential::Sent`]: fail closed toward terminating rather than retrying forever.
    #[default]
    Unknown,
}

/// Hand-written so an unrecognized value from a newer peer degrades to `Unknown` instead of failing the whole containing payload.
/// `#[serde(other)]` is not available on externally-tagged enums.
impl<'de> Deserialize<'de> for SentCredential {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Ok(
            match std::borrow::Cow::<str>::deserialize(deserializer)?.as_ref() {
                "sent" => Self::Sent,
                "missing" => Self::Missing,
                _ => Self::Unknown,
            },
        )
    }
}

impl SentCredential {
    /// Classify from the credential fragment captured when the request was built (`None` means no credential header was stamped on the wire).
    pub fn from_sent_fragment(fragment: Option<&str>) -> Self {
        if fragment.is_some() {
            Self::Sent
        } else {
            Self::Missing
        }
    }

    pub fn is_missing(self) -> bool {
        matches!(self, Self::Missing)
    }

    /// By reference so it can serve as a serde `skip_serializing_if`.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }
}

/// Display prefix of [`SamplingError::Serialization`].
/// Shared with the variant's `#[error(...)]` template so [`SamplingError::serialization_from_rendered`] can never drift from what Display emits.
const SERIALIZATION_DISPLAY_PREFIX: &str = "serialization error: ";

/// Display text of [`SamplingError::MaxTokensTruncation`].
/// Public: the pager sniffs it to recover the kind from rails predating the typed `errorKind` field.
/// Sharing the const with the `#[error(...)]` template prevents drift.
pub const MAX_TOKENS_TRUNCATION_MESSAGE: &str = "response truncated by max_tokens";

#[derive(Debug, Error)]
pub enum SamplingError {
    #[error("{message}")]
    Auth {
        message: String,
        /// Whether the rejected request carried a credential.
        credential: SentCredential,
    },
    #[error("invalid client configuration: {0}")]
    InvalidConfiguration(&'static str),
    /// The model's mTLS endpoint or local client identity cannot be used safely.
    #[error("invalid mTLS client configuration: {0}")]
    MtlsConfiguration(String),
    #[error("request error: {0}")]
    Http(reqwest::Error),
    #[error("{prefix}{0}", prefix = SERIALIZATION_DISPLAY_PREFIX)]
    Serialization(serde_json::Error),
    /// `status` is formatted via [`format_http_status`] so Cloudflare edge
    /// codes (521, …) never render as `<unknown status code>`.
    #[error("API error (status {}): {message}", format_http_status(*status))]
    Api {
        status: StatusCode,
        message: String,
        model_metadata: Option<ResponseModelMetadata>,
        /// Parsed from the `Retry-After` response header (seconds).
        retry_after_secs: Option<u64>,
        /// Parsed from the `x-should-retry` response header. `Some(true)`: transient, retry may help. `Some(false)`:
        /// request-content error, don't retry. `None`: header absent (old server or non-proxy origin).
        should_retry: Option<bool>,
        /// The error envelope's `code` slot; `None` when the body has no envelope or carries no code.
        /// Dedicated code slots (nested envelopes, Responses-stream error events) pass through verbatim.
        /// The flat envelope's `code` slot is overloaded, so only semantic values surface from it.
        error_code: Option<ApiErrorCode>,
    },
    #[error("reqwest error stream: {0}")]
    EventStreamError(String),
    /// Server-side stream error (sent as JSON within the SSE stream)
    #[error("stream error ({error_type}): {message}")]
    StreamError {
        error_type: String,
        message: String,
        /// The stream error envelope's `code` slot, when present.
        code: Option<ApiErrorCode>,
    },
    /// Per-chunk idle timeout: no SSE chunk received from the model within the configured deadline.
    /// NOT retryable: the model (or network path) is stuck, and replaying the same request would likely stall again.
    #[error("inference idle timeout after {elapsed_secs}s with no chunks")]
    IdleTimeout { elapsed_secs: u64 },
    #[error("empty response from model ({})", context.reason)]
    EmptyResponse { context: EmptyResponseContext },
    #[error("{text}", text = MAX_TOKENS_TRUNCATION_MESSAGE)]
    MaxTokensTruncation,
    /// A confident server-reported doom loop on the attempt (mid-stream or on the completed response). Carries the raw
    /// trigger labels (never generation content) and, for telemetry only, the stream chunk index the mid-stream abort fired
    /// at. `aborted_at_chunk` is `None` when the signal was only seen on the completed response.
    #[error("doom loop detected: {}", triggers.join(", "))]
    DoomLoopDetected {
        triggers: Vec<String>,
        aborted_at_chunk: Option<u64>,
    },
    /// Client-side sentence loop in streaming assistant or thought text.
    /// Fatal: stop the turn. Not the server doom-loop resample path.
    #[error("{}", REPETITIVE_GENERATION_USER_MESSAGE)]
    RepetitiveGeneration {
        /// `text` or `reasoning`. Labels only; never generation content.
        channel: String,
        aborted_at_chunk: Option<u64>,
    },
}

/// Operator-facing stop when the stream was repeating the same sentence.
pub const REPETITIVE_GENERATION_USER_MESSAGE: &str =
    "Stopped: the reply was repeating the same sentence.";

/// Semantic `error.code` the server stamps on invalid-image rejections, on both non-stream error bodies and mid-stream SSE error events.
pub const INVALID_IMAGE_ERROR_CODE: &str = "invalid_image";

/// Content path some upstream providers key codeless image rejections on (`.image.source.base64.data`/`.url`). Those
/// arrive as `invalid_request_error` with no `error.code`, so [`INVALID_IMAGE_ERROR_CODE`] misses them. The fragment
/// appears only when the request carried an image, so stripping is safe recovery.
const IMAGE_CONTENT_PATH_MARKER: &str = ".image.source.";

/// Size-error decision map for callers choosing a remedy: 413 status or byte-size code: strip inline images and retry
/// once. Detected by [`SamplingError::is_payload_too_large`] and [`SamplingError::is_byte_size_overflow_coded`];
/// Token-tier code or token/size text: fail fast via [`SamplingError::is_retry_vetoed`].
pub fn is_size_overflow_error_code(code: &str) -> bool {
    is_byte_size_overflow_error_code(code)
        // Token-tier slugs: size overflows image stripping cannot remedy.
        || code.eq_ignore_ascii_case("exceed_context_size_error")
        || code.eq_ignore_ascii_case("context_length_exceeded")
}

/// 413-style subset of [`is_size_overflow_error_code`]: byte-or-count caps where stripping inline images may shrink the request under the limit.
/// Token-tier codes are excluded: images barely move token counts.
fn is_byte_size_overflow_error_code(code: &str) -> bool {
    code.parse::<u16>() == Ok(StatusCode::PAYLOAD_TOO_LARGE.as_u16())
        || code.eq_ignore_ascii_case("payload_too_large")
        || code.eq_ignore_ascii_case("request_too_large")
}

/// A wire `error.code`, parsed once at the boundary so classification compares variants instead of strings.
/// `#[non_exhaustive]`: the next semantic code is a new variant, not another const and `||` chain.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApiErrorCode {
    /// The server rejected an image ([`INVALID_IMAGE_ERROR_CODE`]).
    InvalidImage,
    /// A size-overflow code ([`is_size_overflow_error_code`]).
    /// Carries the verbatim wire code so serialization stays byte-identical.
    ContextOverflow(String),
    /// Any other wire code, preserved verbatim (Responses-stream error events pass arbitrary codes through).
    Other(String),
}

impl ApiErrorCode {
    pub fn parse(code: &str) -> Self {
        match code {
            INVALID_IMAGE_ERROR_CODE => Self::InvalidImage,
            c if is_size_overflow_error_code(c) => Self::ContextOverflow(c.to_string()),
            _ => Self::Other(code.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::InvalidImage => INVALID_IMAGE_ERROR_CODE,
            Self::ContextOverflow(code) | Self::Other(code) => code,
        }
    }

    /// `true` for size-overflow codes; see [`is_size_overflow_error_code`].
    pub fn is_size_overflow(&self) -> bool {
        matches!(self, Self::ContextOverflow(_))
    }

    /// `true` for the byte-size subset of size-overflow codes; see `is_byte_size_overflow_error_code`.
    pub fn is_byte_size_overflow(&self) -> bool {
        matches!(self, Self::ContextOverflow(code) if is_byte_size_overflow_error_code(code))
    }
}

/// Serializes as the plain wire string, so `Option<ApiErrorCode>` fields are byte-identical on the wire to the `Option<String>` they replaced.
impl Serialize for ApiErrorCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ApiErrorCode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self::parse(&String::deserialize(d)?))
    }
}

impl SamplingError {
    /// Auth error of unknown wire provenance.
    /// Used by paths that never sent a request (config validation, cancellation, actor teardown) or that lost the provenance (legacy round trips).
    pub fn auth_unknown(message: impl Into<String>) -> Self {
        Self::Auth {
            message: message.into(),
            credential: SentCredential::Unknown,
        }
    }

    /// Auth error with the wire provenance of the request that was sent.
    /// Prefer this over [`Self::auth_unknown`] at every site that saw the outbound headers.
    pub fn auth(message: impl Into<String>, credential: SentCredential) -> Self {
        Self::Auth {
            message: message.into(),
            credential,
        }
    }

    /// Display plus the hidden source() chain.
    ///
    /// reqwest Error Display hides DNS/connect causes on source().
    pub fn detail_with_causes(&self) -> String {
        match self {
            Self::Http(err) => {
                let mut msg = self.to_string();
                let mut source = std::error::Error::source(err);
                while let Some(cause) = source {
                    msg.push_str(": ");
                    msg.push_str(&cause.to_string());
                    source = cause.source();
                }
                msg
            }
            _ => self.to_string(),
        }
    }

    /// Rebuild a `Serialization` error from a rendered message for non-`Clone` contexts; it must stay `Serialization` so it remains non-retryable.
    pub fn serialization_message(msg: impl fmt::Display) -> Self {
        Self::Serialization(serde::de::Error::custom(msg))
    }

    /// Rebuild from this variant's full rendered Display (e.g. a round-tripped `SamplingErrorInfo` message).
    /// Strips the Display prefix so the rebuilt error does not render it twice.
    pub fn serialization_from_rendered(rendered: &str) -> Self {
        Self::serialization_message(
            rendered
                .strip_prefix(SERIALIZATION_DISPLAY_PREFIX)
                .unwrap_or(rendered),
        )
    }

    pub fn is_auth_error(&self) -> bool {
        // 401 Unauthorized always means credentials were rejected (refresh /
        // re-auth). Bare 403 Forbidden is usually policy (content-safety,
        // ZDR, remote settings) and must not trigger OIDC refresh or
        // auth_required teardown. Exception: some gateways return 403 with a
        // credentials-rejected body (`unauthenticated:bad-credentials`,
        // "OAuth2 access token could not be validated"). Console `api.x.ai`
        // can return HTTP 400 Incorrect API key / invalid_api_key — same class
        // as 401. Credit-exhausted 403 wording is not auth (failover / plain
        // credits). Bare 400 is not auth.
        match self {
            SamplingError::Auth { .. } => true,
            SamplingError::Api {
                status, message, ..
            } => {
                *status == StatusCode::UNAUTHORIZED
                    || ((*status == StatusCode::FORBIDDEN || *status == StatusCode::BAD_REQUEST)
                        && is_credentials_rejected_message(message)
                        && !is_credit_exhausted_message(message))
            }
            _ => false,
        }
    }

    pub fn is_rate_limited(&self) -> bool {
        matches!(
            self,
            SamplingError::Api {
                status: StatusCode::TOO_MANY_REQUESTS,
                ..
            }
        )
    }

    /// True when the model or gateway reports capacity / overload.
    ///
    /// Stream errors classify on `error_type` only (`overloaded_error`,
    /// `service_unavailable_error`). HTTP 529 is always capacity. Other 5xx
    /// bodies classify when the message names those same types or
    /// "overloaded". A 4xx that merely mentions the word is a request
    /// error, not capacity.
    pub fn is_overloaded(&self) -> bool {
        match self {
            SamplingError::StreamError { error_type, .. } => {
                error_type == "overloaded_error" || error_type == "service_unavailable_error"
            }
            SamplingError::Api {
                status, message, ..
            } => {
                status.as_u16() == 529
                    || (status.is_server_error() && api_message_is_overloaded(message))
            }
            SamplingError::Auth { .. }
            | SamplingError::InvalidConfiguration(_)
            | SamplingError::MtlsConfiguration(_)
            | SamplingError::Http(_)
            | SamplingError::Serialization(_)
            | SamplingError::EventStreamError(_)
            | SamplingError::IdleTimeout { .. }
            | SamplingError::EmptyResponse { .. }
            | SamplingError::MaxTokensTruncation
            | SamplingError::DoomLoopDetected { .. }
            | SamplingError::RepetitiveGeneration { .. } => false,
        }
    }

    pub fn is_payload_too_large(&self) -> bool {
        matches!(
            self,
            SamplingError::Api {
                status: StatusCode::PAYLOAD_TOO_LARGE,
                ..
            }
        )
    }

    /// `true` when the error looks like a connection reset or broken pipe during request upload.
    /// That is the pattern nginx produces when it rejects an oversized payload by closing the connection instead of responding 413.
    /// Timeouts and connect failures are excluded: those are unrelated to payload size and stripping images on them would lose context for no reason.
    pub fn is_likely_body_rejected(&self) -> bool {
        match self {
            SamplingError::Http(err) => {
                // `is_request()` covers broken-pipe / connection-reset during body upload
                // `is_body()` covers stream-write failures
                // Timeouts and connect errors are excluded: those are unrelated
                (err.is_request() || err.is_body()) && !err.is_timeout() && !err.is_connect()
            }
            _ => false,
        }
    }

    /// The server rejected the request: the conversation history contains `encrypted_content` from a model family the current model cannot decrypt.
    /// Never retryable: the user must start a new session.
    pub fn is_encrypted_content_error(&self) -> bool {
        matches!(
                    self,
                    SamplingError::Api {
                        status: StatusCode::BAD_REQUEST,
                        message,
                        ..
                    }
        if message.contains("encrypted_content")
                )
    }

    /// The server rejected the request because an image could not be processed. [`INVALID_IMAGE_ERROR_CODE`] is the signal.
    /// Some provider passthroughs stamp neither, keying image rejections on the [`IMAGE_CONTENT_PATH_MARKER`] content path
    /// instead. Recovery destroys request images, so unexpected statuses (422, 415,...) fail closed.
    pub fn is_image_processing_error(&self) -> bool {
        match self {
            SamplingError::Api {
                status,
                message,
                error_code,
                ..
            } if matches!(status.as_u16(), 400 | 500) => {
                *error_code == Some(ApiErrorCode::InvalidImage)
                    || message.contains("Could not process image")
                    || message.contains(IMAGE_CONTENT_PATH_MARKER)
            }
            SamplingError::StreamError { code, .. } => *code == Some(ApiErrorCode::InvalidImage),
            // Explicit like `is_retryable`: a new variant must state its image classification instead of silently defaulting to false
            SamplingError::Api { .. }
            | SamplingError::Auth { .. }
            | SamplingError::InvalidConfiguration(_)
            | SamplingError::MtlsConfiguration(_)
            | SamplingError::Http(_)
            | SamplingError::Serialization(_)
            | SamplingError::EventStreamError(_)
            | SamplingError::IdleTimeout { .. }
            | SamplingError::EmptyResponse { .. }
            | SamplingError::MaxTokensTruncation
            | SamplingError::DoomLoopDetected { .. }
            | SamplingError::RepetitiveGeneration { .. } => false,
        }
    }

    pub fn is_retryable(&self) -> bool {
        match self {
            SamplingError::Auth { .. } => false,
            SamplingError::InvalidConfiguration(_) => false,
            SamplingError::MtlsConfiguration(_) => false,
            SamplingError::Http(err) => is_retryable_reqwest(err),
            SamplingError::Serialization(_) => false,
            SamplingError::Api { status, .. } => is_retryable_api_status(*status),
            SamplingError::EventStreamError(_) => true,
            SamplingError::StreamError { .. } => true,
            SamplingError::IdleTimeout { .. } => false,
            SamplingError::EmptyResponse { .. } => true,
            SamplingError::MaxTokensTruncation => false,
            SamplingError::DoomLoopDetected { .. } => true,
            SamplingError::RepetitiveGeneration { .. } => false,
        }
    }

    /// Whether retry is explicitly vetoed: auth, credits exhausted, a
    /// `x-should-retry: false` header, or a context-length overflow.
    /// Do not auto-retry these as transport flakiness.
    pub fn is_retry_vetoed(&self) -> bool {
        matches!(self, Self::Auth { .. })
            || self.is_credit_exhausted()
            || self.should_retry_header() == Some(false)
            || self.is_context_length_error()
    }

    pub fn model_metadata(&self) -> Option<&ResponseModelMetadata> {
        match self {
            SamplingError::Api { model_metadata, .. } => model_metadata.as_ref(),
            _ => None,
        }
    }

    pub fn retry_after(&self) -> Option<u64> {
        match self {
            SamplingError::Api {
                retry_after_secs, ..
            } => *retry_after_secs,
            _ => None,
        }
    }

    /// Server hint on whether this error is worth retrying.
    pub fn should_retry_header(&self) -> Option<bool> {
        match self {
            SamplingError::Api { should_retry, .. } => *should_retry,
            _ => None,
        }
    }

    /// True when this error is a context-window/size overflow (deterministic; don't retry the same payload). Exception: a 429
    /// carrying `Retry-After` with no structured size code does not classify. Retry loops back off instead of fast-failing,
    /// and the compaction classifier stays transient instead of stepping the input ladder.
    pub fn is_context_length_error(&self) -> bool {
        match self {
            SamplingError::Api {
                status,
                message,
                retry_after_secs,
                error_code,
                ..
            } => {
                let size_coded = error_code
                    .as_ref()
                    .is_some_and(ApiErrorCode::is_size_overflow);
                if *status == StatusCode::TOO_MANY_REQUESTS
                    && retry_after_secs.is_some()
                    && !size_coded
                {
                    return false;
                }
                size_coded || is_context_length_error(message)
            }
            SamplingError::StreamError { message, code, .. } => {
                code.as_ref().is_some_and(ApiErrorCode::is_size_overflow)
                    || is_context_length_error(message)
            }
            // Explicit so a new variant must state its size classification.
            SamplingError::Auth { .. }
            | SamplingError::InvalidConfiguration(_)
            | SamplingError::MtlsConfiguration(_)
            | SamplingError::Http(_)
            | SamplingError::Serialization(_)
            | SamplingError::EventStreamError(_)
            | SamplingError::IdleTimeout { .. }
            | SamplingError::EmptyResponse { .. }
            | SamplingError::MaxTokensTruncation
            | SamplingError::DoomLoopDetected { .. }
            | SamplingError::RepetitiveGeneration { .. } => false,
        }
    }

    /// Structured 413-style rejection on the envelope or stream event: a byte-tier cap, so image stripping may fix it (unlike token overflows).
    pub fn is_byte_size_overflow_coded(&self) -> bool {
        match self {
            SamplingError::Api { error_code, .. } => error_code
                .as_ref()
                .is_some_and(ApiErrorCode::is_byte_size_overflow),
            SamplingError::StreamError { code, .. } => code
                .as_ref()
                .is_some_and(ApiErrorCode::is_byte_size_overflow),
            // Explicit so a new variant must state its size classification.
            SamplingError::Auth { .. }
            | SamplingError::InvalidConfiguration(_)
            | SamplingError::MtlsConfiguration(_)
            | SamplingError::Http(_)
            | SamplingError::Serialization(_)
            | SamplingError::EventStreamError(_)
            | SamplingError::IdleTimeout { .. }
            | SamplingError::EmptyResponse { .. }
            | SamplingError::MaxTokensTruncation
            | SamplingError::DoomLoopDetected { .. }
            | SamplingError::RepetitiveGeneration { .. } => false,
        }
    }

    /// Transient xAI 500 while generating tokens. Retry with the transport
    /// cap. This is not context-length, idle timeout, or serialization.
    pub fn is_token_generation_internal_error(&self) -> bool {
        match self {
            SamplingError::Api {
                status, message, ..
            } => status.as_u16() == 500 && is_token_generation_internal_error(message),
            SamplingError::StreamError { message, .. } => {
                is_token_generation_internal_error(message)
            }
            _ => false,
        }
    }

    /// True when the provider rejected the request because the account is out
    /// of credits or over its spending limit (not a transient throttle).
    ///
    /// Used by multi-key failover: another credential with remaining balance
    /// may still succeed. Matches 402 Payment Required and credit-flavored
    /// 403/429 bodies (OpenRouter and xAI Build wording). HTTP 5xx stays a
    /// gateway outage. Stream and auth errors have no status, so a named 502
    /// wrap is not billing-empty and a named 402 still is.
    pub fn is_credit_exhausted(&self) -> bool {
        match self {
            SamplingError::Api {
                status, message, ..
            } => is_credit_exhausted_status_and_message(status.as_u16(), message),
            SamplingError::StreamError { message, .. } | SamplingError::Auth { message, .. } => {
                is_credit_exhausted_statusless_message_allow_bare_credit_wording(message)
            }
            _ => false,
        }
    }
}

impl From<reqwest::Error> for SamplingError {
    fn from(value: reqwest::Error) -> Self {
        Self::Http(value)
    }
}

impl From<serde_json::Error> for SamplingError {
    fn from(value: serde_json::Error) -> Self {
        tracing::debug!("Serde deserialization error: {:?}", &value);
        Self::Serialization(value)
    }
}

/// OpenAI-standard provider error format: `{"error": {"message": "...", "type": "..."}}`.
#[derive(Debug, Deserialize)]
struct ErrorResponse {
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    message: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    /// Semantic code (e.g. [`INVALID_IMAGE_ERROR_CODE`]), distinct from the `type` slot.
    #[serde(default, deserialize_with = "lenient_code")]
    code: Option<String>,
}

/// Flat error from the Grok proxy/gateway: `{"code": "...", "error": "..."}`. Flat bodies with a non-string code (e.g.
/// `{"code":429,"error":"... [WKE=...]"}`) must keep failing this parse so they reach the provider fallback. The fallback
/// strips `[WKE=...]` markers and lifts slugs; routing them through the rigid path would leak raw markers to users.
#[derive(Debug, Deserialize)]
struct FlatErrorResponse {
    error: String,
    #[serde(default)]
    code: Option<String>,
}

/// Some provider dialects put non-strings in the nested `code` slot (e.g. `"code": 429`).
/// A strict `Option<String>` would fail the whole envelope parse and demote a retryable stream error to a fatal `Serialization` error.
/// Swallow non-string codes instead of rejecting the envelope.
fn lenient_code<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Some(s),
        _ => None,
    })
}

/// Fields extracted from an error payload by [`try_parse_error`].
struct ParsedError {
    error_type: String,
    message: String,
    /// The envelope's `code` slot: nested envelopes pass through verbatim.
    /// The flat envelope's slot is overloaded (gRPC kebab codes, type slots), so only semantic values surface from it.
    code: Option<ApiErrorCode>,
}

/// Extract the error fields from either error format.
fn try_parse_error(data: &str) -> Option<ParsedError> {
    if let Ok(resp) = serde_json::from_str::<ErrorResponse>(data) {
        return Some(ParsedError {
            error_type: resp.error.kind.unwrap_or_else(|| "unknown".to_string()),
            message: resp
                .error
                .message
                .unwrap_or_else(|| "unknown error".to_string()),
            code: resp.error.code.as_deref().map(ApiErrorCode::parse),
        });
    }
    if let Ok(flat) = serde_json::from_str::<FlatErrorResponse>(data) {
        let code = flat
            .code
            .as_deref()
            .map(ApiErrorCode::parse)
            .filter(|c| !matches!(c, ApiErrorCode::Other(_)));
        return Some(ParsedError {
            code,
            error_type: flat.code.unwrap_or_else(|| "server_error".to_string()),
            message: flat.error,
        });
    }
    None
}

/// Semantic `error.code` from a raw error body. Nested envelopes yield their code verbatim.
/// The flat envelope overloads its `code` slot with gRPC kebab codes and type slots, so only exact semantic values surface from it.
pub fn parse_error_code(bytes: &[u8]) -> Option<ApiErrorCode> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(try_parse_error)?
        .code
}

/// Max chars of a structured (JSON) error message shown to users.
pub const MAX_USER_ERROR_BODY_CHARS: usize = 280;

/// Known status phrases for non-IANA / Cloudflare edge codes that
/// [`StatusCode::canonical_reason`] does not know. Used so Display never
/// prints `<unknown status code>` for these outages.
///
/// See [Cloudflare HTTP status codes](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/)
/// (accessed: 2026-08-04).
pub fn http_status_label(code: u16) -> Option<&'static str> {
    match code {
        520 => Some("Web Server Returned an Unknown Error"),
        521 => Some("Web Server Is Down"),
        522 => Some("Connection Timed Out"),
        523 => Some("Origin Is Unreachable"),
        524 => Some("A Timeout Occurred"),
        525 => Some("SSL Handshake Failed"),
        526 => Some("Invalid SSL Certificate"),
        527 => Some("Railgun Error"),
        530 => Some("Origin DNS Error"),
        _ => None,
    }
}

/// Format an HTTP status for user-facing Display.
///
/// Prefers the IANA reason phrase, then our Cloudflare edge map, then the
/// bare code. Never emits `<unknown status code>`.
pub fn format_http_status(status: StatusCode) -> String {
    let code = status.as_u16();
    if let Some(reason) = status.canonical_reason() {
        format!("{code} {reason}")
    } else if let Some(label) = http_status_label(code) {
        format!("{code} {label}")
    } else {
        format!("{code}")
    }
}

/// Transient API / gateway statuses worth retrying with backoff.
///
/// Includes 429, common 5xx gateways, and Cloudflare edge 52x outage codes
/// (origin down, connect fail, timeout, …). Not every 5xx: 501 Not Implemented
/// stays non-retryable.
pub fn is_transient_api_status(code: u16) -> bool {
    matches!(code, 429 | 500 | 502..=504 | 520..=527 | 530)
}

/// Whether an HTTP status is worth retrying: the same 429 + any 5xx rule CCP
/// publishes in `x-should-retry`, minus Cloudflare's origin-TLS 525/526.
/// See [xAI Rate Limits](https://docs.x.ai/developers/rate-limits)
/// (accessed: 2026-08-12) for retry-after / 429; 52x pages are Cloudflare edge.
pub fn is_retryable_api_status(status: StatusCode) -> bool {
    RetryPolicy::edge_client().should_retry(status.as_u16())
}

/// True when the status is a Cloudflare-style origin/edge outage (52x), not
/// a normal app 5xx. Used for operator messaging.
pub fn is_edge_outage_status(code: u16) -> bool {
    matches!(code, 520..=527 | 530)
}

/// Plain-English terminal copy when retries on a connection/outage status
/// are exhausted (or the failure is surfaced after soft retries).
///
/// Prefer this over raw `API error (status …)` / Internal error JSON for
/// operator-facing toasts and RetryFailed chrome.
pub fn outage_exhausted_user_message(status: StatusCode, attempts: u32) -> String {
    let code = status.as_u16();
    let tries = attempts.max(1);
    let try_word = if tries == 1 { "try" } else { "tries" };
    format!("xAI connection failed after {tries} {try_word} (HTTP {code}). Try again shortly.")
}

/// Short status-based copy when the body is not a structured JSON error.
///
/// Edge proxies (Cloudflare 52x, 502/503/504) return HTML pages; we never sniff body text, so only the HTTP status drives this fallback.
pub fn status_user_message(status: StatusCode) -> String {
    match status.as_u16() {
        code @ 502..=504 => {
            format!("Grok is temporarily unavailable. Please try again in a moment. (HTTP {code}).")
        }
        // Upstream capacity, not an edge failure; see [`SamplingError::is_overloaded`]
        code @ 529 => {
            format!("Grok is temporarily overloaded. Please try again in a moment. (HTTP {code}).")
        }
        // Cloudflare 521: the origin refused the connection (Web Server Is Down).
        521 => format!("Connection to Grok failed: origin down. Please try again. (HTTP 521)."),
        // Cloudflare edge: origin unreachable or timed out (520, 522-524), or an edge-side 1xxx failure (530).
        code @ 520 | code @ 522..=524 | code @ 530 => {
            format!(
                "Connection to Grok timed out or was interrupted. Please try again. (HTTP {code})."
            )
        }
        // Cloudflare origin TLS (handshake / invalid certificate); not transient
        code @ 525 | code @ 526 => {
            format!("Secure connection to Grok failed. (HTTP {code}).")
        }
        code if status.is_server_error() => {
            format!("Something went wrong on the server (HTTP {code}).")
        }
        code => format!("Request failed (HTTP {code})."),
    }
}

fn truncate_user_error(s: &str) -> String {
    let s = s.trim();
    let count = s.chars().count();
    if count <= MAX_USER_ERROR_BODY_CHARS {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(MAX_USER_ERROR_BODY_CHARS).collect();
    out.push('\u{2026}');
    out
}

/// Format a known JSON error envelope; `None` if the body is not structured.
fn structured_error_message(bytes: &[u8]) -> Option<String> {
    let rigid = std::str::from_utf8(bytes).ok().and_then(try_parse_error);
    if let Some(ParsedError {
        error_type,
        message,
        ..
    }) = &rigid
        && message != "unknown error"
    {
        if let Some(inner) = parse_provider_error_str(message)
            && inner.message != *message
            && !inner.message_is_markup()
        {
            return Some(inner.display_message());
        }
        let msg = if error_type == "unknown" || error_type == "server_error" {
            message.clone()
        } else {
            format!("{error_type}: {message}")
        };
        return Some(truncate_user_error(&msg));
    }
    if let Some(parsed) = parse_provider_error(bytes)
        && !parsed.message_is_markup()
    {
        return Some(parsed.display_message());
    }
    rigid.map(|parsed| truncate_user_error(&parsed.message))
}

/// Parse an API error body into a short string. Only structured JSON error envelopes are surfaced. Non-JSON bodies (HTML
/// edge pages, plain text dumps) return a fixed placeholder, never the raw bytes. Prefer
/// [`user_facing_api_error_message`] when a status code is available.
pub fn parse_error_bytes(bytes: &[u8]) -> String {
    structured_error_message(bytes).unwrap_or_else(|| "upstream error".into())
}

/// User-facing message for a failed API call. Structured JSON error envelopes keep their message. Everything else
/// (including Cloudflare HTML) maps to a status-based string, with no body content matching.
pub fn user_facing_api_error_message(status: StatusCode, bytes: &[u8]) -> String {
    structured_error_message(bytes).unwrap_or_else(|| status_user_message(status))
}

pub fn try_parse_stream_error(data: &str) -> Option<SamplingError> {
    let ParsedError {
        error_type,
        message,
        code,
    } = try_parse_error(data)?;
    tracing::warn!(error_type, message, "Server-side stream error");
    Some(SamplingError::StreamError {
        error_type,
        message,
        code,
    })
}

/// Shared size-overflow text detector: a single definition (in the compaction engine) so the turn path and compaction loops can't drift.
pub use xai_grok_compaction::is_context_length_error;

/// xAI body when token generation fails with HTTP 500. Transient; retry with
/// the transport cap. Operator-visible Display is
/// `API error (status 500 Internal Server Error): error: Internal error during token generation`.
pub const TOKEN_GENERATION_INTERNAL_ERROR: &str = "Internal error during token generation";

/// True when the body is a transient token-generation 500, not a size overflow.
pub fn is_token_generation_internal_error(message: &str) -> bool {
    message.contains(TOKEN_GENERATION_INTERNAL_ERROR)
}

/// True when the error body says the **credentials themselves** were rejected
/// (invalid / unvalidated OAuth or API token), not a policy or credit denial.
///
/// xAI / cli-chat-proxy sometimes returns this on **HTTP 403** (not only 401),
/// e.g. `unauthenticated:bad-credentials: The OAuth2 access token could not be
/// validated.` Console `api.x.ai` can return **HTTP 400** `Incorrect API key
/// provided` / `invalid_api_key`. Bare "403 Forbidden", bare 400, and
/// content-safety / ZDR bodies must not match. Prefer this over status alone
/// so policy 403s stay non-auth.
pub fn is_credentials_rejected_message(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("bad-credentials")
        || m.contains("bad_credentials")
        || m.contains("oauth2 access token could not be validated")
        || m.contains("access token could not be validated")
        || m.contains("unauthenticated:bad-credentials")
        || m.contains("unauthenticated: bad-credentials")
        || m.contains("incorrect api key provided")
        || m.contains("invalid_api_key")
}

/// Credit / spending-limit wording shared by xAI Build, OpenRouter, SuperGrok
/// Heavy subscription caps, and proxies.
///
/// SuperGrok **Heavy / usage limit** bodies (e.g. "SuperGrok Heavy usage limit")
/// are treated as credit-exhausted so dual-auth can hop to a console key with
/// sticky memo — not only plain 429 throttle. Keep tight: bare 403 and
/// "usage guidelines" policy text must not match.
pub fn is_credit_exhausted_message(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("out of credits")
        || m.contains("run out of credits")
        || m.contains("spending-limit")
        || m.contains("spending limit")
        || m.contains("usage balance exhausted")
        // Subscription / SuperGrok Heavy caps ("…usage limit", not only "…reached").
        || m.contains("usage limit")
        || m.contains("heavy limit")
        || m.contains("resource_exhausted")
        || m.contains("insufficient credits")
        || m.contains("insufficient_quota")
        || m.contains("payment required")
        || m.contains("credit balance is too low")
        || m.contains("exceeded your current quota")
        || m.contains("add credits")
}

fn is_credit_exhausted_status_and_message(status: u16, message: &str) -> bool {
    if status == 402 {
        return true;
    }
    // HTTP 5xx / gateway outage is not billing empty. A 502 HTML or JSON body
    // that mentions payment / usage limit / add credits must not hop, mark
    // SuperGrok used up, or recode as HTTP 402.
    if is_server_or_gateway_outage_status(status) {
        return false;
    }
    // 403 is overloaded (policy, ZDR, credits). Only treat as credits when the
    // body says so — never promote bare 403 into failover. Credit-worded 429
    // and 400 stay on this list. 401 stays auth even if the body mentions credits.
    if matches!(status, 403 | 429 | 400) && is_credit_exhausted_message(message) {
        return true;
    }
    false
}

/// True when the HTTP status is a server or gateway outage (5xx), not a
/// billing-empty 402. Fail-open: these must not recode as used-up or hop.
pub fn is_server_or_gateway_outage_status(status: u16) -> bool {
    (500..600).contains(&status)
}

/// True when an error string names HTTP 5xx / Bad Gateway (compact ACP wrap,
/// Display prefix). Used so compact hop and compact copy do not recode 502 as
/// HTTP 402 when the body also says Payment Required.
pub fn message_names_server_or_gateway_outage(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("status 502")
        || lower.contains("http 502")
        || lower.contains("bad gateway")
        || lower.contains("status 503")
        || lower.contains("http 503")
        || lower.contains("status 504")
        || lower.contains("http 504")
        || lower.contains("status 500")
        || lower.contains("http 500")
        || lower.contains("(http 502)")
        || lower.contains("(http 503)")
        || lower.contains("(http 504)")
        || lower.contains("(http 500)")
}

/// True when the string names HTTP 402 (compact ACP wrap / Display prefix).
pub fn message_names_http_402(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("status 402") || lower.contains("http 402") || lower.contains("402 payment")
}

fn message_names_http_400_403_or_429(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("status 400")
        || lower.contains("http 400")
        || lower.contains("status 403")
        || lower.contains("http 403")
        || lower.contains("status 429")
        || lower.contains("http 429")
}

/// StreamError / Auth have no numeric status. A 5xx / Bad Gateway wrap is
/// not billing empty even if the body says Payment Required. Bare credit
/// wording (mid-stream JSON `Payment Required` with no status) still hops;
/// that is a stream credit event, not a gateway outage. Real `status 402`
/// still hops.
fn is_credit_exhausted_statusless_message_allow_bare_credit_wording(message: &str) -> bool {
    if message_names_server_or_gateway_outage(message) {
        return false;
    }
    message_names_http_402(message) || is_credit_exhausted_message(message)
}

/// Compact ACP wrap hop. Fail-open: bare "Payment Required" / "out of credits"
/// without HTTP 402 (or 400/403/429 plus credit wording) must not hop. A wrap
/// that names 5xx must not hop even with Payment Required. A wrap that names
/// `status 402` still hops.
pub fn is_credit_exhausted_compact_wrap(message: &str) -> bool {
    if message_names_server_or_gateway_outage(message) {
        return false;
    }
    if message_names_http_402(message) {
        return true;
    }
    message_names_http_400_403_or_429(message) && is_credit_exhausted_message(message)
}

/// True when the body is console team prepaid / console API credits copy
/// (team plus used-all-credits or monthly spending limit), not included
/// SuperGrok period limits empty and not SuperGrok dollar credits.
pub fn is_console_team_prepaid_message(message: &str) -> bool {
    let m = strip_api_error_status_prefix(message).to_ascii_lowercase();
    let names_team = m.contains("your team")
        || (m.contains("team") && (m.contains("credit") || m.contains("spending limit")));
    let names_team_prepaid = m.contains("used all available credits")
        || m.contains("monthly spending limit")
        || m.contains("purchase more credits");
    names_team && names_team_prepaid
}

/// Operator copy when a console team prepaid / console API credits 403 must
/// not be painted as included SuperGrok period limits empty.
pub fn console_team_prepaid_stay_on_supergrok_user_message() -> &'static str {
    CONSOLE_TEAM_PREPAID_STAY_ON_SUPERGROK
}

/// Same as [`credit_exhausted_user_message`], with a known included SuperGrok
/// period used percent from grok-oss (client printout, not xAI billing truth).
///
/// Fail-open: a client 100 printout must not recode this console team 403 as
/// SuperGrok included empty. `included_used_percent` documents the compact
/// chip; it is not xAI billing truth.
pub fn credit_exhausted_user_message_for_included_period(
    raw: &str,
    included_used_percent: Option<f64>,
) -> String {
    let _ = included_used_percent;
    credit_exhausted_user_message(raw)
}

/// Strip the [`SamplingError::Api`] Display wrap
/// (`API error (status 403 Forbidden): ...`) so terminal copy is the body only.
pub fn strip_api_error_status_prefix(raw: &str) -> &str {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("API error (status ")
        && let Some(idx) = rest.find("): ")
    {
        return rest[idx + 3..].trim();
    }
    s
}

/// Plain American English for credit / spending-limit failures.
///
/// Console team prepaid / console API credits 403 is not included SuperGrok
/// period limits empty. Stay on SuperGrok. Never invent Internal error JSON.
/// grok-oss remaining is a client printout, not xAI billing truth.
pub fn credit_exhausted_user_message(raw: &str) -> String {
    let body = strip_api_error_status_prefix(raw).trim();
    if is_console_team_prepaid_message(raw) || is_console_team_prepaid_message(body) {
        return CONSOLE_TEAM_PREPAID_STAY_ON_SUPERGROK.to_string();
    }
    if body.is_empty() {
        return TEAM_CREDIT_FALLBACK.to_string();
    }
    if is_credit_exhausted_message(body) {
        return format!("{body}. {TEAM_CREDIT_FALLBACK}");
    }
    body.to_string()
}

const CONSOLE_TEAM_PREPAID_STAY_ON_SUPERGROK: &str = "This HTTP 403 is console team prepaid / console API credits, not included SuperGrok period limits empty. \
Stay on SuperGrok. grok-oss remaining is a client printout, not xAI billing truth. \
Check the product Usage view for that workspace or console.x.ai Billing.";

const TEAM_CREDIT_FALLBACK: &str = "Your team has either used all available credits or \
reached its monthly spending limit. Add credits or raise the monthly spend limit on console.x.ai.";

/// Canned AUTO-compact credit lie (2026-08-21 operator shot). Keep the
/// exact string so paint/rewrite can recognize leftover shells.
pub const COMPACT_CREDIT_BLOCK_ADD_CREDITS_LIE: &str =
    "out of credits or over your spending limit. Add credits and retry.";

/// User-facing AUTO compact failure after a credit / payment-required /
/// spending-limit sampler response.
///
/// grok-oss remaining is a client printout, not xAI billing truth. Do not tell
/// the operator to add credits when the live compact chip already shows console
/// team prepaid remaining, and do not say SuperGrok is used up from that
/// printout.
pub fn compact_credit_block_user_message(
    upstream_error: Option<&str>,
    console_prepaid_remaining_cents: Option<i64>,
) -> String {
    let upstream = upstream_error.unwrap_or("").to_ascii_lowercase();
    // Gateway outage first: a 502 body that says Payment Required is not 402.
    if message_names_server_or_gateway_outage(&upstream) {
        let stay = "Stay on SuperGrok if that is the live identity.";
        return format!(
            "Compaction sampler got a gateway outage. \
             grok-oss remaining is a client printout, not xAI billing truth. \
             {stay} Check the product Usage view or console.x.ai Billing."
        );
    }
    let http_402 = upstream.contains("status 402")
        || upstream.contains("http 402")
        || upstream.contains("402 payment");
    let status = if http_402 {
        "HTTP 402 (payment required)"
    } else if upstream.contains("spending-limit") || upstream.contains("spending limit") {
        "a spending-limit response"
    } else {
        "a payment-required or spending-limit response"
    };
    let remaining_painted = console_prepaid_remaining_cents.is_some_and(|c| c > 0);
    let stay = "Stay on SuperGrok if that is the live identity.";
    if remaining_painted {
        format!(
            "Compaction sampler got {status}. \
             The live compact chip already shows console team prepaid remaining. \
             grok-oss remaining is a client printout, not xAI billing truth. \
             {stay} Check the product Usage view or console.x.ai Billing."
        )
    } else {
        format!(
            "Compaction sampler got {status}. \
             grok-oss remaining is a client printout, not xAI billing truth. \
             {stay} Check the product Usage view or console.x.ai Billing."
        )
    }
}

/// True when compact failure copy is the leftover "Add credits" lie, so paint
/// can rewrite it even if an older shell still emits the canned string.
pub fn is_compact_credit_block_add_credits_lie(error: &str) -> bool {
    let t = error.trim();
    t.eq_ignore_ascii_case(COMPACT_CREDIT_BLOCK_ADD_CREDITS_LIE)
        || t.to_ascii_lowercase()
            .contains("out of credits or over your spending limit")
}

/// Decide whether a [`reqwest::Error`] is worth retrying.
fn api_message_is_overloaded(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("overloaded") || lower.contains("service_unavailable_error")
}

pub fn is_retryable_reqwest(err: &reqwest::Error) -> bool {
    if err.is_timeout() || err.is_connect() {
        return true;
    }

    if err.is_status() {
        return err.status().is_some_and(is_retryable_api_status);
    }

    if err.is_request() || err.is_body() {
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overloaded_detects_stream_and_api_shapes() {
        assert!(
            SamplingError::StreamError {
                error_type: "overloaded_error".into(),
                message: "Overloaded".into(),
                code: None,
            }
            .is_overloaded()
        );
        assert!(
            SamplingError::Api {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: "stream error (overloaded_error): Overloaded".into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: None,
            }
            .is_overloaded()
        );
        assert!(
            SamplingError::Api {
                status: StatusCode::from_u16(529).unwrap(),
                message: "capacity".into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: None,
            }
            .is_overloaded()
        );
        assert!(
            SamplingError::Api {
                status: StatusCode::from_u16(529).unwrap(),
                message: "capacity".into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: None,
            }
            .is_retryable()
        );
        assert!(!SamplingError::auth_unknown("nope").is_overloaded());
        assert!(
            !SamplingError::Api {
                status: StatusCode::BAD_REQUEST,
                message: "invalid json".into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: None,
            }
            .is_overloaded()
        );
        // Only server errors classify on message text; a 4xx that merely mentions "overloaded" is a request error, not capacity
        assert!(
            !SamplingError::Api {
                status: StatusCode::BAD_REQUEST,
                message: "field `overloaded` is not a valid parameter".into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: None,
            }
            .is_overloaded()
        );
        // Stream errors classify on the parsed error_type only; a request-shaped stream error mentioning "overloaded" is not capacity
        assert!(
            !SamplingError::StreamError {
                error_type: "invalid_request_error".into(),
                message: "tool result mentions overloaded".into(),
                code: None,
            }
            .is_overloaded()
        );
        assert!(
            SamplingError::StreamError {
                error_type: "service_unavailable_error".into(),
                message: "upstream capacity".into(),
                code: None,
            }
            .is_overloaded()
        );
    }

    #[test]
    fn overloaded_message_matches_backend_variants() {
        // 5xx messages that classify as capacity.
        for msg in [
            "Overloaded",
            "stream error (overloaded_error): Overloaded",
            "overloaded_error",
            "service_unavailable_error: try again",
        ] {
            assert!(
                SamplingError::Api {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    message: msg.into(),
                    model_metadata: None,
                    retry_after_secs: None,
                    should_retry: None,
                    error_code: None,
                }
                .is_overloaded(),
                "expected overloaded for message: {msg}"
            );
        }
        // 5xx messages that do not.
        for msg in ["upstream connect timeout", "internal error"] {
            assert!(
                !SamplingError::Api {
                    status: StatusCode::INTERNAL_SERVER_ERROR,
                    message: msg.into(),
                    model_metadata: None,
                    retry_after_secs: None,
                    should_retry: None,
                    error_code: None,
                }
                .is_overloaded(),
                "expected not overloaded for message: {msg}"
            );
        }
    }

    #[test]
    fn retry_veto_covers_header_and_context_length() {
        let vetoed_by_header = SamplingError::Api {
            status: StatusCode::from_u16(529).unwrap(),
            message: "capacity".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: Some(false),
            error_code: None,
        };
        assert!(vetoed_by_header.is_retry_vetoed());

        let vetoed_by_context = SamplingError::Api {
            status: StatusCode::from_u16(529).unwrap(),
            message: "prompt is too long: 300000 tokens > 200000 maximum".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(vetoed_by_context.is_retry_vetoed());

        let not_vetoed = SamplingError::Api {
            status: StatusCode::from_u16(529).unwrap(),
            message: "capacity".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!not_vetoed.is_retry_vetoed());
    }

    #[test]
    fn tpm_429_with_retry_after_escapes_the_size_text_veto() {
        let tpm =
            |retry_after_secs: Option<u64>, error_code: Option<ApiErrorCode>| SamplingError::Api {
                status: StatusCode::TOO_MANY_REQUESTS,
                message: "Request too large for model: Limit 30000, Requested 50000 \
                          tokens per min"
                    .into(),
                model_metadata: None,
                retry_after_secs,
                should_retry: None,
                error_code,
            };
        // Retry-After promises capacity later; size wording alone must not fast-fail the backoff path
        let backs_off = tpm(Some(7), None);
        assert!(!backs_off.is_context_length_error());
        assert!(!backs_off.is_retry_vetoed());
        // No Retry-After: the request exceeds the cap outright, so fail fast
        let no_retry_after = tpm(None, None);
        assert!(no_retry_after.is_context_length_error());
        assert!(no_retry_after.is_retry_vetoed());
        // A structured size code cannot be an echo, so it is vetoed even with Retry-After
        let coded = tpm(Some(7), Some(ApiErrorCode::parse("request_too_large")));
        assert!(coded.is_context_length_error());
        assert!(coded.is_retry_vetoed());
    }

    // The canonical wording table lives beside the detector in xai-grok-compaction; tests here pin only crate-local couplings
    #[test]
    fn context_length_error_method_delegates_to_shared_detector() {
        let api = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "none: The prompt is too long for this model's context window.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(api.is_context_length_error());
        assert!(
            SamplingError::StreamError {
                error_type: "overloaded_error".into(),
                message: "prompt is too long".into(),
                code: None,
            }
            .is_context_length_error()
        );
        assert!(!SamplingError::auth_unknown("nope").is_context_length_error());
    }

    /// Named contract: HTTP 500 `Internal error during token generation` is
    /// retryable transport, not context-length / idle / serialization.
    #[test]
    fn token_generation_500_is_retryable_not_context_length_idle_or_serialization() {
        let body = format!("error: {TOKEN_GENERATION_INTERNAL_ERROR}");
        let err = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: body.clone(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        let painted = err.to_string();
        assert_eq!(
            painted,
            format!("API error (status 500 Internal Server Error): {body}")
        );
        assert!(
            painted.contains("Internal error during token generation"),
            "operator-visible Display must quote the token-generation 500: {painted}"
        );
        assert!(err.is_retryable());
        assert!(err.is_token_generation_internal_error());
        assert!(!err.is_context_length_error());
        assert!(!err.is_retry_vetoed());
        assert!(!matches!(err, SamplingError::IdleTimeout { .. }));
        assert!(!matches!(err, SamplingError::Serialization(_)));
        assert!(is_retryable_api_status(StatusCode::INTERNAL_SERVER_ERROR));
        assert!(!is_context_length_error(&body));
        assert!(is_token_generation_internal_error(&body));
        assert!(is_token_generation_internal_error(&painted));
    }

    #[test]
    fn size_overflow_error_codes_parse_structurally() {
        for code in [
            "413",
            "payload_too_large",
            "exceed_context_size_error",
            "request_too_large",
            "context_length_exceeded",
        ] {
            assert!(is_size_overflow_error_code(code), "should match: {code}");
            let parsed = ApiErrorCode::parse(code);
            assert!(parsed.is_size_overflow(), "should be overflow: {code}");
            // Verbatim round-trip keeps wire serialization byte-identical.
            assert_eq!(parsed.as_str(), code);
        }
        for code in ["400", "429", "invalid_request_error", "overloaded_error"] {
            assert!(
                !is_size_overflow_error_code(code),
                "should not match: {code}"
            );
            assert!(!ApiErrorCode::parse(code).is_size_overflow());
        }
        // Byte-size subset: image stripping is a remedy for byte caps only.
        for code in ["413", "payload_too_large", "request_too_large"] {
            assert!(is_byte_size_overflow_error_code(code), "byte-size: {code}");
            assert!(ApiErrorCode::parse(code).is_byte_size_overflow());
        }
        for code in ["exceed_context_size_error", "context_length_exceeded"] {
            assert!(
                !is_byte_size_overflow_error_code(code),
                "token slug must not be byte-size: {code}"
            );
            assert!(!ApiErrorCode::parse(code).is_byte_size_overflow());
        }
    }

    #[test]
    fn text_and_structured_detectors_agree_on_named_size_slugs() {
        // Numeric "413" is a status, not a slug: the text detector matches
        // rendered "413 <reason phrase>", not a bare "413:" prefix.
        for slug in [
            "payload_too_large",
            "exceed_context_size_error",
            "context_length_exceeded",
            "request_too_large",
        ] {
            assert!(is_size_overflow_error_code(slug), "structured: {slug}");
            assert!(
                is_context_length_error(&format!("{slug}: request rejected")),
                "text detector must match structured slug {slug}"
            );
        }
    }

    #[test]
    fn flat_envelope_size_slug_survives_semantic_code_filter() {
        // Size slugs are semantic and must survive the flat envelope's semantic-value filter so downstream classification sees them
        assert_eq!(
            parse_error_code(
                br#"{"code":"payload_too_large","error":"Chat history exceeds the limit"}"#
            ),
            Some(ApiErrorCode::ContextOverflow("payload_too_large".into())),
        );
        // Non-semantic flat codes are still filtered out.
        assert_eq!(
            parse_error_code(br#"{"code":"invalid-argument","error":"boom"}"#),
            None,
        );
    }

    #[test]
    fn structured_size_code_with_opaque_message_is_context_length_error() {
        // The code slot alone must classify when the text matches nothing.
        let stream = SamplingError::StreamError {
            error_type: "BAD_REQUEST".into(),
            message: "request rejected".into(),
            code: Some(ApiErrorCode::parse("request_too_large")),
        };
        assert!(stream.is_context_length_error());

        let api = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "request rejected".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: Some(ApiErrorCode::parse("413")),
        };
        assert!(api.is_context_length_error());

        // An opaque error with a non-size code stays non-size.
        let opaque = SamplingError::StreamError {
            error_type: "server_error".into(),
            message: "internal error".into(),
            code: Some(ApiErrorCode::parse("overloaded_error")),
        };
        assert!(!opaque.is_context_length_error());
    }

    #[test]
    fn serialization_message_stays_serialization_and_non_retryable() {
        let err = SamplingError::serialization_message("bad payload at line 1 column 7");
        assert!(matches!(err, SamplingError::Serialization(_)));
        assert!(!err.is_retryable());
        assert!(err.to_string().contains("bad payload at line 1 column 7"));
    }

    #[test]
    fn serialization_from_rendered_round_trips_display() {
        // Derived from a REAL error's Display so a template rewording cannot silently desynchronize the strip from the prefix it mirrors
        let original =
            SamplingError::Serialization(serde_json::from_str::<i32>("not a number").unwrap_err());
        let rendered = original.to_string();
        let rebuilt = SamplingError::serialization_from_rendered(&rendered);
        assert!(matches!(rebuilt, SamplingError::Serialization(_)));
        assert!(!rebuilt.is_retryable());
        assert_eq!(
            rebuilt.to_string(),
            rendered,
            "rendered Display must round-trip without double-prefixing"
        );
        // Bare (non-rendered) input gains the prefix exactly once.
        assert_eq!(
            SamplingError::serialization_from_rendered("bare message").to_string(),
            format!("{SERIALIZATION_DISPLAY_PREFIX}bare message"),
        );
    }

    #[test]
    fn idle_timeout_is_not_retryable() {
        let err = SamplingError::IdleTimeout { elapsed_secs: 300 };
        assert!(
            !err.is_retryable(),
            "IdleTimeout must not be retried — would cause 3× amplification"
        );
    }

    #[test]
    fn repetitive_generation_is_not_retryable_and_names_the_stop() {
        let err = SamplingError::RepetitiveGeneration {
            channel: "text".into(),
            aborted_at_chunk: Some(3),
        };
        assert!(!err.is_retryable());
        assert_eq!(err.to_string(), REPETITIVE_GENERATION_USER_MESSAGE);
        assert!(err.to_string().contains("repeating the same sentence"));
    }

    #[test]
    fn event_stream_error_is_retryable() {
        let err = SamplingError::EventStreamError("connection reset".into());
        assert!(err.is_retryable());
    }

    #[test]
    fn idle_timeout_display() {
        let err = SamplingError::IdleTimeout { elapsed_secs: 120 };
        let msg = err.to_string();
        assert!(
            msg.contains("120s"),
            "Display should include elapsed_secs: {msg}"
        );
    }

    #[test]
    fn try_parse_stream_error_flat_format() {
        let data = r#"{"code":"The service is currently unavailable","error":"Service temporarily unavailable. The model did not respond to this request."}"#;
        let err = try_parse_stream_error(data).expect("should parse flat error");
        match err {
            SamplingError::StreamError {
                error_type,
                message,
                code,
            } => {
                assert_eq!(error_type, "The service is currently unavailable");
                assert_eq!(
                    message,
                    "Service temporarily unavailable. The model did not respond to this request."
                );
                assert_eq!(
                    code, None,
                    "flat-format code is a type slot, not this contract"
                );
            }
            other => panic!("expected StreamError, got {other:?}"),
        }
    }

    #[test]
    fn try_parse_stream_error_valid_chunk_returns_none() {
        let data = r#"{"id":"abc","object":"chat.completion.chunk","created":0,"model":"test","choices":[]}"#;
        assert!(
            try_parse_stream_error(data).is_none(),
            "valid chunk should not be parsed as error"
        );
    }

    #[test]
    fn parse_error_bytes_flat_format() {
        let bytes =
            br#"{"code":"The service is currently unavailable","error":"Service temporarily unavailable."}"#;
        let msg = parse_error_bytes(bytes);
        assert_eq!(
            msg,
            "The service is currently unavailable: Service temporarily unavailable."
        );
    }

    #[test]
    fn parse_error_bytes_rejects_non_json_body() {
        let html = br#"<!DOCTYPE html>
<html lang="en-US">
<head><title>grok.com | 524: A timeout occurred</title></head>
<body><h1>A timeout occurred Error code 524</h1></body>
</html>"#;
        let msg = parse_error_bytes(html);
        assert_eq!(msg, "upstream error");
        // Plain non-JSON text is also rejected (no body sniffing).
        assert_eq!(
            parse_error_bytes(b"some random gateway text"),
            "upstream error"
        );
    }

    #[test]
    fn user_facing_api_error_message_maps_non_json_by_status() {
        let html = br#"<!DOCTYPE html><html><body>timeout</body></html>"#;
        let msg = user_facing_api_error_message(StatusCode::from_u16(524).unwrap(), html);
        assert_eq!(msg, status_user_message(StatusCode::from_u16(524).unwrap()));

        let msg_503 =
            user_facing_api_error_message(StatusCode::SERVICE_UNAVAILABLE, b"not json either");
        assert_eq!(
            msg_503,
            status_user_message(StatusCode::SERVICE_UNAVAILABLE)
        );
    }

    #[test]
    fn user_facing_keeps_json_error_message() {
        let bytes = br#"{"error":{"message":"rate limit exceeded","type":"rate_limit_error"}}"#;
        let msg = user_facing_api_error_message(StatusCode::TOO_MANY_REQUESTS, bytes);
        assert_eq!(msg, "rate_limit_error: rate limit exceeded");
    }

    /// Non-string `code` slots (numeric HTTP codes from provider dialects) must not fail the envelope parse.
    /// Mid-stream, a failed parse falls through to the chunk parse and surfaces a `Serialization` error where a retryable `StreamError` is correct.
    #[test]
    fn numeric_code_dialects_still_parse_as_envelopes() {
        // Nested envelope: the code is swallowed, the message surfaces.
        let bytes = br#"{"error":{"message":"Provider returned error","code":429}}"#;
        let msg = user_facing_api_error_message(StatusCode::TOO_MANY_REQUESTS, bytes);
        assert_eq!(msg, "Provider returned error");
        assert_eq!(parse_error_code(bytes), None);

        // Mid-stream: still a retryable StreamError.
        let data =
            r#"{"error":{"message":"upstream overloaded","type":"overloaded_error","code":503}}"#;
        let err = try_parse_stream_error(data).expect("numeric-code envelope must still parse");
        assert!(err.is_retryable(), "stream errors must stay retryable");
        match err {
            SamplingError::StreamError {
                error_type, code, ..
            } => {
                assert_eq!(error_type, "overloaded_error");
                assert_eq!(code, None);
            }
            other => panic!("expected StreamError, got {other:?}"),
        }

        // Flat envelope with a non-string code: stays STRICT
        // It must keep failing the rigid parse so the provider fallback runs
        // That path strips `[WKE=...]` machine markers; the rigid path would leak them
        let bytes =
            br#"{"code":429,"error":"You ran out of credits. [WKE=personal-team-blocked:spending-limit]"}"#;
        assert_eq!(parse_error_code(bytes), None);
        let msg = user_facing_api_error_message(StatusCode::TOO_MANY_REQUESTS, bytes);
        assert!(
            !msg.contains("[WKE="),
            "flat numeric-code bodies must reach the WKE-stripping fallback, got: {msg}"
        );
    }

    #[test]
    fn user_facing_surfaces_dialects_the_rigid_parse_rejects() {
        let bytes = br#"{"message":"The model is not ready for inference"}"#;
        let msg = user_facing_api_error_message(StatusCode::TOO_MANY_REQUESTS, bytes);
        assert_eq!(msg, "The model is not ready for inference");

        let bytes =
            br#"[{"error":{"code":429,"message":"Quota exceeded","status":"RESOURCE_EXHAUSTED"}}]"#;
        let msg = user_facing_api_error_message(StatusCode::TOO_MANY_REQUESTS, bytes);
        assert_eq!(msg, "Quota exceeded");

        let bytes = br#""A request may either be streaming or deferred, but not both.""#;
        let msg = user_facing_api_error_message(StatusCode::BAD_REQUEST, bytes);
        assert_eq!(
            msg,
            "A request may either be streaming or deferred, but not both."
        );
    }

    #[test]
    fn user_facing_unwraps_double_encoded_relay_bodies() {
        let bytes = br#"{"error":"{\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"Values detected in request that violate rules: JWT Token\"}}"}"#;
        let msg = user_facing_api_error_message(StatusCode::BAD_REQUEST, bytes);
        assert_eq!(
            msg,
            "invalid_request_error: Values detected in request that violate rules: JWT Token"
        );
    }

    #[test]
    fn user_facing_never_surfaces_double_encoded_html() {
        let bytes = br#"{"error":"<html><body>502 Bad Gateway</body></html>"}"#;
        let msg = user_facing_api_error_message(StatusCode::BAD_GATEWAY, bytes);
        assert_eq!(msg, "<html><body>502 Bad Gateway</body></html>");
    }

    #[test]
    fn user_facing_rigid_shapes_are_unchanged_by_the_fallback() {
        for (body, expected) in [
            (
                r#"{"error":{"message":"rate limit exceeded","type":"rate_limit_error"}}"#,
                "rate_limit_error: rate limit exceeded",
            ),
            (
                r#"{"code":"The service is currently unavailable","error":"Service temporarily unavailable."}"#,
                "The service is currently unavailable: Service temporarily unavailable.",
            ),
            (
                r#"{"error":{"message":"Overloaded","type":"overloaded_error"}}"#,
                "overloaded_error: Overloaded",
            ),
            (r#"{"error":{"message":"boom","type":"unknown"}}"#, "boom"),
        ] {
            assert_eq!(
                user_facing_api_error_message(StatusCode::INTERNAL_SERVER_ERROR, body.as_bytes()),
                expected,
                "body: {body}"
            );
        }
    }

    #[test]
    fn structured_error_message_is_length_capped() {
        let long_msg = "x".repeat(MAX_USER_ERROR_BODY_CHARS + 50);
        let bytes = format!(r#"{{"error":{{"message":"{long_msg}","type":"server_error"}}}}"#);
        let msg = parse_error_bytes(bytes.as_bytes());
        assert!(msg.chars().count() <= MAX_USER_ERROR_BODY_CHARS + 1);
        assert!(msg.ends_with('\u{2026}'));
    }

    /// Regression test: 403 Forbidden must NOT be classified as an auth error. Those cover content-safety blocks, ZDR-gated
    /// operations, and other usage-policy blocks. Misclassifying these as auth errors triggers a pointless OIDC refresh and
    /// surfaces as acp::Error::auth_required on the client.
    #[test]
    fn forbidden_is_not_auth_error() {
        let err = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_auth_error(),
            "403 Forbidden must not be treated as an auth error"
        );
    }

    /// Dogfood 2026-08-09: gateway returned HTTP 403 with
    /// `unauthenticated:bad-credentials` / OAuth token validation failure.
    /// That is credential rejection, not policy — classify as auth so the
    /// session can refresh or show re-auth instead of Internal error JSON.
    #[test]
    fn forbidden_bad_credentials_is_auth_error() {
        let body = "unauthenticated:bad-credentials: The OAuth2 access token \
                    could not be validated.";
        assert!(
            is_credentials_rejected_message(body),
            "body classifier must match dogfood wording"
        );
        let err = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: body.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            err.is_auth_error(),
            "403 + bad-credentials must be auth for refresh / re-auth UX"
        );
        assert!(
            !err.is_credit_exhausted(),
            "bad-credentials is not team credits"
        );

        // Bare 403 / policy still non-auth.
        assert!(!is_credentials_rejected_message("Forbidden"));
        assert!(!is_credentials_rejected_message(
            "Content violates usage guidelines."
        ));
        let policy = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!policy.is_auth_error());
    }

    /// HTTP 400 Incorrect API key / invalid_api_key is rejected credentials.
    /// Bare 403 policy and credit-exhausted 403 stay non-auth.
    #[test]
    fn incorrect_api_key_400_is_auth_error() {
        let incorrect = "invalid-argument: Incorrect API key provided";
        assert!(
            is_credentials_rejected_message(incorrect),
            "Incorrect API key provided is rejected credentials"
        );
        assert!(
            is_credentials_rejected_message("invalid_api_key"),
            "invalid_api_key is rejected credentials"
        );

        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: incorrect.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: Some(ApiErrorCode::Other("invalid_api_key".into())),
        };
        assert!(
            err.is_auth_error(),
            "HTTP 400 Incorrect API key / invalid_api_key must be an auth error"
        );
        assert!(
            !err.is_credit_exhausted(),
            "400 Incorrect API key is not credit-exhausted"
        );

        let policy = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !policy.is_auth_error(),
            "bare 403 policy is not the 400-key case"
        );

        let credits = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "status 403: run out of credits".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(credits.is_credit_exhausted());
        assert!(
            !credits.is_auth_error(),
            "credit-exhausted 403 is not the 400-key case"
        );
    }

    #[test]
    fn unauthorized_is_auth_error() {
        let err = SamplingError::Api {
            status: StatusCode::UNAUTHORIZED,
            message: "Invalid or expired credentials".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            err.is_auth_error(),
            "401 Unauthorized must be an auth error"
        );
    }

    #[test]
    fn auth_variant_is_auth_error() {
        let err = SamplingError::auth_unknown("bad key");
        assert!(err.is_auth_error());
    }

    /// Known values round-trip; an unrecognized value from a newer peer degrades to `Unknown` instead of failing the containing payload.
    #[test]
    fn sent_credential_wire_compat() {
        for (json, expected) in [
            ("\"sent\"", SentCredential::Sent),
            ("\"missing\"", SentCredential::Missing),
            ("\"unknown\"", SentCredential::Unknown),
            ("\"some-future-variant\"", SentCredential::Unknown),
        ] {
            assert_eq!(
                serde_json::from_str::<SentCredential>(json).unwrap(),
                expected
            );
        }
        assert_eq!(
            serde_json::to_string(&SentCredential::Missing).unwrap(),
            "\"missing\""
        );
    }

    #[test]
    fn rate_limited_api_error_is_detected() {
        let err = SamplingError::Api {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "Rate limit exceeded".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(err.is_rate_limited());
        assert!(err.is_retryable(), "429 should be retryable");
        assert!(!err.is_auth_error());
        assert!(!err.is_payload_too_large());
        assert!(
            !err.is_credit_exhausted(),
            "plain 429 is throttle, not credits"
        );
    }

    #[test]
    fn credit_exhausted_detects_402_and_wording() {
        let payment = SamplingError::Api {
            status: StatusCode::PAYMENT_REQUIRED,
            message: "Payment Required".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(payment.is_credit_exhausted());
        assert!(!payment.is_auth_error());

        let or_body = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "status 403: run out of credits".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(or_body.is_credit_exhausted());
        assert!(!or_body.is_auth_error());

        let build = SamplingError::Api {
            status: StatusCode::PAYMENT_REQUIRED,
            message: "Grok Build usage balance exhausted".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(build.is_credit_exhausted());

        let plain_403 = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!plain_403.is_credit_exhausted());

        let unauthorized = SamplingError::Api {
            status: StatusCode::UNAUTHORIZED,
            message: "out of credits".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !unauthorized.is_credit_exhausted(),
            "401 stays auth even if body mentions credits"
        );
    }

    /// SuperGrok Heavy / subscription usage-limit bodies that should hop to a
    /// console key (credit path + sticky memo), not sleep as plain throttle.
    ///
    /// Bare 403 and generic "usage guidelines" stay non-credit.
    #[test]
    fn credit_exhausted_detects_supergrok_heavy_and_usage_limit() {
        // Named fixtures: subscription Heavy cap without the older
        // "usage limit reached" / "out of credits" exact phrases.
        let heavy_403 = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message:
                "You have reached your SuperGrok Heavy usage limit. Upgrade or wait for reset."
                    .into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            heavy_403.is_credit_exhausted(),
            "SuperGrok Heavy usage limit must hop as credit-exhausted"
        );

        let heavy_429 = SamplingError::Api {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "Heavy usage limit exceeded for this SuperGrok plan".into(),
            model_metadata: None,
            retry_after_secs: Some(60),
            should_retry: None,
            error_code: None,
        };
        assert!(
            heavy_429.is_credit_exhausted(),
            "Heavy usage limit on 429 is sticky credit, not plain rate-limit only"
        );
        // Still rate-limited status-wise; credit path runs first in the sampler.
        assert!(heavy_429.is_rate_limited());

        let plan_limit = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "resource_exhausted: monthly usage limit for grok-heavy".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            plan_limit.is_credit_exhausted(),
            "resource_exhausted + heavy monthly usage limit must hop"
        );

        // Must not over-broaden: bare 403 / policy text still no-hop.
        let bare_403 = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Forbidden".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!bare_403.is_credit_exhausted());

        let guidelines = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !guidelines.is_credit_exhausted(),
            "usage guidelines is not a credit/usage-limit cap"
        );
    }

    /// Exact console team dogfood body (2026-08-05): credits **or** monthly
    /// spending limit under HTTP 403 must classify as credit-exhausted hop.
    #[test]
    fn credit_exhausted_detects_console_team_monthly_spending_limit_403() {
        let team_body = "Your team 61fab250-b2c1-40cf-b5b8-628e673a2eeb has either \
            used all available credits or reached its monthly spending limit. \
            Please contact your team admin to purchase more credits or raise \
            the spending limit.";
        let err = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: team_body.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            err.is_credit_exhausted(),
            "console team credits/monthly spending limit 403 must hop as credit-exhausted"
        );
        assert!(!err.is_auth_error());

        // Bare 403 / usage guidelines still false (policy / ZDR).
        let bare = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Forbidden".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!bare.is_credit_exhausted());
        let guidelines = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: "Content violates usage guidelines.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!guidelines.is_credit_exhausted());

        // Console-live team 403 still hops. Operator copy names console team
        // prepaid / console API credits and stays on SuperGrok; it must not
        // paint this body as included SuperGrok period limits empty.
        let wrapped = format!("API error (status 403 Forbidden): {team_body}");
        let plain = credit_exhausted_user_message(&wrapped);
        let lower = plain.to_ascii_lowercase();
        assert!(
            lower.contains("console team prepaid") && lower.contains("console api credits"),
            "plain copy must name console team prepaid / console API credits: {plain}"
        );
        assert!(
            lower.contains("stay on supergrok"),
            "plain copy must say stay on SuperGrok: {plain}"
        );
        assert!(
            !plain.contains("API error (status"),
            "must not keep Display status prefix: {plain}"
        );
        assert!(
            !plain.contains("Internal error"),
            "must not invent Internal error chrome: {plain}"
        );
    }

    /// Operator shot 2026-08-22: team 61fab250 403 body is console team prepaid
    /// / console API credits, not included SuperGrok period limits empty.
    #[test]
    fn console_team_403_body_is_console_team_prepaid_not_supergrok_included_empty() {
        let team_body = "Your team 61fab250-b2c1-40cf-b5b8-628e673a2eeb has either \
            used all available credits or reached its monthly spending limit. \
            To continue making API requests, please purchase more credits.";
        assert!(
            is_console_team_prepaid_message(team_body),
            "team 403 body must classify as console team prepaid / console API credits"
        );
        assert!(
            is_console_team_prepaid_message(&format!(
                "API error (status 403 Forbidden): {team_body}"
            )),
            "Display wrap must still classify as console team prepaid"
        );
        assert!(
            !is_console_team_prepaid_message(
                "You have reached your SuperGrok Heavy usage limit. Upgrade or wait for reset."
            ),
            "SuperGrok Heavy usage limit is not console team prepaid"
        );
        assert!(
            !is_console_team_prepaid_message("Forbidden"),
            "bare 403 is not console team prepaid"
        );
        let err = SamplingError::Api {
            status: StatusCode::FORBIDDEN,
            message: team_body.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            err.is_credit_exhausted(),
            "console-live team 403 still hops as credit-exhausted for the console identity"
        );
        assert!(
            !err.to_string().to_ascii_lowercase().contains("included"),
            "raw body must not name included SuperGrok period limits"
        );
    }

    /// Named contract: when included SuperGrok period limits still have room
    /// (used percent below 100, known), operator copy must not command a
    /// console top-up as if SuperGrok included were empty.
    #[test]
    fn console_team_403_user_message_must_not_tell_operator_to_purchase_console_credits_while_included_has_room()
     {
        let team_body = "Your team 61fab250-b2c1-40cf-b5b8-628e673a2eeb has either \
            used all available credits or reached its monthly spending limit. \
            To continue making API requests, please purchase more credits.";
        let msg = credit_exhausted_user_message_for_included_period(team_body, Some(27.0));
        let lower = msg.to_ascii_lowercase();
        assert!(
            lower.contains("console team prepaid") && lower.contains("console api credits"),
            "must name console team prepaid / console API credits: {msg}"
        );
        assert!(
            lower.contains("stay on supergrok"),
            "must say stay on SuperGrok: {msg}"
        );
        assert!(
            lower.contains("client printout") && lower.contains("not xai billing truth"),
            "must say grok-oss remaining is a client printout, not xAI billing truth: {msg}"
        );
        assert!(!lower.contains("used up"), "must not say used up: {msg}");
        assert!(
            !lower.contains("purchase more")
                && !lower.contains("add credits")
                && !lower.contains("used all available credits"),
            "must not command a console top-up as if SuperGrok included were empty: {msg}"
        );
        assert!(
            !lower.contains("free"),
            "SuperGrok is paid; must not call SuperGrok free: {msg}"
        );
    }

    /// Operator shot 2026-08-21: footer `console · $12.45` while compact
    /// painted "Add credits and retry." That pair is a product lie.
    #[test]
    fn compact_credit_block_must_not_tell_operator_to_add_credits_when_console_prepaid_remaining_is_painted()
     {
        let msg = compact_credit_block_user_message(
            Some("API error (status 402 Payment Required): Grok Build usage balance exhausted"),
            Some(1_245),
        );
        let lower = msg.to_ascii_lowercase();
        assert!(
            !lower.contains("add credits"),
            "must not tell the operator to add credits while console team prepaid remaining is on the chip: {msg}"
        );
        assert!(
            !lower.contains("out of credits"),
            "must not say out of credits while console · $12.45 is painted: {msg}"
        );
        assert!(
            lower.contains("console team prepaid"),
            "must name the console team prepaid meter: {msg}"
        );
        assert!(
            lower.contains("http 402") || lower.contains("payment required"),
            "must classify the compact sampler HTTP 402 honestly: {msg}"
        );
        assert!(
            lower.contains("client printout") || lower.contains("not xai billing truth"),
            "must say grok-oss remaining is a client printout, not xAI billing truth: {msg}"
        );
        assert!(
            !lower.contains("used up") && !lower.contains("exhausted"),
            "must not mark SuperGrok used up from a printout: {msg}"
        );
        assert!(
            msg.contains("Stay on SuperGrok if that is the live identity"),
            "compact recovery must stay on SuperGrok if that is the live identity: {msg}"
        );
    }

    /// Fail-open: even without a painted remaining figure, compact must not
    /// command "Add credits and retry" as if the printout were billing truth.
    #[test]
    fn compact_credit_block_must_not_command_add_credits_from_a_client_printout() {
        let msg = compact_credit_block_user_message(
            Some("compact failed: API error (status 402 Payment Required): Payment Required"),
            None,
        );
        let lower = msg.to_ascii_lowercase();
        assert!(
            !lower.contains("add credits"),
            "fail-open: compact must not command add credits from a client printout: {msg}"
        );
        assert!(
            lower.contains("http 402") || lower.contains("payment required"),
            "must name HTTP 402: {msg}"
        );
    }

    /// Named contract: HTTP 502 is a gateway outage. A body that says
    /// "Payment Required" or "usage limit" must not recode it as HTTP 402,
    /// mark SuperGrok used up, or hop. Operator Usage wins over this printout.
    #[test]
    fn http_502_must_not_be_credit_exhausted_even_with_payment_required_body() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_GATEWAY,
            message: "API error (status 502 Bad Gateway): Payment Required".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_credit_exhausted(),
            "HTTP 502 must not hop or mark used-up even when the body says Payment Required"
        );
        assert!(err.is_retryable(), "502 stays a retryable outage");

        let usage = SamplingError::Api {
            status: StatusCode::BAD_GATEWAY,
            message: "Grok Build usage balance exhausted".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !usage.is_credit_exhausted(),
            "HTTP 502 must not recode Grok Build wording as SuperGrok used-up"
        );

        let add = SamplingError::Api {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: "Add credits and retry.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !add.is_credit_exhausted(),
            "HTTP 503 must not recode Add credits copy as billing empty"
        );
    }

    /// Named contract: StreamError / Auth have no HTTP status field. A 502
    /// wrap that also says Payment Required must not classify as used-up.
    /// Real `status 402` in that text still does.
    #[test]
    fn stream_and_auth_502_text_must_not_be_credit_exhausted() {
        let stream_502 = SamplingError::StreamError {
            error_type: "server_error".into(),
            message: "API error (status 502 Bad Gateway): Payment Required".into(),
            code: None,
        };
        assert!(
            !stream_502.is_credit_exhausted(),
            "StreamError 502 text must not hop or mark used-up: {stream_502}"
        );

        let auth_502 =
            SamplingError::auth_unknown("API error (status 502 Bad Gateway): Payment Required");
        assert!(
            !auth_502.is_credit_exhausted(),
            "Auth 502 text must not hop or mark used-up: {auth_502}"
        );

        let stream_402 = SamplingError::StreamError {
            error_type: "insufficient_quota".into(),
            message: "API error (status 402 Payment Required): Payment Required".into(),
            code: None,
        };
        assert!(
            stream_402.is_credit_exhausted(),
            "StreamError that names status 402 still hops"
        );

        let auth_402 = SamplingError::auth_unknown(
            "API error (status 402 Payment Required): Payment Required",
        );
        assert!(
            auth_402.is_credit_exhausted(),
            "Auth that names status 402 still hops"
        );
    }

    /// Named leftover: StreamError text `HTTP 502 Bad Gateway: Payment Required`
    /// is a gateway outage stored without a status field. Fail-open: not used-up.
    #[test]
    fn stream_error_502_must_not_be_credit_exhausted() {
        let err = SamplingError::StreamError {
            error_type: "server_error".into(),
            message: "HTTP 502 Bad Gateway: Payment Required".into(),
            code: None,
        };
        assert!(
            !err.is_credit_exhausted(),
            "StreamError HTTP 502 Bad Gateway: Payment Required must not hop or mark used-up"
        );
    }

    /// Named leftover: Auth text with 502 plus Payment Required is not billing empty.
    #[test]
    fn auth_error_502_must_not_be_credit_exhausted() {
        let err = SamplingError::auth_unknown("HTTP 502 Bad Gateway: Payment Required");
        assert!(
            !err.is_credit_exhausted(),
            "Auth HTTP 502 Bad Gateway: Payment Required must not hop or mark used-up"
        );
    }

    /// Named contract: compact copy must not call a 502 a payment-required 402.
    #[test]
    fn compact_credit_block_must_not_recode_502_as_http_402() {
        let msg = compact_credit_block_user_message(
            Some("compact failed: API error (status 502 Bad Gateway): Payment Required"),
            None,
        );
        let lower = msg.to_ascii_lowercase();
        assert!(
            !lower.contains("http 402"),
            "fail-open: 502 must not be recoded as HTTP 402: {msg}"
        );
        assert!(
            !lower.contains("add credits"),
            "502 must not command a SuperGrok dollar-credits top-up: {msg}"
        );
        assert!(
            !lower.contains("used up") && !lower.contains("exhausted"),
            "502 must not mark SuperGrok used up: {msg}"
        );
    }

    #[test]
    fn non_rate_limit_errors_are_not_rate_limited() {
        let server_error = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "internal".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!server_error.is_rate_limited());

        let auth_error = SamplingError::auth_unknown("bad key");
        assert!(!auth_error.is_rate_limited());

        let timeout = SamplingError::IdleTimeout { elapsed_secs: 30 };
        assert!(!timeout.is_rate_limited());
    }

    #[test]
    fn is_likely_body_rejected_is_http_only() {
        // Coded 413 / invalid_image are ServerRejected, not this heuristic.
        let payload_too_large = SamplingError::Api {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            message: "too large".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!payload_too_large.is_likely_body_rejected());
        assert!(payload_too_large.is_payload_too_large());
        // Pins the coupling between the Display template and the detector: the rendered status phrase makes any rendered 413 text-detectable
        assert!(is_context_length_error(&payload_too_large.to_string()));

        let invalid_image = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "nope".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: Some(ApiErrorCode::InvalidImage),
        };
        assert!(!invalid_image.is_likely_body_rejected());
        assert!(invalid_image.is_image_processing_error());

        assert!(
            !SamplingError::EventStreamError("connection reset".into()).is_likely_body_rejected()
        );
        assert!(!SamplingError::IdleTimeout { elapsed_secs: 5 }.is_likely_body_rejected());
    }

    #[test]
    fn retry_after_returns_header_value() {
        let err = SamplingError::Api {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "slow down".into(),
            model_metadata: None,
            retry_after_secs: Some(42),
            should_retry: None,
            error_code: None,
        };
        assert_eq!(err.retry_after(), Some(42));
    }

    #[test]
    fn retry_after_returns_none_when_absent() {
        let err = SamplingError::Api {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "slow down".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert_eq!(err.retry_after(), None);
    }

    #[test]
    fn retry_after_returns_none_for_non_api_errors() {
        assert_eq!(SamplingError::auth_unknown("x").retry_after(), None);
        assert_eq!(
            SamplingError::IdleTimeout { elapsed_secs: 10 }.retry_after(),
            None
        );
    }

    #[test]
    fn encrypted_content_400_is_detected() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "Could not decrypt the provided encrypted_content. Ensure the value is the unmodified encrypted_content from a previous response.".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(err.is_encrypted_content_error());
        assert!(
            !err.is_retryable(),
            "encrypted_content errors must not be retried"
        );
    }

    #[test]
    fn encrypted_content_wrong_status_not_detected() {
        let err = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "encrypted_content decryption failed".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_encrypted_content_error(),
            "only 400 should match, not 500"
        );
    }

    #[test]
    fn encrypted_content_unrelated_400_not_detected() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "Invalid model parameter".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_encrypted_content_error(),
            "unrelated 400 errors must not match"
        );
    }

    #[test]
    fn image_processing_error_direct_400_detected() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "Could not process image: unsupported format".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(err.is_image_processing_error());
        assert!(!err.is_encrypted_content_error());
    }

    #[test]
    fn image_processing_error_500_wrapped_detected() {
        let err = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "upstream error: 400 Bad Request: Could not process image".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(err.is_image_processing_error());
    }

    #[test]
    fn image_processing_error_unrelated_400_not_detected() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "Invalid model parameter".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!err.is_image_processing_error());
    }

    #[test]
    fn image_processing_error_unrelated_500_not_detected() {
        let err = SamplingError::Api {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: "internal server error".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(!err.is_image_processing_error());
    }

    #[test]
    fn image_processing_error_wrong_status_not_detected() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_GATEWAY,
            message: "Could not process image".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_image_processing_error(),
            "only 400 and 500 should match"
        );
    }

    #[test]
    fn image_processing_error_400_is_not_retryable_standalone() {
        let err = SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: "Could not process image".into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        };
        assert!(
            !err.is_retryable(),
            "direct 400 must not be retryable by is_retryable()"
        );
    }

    fn api_400(message: &str) -> SamplingError {
        SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        }
    }

    fn api_400_with_code(message: &str, code: &str) -> SamplingError {
        SamplingError::Api {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: Some(ApiErrorCode::parse(code)),
        }
    }

    fn api_status(code: u16, message: &str) -> SamplingError {
        SamplingError::Api {
            status: StatusCode::from_u16(code).expect("valid status"),
            message: message.into(),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        }
    }

    /// 525 and 526 stay transient for sampler classify. Origin TLS is not `SamplingError::is_retryable`.
    #[test]
    fn origin_tls_stays_transient_for_classify_but_not_sampling_retryable() {
        for code in [525u16, 526] {
            assert!(
                is_transient_api_status(code),
                "status {code} must stay transient for sampler classify"
            );
            assert!(
                !api_status(code, "tls").is_retryable(),
                "origin-TLS {code} must not be SamplingError::is_retryable"
            );
        }
    }

    /// The semantic code classifies on its own, whatever the message says; a different code with the same wording never does.
    #[test]
    fn image_processing_error_code_is_the_signal() {
        let unknown_wording = "some future wording without the legacy phrase";
        assert!(
            api_400_with_code(unknown_wording, INVALID_IMAGE_ERROR_CODE)
                .is_image_processing_error()
        );
        // A 500 with a code: the shape every synthesized mid-stream failure takes (Responses-stream events and info round trips land on 500)
        // The status gate must admit it or mid-stream recovery silently dies
        assert!(
            SamplingError::Api {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: unknown_wording.into(),
                model_metadata: None,
                retry_after_secs: None,
                should_retry: None,
                error_code: Some(ApiErrorCode::InvalidImage),
            }
            .is_image_processing_error()
        );
        assert!(
            !api_400_with_code(unknown_wording, "context_length_exceeded")
                .is_image_processing_error()
        );
        // Deliberate: server prose without the code does not strip
        // Any server new enough to emit these rejections stamps the code
        assert!(!api_400("Invalid base64-encoded image.").is_image_processing_error());
    }

    #[test]
    fn image_processing_error_image_content_path_detected() {
        let err = api_400(
            "invalid_request_error: messages.0.content.4.image.source.base64.data: \
             At least one of the image dimensions exceed max allowed size for \
             many-image requests: 2000 pixels",
        );
        assert!(err.is_image_processing_error());
    }

    #[test]
    fn image_processing_error_non_image_invalid_request_not_detected() {
        let err = api_400("invalid_request_error: messages.1.content.0.text: field required");
        assert!(!err.is_image_processing_error());
    }

    /// Mid-stream rejections strip only on the code: the server stamps stream errors too, and there is no legacy phrase to honor there.
    #[test]
    fn image_processing_error_stream_requires_code() {
        let stream = |code: Option<&str>, message: &str| SamplingError::StreamError {
            error_type: "invalid_request_error".into(),
            message: message.into(),
            code: code.map(ApiErrorCode::parse),
        };
        assert!(stream(Some(INVALID_IMAGE_ERROR_CODE), "anything").is_image_processing_error());
        assert!(!stream(Some("context_length_exceeded"), "anything").is_image_processing_error());
        // Deliberate: message text alone must not trigger a destructive strip
        assert!(
            !stream(None, "Base64 string of provided image cannot be decoded.")
                .is_image_processing_error()
        );
    }

    #[test]
    fn parse_error_code_extracts_semantic_codes() {
        // Nested envelope with a code.
        assert_eq!(
            parse_error_code(
                br#"{"error":{"message":"bad image","type":"invalid_request_error","code":"invalid_image"}}"#
            ),
            Some(ApiErrorCode::InvalidImage)
        );
        // Nested envelope without a code.
        assert_eq!(
            parse_error_code(br#"{"error":{"message":"boom","type":"server_error"}}"#),
            None
        );
        // Flat envelope: the server's non-stream image rejections arrive in this shape; only the exact semantic code is surfaced
        assert_eq!(
            parse_error_code(br#"{"code":"invalid_image","error":"Invalid PNG image."}"#),
            Some(ApiErrorCode::InvalidImage)
        );
        // Flat envelope's usual occupants (gRPC kebab codes, type slots) never surface
        assert_eq!(
            parse_error_code(br#"{"code":"invalid-argument","error":"bad request"}"#),
            None
        );
        assert_eq!(
            parse_error_code(br#"{"code":"server_error","error":"Service unavailable."}"#),
            None
        );
        // Unstructured bodies.
        assert_eq!(parse_error_code(b"<html>502</html>"), None);
    }

    #[test]
    fn try_parse_stream_error_captures_code() {
        let data = r#"{"error":{"message":"bad image","type":"invalid_request_error","code":"invalid_image"}}"#;
        match try_parse_stream_error(data) {
            Some(SamplingError::StreamError { code, .. }) => {
                assert_eq!(code, Some(ApiErrorCode::InvalidImage));
            }
            other => panic!("expected StreamError, got {other:?}"),
        }
    }

    fn api_status_err(code: u16) -> SamplingError {
        SamplingError::Api {
            status: StatusCode::from_u16(code).unwrap(),
            message: status_user_message(StatusCode::from_u16(code).unwrap()),
            model_metadata: None,
            retry_after_secs: None,
            should_retry: None,
            error_code: None,
        }
    }

    #[test]
    fn transient_5xx_is_retryable_but_origin_tls_is_not() {
        // Cloudflare edge pages (520-524, 530), upstream overload (529), and non-CF 5xx like 501/507; the rule is any 5xx, not a code list
        for code in [501u16, 507, 520, 521, 522, 523, 524, 529, 530] {
            assert!(
                api_status_err(code).is_retryable(),
                "{code} must be retried"
            );
        }
        // Origin TLS: a broken certificate never clears on its own.
        for code in [525u16, 526] {
            assert!(
                !api_status_err(code).is_retryable(),
                "origin-TLS {code} must not be retried"
            );
        }
    }
}

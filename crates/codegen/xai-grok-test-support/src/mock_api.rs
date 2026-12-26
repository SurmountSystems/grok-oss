//! Per-bearer mock inference server for pooled SuperGrok failover tests.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::response::sse::Sse;
use axum::routing::post;
use futures_util::stream;
use tokio::sync::oneshot;

use crate::sse;

/// One canned HTTP response for a bearer.
#[derive(Clone, Debug)]
pub struct MockResponse {
    status: u16,
    body: Option<&'static str>,
    reset_at: Option<u64>,
    success_text: String,
}

impl MockResponse {
    pub fn streamed_success(text: impl Into<String>) -> Self {
        Self {
            status: 200,
            body: None,
            reset_at: None,
            success_text: text.into(),
        }
    }

    pub fn status(code: u16) -> Self {
        Self {
            status: code,
            body: None,
            reset_at: None,
            success_text: String::new(),
        }
    }

    pub fn monthly_usage_limit() -> Self {
        let mut response = Self::status(402);
        response.body = Some(
            r#"{"code":"permission-denied","error":"Your team 61fab250-b2c1-40cf-b5b8-628e673a2eeb has reached its monthly additional usage limit. Please increase your monthly additional usage limit in your billing settings to continue making API requests."}"#,
        );
        response
    }

    pub fn with_reset_at(mut self, unix_secs: u64) -> Self {
        self.reset_at = Some(unix_secs);
        self
    }
}

#[derive(Clone)]
struct MockState {
    seen: Arc<Mutex<Vec<String>>>,
    per_key: Arc<Mutex<HashMap<String, MockResponse>>>,
}

/// Loopback Chat Completions mock that records Authorization bearers in order.
pub struct MockApi {
    base_url: String,
    seen: Arc<Mutex<Vec<String>>>,
    per_key: Arc<Mutex<HashMap<String, MockResponse>>>,
    _shutdown: Option<oneshot::Sender<()>>,
}

impl MockApi {
    pub async fn start() -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let per_key = Arc::new(Mutex::new(HashMap::new()));
        let state = MockState {
            seen: Arc::clone(&seen),
            per_key: Arc::clone(&per_key),
        };
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("mock api runtime");
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind mock api");
                let addr = listener.local_addr().expect("mock api addr");
                let _ = addr_tx.send(addr);
                let app = Router::new()
                    .route("/v1/chat/completions", post(handle_chat))
                    .route("/v1/responses", post(handle_responses))
                    .with_state(state);
                let _ = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.await;
                    })
                    .await;
            });
        });
        let addr = addr_rx.recv().expect("mock api started");
        Self {
            base_url: format!("http://{addr}/v1"),
            seen,
            per_key,
            _shutdown: Some(shutdown_tx),
        }
    }

    pub fn base_url(&self) -> String {
        self.base_url.clone()
    }

    pub fn on_key(&self, key: &str, response: MockResponse) {
        self.per_key
            .lock()
            .expect("mock api per-key lock")
            .insert(key.to_owned(), response);
    }

    pub fn seen_api_keys(&self) -> Vec<String> {
        self.seen.lock().expect("mock api seen lock").clone()
    }

    pub fn reset_seen(&self) {
        self.seen.lock().expect("mock api seen lock").clear();
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn bearer_from(headers: &HeaderMap) -> String {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .unwrap_or("")
        .to_owned()
}

async fn handle_chat(
    axum::extract::State(state): axum::extract::State<MockState>,
    headers: HeaderMap,
) -> axum::response::Response {
    let key = bearer_from(&headers);
    state
        .seen
        .lock()
        .expect("mock api seen lock")
        .push(key.clone());
    let canned = state
        .per_key
        .lock()
        .expect("mock api per-key lock")
        .get(&key)
        .cloned()
        .unwrap_or_else(|| MockResponse::streamed_success("ok"));
    if canned.status == 200 {
        let events = sse::chat_completion_events(&canned.success_text, "test-model");
        return Sse::new(stream::iter(events.into_iter().map(Ok::<_, Infallible>))).into_response();
    }
    let mut out_headers = HeaderMap::new();
    if let Some(reset) = canned.reset_at {
        let wait = reset.saturating_sub(unix_now()).max(1);
        if let Ok(v) = wait.to_string().parse() {
            out_headers.insert(header::RETRY_AFTER, v);
        }
        if let Ok(v) = reset.to_string().parse() {
            out_headers.insert("x-ratelimit-reset", v);
        }
    }
    (
        StatusCode::from_u16(canned.status).unwrap_or(StatusCode::TOO_MANY_REQUESTS),
        out_headers,
        canned
            .body
            .unwrap_or(r#"{"error":{"message":"Rate limit exceeded"}}"#),
    )
        .into_response()
}

async fn handle_responses(
    axum::extract::State(state): axum::extract::State<MockState>,
    headers: HeaderMap,
) -> axum::response::Response {
    let key = bearer_from(&headers);
    let canned = state
        .per_key
        .lock()
        .expect("mock api per-key lock")
        .get(&key)
        .cloned();
    if canned.as_ref().is_none_or(|c| c.status == 200) {
        state.seen.lock().expect("mock api seen lock").push(key);
        let text = canned
            .map(|c| c.success_text)
            .unwrap_or_else(|| "ok".into());
        let events = sse::responses_api_events(&text, "test-model");
        return Sse::new(stream::iter(events.into_iter().map(Ok::<_, Infallible>))).into_response();
    }
    handle_chat(axum::extract::State(state), headers).await
}

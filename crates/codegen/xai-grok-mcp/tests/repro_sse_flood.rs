//! Black-box check that `McpHttpClient` is invisible to a healthy streamable-HTTP MCP server.
//! Handshake and tools/list succeed. A 2025-11-25 session opens one standing GET and never
//! reconnects. A 2026-07-28 session never opens GET (rmcp 3.14.0+, `STANDARD_HEADERS`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

use xai_grok_mcp::mcp_http_client::{McpHttpClient, WarnBudget, reqwest_client};
use xai_grok_mcp::rmcp::ServiceExt;
use xai_grok_mcp::rmcp::model::{
    ClientCapabilities, ClientConfig, Implementation, ProtocolVersion,
};
use xai_grok_mcp::rmcp::transport::StreamableHttpClientTransport;
use xai_grok_mcp::rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

#[derive(Clone)]
struct ServerState {
    gets: Arc<AtomicUsize>,
}

async fn handle_post(Json(req): Json<Value>) -> Response {
    match req["method"].as_str() {
        Some("initialize") => {
            let result = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": {
                    "protocolVersion": req["params"]["protocolVersion"],
                    "capabilities": {},
                    "serverInfo": {"name": "fake", "version": "0.0.0"},
                },
            });
            ([("mcp-session-id", "fake-session-1")], Json(result)).into_response()
        }
        Some("tools/list") => {
            let result = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]},
            });
            Json(result).into_response()
        }
        // notifications/initialized and anything else.
        _ => StatusCode::ACCEPTED.into_response(),
    }
}

async fn handle_get(State(state): State<ServerState>) -> Response {
    state.gets.fetch_add(1, Ordering::Relaxed);
    let body = Body::from_stream(futures::stream::pending::<Result<String, std::io::Error>>());
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

async fn spawn_fake_server() -> (String, Arc<AtomicUsize>) {
    let gets = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new()
        .route("/mcp", get(handle_get).post(handle_post))
        .with_state(ServerState { gets: gets.clone() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/mcp"), gets)
}

fn initialize_handler(protocol_version: &ProtocolVersion) -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new("sse-flood-fixture", "0.0.0"),
    )
    .with_protocol_version(protocol_version.clone())
}

/// Handshake + tools/list through `McpHttpClient`, then GET count after the old flood window.
async fn healthy_get_count(protocol_version: ProtocolVersion) -> usize {
    let (url, gets) = spawn_fake_server().await;
    let throttled = McpHttpClient::new(
        reqwest_client().expect("MCP HTTP client must construct"),
        "fake-server",
        WarnBudget::default(),
    );
    let client = initialize_handler(&protocol_version)
        .serve(StreamableHttpClientTransport::with_client(
            throttled,
            StreamableHttpClientTransportConfig::with_uri(url.as_str()),
        ))
        .await
        .expect("handshake against healthy server should succeed");

    let tools = client
        .list_tools(Default::default())
        .await
        .expect("tools/list should succeed through the throttled client");
    assert_eq!(tools.tools.len(), 1);
    assert_eq!(tools.tools[0].name, "echo");

    tokio::time::sleep(Duration::from_secs(3)).await;
    let n = gets.load(Ordering::Relaxed);
    let _ = client.cancel().await;
    eprintln!("[repro] healthy server {protocol_version}: {n} GET(s) in 3s, tools/list ok");
    n
}

#[tokio::test(flavor = "multi_thread")]
async fn throttled_client_does_not_affect_healthy_server() {
    // Production initialize pin (`make_client_info`). rmcp still opens one GET when
    // negotiated version < STANDARD_HEADERS (2026-07-28).
    let n = healthy_get_count(ProtocolVersion::V_2025_11_25).await;
    assert_eq!(
        n, 1,
        "healthy 2025-11-25 stream must be opened once and never reconnected"
    );

    // rmcp 3.14.0 (#1256): session_id_for_version drops the GET at 2026-07-28.
    // Default `()` would send LATEST (2026-07-28) and GET == 0; throttle must not
    // invent a stream or starve tools/list.
    let n = healthy_get_count(ProtocolVersion::V_2026_07_28).await;
    assert_eq!(
        n, 0,
        "2026-07-28 has no standing GET by design; throttle must not open one"
    );
}

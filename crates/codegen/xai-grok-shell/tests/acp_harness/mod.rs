//! Drives a real in-process `MvpAgent` over ACP on duplex pipes.
//! This lives outside `tests/common/` because that compiles into every integration binary and would pull the transport stack into all of them.

use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{Agent, ByteStreams, Client};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use xai_acp_lib::{
    AcpAgent, AcpAgentGatewayReceiver as GatewayReceiver, AcpAgentGatewaySender as GatewaySender,
    AcpClient, acp_internal_error, agent_inbound_table, agent_v1, run_agent_inbound,
};
use xai_grok_shell::agent::config::Config as AgentConfig;
use xai_grok_shell::agent::mvp_agent::MvpAgent;

/// Matches production's `MAX_BUFFER_SIZE` in `agent::app`.
pub const DUPLEX_BUFFER_BYTES: usize = 8 * 1024 * 1024;

pub const RPC_TIMEOUT: Duration = Duration::from_secs(60);

/// Client handle to the in-process agent. ACP 5.6.1: `ClientSideConnection` is gone.
pub type HarnessConn = ConnectionTo<Agent>;

/// This is compiled into each including binary, so a client only one uses is dead code in the others.
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct AutoApproveClient;

#[async_trait::async_trait(?Send)]
impl AcpClient for AutoApproveClient {
    async fn request_permission(
        &self,
        args: acp::RequestPermissionRequest,
    ) -> xai_acp_lib::AcpResult<acp::RequestPermissionResponse> {
        Ok(acp::RequestPermissionResponse::new(allow_once(&args)))
    }

    async fn session_notification(
        &self,
        _args: acp::SessionNotification,
    ) -> xai_acp_lib::AcpResult<()> {
        Ok(())
    }
}

/// Auto-approving client that records `subagent_finished` ids so a test can wait for children to finish.
#[allow(dead_code)]
#[derive(Clone, Default)]
pub struct SubagentFinishedRecorder {
    finished: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    changed: std::rc::Rc<tokio::sync::Notify>,
}

#[allow(dead_code)]
impl SubagentFinishedRecorder {
    pub async fn wait_for_subagent_finished(&self, ids: &[&str], timeout: Duration) {
        tokio::time::timeout(timeout, async {
            loop {
                if ids
                    .iter()
                    .all(|id| self.finished.borrow().iter().any(|f| f == id))
                {
                    return;
                }
                self.changed.notified().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "subagent_finished never arrived for {ids:?}; saw {:?}",
                self.finished.borrow()
            )
        });
    }
}

#[async_trait::async_trait(?Send)]
impl AcpClient for SubagentFinishedRecorder {
    async fn request_permission(
        &self,
        args: acp::RequestPermissionRequest,
    ) -> xai_acp_lib::AcpResult<acp::RequestPermissionResponse> {
        Ok(acp::RequestPermissionResponse::new(allow_once(&args)))
    }

    async fn session_notification(
        &self,
        _args: acp::SessionNotification,
    ) -> xai_acp_lib::AcpResult<()> {
        Ok(())
    }

    async fn ext_notification(&self, args: acp::ExtNotification) -> xai_acp_lib::AcpResult<()> {
        if args.method.as_ref() != "x.ai/session_notification" {
            return Ok(());
        }
        let Ok(params) = serde_json::from_str::<serde_json::Value>(args.params.get()) else {
            return Ok(());
        };
        let update = &params["update"];
        if update["sessionUpdate"] == "subagent_finished"
            && let Some(subagent_id) = update["subagent_id"].as_str()
        {
            self.finished.borrow_mut().push(subagent_id.to_owned());
            self.changed.notify_one();
        }
        Ok(())
    }
}

pub fn allow_once(args: &acp::RequestPermissionRequest) -> acp::RequestPermissionOutcome {
    args.options
        .iter()
        .find(|o| o.kind == acp::PermissionOptionKind::AllowOnce)
        .or(args.options.first())
        .map(|o| {
            acp::RequestPermissionOutcome::Selected(acp::SelectedPermissionOutcome::new(
                o.option_id.clone(),
            ))
        })
        .unwrap_or(acp::RequestPermissionOutcome::Cancelled)
}

/// Client-half ends of the duplex pair linking a client to a stood-up agent.
pub struct AgentPipes {
    pub to_agent: tokio::io::DuplexStream,
    pub from_agent: tokio::io::DuplexStream,
}

/// Stand up `MvpAgent` plus its ACP connection and IO tasks on the current `LocalSet`.
/// `remote` is installed before `MvpAgent::new` so tests can seed `RemoteSettings`
/// (including a grove kill) before the first worktree RPC.
fn spawn_agent_local(remote: Option<xai_grok_shell::util::config::RemoteSettings>) -> AgentPipes {
    let (c2a_a, c2a_b) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);
    let (a2c_a, a2c_b) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);

    let mut agent_config = AgentConfig::default();
    agent_config.remote_settings = remote;
    let auth_manager = Arc::new(agent_config.create_auth_manager());
    let (gw_tx, gw_rx) = tokio::sync::mpsc::unbounded_channel();
    let agent = Rc::new(
        MvpAgent::new(
            GatewaySender::new(gw_tx),
            &agent_config,
            auth_manager,
            None,
            None,
        )
        .expect("valid config"),
    );
    let keepalive = Rc::clone(&agent);
    let (inbound, inbound_rx) = agent_inbound_table();

    // ACP 5.6.1: AgentSideConnection is gone. ByteStreams plus Agent.v1() is the
    // v1 transport. Incoming JSON-RPC `initialize` is registered on the agent method table.
    tokio::task::spawn_local(async move {
        let incoming = c2a_b.compat();
        let outgoing = a2c_a.compat_write();
        tokio::task::spawn_local(run_agent_inbound(
            inbound_rx,
            keepalive,
            xai_grok_otel::span_from_meta_traceparent,
        ));
        let io = agent_v1("grok-oss", inbound).connect_with(
            ByteStreams::new(outgoing, incoming),
            async move |cx| {
                GatewayReceiver::new(gw_rx, cx)
                    .with_on_meta(xai_grok_otel::span_from_meta_traceparent)
                    .run()
                    .await;
                Ok(())
            },
        );
        let _ = io.await;
    });

    AgentPipes {
        to_agent: c2a_a,
        from_agent: a2c_b,
    }
}

/// IO tasks spawn on the current `LocalSet`.
pub async fn connect_and_auth<C>(
    client: C,
    client_type: &str,
) -> (HarnessConn, acp::InitializeResponse)
where
    C: AcpClient + Clone + 'static,
{
    connect_and_auth_with_remote(client, client_type, None).await
}

/// [`connect_and_auth`] with a seeded remote-settings object (grove gate).
#[allow(dead_code)]
pub async fn connect_and_auth_with_remote<C>(
    client: C,
    client_type: &str,
    remote: Option<xai_grok_shell::util::config::RemoteSettings>,
) -> (HarnessConn, acp::InitializeResponse)
where
    C: AcpClient + Clone + 'static,
{
    let pipes = spawn_agent_local(remote);
    connect_client(client, client_type, pipes).await
}

/// Initialize plus API-key auth over `pipes`; the one handshake every harness topology shares.
pub async fn connect_client<C>(
    client: C,
    client_type: &str,
    pipes: AgentPipes,
) -> (HarnessConn, acp::InitializeResponse)
where
    C: AcpClient + Clone + 'static,
{
    let AgentPipes {
        to_agent,
        from_agent,
    } = pipes;
    let (incoming_tx, mut incoming_rx) = mpsc::unbounded_channel();
    let gw_tx = GatewaySender::new(incoming_tx);
    let (cx_tx, cx_rx) = oneshot::channel();
    let perm = gw_tx.clone();
    let session_n = gw_tx.clone();
    let ext_m = gw_tx.clone();
    let ext_n = gw_tx;

    // ACP 5.6.1: ClientSideConnection is gone. ByteStreams plus Client.v1() is the
    // v1 transport. Incoming client handlers stay on the gateway sender.
    tokio::task::spawn_local(async move {
        let incoming = from_agent.compat();
        let outgoing = to_agent.compat_write();
        let io = Client
            .v1()
            .name("acp-harness")
            .on_receive_request(
                async move |request: acp::RequestPermissionRequest, responder, _cx| {
                    // ACP 5.6.1 casts this handler to `Pin<Box<dyn Future + Send>>`.
                    // `AcpClient` is `async_trait(?Send)`, so await the boxed future on
                    // a local task the way `xai-grok-test-support` AgentConnection does.
                    let handler = perm.clone();
                    tokio::task::spawn_local(async move {
                        match handler.request_permission(request).await {
                            Ok(response) => {
                                let _ = responder.respond(response);
                            }
                            Err(error) => {
                                let _ = responder.respond_with_error(error);
                            }
                        }
                    });
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_notification(
                async move |notification: acp::SessionNotification, _cx| {
                    let handler = session_n.clone();
                    tokio::task::spawn_local(async move {
                        let _ = handler.session_notification(notification).await;
                    });
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: acp::AgentRequest, responder, _cx| {
                    let acp::AgentRequest::ExtMethodRequest(request) = request else {
                        let _ = responder.respond_with_error(acp::Error::method_not_found().into());
                        return Ok(());
                    };
                    let handler = ext_m.clone();
                    tokio::task::spawn_local(async move {
                        match handler.ext_method(request).await {
                            Ok(response) => match serde_json::from_str(response.0.get()) {
                                Ok(value) => {
                                    let _ = responder.respond(value);
                                }
                                Err(error) => {
                                    let _ = responder
                                        .respond_with_error(acp_internal_error(error.to_string()));
                                }
                            },
                            Err(error) => {
                                let _ = responder.respond_with_error(error);
                            }
                        }
                    });
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_notification(
                async move |notification: acp::AgentNotification, _cx| {
                    let acp::AgentNotification::ExtNotification(notification) = notification else {
                        return Ok(());
                    };
                    let handler = ext_n.clone();
                    tokio::task::spawn_local(async move {
                        let _ = handler.ext_notification(notification).await;
                    });
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .connect_with(ByteStreams::new(outgoing, incoming), async move |cx| {
                let _ = cx_tx.send(cx.clone());
                cx.incoming_closed().await;
                Ok(())
            });
        let _ = io.await;
    });

    tokio::task::spawn_local(async move {
        while let Some(msg) = incoming_rx.recv().await {
            msg.route_to_client(client.clone(), |fut| {
                tokio::task::spawn_local(fut);
            });
        }
    });

    let client_conn = cx_rx.await.expect("client connected");

    let init = tokio::time::timeout(
        RPC_TIMEOUT,
        client_conn.initialize(
            acp::InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(
                    acp::ClientCapabilities::new()
                        .fs(acp::FileSystemCapabilities::new())
                        .terminal(false),
                )
                .meta(
                    json!({
                        "startupHints": {
                            "nonInteractive": true,
                        },
                        "clientType": client_type,
                        "clientVersion": "0.0-test",
                    })
                    .as_object()
                    .cloned(),
                ),
        ),
    )
    .await
    .expect("initialize timed out")
    .expect("initialize failed");

    // API-key auth so sessions resolve the mock's `test-model`.
    let method = init
        .auth_methods
        .iter()
        .find(|m| &*m.id().0 == "xai.api_key")
        .expect("xai.api_key auth method not advertised");
    tokio::time::timeout(
        RPC_TIMEOUT,
        client_conn.authenticate(
            acp::AuthenticateRequest::new(method.id().clone())
                .meta(json!({ "headless": true }).as_object().cloned()),
        ),
    )
    .await
    .expect("authenticate timed out")
    .expect("authenticate failed");

    (client_conn, init)
}

// Dead-code allows below: same per-binary compilation as `AutoApproveClient` above; each helper is used by some including test binaries, not all
#[allow(dead_code)]
pub async fn ext_method(
    conn: &HarnessConn,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let params_json =
        serde_json::value::RawValue::from_string(params.to_string()).expect("serialize ext params");
    let resp = tokio::time::timeout(
        RPC_TIMEOUT,
        conn.ext_method(acp::ExtRequest::new(method, Arc::from(params_json))),
    )
    .await
    .unwrap_or_else(|_| panic!("{method} timed out"))
    .unwrap_or_else(|e| panic!("{method} failed: {e}"));
    serde_json::from_str(resp.0.get()).unwrap_or_else(|e| panic!("{method}: bad response: {e}"))
}

#[allow(dead_code)]
pub async fn new_session(conn: &HarnessConn, cwd: &std::path::Path) -> acp::SessionId {
    tokio::time::timeout(
        RPC_TIMEOUT,
        conn.new_session(
            acp::NewSessionRequest::new(cwd.to_path_buf())
                .meta(json!({ "modelId": "test-model" }).as_object().cloned()),
        ),
    )
    .await
    .expect("session/new timed out")
    .expect("session/new failed")
    .session_id
}

#[allow(dead_code)]
pub async fn prompt_turn(conn: &HarnessConn, session_id: &acp::SessionId, text: &str) {
    let resp = tokio::time::timeout(
        RPC_TIMEOUT,
        conn.prompt(acp::PromptRequest::new(
            session_id.clone(),
            vec![acp::ContentBlock::Text(acp::TextContent::new(
                text.to_owned(),
            ))],
        )),
    )
    .await
    .unwrap_or_else(|_| panic!("prompt on {} timed out", session_id.0))
    .unwrap_or_else(|e| panic!("prompt on {} failed: {e}", session_id.0));
    assert!(
        matches!(resp.stop_reason, acp::StopReason::EndTurn),
        "expected EndTurn on {}, got {:?}",
        session_id.0,
        resp.stop_reason
    );
}

/// Clears process-global prefetch / profile / OTEL state on enter and drop.
struct RestoreProcessGlobals;

impl RestoreProcessGlobals {
    fn enter() -> Self {
        Self::reset();
        Self
    }

    fn reset() {
        // These seams exist only when the library is built with test-support
        // (integration tests) or as a unit-test crate.
        #[cfg(feature = "test-support")]
        {
            xai_grok_shell::managed_config::clear_startup_profile_for_tests();
        }
        xai_grok_telemetry::external::mark_external_otel_settings_resolved();
    }
}

impl Drop for RestoreProcessGlobals {
    fn drop(&mut self) {
        Self::reset();
    }
}

fn set_test_env(grok_home: &std::path::Path, server_url: &str) {
    // SAFETY: the only live threads are the mock's HTTP workers, which never read env.
    unsafe {
        std::env::set_var("GROK_HOME", grok_home);
        std::env::set_var("GROK_CLI_CHAT_PROXY_BASE_URL", server_url);
        std::env::set_var("GROK_XAI_API_BASE_URL", server_url);
        std::env::set_var("XAI_API_KEY", "test-key-for-ci");
        std::env::set_var("GROK_TELEMETRY_ENABLED", "false");
        std::env::set_var("GROK_FEEDBACK_ENABLED", "false");
        std::env::set_var("GROK_TRACE_UPLOAD", "false");
        // Turn summaries fire one more request to the same mock endpoint after the turn, on a spawned task
        // The race makes request-count assertions flaky
        std::env::set_var("GROK_TURN_SUMMARY", "false");
    }
}

/// Runs `body` against a mock inference server with `GROK_HOME` isolated to a
/// temp dir. `body` gets the cwd and the mock, and opens its own connection,
/// since each test wants a different [`AcpClient`].
pub fn run_agent_test<F, Fut>(body: F)
where
    F: FnOnce(std::path::PathBuf, std::rc::Rc<xai_grok_test_support::MockInferenceServer>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    run_agent_test_with_models(
        vec![xai_grok_test_support::MockModelEntry::new("test-model")],
        body,
    )
}

/// [`run_agent_test`] with a custom `/v1/models` catalog.
#[allow(dead_code)]
pub fn run_agent_test_with_models<F, Fut>(
    models: Vec<xai_grok_test_support::MockModelEntry>,
    body: F,
) where
    F: FnOnce(std::path::PathBuf, std::rc::Rc<xai_grok_test_support::MockInferenceServer>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let _env_guard = hold_global_env();
    xai_grok_shell::agent::remote_config::settings_get::reset_startup_settings_for_tests();
    xai_grok_extra_ca::ensure_default_crypto_provider();

    // Own thread: agent startup blocks on a models prefetch and would starve the mock.
    let mock_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("mock runtime");
    let server = std::rc::Rc::new(
        mock_rt
            .block_on(xai_grok_test_support::MockInferenceServer::start_with_models(models))
            .expect("mock server"),
    );
    let grok_home = tempfile::TempDir::new().expect("grok home");
    let workdir = tempfile::TempDir::new().expect("workdir");
    set_test_env(grok_home.path(), &server.url());
    // After GROK_HOME is the temp dir, so teardown cannot OnceLock ~/.grok.
    let _globals = RestoreProcessGlobals::enter();

    let agent_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("agent runtime");
    let local = tokio::task::LocalSet::new();
    agent_rt.block_on(local.run_until(body(
        workdir.path().to_path_buf(),
        std::rc::Rc::clone(&server),
    )));
}

fn hold_global_env() -> MutexGuard<'static, ()> {
    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    ENV_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Runs one session under `GROK_INSTRUMENTATION=log` and asserts each `probe` name reaches the log file.
/// `name` labels the temp log file and the client. The instrumentation mode is read once per process, so a
/// caller must own its own test binary.
#[allow(dead_code)]
pub fn assert_probes_emitted(name: &str, probes: &[&str]) {
    use tracing_subscriber::prelude::*;

    let log_path = std::env::temp_dir().join(format!("{name}-{}.jsonl", std::process::id()));
    // SAFETY: set before any agent code; mode is read once on first use.
    unsafe {
        std::env::set_var("GROK_INSTRUMENTATION", "log");
        std::env::set_var("GROK_INSTRUMENTATION_LOG", &log_path);
    }
    let _ = tracing_subscriber::registry()
        .with(xai_grok_shell::instrumentation::layer::<
            tracing_subscriber::Registry,
        >())
        .try_init();

    let session_name = name.to_owned();
    run_agent_test(move |cwd, _server| async move {
        let (conn, _init) = connect_and_auth(AutoApproveClient, &session_name).await;
        let _session_id = new_session(&conn, &cwd).await;
    });
    let _ = xai_grok_shell::instrumentation::finalize();

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let log = loop {
        let log = std::fs::read_to_string(&log_path).unwrap_or_default();
        if probes.iter().all(|probe| log.contains(probe)) || std::time::Instant::now() >= deadline {
            break log;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    for probe in probes {
        assert!(
            log.contains(probe),
            "must emit the {probe} probe; log:\n{log}"
        );
    }
    let _ = std::fs::remove_file(&log_path);
}

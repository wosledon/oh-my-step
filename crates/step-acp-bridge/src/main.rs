mod mapping;
mod permission;
mod step_rpc;

use agent_client_protocol::v1::{
    ConnectionTo,
    schema::{
        AgentCapabilities, CancelNotification, CloseSessionRequest, CloseSessionResponse,
        ContentBlock, InitializeRequest, InitializeResponse, LoadSessionRequest,
        LoadSessionResponse, NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse,
        SessionId, SessionNotification, StopReason,
    },
};
use agent_client_protocol::{Agent, Client, Error, Stdio};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{Mutex, broadcast::error::RecvError};
use tracing::{info, warn};

use crate::step_rpc::StepRpc;

struct SessionEntry {
    rpc: StepRpc,
    cancelled: Arc<AtomicBool>,
}

struct BridgeState {
    step_bin: String,
    step_args: Vec<String>,
    sessions: Mutex<HashMap<SessionId, Arc<SessionEntry>>>,
}

struct Args {
    step_bin: String,
    step_args: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "step_acp_bridge=info".into()),
        )
        .init();

    let args = parse_args()?;
    let state = Arc::new(BridgeState {
        step_bin: args.step_bin,
        step_args: args.step_args,
        sessions: Mutex::new(HashMap::new()),
    });

    info!("starting Step Code ACP bridge");

    Agent
        .v1()
        .name("step-acp-bridge")
        .on_receive_request(
            async |request: InitializeRequest, responder, _connection| {
                responder.respond(
                    InitializeResponse::new(request.protocol_version)
                        .agent_capabilities(AgentCapabilities::new()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: NewSessionRequest, responder, connection| match create_session(
                    &state,
                    &request.cwd,
                    None,
                    &connection,
                )
                .await
                {
                    Ok(session_id) => responder.respond(NewSessionResponse::new(session_id)),
                    Err(error) => responder
                        .respond_with_error(Error::internal_error().data(error.to_string())),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: LoadSessionRequest, responder, connection| {
                    match create_session(
                        &state,
                        &request.cwd,
                        Some(request.session_id.0.as_ref()),
                        &connection,
                    )
                    .await
                    {
                        Ok(_) => responder.respond(LoadSessionResponse::new()),
                        Err(error) => responder
                            .respond_with_error(Error::internal_error().data(error.to_string())),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: PromptRequest, responder, connection| {
                    connection.spawn({
                        let state = state.clone();
                        async move {
                            match run_prompt(&state, request).await {
                                Ok(stop_reason) => {
                                    responder.respond(PromptResponse::new(stop_reason))
                                }
                                Err(error) => responder.respond_with_error(
                                    Error::internal_error().data(error.to_string()),
                                ),
                            }
                        }
                    })?;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: CloseSessionRequest, responder, connection| {
                    connection.spawn({
                        let state = state.clone();
                        async move {
                            let entry = state.sessions.lock().await.remove(&request.session_id);
                            if let Some(entry) = entry {
                                entry.rpc.stop().await;
                            }
                            responder.respond(CloseSessionResponse::new())
                        }
                    })?;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let state = state.clone();
                async move |request: CancelNotification, connection| {
                    connection.spawn({
                        let state = state.clone();
                        async move {
                            if let Some(entry) = state
                                .sessions
                                .lock()
                                .await
                                .get(&request.session_id)
                                .cloned()
                            {
                                entry.cancelled.store(true, Ordering::SeqCst);
                                let _ = entry.rpc.post(json!({ "type": "abort" })).await;
                            }
                            Ok(())
                        }
                    })?;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await?;

    Ok(())
}

async fn create_session(
    state: &Arc<BridgeState>,
    cwd: &Path,
    step_session: Option<&str>,
    connection: &ConnectionTo<Client>,
) -> Result<SessionId> {
    let mut extra_args = state.step_args.clone();
    if let Some(session) = step_session {
        extra_args.push("--session".to_string());
        extra_args.push(session.to_string());
    }

    let rpc = StepRpc::spawn(&state.step_bin, cwd, &extra_args).await?;
    if step_session.is_none() {
        let response = rpc.send(json!({ "type": "new_session" })).await?;
        if response.get("cancelled").and_then(Value::as_bool) == Some(true) {
            anyhow::bail!("Step Code cancelled new session");
        }
    }

    let snapshot = rpc.send(json!({ "type": "get_state" })).await?;
    let step_session_id = snapshot
        .get("sessionId")
        .and_then(Value::as_str)
        .context("Step Code get_state returned no sessionId")?;
    let session_id = SessionId::new(step_session_id);

    state.sessions.lock().await.insert(
        session_id.clone(),
        Arc::new(SessionEntry {
            rpc: rpc.clone(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
    );

    connection
        .spawn(forward_events(rpc, session_id.clone(), connection.clone()))
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;

    Ok(session_id)
}

async fn run_prompt(state: &Arc<BridgeState>, request: PromptRequest) -> Result<StopReason> {
    let entry = state
        .sessions
        .lock()
        .await
        .get(&request.session_id)
        .cloned()
        .context("unknown ACP session")?;
    entry.cancelled.store(false, Ordering::SeqCst);

    let mut events = entry.rpc.subscribe();
    let (message, images) = prompt_payload(&request.prompt);
    entry
        .rpc
        .send(json!({
            "type": "prompt",
            "message": message,
            "images": images
        }))
        .await?;

    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(skipped)) => {
                warn!(skipped, "ACP event receiver lagged behind Step RPC");
                continue;
            }
            Err(RecvError::Closed) => anyhow::bail!("Step RPC event stream closed"),
        };

        if event.get("type").and_then(Value::as_str) == Some("agent_settled") {
            if entry.cancelled.load(Ordering::SeqCst) {
                return Ok(StopReason::Cancelled);
            }
            if let Some(failure) = event.get("failure") {
                anyhow::bail!("Step Code agent settled with failure: {failure}");
            }
            return Ok(StopReason::EndTurn);
        }
    }
}

async fn forward_events(
    rpc: StepRpc,
    session_id: SessionId,
    connection: ConnectionTo<Client>,
) -> agent_client_protocol::Result<()> {
    let mut events = rpc.subscribe();
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(RecvError::Lagged(skipped)) => {
                warn!(skipped, "ACP forwarder lagged behind Step RPC");
                continue;
            }
            Err(RecvError::Closed) => break,
        };

        if event.get("type").and_then(Value::as_str) == Some("extension_ui_request") {
            permission::handle_extension_ui(&event, &session_id, &connection, &rpc).await?;
        } else if let Some(update) = mapping::map_event(&event) {
            connection.send_notification(SessionNotification::new(session_id.clone(), update))?;
        }
    }
    Ok(())
}

fn prompt_payload(blocks: &[ContentBlock]) -> (String, Vec<Value>) {
    let mut text = String::new();
    let mut images = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text(content) => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&content.text);
            }
            ContentBlock::Image(image) => images.push(json!({
                "type": "image",
                "data": image.data,
                "mimeType": image.mime_type
            })),
            _ => {}
        }
    }
    (text, images)
}

fn parse_args() -> Result<Args> {
    let mut args = std::env::args().skip(1);
    let mut step_bin = "step".to_string();
    let mut step_args = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--step-bin" => {
                step_bin = args.next().context("--step-bin requires a path")?;
            }
            "--step-arg" => {
                step_args.push(args.next().context("--step-arg requires a value")?);
            }
            "--help" | "-h" => {
                eprintln!("Usage: step-acp-bridge [--step-bin <path>] [--step-arg <arg>]...");
                std::process::exit(0);
            }
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }
    Ok(Args {
        step_bin,
        step_args,
    })
}

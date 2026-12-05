use agent_client_protocol::v1::{
    ConnectionTo,
    schema::{
        CancelNotification, CloseSessionRequest, ContentBlock, InitializeRequest,
        LoadSessionRequest, NewSessionRequest, PermissionOption, PromptRequest,
        RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
        SelectedPermissionOutcome, SessionId, SessionNotification, SessionUpdate, StopReason,
        TextContent, ToolCall, ToolCallUpdate,
    },
};
use agent_client_protocol::{AcpAgent, Agent, Client, Result as AcpResult};
use anyhow::Result;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::{Mutex, mpsc, oneshot};

#[derive(Debug, Clone)]
pub enum AgentCommand {
    NewSession {
        cwd: PathBuf,
    },
    LoadSession {
        cwd: PathBuf,
        session_id: SessionId,
    },
    Prompt {
        text: String,
    },
    Cancel,
    RespondPermission {
        request_id: String,
        option_id: Option<String>,
    },
    CloseSession,
}

#[derive(Debug, Clone)]
pub enum AgentEvent {
    Connected,
    SessionCreated(SessionId),
    SessionClosed,
    AssistantDelta(String),
    ThoughtDelta(String),
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCallUpdate),
    PermissionRequested {
        request_id: String,
        title: String,
        options: Vec<PermissionOption>,
    },
    PromptFinished(StopReason),
    Status(String),
    Error(String),
    Disconnected,
}

pub struct AgentHandle {
    _runtime: Option<Arc<tokio::runtime::Runtime>>,
    commands: mpsc::UnboundedSender<AgentCommand>,
    events: Mutex<mpsc::UnboundedReceiver<AgentEvent>>,
}

impl AgentHandle {
    pub fn spawn(bridge_path: PathBuf, step_bin: String) -> Self {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("failed to create agent Tokio runtime"),
        );
        let (commands, command_rx) = mpsc::unbounded_channel();
        let (events, event_rx) = mpsc::unbounded_channel();
        runtime.spawn(run_service(bridge_path, step_bin, command_rx, events));
        Self {
            _runtime: Some(runtime),
            commands,
            events: Mutex::new(event_rx),
        }
    }

    pub fn send(&self, command: AgentCommand) -> Result<()> {
        self.commands
            .send(command)
            .map_err(|_| anyhow::anyhow!("agent service is not running"))
    }

    pub async fn next_event(&self) -> Option<AgentEvent> {
        self.events.lock().await.recv().await
    }
}

impl Drop for AgentHandle {
    fn drop(&mut self) {
        if let Some(runtime) = self._runtime.take()
            && let Ok(runtime) = Arc::try_unwrap(runtime)
        {
            runtime.shutdown_background();
        }
    }
}

async fn run_service(
    bridge_path: PathBuf,
    step_bin: String,
    mut commands: mpsc::UnboundedReceiver<AgentCommand>,
    events: mpsc::UnboundedSender<AgentEvent>,
) {
    let Some(first) = commands.recv().await else {
        return;
    };
    let (cwd, load_session) = match first {
        AgentCommand::NewSession { cwd } => (cwd, None),
        AgentCommand::LoadSession { cwd, session_id } => (cwd, Some(session_id)),
        _ => {
            let _ = events.send(AgentEvent::Error(
                "first command must start a session".into(),
            ));
            return;
        }
    };

    let bridge = bridge_path.to_string_lossy().to_string();
    let agent = match AcpAgent::from_args([bridge, "--step-bin".to_string(), step_bin]) {
        Ok(agent) => agent,
        Err(error) => {
            let _ = events.send(AgentEvent::Error(error.to_string()));
            let _ = events.send(AgentEvent::Disconnected);
            return;
        }
    };

    let pending_permissions = Arc::new(Mutex::new(HashMap::<
        String,
        oneshot::Sender<Option<String>>,
    >::new()));
    let notification_events = events.clone();
    let permission_events = events.clone();
    let connection_events = events.clone();
    let handler_permissions = pending_permissions.clone();

    let result = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification, _connection| {
                if let Some(event) = map_session_update(notification.update) {
                    let _ = notification_events.send(event);
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, connection| {
                let request_id = responder.id().to_string();
                let title = request
                    .tool_call
                    .fields
                    .title
                    .clone()
                    .unwrap_or_else(|| "Permission requested".to_string());
                let options = request.options.clone();
                let (sender, receiver) = oneshot::channel();
                handler_permissions
                    .lock()
                    .await
                    .insert(request_id.clone(), sender);
                let _ = permission_events.send(AgentEvent::PermissionRequested {
                    request_id: request_id.clone(),
                    title,
                    options,
                });
                connection.spawn(async move {
                    let option_id = receiver.await.unwrap_or(None);
                    let outcome = match option_id {
                        Some(option_id) => RequestPermissionOutcome::Selected(
                            SelectedPermissionOutcome::new(option_id),
                        ),
                        None => RequestPermissionOutcome::Cancelled,
                    };
                    responder.respond(RequestPermissionResponse::new(outcome))
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, async move |connection| {
            connection
                .send_request(InitializeRequest::new(
                    agent_client_protocol::schema::ProtocolVersion::V1,
                ))
                .block_task()
                .await?;
            let _ = connection_events.send(AgentEvent::Connected);

            let session_id = if let Some(session_id) = load_session {
                connection
                    .send_request(LoadSessionRequest::new(session_id.clone(), cwd))
                    .block_task()
                    .await?;
                session_id
            } else {
                connection
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?
                    .session_id
            };
            let _ = connection_events.send(AgentEvent::SessionCreated(session_id.clone()));
            let _ = connection_events.send(AgentEvent::Status(format!("Session {session_id}")));

            command_loop(
                connection,
                commands,
                connection_events,
                pending_permissions,
                Some(session_id),
            )
            .await
        })
        .await;

    if let Err(error) = result {
        let _ = events.send(AgentEvent::Error(error.to_string()));
    }
    let _ = events.send(AgentEvent::Disconnected);
}

async fn command_loop(
    connection: ConnectionTo<Agent>,
    mut commands: mpsc::UnboundedReceiver<AgentCommand>,
    events: mpsc::UnboundedSender<AgentEvent>,
    pending_permissions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    mut session_id: Option<SessionId>,
) -> AcpResult<()> {
    while let Some(command) = commands.recv().await {
        match command {
            AgentCommand::NewSession { cwd } => {
                let response = connection
                    .send_request(NewSessionRequest::new(cwd))
                    .block_task()
                    .await?;
                let created = response.session_id.clone();
                session_id = Some(created.clone());
                let _ = events.send(AgentEvent::SessionCreated(created.clone()));
                let _ = events.send(AgentEvent::Status(format!("Session {created}")));
            }
            AgentCommand::LoadSession {
                cwd,
                session_id: requested,
            } => {
                connection
                    .send_request(LoadSessionRequest::new(requested.clone(), cwd))
                    .block_task()
                    .await?;
                session_id = Some(requested.clone());
                let _ = events.send(AgentEvent::SessionCreated(requested.clone()));
            }
            AgentCommand::Prompt { text } => {
                let Some(prompt_session) = session_id.clone() else {
                    let _ = events.send(AgentEvent::Error("no active session".into()));
                    continue;
                };
                let task_connection = connection.clone();
                let task_events = events.clone();
                connection.spawn(async move {
                    match task_connection
                        .send_request(PromptRequest::new(
                            prompt_session,
                            vec![ContentBlock::Text(TextContent::new(text))],
                        ))
                        .block_task()
                        .await
                    {
                        Ok(response) => {
                            let _ =
                                task_events.send(AgentEvent::PromptFinished(response.stop_reason));
                        }
                        Err(error) => {
                            let _ = task_events.send(AgentEvent::Error(error.to_string()));
                        }
                    }
                    Ok(())
                })?;
            }
            AgentCommand::Cancel => {
                if let Some(session_id) = &session_id {
                    connection.send_notification(CancelNotification::new(session_id.clone()))?;
                }
            }
            AgentCommand::RespondPermission {
                request_id,
                option_id,
            } => {
                let sender = pending_permissions.lock().await.remove(&request_id);
                if let Some(sender) = sender {
                    let _ = sender.send(option_id);
                }
            }
            AgentCommand::CloseSession => {
                let Some(session_id) = session_id.take() else {
                    continue;
                };
                connection
                    .send_request(CloseSessionRequest::new(session_id))
                    .block_task()
                    .await?;
                let _ = events.send(AgentEvent::SessionClosed);
            }
        }
    }
    Ok(())
}

fn map_session_update(update: SessionUpdate) -> Option<AgentEvent> {
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
            ContentBlock::Text(text) => Some(AgentEvent::AssistantDelta(text.text)),
            _ => None,
        },
        SessionUpdate::AgentThoughtChunk(chunk) => match chunk.content {
            ContentBlock::Text(text) => Some(AgentEvent::ThoughtDelta(text.text)),
            _ => None,
        },
        SessionUpdate::ToolCall(call) => Some(AgentEvent::ToolCall(call)),
        SessionUpdate::ToolCallUpdate(update) => Some(AgentEvent::ToolCallUpdate(update)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{ContentBlock, ContentChunk, TextContent, ToolCall};
    use std::time::Duration;

    #[test]
    fn maps_streamed_text_and_thought() {
        let text = map_session_update(SessionUpdate::AgentMessageChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new("hello")),
        )));
        assert!(matches!(text, Some(AgentEvent::AssistantDelta(text)) if text == "hello"));

        let thought = map_session_update(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new("hmm")),
        )));
        assert!(matches!(thought, Some(AgentEvent::ThoughtDelta(text)) if text == "hmm"));
    }

    #[test]
    fn maps_tool_calls() {
        let call = ToolCall::new("call-1", "Run command");
        let event = map_session_update(SessionUpdate::ToolCall(call.clone()));
        assert!(
            matches!(event, Some(AgentEvent::ToolCall(mapped)) if mapped.tool_call_id == call.tool_call_id)
        );
    }

    #[tokio::test]
    #[ignore = "requires a built step-acp-bridge and an authenticated Step Code CLI"]
    async fn real_bridge_session_smoke() {
        let bridge = std::env::var("STEP_ACP_BRIDGE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/debug/step-acp-bridge.exe")
            });
        let step_bin = std::env::var("STEP_BIN").unwrap_or_else(|_| "step".into());
        let handle = AgentHandle::spawn(bridge, step_bin);
        handle
            .send(AgentCommand::NewSession {
                cwd: std::env::current_dir().unwrap(),
            })
            .unwrap();

        let (created, closed) = tokio::time::timeout(Duration::from_secs(30), async {
            let mut created = false;
            let mut closed = false;
            while let Some(event) = handle.next_event().await {
                match event {
                    AgentEvent::SessionCreated(_) => {
                        created = true;
                        handle.send(AgentCommand::CloseSession).unwrap();
                    }
                    AgentEvent::SessionClosed => {
                        closed = true;
                        break;
                    }
                    AgentEvent::Error(error) => panic!("agent error: {error}"),
                    AgentEvent::Disconnected => break,
                    _ => {}
                }
            }
            (created, closed)
        })
        .await
        .expect("agent smoke test timed out");

        assert!(created, "session was not created");
        assert!(closed, "session was not closed");
    }
}

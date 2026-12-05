use agent_client_protocol::Client;
use agent_client_protocol::v1::{
    ConnectionTo,
    schema::{
        PermissionOption, PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
        SelectedPermissionOutcome, SessionId, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields,
        ToolKind,
    },
};
use serde_json::{Value, json};

use crate::step_rpc::StepRpc;

pub async fn handle_extension_ui(
    event: &Value,
    session_id: &SessionId,
    connection: &ConnectionTo<Client>,
    rpc: &StepRpc,
) -> agent_client_protocol::Result<()> {
    let method = event
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let request_id = event.get("id").and_then(Value::as_str).unwrap_or_default();

    match method {
        "confirm" | "select" => {
            let title = event
                .get("title")
                .and_then(Value::as_str)
                .or_else(|| event.get("message").and_then(Value::as_str))
                .unwrap_or("Permission requested");
            let options = permission_options(event, method);
            let tool_call = ToolCallUpdate::new(
                format!("permission-{request_id}"),
                ToolCallUpdateFields::new()
                    .title(title)
                    .kind(ToolKind::Other)
                    .status(ToolCallStatus::Pending),
            );
            let request = RequestPermissionRequest::new(session_id.clone(), tool_call, options);
            let response = connection.send_request(request).block_task().await?;
            let command = match response.outcome {
                RequestPermissionOutcome::Cancelled => json!({
                    "type": "extension_ui_response",
                    "id": request_id,
                    "cancelled": true
                }),
                RequestPermissionOutcome::Selected(SelectedPermissionOutcome {
                    option_id, ..
                }) => {
                    if method == "confirm" {
                        json!({
                            "type": "extension_ui_response",
                            "id": request_id,
                            "confirmed": option_id.0.as_ref() == "allow"
                        })
                    } else {
                        json!({
                            "type": "extension_ui_response",
                            "id": request_id,
                            "value": option_id.0.as_ref()
                        })
                    }
                }
                _ => json!({
                    "type": "extension_ui_response",
                    "id": request_id,
                    "cancelled": true
                }),
            };
            rpc.post(command).await.map_err(bridge_error)
        }
        "input" | "editor" => {
            // Full elicitation/editor mapping is intentionally out of scope for the MVP.
            rpc.post(json!({
                "type": "extension_ui_response",
                "id": request_id,
                "cancelled": true
            }))
            .await
            .map_err(bridge_error)
        }
        _ => Ok(()),
    }
}

fn permission_options(event: &Value, method: &str) -> Vec<PermissionOption> {
    if method == "confirm" {
        return vec![
            PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
            PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
        ];
    }

    event
        .get("options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|option| {
                    PermissionOption::new(
                        option.to_string(),
                        option.to_string(),
                        PermissionOptionKind::AllowOnce,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn bridge_error(error: anyhow::Error) -> agent_client_protocol::Error {
    agent_client_protocol::Error::internal_error().data(error.to_string())
}

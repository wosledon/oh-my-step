use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, SessionUpdate, TextContent, ToolCall, ToolCallContent,
    ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use serde_json::Value;

pub fn map_event(event: &Value) -> Option<SessionUpdate> {
    match event.get("type")?.as_str()? {
        "message_update" => map_message_update(event),
        "tool_execution_start" => map_tool_start(event),
        "tool_execution_update" => map_tool_update(event),
        "tool_execution_end" => map_tool_end(event),
        _ => None,
    }
}

fn map_message_update(event: &Value) -> Option<SessionUpdate> {
    let update = event.get("assistantMessageEvent")?;
    match update.get("type")?.as_str()? {
        "text_delta" => Some(SessionUpdate::AgentMessageChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new(update.get("delta")?.as_str()?.to_string())),
        ))),
        "thinking_delta" => Some(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
            ContentBlock::Text(TextContent::new(update.get("delta")?.as_str()?.to_string())),
        ))),
        "toolcall_start" => {
            let id = update.get("id")?.as_str()?;
            let name = update.get("toolName")?.as_str()?;
            Some(SessionUpdate::ToolCall(
                ToolCall::new(id.to_string(), name)
                    .name(name)
                    .kind(tool_kind(name))
                    .status(ToolCallStatus::Pending),
            ))
        }
        "toolcall_end" => {
            let call = update.get("toolCall")?;
            let id = call.get("id")?.as_str()?;
            let name = call.get("name")?.as_str()?;
            Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                id.to_string(),
                ToolCallUpdateFields::new()
                    .title(name)
                    .name(name)
                    .kind(tool_kind(name))
                    .status(ToolCallStatus::Pending)
                    .raw_input(call.get("arguments").cloned().unwrap_or(Value::Null)),
            )))
        }
        _ => None,
    }
}

fn map_tool_start(event: &Value) -> Option<SessionUpdate> {
    let id = event.get("toolCallId")?.as_str()?;
    let name = event.get("toolName")?.as_str()?;
    Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
        id.to_string(),
        ToolCallUpdateFields::new()
            .title(name)
            .name(name)
            .kind(tool_kind(name))
            .status(ToolCallStatus::InProgress)
            .raw_input(event.get("args").cloned().unwrap_or(Value::Null)),
    )))
}

fn map_tool_update(event: &Value) -> Option<SessionUpdate> {
    let id = event.get("toolCallId")?.as_str()?;
    let name = event.get("toolName").and_then(Value::as_str);
    let partial = event.get("partialResult");
    let mut fields = ToolCallUpdateFields::new().status(ToolCallStatus::InProgress);
    if let Some(name) = name {
        fields = fields.title(name).name(name).kind(tool_kind(name));
    }
    if let Some(partial) = partial {
        fields = fields
            .content(step_content_to_acp(
                partial.get("content").unwrap_or(&Value::Null),
            ))
            .raw_output(partial.clone());
    }
    Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
        id.to_string(),
        fields,
    )))
}

fn map_tool_end(event: &Value) -> Option<SessionUpdate> {
    let id = event.get("toolCallId")?.as_str()?;
    let name = event.get("toolName").and_then(Value::as_str);
    let result = event.get("result");
    let failed = event.get("isError").and_then(Value::as_bool) == Some(true);
    let mut fields = ToolCallUpdateFields::new().status(if failed {
        ToolCallStatus::Failed
    } else {
        ToolCallStatus::Completed
    });
    if let Some(name) = name {
        fields = fields.title(name).name(name).kind(tool_kind(name));
    }
    if let Some(result) = result {
        fields = fields
            .content(step_content_to_acp(
                result.get("content").unwrap_or(&Value::Null),
            ))
            .raw_output(result.clone());
    }
    Some(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
        id.to_string(),
        fields,
    )))
}

fn step_content_to_acp(content: &Value) -> Vec<ToolCallContent> {
    content
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value::<ContentBlock>(item.clone()).ok())
                .map(ToolCallContent::from)
                .collect()
        })
        .unwrap_or_default()
}

fn tool_kind(name: &str) -> ToolKind {
    match name {
        "read" => ToolKind::Read,
        "edit" | "write" => ToolKind::Edit,
        "bash" | "powershell" => ToolKind::Execute,
        "grep" | "find" | "ls" => ToolKind::Search,
        _ => ToolKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_text_and_thought_deltas() {
        let text = map_event(&json!({
            "type": "message_update",
            "assistantMessageEvent": { "type": "text_delta", "delta": "hello" }
        }));
        assert!(matches!(text, Some(SessionUpdate::AgentMessageChunk(_))));

        let thought = map_event(&json!({
            "type": "message_update",
            "assistantMessageEvent": { "type": "thinking_delta", "delta": "hmm" }
        }));
        assert!(matches!(thought, Some(SessionUpdate::AgentThoughtChunk(_))));
    }

    #[test]
    fn maps_tool_lifecycle() {
        let start = map_event(&json!({
            "type": "tool_execution_start",
            "toolCallId": "call-1",
            "toolName": "bash",
            "args": { "command": "pwd" }
        }));
        assert!(matches!(start, Some(SessionUpdate::ToolCallUpdate(_))));

        let end = map_event(&json!({
            "type": "tool_execution_end",
            "toolCallId": "call-1",
            "toolName": "bash",
            "result": { "content": [{ "type": "text", "text": "ok" }] },
            "isError": false
        }));
        assert!(matches!(end, Some(SessionUpdate::ToolCallUpdate(_))));
    }

    #[test]
    fn ignores_unknown_events() {
        assert!(map_event(&json!({ "type": "future_event" })).is_none());
    }
}

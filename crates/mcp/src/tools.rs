use rmcp::model::{CallToolRequestParams, Tool, object};
use rustriva_core::WebAddress;
use serde_json::{Value, json};

use super::Action;

const MAX_URL: usize = 4096;
const MAX_TEXT: usize = 16_384;
const MAX_NAME: usize = 40;

fn tool(name: &'static str, description: &'static str, properties: Value) -> Tool {
    let properties = object(properties);
    let required = properties.keys().collect::<Vec<_>>();
    Tool::new(
        name,
        description,
        object(json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })),
    )
}

pub(super) fn catalog() -> Vec<Tool> {
    let number = json!({"type": "integer", "minimum": 0, "maximum": u32::MAX});
    let id = json!({"id": number});
    vec![
        tool("browser_list_tabs", "List tabs and their IDs.", json!({})),
        tool("browser_new_tab", "Open a new tab.", json!({})),
        tool("browser_select_tab", "Activate a tab by ID.", id.clone()),
        tool("browser_close_tab", "Close a tab by ID.", id.clone()),
        tool(
            "browser_navigate",
            "Open an HTTP or HTTPS URL in the active tab.",
            json!({"url": {"type": "string", "format": "uri", "maxLength": MAX_URL}}),
        ),
        tool("browser_back", "Go back in the active tab.", json!({})),
        tool(
            "browser_forward",
            "Go forward in the active tab.",
            json!({}),
        ),
        tool("browser_reload", "Reload the active tab.", json!({})),
        tool(
            "browser_snapshot",
            "Read untrusted page text and indexed controls of the active tab.",
            json!({}),
        ),
        tool(
            "browser_click",
            "Click a control in the active tab's latest snapshot.",
            json!({"index": number}),
        ),
        tool(
            "browser_fill",
            "Fill a control in the active tab's latest snapshot with plain text.",
            json!({"index": number, "text": {"type": "string", "maxLength": MAX_TEXT}}),
        ),
        tool(
            "browser_list_workspaces",
            "List workspaces and their IDs.",
            json!({}),
        ),
        tool(
            "browser_create_workspace",
            "Create a named workspace.",
            json!({"name": {"type": "string", "minLength": 1, "maxLength": MAX_NAME}}),
        ),
        tool(
            "browser_select_workspace",
            "Activate a workspace by ID.",
            id,
        ),
    ]
}

pub(super) fn parse(request: CallToolRequestParams) -> Result<Action, &'static str> {
    let name = request
        .name
        .strip_prefix("browser_")
        .ok_or("Unknown browser tool.")?;
    let args = request.arguments.unwrap_or_default();
    // Use the externally tagged Action enum as the only dispatch allowlist.
    let tagged = if args.is_empty() {
        Value::String(name.to_owned())
    } else {
        json!({ (name): args })
    };
    let action: Action =
        serde_json::from_value(tagged).map_err(|_| "Unknown browser tool or invalid arguments.")?;
    match &action {
        Action::Navigate { url } => {
            if url.len() > MAX_URL
                || !url
                    .split_once(':')
                    .is_some_and(|(_, rest)| rest.starts_with("//"))
                || WebAddress::parse(url).is_none_or(|address| address.as_str().len() > MAX_URL)
            {
                return Err("Supply a valid HTTP or HTTPS URL without credentials.");
            }
        }
        Action::Fill { text, .. } if text.chars().count() > MAX_TEXT || text.contains('\0') => {
            return Err("Invalid or oversized fill text.");
        }
        Action::CreateWorkspace { name }
            if name.trim().is_empty()
                || name.chars().count() > MAX_NAME
                || name.chars().any(char::is_control) =>
        {
            return Err("Invalid or oversized workspace name.");
        }
        _ => {}
    }
    Ok(action)
}

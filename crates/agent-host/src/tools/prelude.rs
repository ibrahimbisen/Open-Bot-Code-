//! The `codebot` tools that `handle` answers before `#handleCodeBotTool`: `ask_ui`, `acknowledge_request` and
//! `request_location` (cards of the attention registry), and the screen capture, the API key and the MCP server tools.
use super::call::param;
use super::catalog::CALLING_AGENT_UNKNOWN;
use super::dispatch::Cx;
use super::env::Res;
use super::errors::prettified_refusal;
use super::request::ToolRequest;
use super::schema::{Z, boolean, int_range, one_of, text, text_max};
use codebot_contracts::ui_blocks::{is_ui_block_id, normalize_ui_block_spec};
use codebot_runtime::attention_prompts::location_form_spec;
use codebot_runtime::tools::zod::{Pattern, S};
use codebot_runtime::tools::{ToolError, tool_failure};
use serde_json::{Value, json};

/// `UI_BLOCK_LIMITS`.
mod limits {
    pub const TITLE: usize = 200;
    pub const LABEL: usize = 120;
    pub const TEXT: usize = 2_000;
    pub const PREVIEW: usize = 8_000;
    pub const ACTIONS: usize = 4;
    pub const CONFIRM_FIELDS: usize = 8;
    pub const SELECT_OPTIONS: usize = 50;
    pub const HOLD_MIN_MS: f64 = 400.0;
    pub const HOLD_MAX_MS: f64 = 3_000.0;
}

/// `ACKNOWLEDGE_REQUEST_ACTIONS`.
pub const ACK_START: &str = "start";
pub const ACK_ALTERNATIVE: &str = "alternative";
pub const ACK_CANCEL: &str = "cancel";

const BLOCK_ID_PATTERN: Pattern = Pattern { matches: block_id_matches, source: "/^[A-Za-z0-9.:-][A-Za-z0-9_.:-]{0,63}$/" };

/// `/^[A-Za-z0-9.:-][A-Za-z0-9_.:-]{0,63}$/`.
fn block_id_matches(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else { return false };
    let rest: Vec<char> = chars.collect();
    (first.is_ascii_alphanumeric() || matches!(first, '.' | ':' | '-'))
        && rest.len() <= 63
        && rest.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// `uiBlockIdSchema`.
fn block_id() -> Z {
    Z::S(S::pattern(BLOCK_ID_PATTERN))
        .refine(is_ui_block_id, "Use another id: botId, recipientBotId, recipientBotIds and senderBotId are reserved.")
}

/// `uiTextSchema(max)`.
fn ui_text(max: usize) -> Z {
    text(1, max)
}

/// `uiLabelSchema`.
fn ui_label() -> Z {
    ui_text(limits::LABEL)
}

/// `uiActionSchema`.
fn ui_action() -> Z {
    Z::strict(vec![
        ("id", block_id()),
        ("label", ui_label()),
        ("style", one_of(&["primary", "secondary", "ghost", "danger"]).opt()),
        ("confirm", boolean().opt()),
    ])
}

/// `askUiToolSchema`.
pub fn ask_ui_schema() -> Z {
    Z::object(vec![
        ("blockId", block_id().opt()),
        (
            "block",
            Z::strict(vec![
                ("type", Z::Literal("confirm")),
                ("title", ui_text(limits::TITLE)),
                ("danger", boolean().opt()),
                ("confirmHold", int_range(limits::HOLD_MIN_MS, limits::HOLD_MAX_MS).opt()),
                (
                    "fields",
                    Z::array(
                        Z::Union(vec![
                            Z::strict(vec![("label", ui_label()), ("value", text_max(limits::TEXT))]),
                            Z::strict(vec![
                                ("label", ui_label()),
                                ("select", block_id()),
                                ("options", Z::array(ui_label(), Some(1), Some(limits::SELECT_OPTIONS))),
                            ]),
                        ]),
                        None,
                        Some(limits::CONFIRM_FIELDS),
                    )
                    .opt(),
                ),
                ("preview", ui_text(limits::PREVIEW).opt()),
                ("actions", Z::array(ui_action(), Some(1), Some(limits::ACTIONS))),
            ]),
        ),
    ])
}

/// `acknowledgeRequestToolSchema`.
pub fn acknowledge_schema() -> Z {
    Z::object(vec![
        ("message", ui_text(limits::TITLE)),
        (
            "steps",
            Z::array(Z::strict(vec![("label", ui_label()), ("step", ui_text(limits::TEXT))]), Some(1), Some(4)),
        ),
        ("startLabel", ui_label()),
        ("cancelLabel", ui_label()),
        ("alternativeLabel", ui_label().opt()),
    ])
}

/// `requestLocationToolSchema`.
pub fn request_location_schema() -> Z {
    Z::strict(vec![("reason", ui_text(limits::TITLE))])
}

/// `#askUi(client, request, params)`.
pub fn ask_ui(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<()> {
    let refuse = |message: &str| cx.client.respond(&request.id, tool_failure(message));
    let parsed = match ask_ui_schema().safe_parse(params.get("arguments")) {
        Ok(parsed) => parsed,
        Err(issues) => {
            refuse(&prettified_refusal(&issues));
            return Ok(());
        }
    };
    let spec = normalize_ui_block_spec(&parsed["block"]);
    let block_id = match parsed.get("blockId") {
        Some(id) => id.clone(),
        None => Value::String(cx.env.random_uuid()),
    };
    let Some(spec) = spec.filter(|_| is_ui_block_id(&block_id)) else {
        refuse(
            "The block breaks a rule: ids and option labels must be unique, an id must not be botId or a similar name, and a value must be one of its options. Correct the block and retry.",
        );
        return Ok(());
    };
    cx.env.surface_ui_block(cx.client, request, &json!({ "blockId": block_id, "spec": spec }), None)
}

/// `#acknowledgeRequest(client, request, params)`.
pub fn acknowledge_request(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<()> {
    let env = cx.env;
    let refuse = |message: &str| cx.client.respond(&request.id, tool_failure(message));
    let thread_id = param(params, "threadId");
    let agent_id = env.agent_for_thread(thread_id)?;
    let agent = match &agent_id {
        Some(agent_id) => {
            env.store_list()?.into_iter().find(|agent| agent.get("id").and_then(Value::as_str) == Some(agent_id))
        }
        None => None,
    };
    let defaults = env.agent_defaults()?;
    let enabled = agent.as_ref().is_some_and(|agent| {
        agent
            .get("quickAcknowledgement")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| defaults.get("quickAcknowledgement").and_then(Value::as_bool) == Some(true))
    });
    let Some(agent) = agent.filter(|_| enabled) else {
        refuse("The user has not turned on the plan card for you. Start the work without it.");
        return Ok(());
    };
    let agent_id = agent.get("id").and_then(Value::as_str).unwrap_or_default();
    let public = env.public_thread_id(agent_id, thread_id)?;
    if env.link_for_thread(&public)?.is_some() {
        refuse("This chat cannot show the plan card. Do not call it here; start the work.");
        return Ok(());
    }
    let parsed = match acknowledge_schema().safe_parse(params.get("arguments")) {
        Ok(parsed) => parsed,
        Err(issues) => {
            refuse(&prettified_refusal(&issues));
            return Ok(());
        }
    };
    let steps: Vec<Value> = parsed["steps"]
        .as_array()
        .map(|steps| steps.iter().map(|step| json!({ "label": step["label"], "value": step["step"] })).collect())
        .unwrap_or_default();
    let mut actions = vec![json!({ "id": ACK_START, "label": parsed["startLabel"], "style": "primary" })];
    if let Some(alternative) = parsed.get("alternativeLabel").and_then(Value::as_str).filter(|label| !label.is_empty()) {
        actions.push(json!({ "id": ACK_ALTERNATIVE, "label": alternative }));
    }
    actions.push(json!({ "id": ACK_CANCEL, "label": parsed["cancelLabel"], "style": "ghost" }));
    let spec = normalize_ui_block_spec(&json!({
        "type": "confirm",
        "title": parsed["message"],
        "fields": steps,
        "actions": actions,
    }));
    let Some(spec) = spec else {
        refuse("Each button needs a different label. Correct the labels and retry.");
        return Ok(());
    };
    let auto = match defaults.get("planStartAfterMs") {
        None | Some(Value::Null) => None,
        Some(after) => Some(json!({ "actionId": ACK_START, "afterMs": after })),
    };
    env.surface_ui_block(cx.client, request, &json!({ "blockId": env.random_uuid(), "spec": spec }), auto.as_ref())
}

/// `#locationTool(client, request, params)`: a failure to answer, or `None` when the card is shown.
pub fn location_tool(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<Option<Value>> {
    let env = cx.env;
    let thread_id = param(params, "threadId");
    let Some(agent_id) = env.agent_for_thread(thread_id)? else {
        return Err(ToolError::failed(CALLING_AGENT_UNKNOWN));
    };
    let parsed = match request_location_schema().safe_parse(params.get("arguments")) {
        Ok(parsed) => parsed,
        Err(issues) => return Ok(Some(tool_failure(&prettified_refusal(&issues)))),
    };
    let public = env.public_thread_id(&agent_id, thread_id)?;
    if env.link_for_thread(&public)?.is_some() {
        return Ok(Some(tool_failure(
            "request_location does not work in an external chat. Ask the person for a place in your answer.",
        )));
    }
    if env.channel_for_thread(&public)?.is_some() {
        return Ok(Some(tool_failure(
            "request_location does not work in a channel, because all members read it. Ask the person for a place in your answer.",
        )));
    }
    let Some(spec) = location_form_spec(parsed["reason"].as_str().unwrap_or_default()) else {
        return Ok(Some(tool_failure("CodeBot could not show this card. Use a shorter reason and retry.")));
    };
    env.surface_ui_block(
        cx.client,
        request,
        &json!({ "blockId": env.random_uuid(), "spec": spec, "location": true }),
        None,
    )?;
    Ok(None)
}

/// `#screenCaptureTool(client, request, params)`.
pub async fn screen_capture_tool(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<Value> {
    cx.env.screen_capture_tool(cx.client, request, params).await
}

/// `#apiKeyTool(client, request, params)`: the answer, or `None` when a form asks the user.
pub async fn api_key_tool(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<Option<Value>> {
    cx.env.api_key_tool(cx.client, request, params).await
}

/// `#mcpServerTool(client, request, params)`.
pub async fn mcp_server_tool(cx: &Cx<'_>, request: &ToolRequest, params: &Value) -> Res<Value> {
    cx.env.mcp_server_tool(cx.client, request, params).await
}

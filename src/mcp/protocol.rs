//! The Model Context Protocol's messages, as this build speaks them: JSON-RPC 2.0 over a pipe.
//!
//! One message a line — a request in, a response out — which is what `Editroom --mcp` does when an
//! agent (Claude, ChatGPT/Codex) starts it (`docs/spec-engine.md` §8.1, the stdio bridge of
//! `MCPBridge.swift`). The macOS app answers the same protocol over Streamable HTTP on
//! `127.0.0.1:47920/mcp`; this port answers on stdin/stdout only, which is what an MCP client
//! configured as a *command* speaks.
//!
//! What is here and nowhere else: the wire types. `initialize`'s answer, the tool descriptor, and
//! the `content` blocks a tool call returns. Everything that has an opinion about the project lives
//! in [`super::tools`], and the reading and writing of the pipe in [`super::server`].

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The revision this build answers `initialize` with when the client does not ask for one this
/// build knows. (`MCPServer.swift:237`.)
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// The revisions it will agree to; one it does not know gets [`PROTOCOL_VERSION`] back, and the
/// client decides whether to go on. (`MCPServer.swift:228`.)
pub const SUPPORTED_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The only version of JSON-RPC there is.
pub const JSONRPC_VERSION: &str = "2.0";

/// JSON-RPC's own error codes, plus nothing MCP-specific: a tool that fails is a *result* with
/// `isError`, not an error (`docs/spec-engine.md` §8.4).
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

// ---------------------------------------------------------------------------------------------
// Requests and responses

/// One message from the client. A missing (or null) `id` makes it a notification: it is acted on
/// and never answered (`notifications/initialized` is the one every client sends).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

impl Request {
    /// Reads one line of the pipe.
    pub fn parse(line: &str) -> Result<Request, RpcError> {
        serde_json::from_str::<Request>(line).map_err(|error| RpcError {
            code: PARSE_ERROR,
            message: format!("not a JSON-RPC message: {error}"),
            data: None,
        })
    }

    /// Notifications are answered with nothing at all, per JSON-RPC.
    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }

    /// The parameters as an object, or an empty one. `params` is optional in every method here.
    pub fn object(&self) -> &Value {
        const EMPTY: Value = Value::Null;
        self.params.as_ref().unwrap_or(&EMPTY)
    }
}

/// What went wrong with a *message*. A tool's own failure is a [`CallToolResult`] with `isError`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn method_not_found(method: &str) -> RpcError {
        RpcError::new(METHOD_NOT_FOUND, format!("Unknown method: {method}"))
    }

    pub fn invalid_params(message: impl Into<String>) -> RpcError {
        RpcError::new(INVALID_PARAMS, message)
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// One message back. Exactly one of `result` and `error` is set.
#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn ok(id: Value, result: Value) -> Response {
        Response {
            jsonrpc: JSONRPC_VERSION,
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn failed(id: Value, error: RpcError) -> Response {
        Response {
            jsonrpc: JSONRPC_VERSION,
            id,
            result: None,
            error: Some(error),
        }
    }

    /// The line to write: one message, no newline of its own.
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|error| {
            format!(
                r#"{{"jsonrpc":"2.0","id":null,"error":{{"code":{},"message":"cannot encode a reply: {}"}}}}"#,
                INTERNAL_ERROR, error
            )
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The handshake

/// `initialize`'s answer. `capabilities` says what this server offers — tools, and only tools, with
/// a list that never changes while it runs (`listChanged: false`, `MCPServer.swift:239`).
#[derive(Debug, Clone, Serialize)]
pub struct InitializeResult {
    #[serde(rename = "protocolVersion")]
    pub protocol_version: String,
    pub capabilities: ServerCapabilities,
    #[serde(rename = "serverInfo")]
    pub server_info: ServerInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerCapabilities {
    pub tools: ToolsCapability,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolsCapability {
    #[serde(rename = "listChanged")]
    pub list_changed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerInfo {
    pub name: String,
    pub title: String,
    pub version: String,
}

impl InitializeResult {
    /// The answer to `initialize`: the version the client asked for when this build knows it, the
    /// tool capability, and who is answering.
    pub fn new(requested: Option<&str>, instructions: &str) -> InitializeResult {
        let version = requested
            .filter(|wanted| SUPPORTED_VERSIONS.contains(wanted))
            .unwrap_or(PROTOCOL_VERSION)
            .to_owned();
        InitializeResult {
            protocol_version: version,
            capabilities: ServerCapabilities {
                tools: ToolsCapability { list_changed: false },
            },
            server_info: ServerInfo {
                name: "editroom".to_owned(),
                title: "Editroom".to_owned(),
                version: "1.0".to_owned(),
            },
            instructions: if instructions.is_empty() {
                None
            } else {
                Some(instructions.to_owned())
            },
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tools

/// One tool, as `tools/list` describes it. There is no `outputSchema`: an answer is text holding
/// JSON (§8.4), so `inputSchema` is the only schema there is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
}

/// What a client may assume about calling a tool without asking the person first.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ToolAnnotations {
    #[serde(rename = "readOnlyHint")]
    pub read_only_hint: bool,
    #[serde(rename = "destructiveHint")]
    pub destructive_hint: bool,
    #[serde(rename = "openWorldHint")]
    pub open_world_hint: bool,
}

impl Tool {
    /// A tool with a hand-written JSON Schema and the annotations every Editroom tool carries
    /// (`MCPTools.swift:32`).
    pub fn new(
        name: &str,
        title: &str,
        description: &str,
        properties: Value,
        required: &[&str],
        read_only: bool,
    ) -> Tool {
        Tool {
            name: name.to_owned(),
            title: Some(title.to_owned()),
            description: description.to_owned(),
            input_schema: object_schema(properties, required),
            annotations: Some(ToolAnnotations {
                read_only_hint: read_only,
                destructive_hint: false,
                open_world_hint: false,
            }),
        }
    }
}

/// `{"type":"object","properties":{…},"required":[…]}` — the shape every `inputSchema` has.
pub fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

// The property builders: one per JSON Schema type an argument here uses.

pub fn prop_number(description: &str) -> Value {
    json!({ "type": "number", "description": description })
}

pub fn prop_integer(description: &str) -> Value {
    json!({ "type": "integer", "description": description })
}

pub fn prop_string(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

pub fn prop_boolean(description: &str) -> Value {
    json!({ "type": "boolean", "description": description })
}

pub fn prop_strings(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

/// A string out of a fixed set, which is what `enum` is for.
pub fn prop_choice(description: &str, options: &[&str]) -> Value {
    json!({ "type": "string", "enum": options, "description": description })
}

// ---------------------------------------------------------------------------------------------
// Tool results

/// One block of a tool's answer. Text is what Editroom uses almost everywhere (a JSON document or
/// a sentence); an image is here for the tools that hand back a picture.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Content {
    Text { text: String },
    /// The macOS tools that hand back a picture use this block; nothing in this build does yet,
    /// but a client that gets one should be able to read it, so the shape is here.
    #[allow(dead_code)]
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

impl Content {
    pub fn text(text: impl Into<String>) -> Content {
        Content::Text { text: text.into() }
    }
}

/// What a `tools/call` answers. A tool that failed says so with `isError: true` and a sentence a
/// person could act on — not a JSON-RPC error, which is reserved for bad messages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallToolResult {
    pub content: Vec<Content>,
    #[serde(rename = "isError", default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl CallToolResult {
    /// A sentence.
    pub fn text(text: impl Into<String>) -> CallToolResult {
        CallToolResult {
            content: vec![Content::text(text)],
            is_error: None,
        }
    }

    /// A JSON document, pretty-printed with its keys in order so a diff of two answers reads.
    pub fn json(value: &Value) -> CallToolResult {
        let text = serde_json::to_string_pretty(value)
            .unwrap_or_else(|error| format!("{{\"error\":\"cannot write JSON: {error}\"}}"));
        CallToolResult::text(text)
    }

    /// A tool that could not do what was asked. Still a successful *message*.
    pub fn failure(message: impl Into<String>) -> CallToolResult {
        CallToolResult {
            content: vec![Content::text(message)],
            is_error: Some(true),
        }
    }

    /// Everything this answer says, joined — what a test reads back.
    #[cfg(test)]
    pub fn joined_text(&self) -> String {
        self.content
            .iter()
            .map(|block| match block {
                Content::Text { text } => text.clone(),
                Content::Image { mime_type, .. } => format!("[{mime_type}]"),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The answer as JSON, when it holds a JSON document.
    #[cfg(test)]
    pub fn json_body(&self) -> Option<Value> {
        serde_json::from_str(&self.joined_text()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_carries_an_id_and_a_method() {
        let request = Request::parse(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).unwrap();
        assert_eq!(request.method, "tools/list");
        assert_eq!(request.id, Some(json!(3)));
        assert!(!request.is_notification());
    }

    #[test]
    fn a_notification_has_no_id_and_gets_no_reply() {
        let request = Request::parse(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .unwrap();
        assert!(request.is_notification());
    }

    #[test]
    fn a_line_that_is_not_json_is_a_parse_error() {
        let error = Request::parse("hello").unwrap_err();
        assert_eq!(error.code, PARSE_ERROR);
    }

    #[test]
    fn an_error_reply_is_a_json_rpc_error_and_not_a_result() {
        let line = Response::failed(json!(7), RpcError::method_not_found("nope")).to_line();
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["id"], 7);
        assert_eq!(value["error"]["code"], METHOD_NOT_FOUND);
        assert!(value.get("result").is_none());
    }

    #[test]
    fn initialize_answers_with_the_versions_it_knows() {
        let known = InitializeResult::new(Some("2025-03-26"), "hi");
        assert_eq!(known.protocol_version, "2025-03-26");
        assert!(!known.capabilities.tools.list_changed);
        assert_eq!(known.server_info.name, "editroom");
        // A revision this build does not know falls back rather than refusing the client.
        let unknown = InitializeResult::new(Some("1999-01-01"), "");
        assert_eq!(unknown.protocol_version, PROTOCOL_VERSION);
        assert!(unknown.instructions.is_none());
    }

    #[test]
    fn a_tool_with_no_arguments_still_has_an_object_schema() {
        let tool = Tool::new("project_info", "Project", "What the cut is.", json!({}), &[], true);
        assert_eq!(tool.input_schema["type"], "object");
        assert_eq!(tool.input_schema["required"], json!([]));
        assert_eq!(tool.annotations.unwrap().read_only_hint, true);
    }

    #[test]
    fn content_blocks_are_tagged_the_way_the_protocol_says() {
        let result = CallToolResult::json(&json!({"clips": 2}));
        let value = serde_json::to_value(&result).unwrap();
        assert_eq!(value["content"][0]["type"], "text");
        assert!(value.get("isError").is_none());
        assert_eq!(result.json_body().unwrap()["clips"], 2);

        let failed = serde_json::to_value(CallToolResult::failure("no")).unwrap();
        assert_eq!(failed["isError"], true);

        let image = serde_json::to_value(Content::Image {
            data: "AA".into(),
            mime_type: "image/png".into(),
        })
        .unwrap();
        assert_eq!(image["type"], "image");
        assert_eq!(image["mimeType"], "image/png");
    }
}

//! The pipe: one JSON-RPC message a line in, one a line out, and nothing else on stdout.
//!
//! An MCP client started as a command speaks newline-delimited JSON to the process's standard
//! input and reads answers from its standard output (`docs/spec-engine.md` §8.1 — this is the
//! stdio bridge of `MCPBridge.swift:9`, minus the HTTP hop the macOS app needs, because here the
//! protocol and the editor are the same process).
//!
//! Two rules make the difference between a working server and an agent that cannot parse anything:
//!
//! - **stdout carries JSON-RPC and nothing else.** Every log line, every ffmpeg command, every
//!   progress note goes to stderr.
//! - **A tool that fails is a result, not an error.** `isError: true` with a sentence; JSON-RPC
//!   errors are only for messages that are themselves wrong.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::mcp::protocol::{
    CallToolResult, InitializeResult, Request, Response, RpcError, INVALID_REQUEST, PARSE_ERROR,
};
use crate::mcp::tools::{self, EditorSession};

/// What stops the server from running at all: the pipe, or a project that cannot be opened.
#[derive(Debug)]
pub enum McpError {
    Io(std::io::Error),
    Project(String),
}

impl std::fmt::Display for McpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            McpError::Io(error) => write!(f, "{error}"),
            McpError::Project(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for McpError {}

impl From<std::io::Error> for McpError {
    fn from(error: std::io::Error) -> Self {
        McpError::Io(error)
    }
}

/// Serves one project over standard input and output until the client closes the pipe.
///
/// `project_path` is the `.room` file this process owns for as long as it runs — `--mcp
/// <project.room>`. Without one, an empty project is served and nothing is written to disk.
pub fn serve(project_path: Option<PathBuf>) -> Result<(), McpError> {
    let live_bridge = project_path.is_none();
    let mut session = EditorSession::open(project_path).map_err(McpError::Project)?;
    eprintln!(
        "editroom mcp: {} tools on stdin/stdout{}",
        tools::tool_table().len(),
        if live_bridge {
            " (bridging to live GUI on 127.0.0.1:47920 when open)"
        } else {
            ""
        }
    );

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        // When launched without a file path (`editroom --mcp`), forward to the running GUI's
        // embedded HTTP MCP server first (`MCPBridge.swift`), falling back to the headless session.
        let reply = if live_bridge {
            match crate::mcp::http::forward_to_live_gui(&line) {
                Some(live_reply) => live_reply,
                None => dispatch(&mut session, &line),
            }
        } else {
            dispatch(&mut session, &line)
        };
        let Some(reply) = reply else {
            continue;
        };
        stdout.write_all(reply.as_bytes())?;
        stdout.write_all(b"\n")?;
        stdout.flush()?;
    }
    eprintln!("editroom mcp: the client closed the pipe");
    Ok(())
}

/// Answers one line. `None` means there is nothing to say: a blank line, or a notification.
///
/// Public so a test can drive the protocol without a pipe — the tests below send the same four
/// messages an agent sends on its first breath.
pub fn dispatch(session: &mut EditorSession, line: &str) -> Option<String> {
    if line.trim().is_empty() {
        return None;
    }
    let request = match Request::parse(line) {
        Ok(request) => request,
        Err(error) => {
            // A line that is not JSON has no id to answer to, so the answer's id is null.
            return Some(Response::failed(Value::Null, error).to_line());
        }
    };
    if request.method.trim().is_empty() {
        let id = request.id.clone().unwrap_or(Value::Null);
        return Some(Response::failed(id, RpcError::new(INVALID_REQUEST, "a message needs a method")).to_line());
    }
    if request.is_notification() {
        // Notifications are acted on and never answered, including the ones this build does not
        // know: JSON-RPC says a notification gets no reply, not even an error.
        return None;
    }

    let id = request.id.clone().unwrap_or(Value::Null);
    let response = match request.method.as_str() {
        "initialize" => Response::ok(id, initialize(&request)),
        "ping" => Response::ok(id, json!({})),
        "tools/list" => Response::ok(id, json!({ "tools": tools::tool_table() })),
        // Declared, and empty: this build has no resources and no prompts, and says so rather than
        // lying with an error a client would retry. (`MCPServer.swift:245`.)
        "resources/list" => Response::ok(id, json!({ "resources": [] })),
        "resources/templates/list" => Response::ok(id, json!({ "resourceTemplates": [] })),
        "prompts/list" => Response::ok(id, json!({ "prompts": [] })),
        "tools/call" => match call_tool(session, &request) {
            Ok(result) => match serde_json::to_value(&result) {
                Ok(value) => Response::ok(id, value),
                Err(error) => Response::failed(
                    id,
                    RpcError::new(PARSE_ERROR, format!("cannot write the answer: {error}")),
                ),
            },
            Err(error) => Response::failed(id, error),
        },
        other => Response::failed(id, RpcError::method_not_found(other)),
    };
    Some(response.to_line())
}

/// `initialize`: the version echo, the tool capability, who is answering, and the instructions.
fn initialize(request: &Request) -> Value {
    let wanted = request.object().get("protocolVersion").and_then(Value::as_str);
    let result = InitializeResult::new(wanted, tools::INSTRUCTIONS);
    serde_json::to_value(&result).unwrap_or(Value::Null)
}

/// `tools/call`: the name and its arguments. A name that is not there is a protocol error; a tool
/// that cannot do the job answers with `isError`.
fn call_tool(session: &mut EditorSession, request: &Request) -> Result<CallToolResult, RpcError> {
    let params = request.object();
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| RpcError::invalid_params("tools/call needs a tool name."))?;
    let empty = json!({});
    let arguments = params.get("arguments").unwrap_or(&empty);
    if !arguments.is_object() && !arguments.is_null() {
        return Err(RpcError::invalid_params(
            "arguments is an object of the tool's parameters.",
        ));
    }
    Ok(tools::call(session, &name, arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> EditorSession {
        EditorSession::open(None).unwrap()
    }

    /// The four messages every client sends first, in the order it sends them.
    #[test]
    fn the_handshake_answers_initialize_list_and_a_call() {
        let mut session = session();

        let initialized = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .expect("initialize is answered");
        let answer: Value = serde_json::from_str(&initialized).unwrap();
        assert_eq!(answer["jsonrpc"], "2.0");
        assert_eq!(answer["id"], 1);
        assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answer["result"]["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(answer["result"]["serverInfo"]["name"], "editroom");
        assert!(answer["result"]["instructions"].as_str().unwrap().contains("Editroom"));

        // A notification: nothing comes back at all.
        assert!(
            dispatch(
                &mut session,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );

        let listed = dispatch(&mut session, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .expect("tools/list is answered");
        let answer: Value = serde_json::from_str(&listed).unwrap();
        let tools = answer["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 50, "{} tools", tools.len());
        let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"project_info"));
        assert!(names.contains(&"add_clip"));
        assert!(names.contains(&"export"));

        // The first tool call: a JSON document, and no `isError` at all.
        let called = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"project_info","arguments":{}}}"#,
        )
        .expect("a tool call is answered");
        let answer: Value = serde_json::from_str(&called).unwrap();
        assert_eq!(answer["id"], 3);
        assert!(answer["result"].get("isError").is_none());
        assert_eq!(answer["result"]["content"][0]["type"], "text");
        let body: Value = serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["sequence"]["width"], 1920);
        assert!(body["clips"].as_array().unwrap().is_empty());
    }

    #[test]
    fn an_unknown_method_is_a_method_not_found() {
        let mut session = session();
        let line = dispatch(&mut session, r#"{"jsonrpc":"2.0","id":9,"method":"tools/nope"}"#)
            .unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["error"]["code"], -32601);
        assert_eq!(answer["id"], 9);
        // A notification with an unknown method is dropped, not blamed.
        assert!(dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","method":"notifications/nope"}"#
        )
        .is_none());
    }

    #[test]
    fn a_failing_tool_is_a_result_with_is_error() {
        let mut session = session();
        // No such clip: the answer is content, not a JSON-RPC error.
        let line = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"move_clip","arguments":{"clip_id":"6F1D8C64-0000-4000-8000-000000000001","start":1}}}"#,
        )
        .unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert!(answer.get("error").is_none());
        assert_eq!(answer["result"]["isError"], true);
        assert!(answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("No clip with id"));
    }

    #[test]
    fn a_message_without_a_tool_name_is_invalid_params() {
        let mut session = session();
        let line = dispatch(
            &mut session,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{}}"#,
        )
        .unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["error"]["code"], -32602);
    }

    #[test]
    fn a_line_that_is_not_json_still_gets_an_answer() {
        let mut session = session();
        let line = dispatch(&mut session, "{oops").unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["error"]["code"], -32700);
        assert_eq!(answer["id"], Value::Null);
        // A blank line is not a message, and nothing comes back for it.
        assert!(dispatch(&mut session, "   ").is_none());
    }

    #[test]
    fn ping_answers_an_empty_object() {
        let mut session = session();
        let line = dispatch(&mut session, r#"{"jsonrpc":"2.0","id":6,"method":"ping"}"#).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["result"], json!({}));
    }
}

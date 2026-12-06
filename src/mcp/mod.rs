//! The MCP server: what lets Claude or ChatGPT cut a project in this build.
//!
//! The macOS app runs one of these on `127.0.0.1:47920/mcp` and a stdio bridge beside it
//! (`docs/spec-engine.md` §8). On Windows the editor and the server are the same process, so there
//! is one transport, and it is the one an MCP client configured as a *command* speaks: newline
//! delimited JSON-RPC on stdin and stdout.
//!
//! ```text
//! editroom.exe --mcp D:\cut.room
//! ```
//!
//! Three parts, and a rule about which does what:
//!
//! - [`protocol`] — the wire types. JSON-RPC requests and responses, `initialize`'s answer, a
//!   tool descriptor, and the `content` blocks a call returns. No opinions about the project.
//! - [`tools`] — the tool table (§8.4) and what each tool does to the [`EditorSession`]. Every
//!   failure is a sentence in `isError: true`, never a made-up success.
//! - [`server`] — the loop: read a line, answer it, write a line. Standard output carries JSON-RPC
//!   and nothing else; every log line goes to stderr, so a client can always parse the pipe.
//!
//! The server has the project to itself: it opens one `.room` file at start, keeps the whole
//! [`Project`](crate::model::Project) and its undo history in memory, and writes the file back
//! after every change.

// As `model` and `engine` do: the re-exports are this module's surface, and a binary uses the ones
// it needs by path rather than through them.
#![allow(unused_imports)]

pub mod http;
pub mod protocol;
pub mod retime;
pub mod server;
pub mod tools;

pub use protocol::{
    CallToolResult, Content, InitializeResult, Request, Response, RpcError, Tool, PROTOCOL_VERSION,
};
pub use server::{dispatch, serve, McpError};
pub use tools::{call, tool_table, EditorSession, INSTRUCTIONS};

//! Embedded Streamable HTTP MCP server (`http://127.0.0.1:47920/mcp`, `MG-047`).
//!
//! Runs on a background thread inside the GUI process using Rust stdlib `TcpListener` (no extra
//! crates, no unsafe code). Incoming JSON-RPC requests are dispatched to the live `EditroomApp`
//! on the UI thread via a channel so external AI agents (Claude Desktop, Claude Code, Codex,
//! Cursor, etc.) edit the open timeline in real time.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};

pub const DEFAULT_PORT: u16 = 47920;
const MAX_CONCURRENT_CONNS: usize = 64;
static NEXT_SESSION_ID: AtomicUsize = AtomicUsize::new(1);

/// One incoming HTTP MCP JSON-RPC request awaiting execution on the live GUI project.
pub struct LiveMcpRequest {
    pub body: String,
    /// Per-client `Mcp-Session-Id` so concurrent agents each receive their own colored AI cursor.
    pub session_id: Option<String>,
    /// Optional explicit cursor name from `X-Agent-Name` header or `?agent=...` query parameter.
    pub agent_name: Option<String>,
    /// `None` for fire-and-forget UI notifications (e.g. `initialize` already answered on HTTP thread).
    pub reply: Option<SyncSender<Option<String>>>,
}

/// Handle held by `EditroomApp` to poll incoming live MCP tool calls.
pub struct LiveMcpServer {
    pub addr: SocketAddr,
    pub inbox: Receiver<LiveMcpRequest>,
    waker: Arc<Mutex<Option<cpui::Waker>>>,
    shutdown: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for LiveMcpServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Wake the blocking `listener.incoming()` accept loop so the thread drops `TcpListener`
        // and releases port 47920 synchronously before `drop` returns.
        let _ = TcpStream::connect_timeout(&self.addr, std::time::Duration::from_millis(80));
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl LiveMcpServer {
    /// Binds `127.0.0.1:47920` (retrying briefly in case a previous instance is exiting, then
    /// falling back to an ephemeral loopback port) and spawns the HTTP accept loop.
    pub fn start() -> Option<Self> {
        let mut listener = None;
        for attempt in 0..5 {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", DEFAULT_PORT)) {
                listener = Some(l);
                break;
            }
            if attempt < 4 {
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
        }
        let listener = listener.or_else(|| TcpListener::bind(("127.0.0.1", 0)).ok())?;
        let addr = listener.local_addr().ok()?;
        let (tx, rx) = mpsc::channel::<LiveMcpRequest>();
        let waker: Arc<Mutex<Option<cpui::Waker>>> = Arc::new(Mutex::new(None));
        let thread_waker = Arc::clone(&waker);
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let active_conns = Arc::new(AtomicUsize::new(0));
        let join = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if thread_shutdown.load(Ordering::Acquire) {
                    break;
                }
                if active_conns.load(Ordering::Acquire) >= MAX_CONCURRENT_CONNS {
                    let mut s = stream;
                    write_http(
                        &mut s,
                        503,
                        "Service Unavailable",
                        "application/json",
                        r#"{"error":"too many concurrent MCP connections"}"#,
                        None,
                        None,
                    );
                    continue;
                }
                let tx = tx.clone();
                let waker = Arc::clone(&thread_waker);
                let counter = Arc::clone(&active_conns);
                counter.fetch_add(1, Ordering::AcqRel);
                std::thread::spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        handle_connection(stream, &tx, &waker);
                    }));
                    counter.fetch_sub(1, Ordering::AcqRel);
                });
            }
        });
        Some(Self {
            addr,
            inbox: rx,
            waker,
            shutdown,
            join: Some(join),
        })
    }

    /// Registers the GUI event-loop waker so incoming HTTP MCP requests wake `App::update`
    /// immediately (<1ms), even when Editroom is unfocused or minimized.
    pub fn set_waker(&self, waker: cpui::Waker) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = Some(waker);
        }
    }

    /// Returns a handle to the shared GUI waker so background async MCP threads can wake the UI.
    pub fn shared_waker(&self) -> Arc<Mutex<Option<cpui::Waker>>> {
        Arc::clone(&self.waker)
    }
}

fn is_loopback_header(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "null" {
        return true;
    }
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
        .unwrap_or(&lower)
        .split('/')
        .next()
        .unwrap_or("");
    let host = if rest.starts_with('[') {
        rest.split(']').next().unwrap_or("").trim_start_matches('[')
    } else {
        rest.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Reads an HTTP/1.1 `Transfer-Encoding: chunked` body safely (up to 4 MB).
fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, std::io::Error> {
    const MAX_BODY: usize = 4 * 1024 * 1024;
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line)? == 0 {
            break;
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
        if size == 0 {
            // Drain trailing headers until blank line.
            loop {
                let mut trailer = String::new();
                if reader.read_line(&mut trailer)? == 0 || trailer.trim().is_empty() {
                    break;
                }
            }
            break;
        }
        if out.len().saturating_add(size) > MAX_BODY {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "chunked body too large",
            ));
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader.read_exact(&mut out[start..])?;
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf);
    }
    Ok(out)
}

fn handle_connection(
    mut stream: TcpStream,
    tx: &Sender<LiveMcpRequest>,
    waker: &Arc<Mutex<Option<cpui::Waker>>>,
) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(10)));
    let Ok(reader_stream) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(reader_stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        write_http(
            &mut stream,
            400,
            "Bad Request",
            "application/json",
            r#"{"error":"bad request"}"#,
            None,
            None,
        );
        return;
    }
    let method = parts[0];
    let raw_path = parts[1];
    let (path, query) = match raw_path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw_path, None),
    };
    let mut agent_name: Option<String> = query.and_then(|q| {
        q.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            if k.eq_ignore_ascii_case("agent") || k.eq_ignore_ascii_case("cursor") {
                let decoded = v.replace("%20", " ").replace('+', " ");
                (!decoded.trim().is_empty()).then_some(decoded.trim().to_owned())
            } else {
                None
            }
        })
    });

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut expect_continue = false;
    let mut host_ok = true;
    let mut origin_ok = true;
    let mut origin_header: Option<String> = None;
    let mut accept_sse = false;
    let mut session_id: Option<String> = None;

    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse().ok();
            } else if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            } else if key == "expect" && val.to_ascii_lowercase().contains("100-continue") {
                expect_continue = true;
            } else if key == "host" {
                host_ok = is_loopback_header(val);
            } else if key == "origin" {
                origin_ok = is_loopback_header(val);
                origin_header = Some(val.to_owned());
            } else if key == "accept" && val.to_ascii_lowercase().contains("text/event-stream") {
                accept_sse = true;
            } else if key == "mcp-session-id" && !val.is_empty() {
                session_id = Some(val.to_owned());
            } else if (key == "x-agent-name" || key == "x-editroom-agent") && !val.is_empty() {
                agent_name = Some(val.to_owned());
            }
        }
    }

    if expect_continue {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    // Loopback CSRF protection (`MCPServer.swift`).
    if !host_ok || !origin_ok {
        write_http(
            &mut stream,
            403,
            "Forbidden",
            "application/json",
            r#"{"error":"forbidden origin"}"#,
            None,
            None,
        );
        return;
    }

    let cors = origin_header.as_deref();

    if path != "/mcp" && path != "/" {
        write_http(
            &mut stream,
            404,
            "Not Found",
            "application/json",
            r#"{"error":"not found"}"#,
            cors,
            session_id.as_deref(),
        );
        return;
    }

    if method == "OPTIONS" {
        write_http(&mut stream, 204, "No Content", "application/json", "", cors, session_id.as_deref());
        return;
    }
    if method == "GET" {
        if accept_sse {
            // Per MCP Streamable HTTP spec: servers that do not expose an unsolicited SSE
            // stream on GET /mcp return 405 Method Not Allowed so SDK clients skip SSE cleanly.
            write_http(
                &mut stream,
                405,
                "Method Not Allowed",
                "application/json",
                r#"{"error":"SSE stream not offered on GET; use POST /mcp"}"#,
                cors,
                session_id.as_deref(),
            );
            return;
        }
        write_http(
            &mut stream,
            200,
            "OK",
            "application/json",
            r#"{"name":"editroom","transport":"streamable-http","status":"ok"}"#,
            cors,
            session_id.as_deref(),
        );
        return;
    }
    if method == "DELETE" {
        write_http(&mut stream, 204, "No Content", "application/json", "", cors, session_id.as_deref());
        return;
    }
    if method != "POST" {
        write_http(
            &mut stream,
            405,
            "Method Not Allowed",
            "application/json",
            r#"{"error":"method not allowed"}"#,
            cors,
            session_id.as_deref(),
        );
        return;
    }

    let body_bytes = if chunked {
        match read_chunked_body(&mut reader) {
            Ok(bytes) => bytes,
            Err(_) => {
                write_http(
                    &mut stream,
                    400,
                    "Bad Request",
                    "application/json",
                    r#"{"error":"invalid chunked body"}"#,
                    cors,
                    session_id.as_deref(),
                );
                return;
            }
        }
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len.min(4 * 1024 * 1024)];
        if len > 0 && reader.read_exact(&mut buf).is_err() {
            write_http(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                r#"{"error":"truncated body"}"#,
                cors,
                session_id.as_deref(),
            );
            return;
        }
        buf
    } else {
        Vec::new()
    };
    let body = String::from_utf8_lossy(&body_bytes).into_owned();

    // Fast-path stateless MCP handshake/metadata & notifications directly on the HTTP thread
    // (<0.1ms, never blocks on or stalls the GUI event loop even during resize/dialogs/playback).
    if let Some((instant_reply, notify_ui)) = try_stateless_mcp(&body) {
        // Assign a fresh unique `Mcp-Session-Id` on every `initialize` handshake so concurrent
        // clients (e.g. 5 parallel Codex / Claude / Antigravity workers) each get a distinct cursor.
        if notify_ui && session_id.is_none() {
            let seq = NEXT_SESSION_ID.fetch_add(1, Ordering::AcqRel);
            session_id = Some(format!("editroom-s{seq}"));
        }
        if notify_ui {
            let _ = tx.send(LiveMcpRequest {
                body,
                session_id: session_id.clone(),
                agent_name,
                reply: None,
            });
            if let Ok(guard) = waker.lock()
                && let Some(w) = guard.as_ref()
            {
                w.wake();
            }
        }
        match instant_reply {
            Some(json_reply) => {
                write_http(
                    &mut stream,
                    200,
                    "OK",
                    "application/json; charset=utf-8",
                    &json_reply,
                    cors,
                    session_id.as_deref(),
                );
            }
            None => {
                write_http(&mut stream, 202, "Accepted", "", "", cors, session_id.as_deref());
            }
        }
        return;
    }

    let (reply_tx, reply_rx) = mpsc::sync_channel::<Option<String>>(1);
    if tx
        .send(LiveMcpRequest {
            body,
            session_id: session_id.clone(),
            agent_name,
            reply: Some(reply_tx),
        })
        .is_err()
    {
        write_http(
            &mut stream,
            503,
            "Service Unavailable",
            "application/json",
            r#"{"error":"editor closed"}"#,
            cors,
            session_id.as_deref(),
        );
        return;
    }
    // Wake the cpui event loop immediately so `App::update` services this MCP call in <1ms,
    // even when the Editroom window is unfocused, occluded, or minimized.
    if let Ok(guard) = waker.lock()
        && let Some(w) = guard.as_ref()
    {
        w.wake();
    }
    match reply_rx.recv_timeout(std::time::Duration::from_secs(300)) {
        Ok(Some(json_reply)) => {
            write_http(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &json_reply,
                cors,
                session_id.as_deref(),
            );
        }
        Ok(None) => {
            // Notification: 202 Accepted with empty body (no Content-Type) per MCP Streamable HTTP spec.
            write_http(&mut stream, 202, "Accepted", "", "", cors, session_id.as_deref());
        }
        Err(_) => {
            write_http(
                &mut stream,
                504,
                "Gateway Timeout",
                "application/json",
                r#"{"error":"timeout waiting for editor UI thread"}"#,
                cors,
                session_id.as_deref(),
            );
        }
    }
}

/// Answers stateless MCP protocol messages (`initialize`, `ping`, `tools/list`, `resources/list`,
/// `resources/templates/list`, `prompts/list`, and notifications with no `id`) immediately on the
/// HTTP thread so connecting/handshaking NEVER stalls or hangs the GUI window.
/// Returns `Some((optional_json_reply, should_notify_ui_async))` when handled statelessly.
fn try_stateless_mcp(body: &str) -> Option<(Option<String>, bool)> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Some((None, false));
    }
    if trimmed.starts_with('[') {
        return None;
    }
    let req = crate::mcp::protocol::Request::parse(trimmed).ok()?;
    if req.is_notification() {
        return Some((None, false));
    }
    let method = req.method.as_str();
    let stateless = matches!(
        method,
        "initialize"
            | "ping"
            | "tools/list"
            | "resources/list"
            | "resources/templates/list"
            | "prompts/list"
    );
    if !stateless {
        return None;
    }
    let mut dummy = crate::mcp::tools::EditorSession {
        project: crate::model::Project::default(),
        history: crate::model::History::new(),
        path: None,
        auto_save: false,
        name: "Editroom".to_owned(),
        clock: crate::engine::Clock::new(30.0),
        last_export: None,
        notes: std::collections::HashMap::new(),
    };
    let reply = crate::mcp::server::dispatch(&mut dummy, trimmed);
    let notify_ui = method == "initialize";
    Some((reply, notify_ui))
}

fn write_http(
    stream: &mut TcpStream,
    code: u16,
    status: &str,
    content_type: &str,
    body: &str,
    origin: Option<&str>,
    session_id: Option<&str>,
) {
    let allow_origin = origin.unwrap_or("*");
    let sid = session_id.unwrap_or("editroom-live");
    let allow_hdr = if code == 405 {
        "Allow: POST, DELETE, OPTIONS\r\n"
    } else {
        ""
    };
    let ct_hdr = if !body.is_empty() && !content_type.is_empty() {
        let ct = if content_type == "application/json" {
            "application/json; charset=utf-8"
        } else {
            content_type
        };
        format!("Content-Type: {ct}\r\n")
    } else {
        String::new()
    };
    let header = format!(
        "HTTP/1.1 {code} {status}\r\n\
{ct_hdr}\
Content-Length: {}\r\n\
{allow_hdr}\
Mcp-Session-Id: {sid}\r\n\
Access-Control-Allow-Origin: {allow_origin}\r\n\
Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
Access-Control-Allow-Headers: Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version, X-Agent-Name, X-Editroom-Agent\r\n\
Access-Control-Expose-Headers: Mcp-Session-Id\r\n\
Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    if !body.is_empty() {
        let _ = stream.write_all(body.as_bytes());
    }
    let _ = stream.flush();
}

/// Forwards a single JSON-RPC line to a running GUI Editroom HTTP server on `127.0.0.1:47920`
/// (`MCPBridge` stdio-to-HTTP bridge, `MG-048`). Returns `None` if no live GUI server responds.
/// Stamps a per-process `Mcp-Session-Id: stdio-<PID>` so multiple concurrent `--mcp` bridge
/// processes automatically appear as distinct colored AI cursors on the timeline.
pub fn forward_to_live_gui(line: &str) -> Option<Option<String>> {
    let mut stream = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
        std::time::Duration::from_millis(250),
    )
    .ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    let pid = std::process::id();
    let req = format!(
        "POST /mcp HTTP/1.1\r\n\
Host: 127.0.0.1:{DEFAULT_PORT}\r\n\
Content-Type: application/json\r\n\
Accept: application/json, text/event-stream\r\n\
Mcp-Session-Id: stdio-{pid}\r\n\
Content-Length: {}\r\n\
Connection: close\r\n\r\n{line}",
        line.len()
    );
    stream.write_all(req.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).ok()?;
    let (head, body) = resp.split_once("\r\n\r\n")?;
    if head.contains(" 202 ") || head.contains(" 204 ") || body.trim().is_empty() {
        return Some(None);
    }
    if head.contains(" 200 ") {
        return Some(Some(body.trim().to_owned()));
    }
    None
}

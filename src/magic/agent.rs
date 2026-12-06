//! Multi-turn Tool-Calling Magic AI Agent (`MagicAgent.swift`, `A6`).
//!
//! When an OpenAI-compatible LLM endpoint is configured, lets the model autonomously inspect
//! the project (via MCP read tools like `project_info`, `list_assets`, `list_clips`,
//! `get_transcript`, `search_media`) and execute multi-step editing tools (`add_clip`,
//! `split_clip`, `set_grade`, `set_transform`, `set_audio`, `set_transition`, `add_title`,
//! `auto_edit`, etc.) over up to 4 tool-use turns against an isolated copy of the `Project`,
//! then returns the updated `Project` + human-readable step log for one-click atomic Undo!

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::magic::Config;
use crate::mcp::tools::{self, EditorSession};
use crate::model::{History, Project};

/// Result of an autonomous multi-turn Magic agent run.
pub struct AgentResult {
    pub project: Project,
    pub steps: Vec<String>,
    pub summary: String,
}

const AGENT_SYSTEM: &str = "\
You are Editroom's autonomous video-editing agent. You have access to Editroom MCP tools \
to inspect assets, clips, transcripts and apply edits directly to the timeline. \
Always inspect the project first if unsure, make the requested edits cleanly, and reply \
with a concise summary of what you changed.";

fn tool_definitions() -> Value {
    let allowed = [
        "project_info",
        "list_assets",
        "list_clips",
        "list_tracks",
        "get_transcript",
        "search_media",
        "add_clip",
        "add_title",
        "add_solid",
        "move_clip",
        "trim_clip",
        "split_clip",
        "delete_clips",
        "ripple_delete",
        "set_speed",
        "set_transform",
        "set_grade",
        "set_audio",
        "set_transition",
        "set_title_style",
        "set_effects",
        "auto_edit",
    ];
    let defs: Vec<Value> = tools::tool_table()
        .into_iter()
        .filter(|t| allowed.contains(&t.name.as_str()))
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema,
                }
            })
        })
        .collect();
    Value::Array(defs)
}

fn post_chat(cfg: &Config, body: &Value) -> Result<Value, String> {
    let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
    ]);
    if cfg.has_key() {
        cmd.args(["-H", &format!("Authorization: Bearer {}", cfg.key)]);
    }
    cmd.args(["--data-binary", "@-", &cfg.url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("curl failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("curl wait failed: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    serde_json::from_slice::<Value>(&output.stdout)
        .map_err(|e| format!("invalid JSON from LLM: {e}"))
}

/// Runs up to 4 multi-turn OpenAI-compatible tool-calling iterations against a working copy of `project`.
pub fn run(cfg: &Config, project: &Project, prompt: &str) -> Result<AgentResult, String> {
    let mut session = EditorSession {
        project: project.clone(),
        history: History::new(),
        path: None,
        auto_save: false,
        name: "Magic".to_owned(),
        clock: crate::engine::Clock::new(project.fps),
        last_export: None,
        notes: std::collections::HashMap::new(),
    };
    let tools_json = tool_definitions();
    let mut messages = vec![
        json!({ "role": "system", "content": AGENT_SYSTEM }),
        json!({ "role": "user", "content": prompt }),
    ];
    let mut steps = Vec::new();
    let mut final_summary = String::new();

    for _turn in 0..4 {
        let req = json!({
            "model": cfg.model,
            "messages": messages,
            "tools": tools_json,
            "tool_choice": "auto",
            "temperature": 0.2,
        });
        let resp = post_chat(cfg, &req)?;
        if let Some(err) = resp.get("error").and_then(|e| e.get("message")).and_then(Value::as_str) {
            return Err(err.to_owned());
        }
        let Some(msg) = resp
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .cloned()
        else {
            return Err("LLM returned no choices".to_owned());
        };
        let tool_calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        messages.push(msg.clone());

        if tool_calls.is_empty() {
            final_summary = msg
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            break;
        }

        for tc in tool_calls {
            let call_id = tc.get("id").and_then(Value::as_str).unwrap_or("call_0");
            let func = tc.get("function");
            let name = func
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let raw_args = func
                .and_then(|f| f.get("arguments"))
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let args: Value = serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
            let res = tools::call(&mut session, name, &args);
            let text = res
                .content
                .iter()
                .filter_map(|c| match c {
                    crate::mcp::protocol::Content::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            steps.push(format!("{name}({})", if res.is_error == Some(true) { "err" } else { "ok" }));
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": text,
            }));
        }
    }

    Ok(AgentResult {
        project: session.project,
        steps,
        summary: final_summary,
    })
}

/// Resolves an external CLI binary (such as `claude` or `codex`) on `PATH`.
/// On Windows, npm/nvm installs `.cmd` shims alongside extensionless POSIX scripts, so we prefer
/// `.exe`, then `.cmd` / `.bat`, and invoke `.cmd`/`.bat` cleanly through `cmd.exe /D /C`.
fn resolve_cli(name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = Command::new("where.exe")
            .arg(name)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty())
            .collect();
        if let Some(exe) = lines.iter().find(|l| l.to_ascii_lowercase().ends_with(".exe")) {
            return Some(exe.clone());
        }
        if let Some(cmd) = lines.iter().find(|l| {
            let low = l.to_ascii_lowercase();
            low.ends_with(".cmd") || low.ends_with(".bat")
        }) {
            return Some(cmd.clone());
        }
        lines.into_iter().next()
    }
    #[cfg(not(windows))]
    {
        let out = Command::new("which")
            .arg(name)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_owned())
            .find(|l| !l.is_empty())
    }
}

/// Checks whether an external CLI binary (such as `claude` or `codex`) is installed on `PATH`.
pub fn has_cli(name: &str) -> bool {
    resolve_cli(name).is_some()
}

fn spawn_cli(resolved: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let low = resolved.to_ascii_lowercase();
        let mut cmd = if low.ends_with(".cmd") || low.ends_with(".bat") {
            let mut c = Command::new("cmd.exe");
            c.arg("/D").arg("/C").arg(resolved);
            c
        } else {
            Command::new(resolved)
        };
        cmd.args(args);
        cmd.creation_flags(0x0800_0000);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(resolved);
        cmd.args(args);
        cmd
    }
}

/// Runs the local Claude Code CLI against the live Editroom HTTP MCP server using the user's
/// Claude subscription plan (`Magic/ClaudeRunner.swift`).
pub fn run_claude_cli(
    model: Option<&str>,
    effort: &str,
    mcp_url: &str,
    prompt: &str,
) -> Result<String, String> {
    let resolved = resolve_cli("claude").ok_or_else(|| "claude CLI not found on PATH".to_owned())?;
    let cfg_path = std::env::temp_dir().join(format!(
        "editroom-claude-mcp-{}.json",
        std::process::id()
    ));
    let mcp_cfg = json!({
        "mcpServers": {
            "editroom": {
                "type": "http",
                "url": mcp_url,
            }
        }
    });
    std::fs::write(&cfg_path, mcp_cfg.to_string())
        .map_err(|e| format!("failed to write MCP config: {e}"))?;

    let full_prompt = format!(
        "You are controlling the live open Editroom video editor via the `editroom` MCP server. \
         Effort level: {effort}. Inspect the project first with `project_info`/`list_assets`/`list_clips`, \
         then apply the requested edits cleanly to the live timeline and reply in 1 concise sentence.\n\n\
         User request: {prompt}"
    );

    let mut args = vec!["-p".to_owned()];
    if let Some(m) = model
        && !m.is_empty()
    {
        args.push("--model".to_owned());
        args.push(m.to_owned());
    }
    args.extend([
        "--mcp-config".to_owned(),
        cfg_path.to_string_lossy().into_owned(),
        "--allowedTools".to_owned(),
        "mcp__editroom__*".to_owned(),
        "--permission-mode".to_owned(),
        "bypassPermissions".to_owned(),
    ]);

    let mut cmd = spawn_cli(&resolved, &args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let spawn_res = cmd.spawn();
    let output = match spawn_res {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(full_prompt.as_bytes());
            }
            child.wait_with_output()
        }
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&cfg_path);
    let output = output.map_err(|e| format!("failed to launch claude CLI: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !output.status.success() {
        return Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("claude CLI exited with {}", output.status)
        });
    }
    Ok(stdout)
}

/// Runs the local OpenAI Codex CLI against the live Editroom HTTP MCP server using the user's
/// ChatGPT plan (`Magic/CodexRunner.swift`).
pub fn run_codex_cli(
    model: Option<&str>,
    effort: &str,
    mcp_url: &str,
    prompt: &str,
) -> Result<String, String> {
    let resolved = resolve_cli("codex").ok_or_else(|| "codex CLI not found on PATH".to_owned())?;
    let full_prompt = format!(
        "You are controlling the live open Editroom video editor via the `editroom` MCP server. \
         Inspect the project first with `project_info`/`list_assets`/`list_clips`, then apply the \
         requested edits directly to the live timeline and reply in 1 concise sentence.\n\n\
         User request: {prompt}"
    );
    let mcp_override = format!("mcp_servers.editroom.url=\"{mcp_url}\"");
    let effort_override = format!("model_reasoning_effort=\"{effort}\"");

    let mut args = vec!["exec".to_owned()];
    if let Some(m) = model
        && !m.is_empty()
    {
        args.push("-m".to_owned());
        args.push(m.to_owned());
    }
    args.extend([
        "-c".to_owned(),
        effort_override,
        "-c".to_owned(),
        mcp_override,
        "--skip-git-repo-check".to_owned(),
        "-".to_owned(),
    ]);

    let mut cmd = spawn_cli(&resolved, &args);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch codex CLI: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(full_prompt.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("codex CLI wait failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !output.status.success() {
        return Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("codex CLI exited with {}", output.status)
        });
    }
    Ok(stdout)
}

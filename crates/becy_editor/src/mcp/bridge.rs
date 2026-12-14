//! `becy --mcp-bridge <project>`: the stdio transport desktop MCP clients
//! launch (Claude Desktop, Codex…). It forwards newline-delimited JSON-RPC
//! from stdin to the running editor's local HTTP endpoint (port and token
//! from `<project>/Library/mcp/endpoint.json`) and writes replies to stdout.
//! It starts in milliseconds (no Bevy), and when Becy is not running it
//! still answers `initialize` and offers a status tool explaining what to do.
//!
//! Also: the ready-to-paste client configurations shown in the MCP window.

use super::{EndpointInfo, PROTOCOL_VERSIONS, server};
use becy_runtime::sync::LockExt as _;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const BRIDGE_FLAG: &str = "--mcp-bridge";

/// Call first thing in `main`: runs the bridge and returns its exit code
/// when the process was started as one.
pub fn run_if_requested() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(BRIDGE_FLAG) {
        return None;
    }
    let project = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    Some(run(&project))
}

pub fn run(project: &Path) -> i32 {
    let stdin = std::io::stdin();
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let session: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let project = Arc::new(project.to_path_buf());
    let mut workers = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let (out, session, project) = (out.clone(), session.clone(), project.clone());
        // Requests run concurrently: a slow screenshot or approval doesn't block ping.
        workers.push(std::thread::spawn(move || {
            if let Some(reply) = forward(&project, &session, &line) {
                let mut o = out.lock_ok();
                let _ = writeln!(o, "{reply}");
                let _ = o.flush();
            }
        }));
        workers.retain(|w| !w.is_finished());
    }
    for w in workers {
        let _ = w.join();
    }
    0
}

/// Handle one stdin line (public for tests).
pub fn forward(project: &Path, session: &Mutex<Option<String>>, line: &str) -> Option<String> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            return Some(
                super::protocol::rpc_error(&Value::Null, -32700, "parse error").to_string(),
            );
        }
    };
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let endpoint = EndpointInfo::read(project);
    if let Some(ep) = &endpoint {
        let sid = session.lock_ok().clone();
        match server::post(
            ep.port,
            &ep.token,
            sid.as_deref(),
            line,
            Duration::from_secs(330),
        ) {
            Ok(r) if r.status == 200 || r.status == 202 => {
                if let Some(s) = r.session {
                    *session.lock_ok() = Some(s);
                }
                return (!r.body.is_empty()).then_some(r.body);
            }
            Ok(r) if r.status == 401 => {
                return id.map(|id| super::protocol::rpc_error(&id, -32000, "Becy rejected the token: copy the configuration again from Becy ▸ Settings ▸ MCP / AI Integration").to_string());
            }
            _ => {} // fall through: offline
        }
    }
    let id = id?;
    Some(offline_reply(&id, &method, &msg, project, endpoint.is_some()).to_string())
}

/// What the bridge answers while Becy (or its MCP server) is not running.
fn offline_reply(
    id: &Value,
    method: &str,
    msg: &Value,
    project: &Path,
    had_endpoint: bool,
) -> Value {
    let why = if had_endpoint {
        "Becy's MCP server is not answering (the editor may have closed or crashed)."
    } else {
        "Becy is not running for this project, or its MCP server is off."
    };
    let help = format!(
        "{why} Open the project {} in Becy and turn on Settings ▸ MCP / AI Integration ▸ Start MCP Server (tick 'Start with the editor' to keep it on). Then retry.",
        project.display()
    );
    match method {
        "initialize" => {
            let requested = msg
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSIONS[0]
            };
            json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false }, "resources": { "listChanged": false }, "prompts": { "listChanged": false } },
                "serverInfo": { "name": "becy", "title": "Becy Editor (bridge)", "version": env!("CARGO_PKG_VERSION") },
                "instructions": format!("{help}\n\n{}", super::protocol::INSTRUCTIONS),
            } })
        }
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{
            "name": "becy_status",
            "description": "Becy is not reachable yet. Call this to check again; once Becy is open with MCP on, all editor tools become available (re-list tools).",
            "inputSchema": { "type": "object", "properties": {} },
        }] } }),
        "tools/call" => {
            json!({ "jsonrpc": "2.0", "id": id, "result": { "isError": true, "content": [{ "type": "text", "text": json!({ "ok": false, "error": { "code": "BECY_NOT_RUNNING", "message": why, "suggestion": help } }).to_string() }] } })
        }
        "resources/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": [] } }),
        "prompts/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": [] } }),
        "resources/templates/list" => {
            json!({ "jsonrpc": "2.0", "id": id, "result": { "resourceTemplates": [] } })
        }
        _ => super::protocol::rpc_error(id, -32000, &help),
    }
}

// =====================================================================
// Client configuration
// =====================================================================

/// The executable clients should launch (this editor binary).
pub fn bridge_command() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|p| p.canonicalize().unwrap_or(p))
}

fn toml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn server_name(project: &Path) -> String {
    let base: String = project
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let base = base.trim_matches('-');
    if base.is_empty() {
        "becy".into()
    } else {
        format!("becy-{base}")
    }
}

/// Claude Desktop (`claude_desktop_config.json`): the stdio bridge.
pub fn claude_desktop_config(exe: &Path, project: &Path) -> String {
    let v = json!({ "mcpServers": { server_name(project): { "command": exe.display().to_string(), "args": [BRIDGE_FLAG, project.display().to_string()] } } });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Codex (`~/.codex/config.toml`): the stdio bridge.
pub fn codex_config(exe: &Path, project: &Path) -> String {
    format!(
        "[mcp_servers.{}]\ncommand = {}\nargs = [{}, {}]\nstartup_timeout_sec = 20\ntool_timeout_sec = 330\n",
        server_name(project),
        toml_str(&exe.display().to_string()),
        toml_str(BRIDGE_FLAG),
        toml_str(&project.display().to_string())
    )
}

/// Clients that speak Streamable HTTP directly (Claude Code, Cursor, …).
pub fn http_config(project: &Path, url: &str, token: &str) -> String {
    let v = json!({ "mcpServers": { server_name(project): { "type": "http", "url": url, "headers": { "Authorization": format!("Bearer {token}") } } } });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Codex over HTTP (token from an environment variable).
pub fn codex_http_config(project: &Path, url: &str) -> String {
    format!(
        "[mcp_servers.{}]\nurl = {}\nbearer_token_env_var = \"BECY_MCP_TOKEN\"\n",
        server_name(project),
        toml_str(url)
    )
}

/// Where each client keeps its configuration (for the hint under the button).
pub fn claude_config_location() -> &'static str {
    if cfg!(target_os = "macos") {
        "~/Library/Application Support/Claude/claude_desktop_config.json"
    } else if cfg!(target_os = "windows") {
        "%APPDATA%\\Claude\\claude_desktop_config.json"
    } else {
        "~/.config/Claude/claude_desktop_config.json"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configs_quote_paths() {
        let exe = Path::new("/Apps/My \"Becy\"/becy");
        let project = Path::new("/Users/me/Game Project");
        let toml = codex_config(exe, project);
        assert!(toml.contains("[mcp_servers.becy-game-project]"));
        assert!(toml.contains("\\\"Becy\\\""));
        let json: Value = serde_json::from_str(&claude_desktop_config(exe, project)).unwrap();
        assert_eq!(
            json["mcpServers"]["becy-game-project"]["args"][0],
            BRIDGE_FLAG
        );
        assert_eq!(
            json["mcpServers"]["becy-game-project"]["args"][1],
            "/Users/me/Game Project"
        );
    }
}

//! The local transport: MCP *Streamable HTTP* (POST /mcp, JSON responses)
//! on 127.0.0.1 only, with a bearer token, Origin checks (DNS-rebinding
//! protection) and size/time limits. Messages are forwarded to the editor's
//! main thread; nothing here touches the World.
//!
//! Plain `std::net` keeps the editor free of an async runtime; requests are
//! small and few, one short-lived thread per connection is plenty.

use super::Inbound;
use crossbeam_channel::Sender;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_HEADER: usize = 64 * 1024;
/// How long a request may wait for the editor (approvals can take minutes).
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);

pub struct ServerHandle {
    pub port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ServerHandle {
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept.
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(200),
        );
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Bind on 127.0.0.1 (the port, or the next free one of 10) and serve.
pub fn start(
    port: u16,
    token: String,
    require_auth: bool,
    sender: Sender<Inbound>,
) -> Result<ServerHandle, String> {
    let mut last_err = String::new();
    let listener = (0..10u16)
        .find_map(|i| {
            match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port.saturating_add(i)))) {
                Ok(l) => Some(l),
                Err(e) => {
                    last_err = e.to_string();
                    None
                }
            }
        })
        .ok_or_else(|| {
            format!(
                "no free port in {port}–{}: {last_err}",
                port.saturating_add(9)
            )
        })?;
    let actual = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let token = Arc::new(token);
    let thread = std::thread::Builder::new()
        .name("becy-mcp-server".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                // Only loopback peers (the bind already guarantees it; belt and braces).
                if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
                    continue;
                }
                let (token, sender) = (token.clone(), sender.clone());
                let _ = std::thread::Builder::new()
                    .name("becy-mcp-conn".into())
                    .spawn(move || connection(stream, &token, require_auth, &sender));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(ServerHandle {
        port: actual,
        stop,
        thread: Some(thread),
    })
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Result<Option<Request>, (u16, &'static str)> {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(_) => return Ok(None),
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Err((400, "bad request line"));
    };
    let (method, path) = (
        method.to_string(),
        path.split('?').next().unwrap_or("/").to_string(),
    );
    let mut headers = HashMap::new();
    let mut total = line.len();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).map_err(|_| (400, "bad header"))? == 0 {
            break;
        }
        total += h.len();
        if total > MAX_HEADER {
            return Err((431, "headers too large"));
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if len > MAX_BODY {
        return Err((413, "body too large"));
    }
    let mut body = vec![0; len];
    reader
        .read_exact(&mut body)
        .map_err(|_| (400, "short body"))?;
    Ok(Some(Request {
        method,
        path,
        headers,
        body,
    }))
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    extra: &[(&str, String)],
    body: &str,
    keep_alive: bool,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n",
        body.len()
    );
    if !body.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(if keep_alive {
        "Connection: keep-alive\r\n\r\n"
    } else {
        "Connection: close\r\n\r\n"
    });
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

/// Constant-time comparison (don't leak the token through timing).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn origin_ok(origin: Option<&String>) -> bool {
    match origin {
        None => true,
        Some(o) => {
            let o = o.to_ascii_lowercase();
            o == "null"
                || [
                    "http://localhost",
                    "http://127.0.0.1",
                    "https://localhost",
                    "https://127.0.0.1",
                ]
                .iter()
                .any(|p| o == *p || o.starts_with(&format!("{p}:")))
        }
    }
}

fn connection(stream: TcpStream, token: &str, require_auth: bool, sender: &Sender<Inbound>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    loop {
        let req = match read_request(&mut reader) {
            Ok(Some(r)) => r,
            Ok(None) => break,
            Err((code, msg)) => {
                let _ = respond(
                    &mut out,
                    code,
                    &[],
                    &json!({ "error": msg }).to_string(),
                    false,
                );
                break;
            }
        };
        let keep = req
            .headers
            .get("connection")
            .is_none_or(|c| !c.eq_ignore_ascii_case("close"));
        let result = route(&req, token, require_auth, sender);
        let (status, headers, body) = result;
        if respond(&mut out, status, &headers, &body, keep).is_err() || !keep {
            break;
        }
    }
    let _ = out.shutdown(Shutdown::Both);
}

fn route(
    req: &Request,
    token: &str,
    require_auth: bool,
    sender: &Sender<Inbound>,
) -> (u16, Vec<(&'static str, String)>, String) {
    if !origin_ok(req.headers.get("origin")) {
        return (
            403,
            vec![],
            json!({ "error": "origin not allowed" }).to_string(),
        );
    }
    if req.path == "/health" && req.method == "GET" {
        return (
            200,
            vec![],
            json!({ "ok": true, "server": "becy-mcp" }).to_string(),
        );
    }
    if req.path != "/mcp" && req.path != "/mcp/" {
        return (
            404,
            vec![],
            json!({ "error": "not found; the MCP endpoint is /mcp" }).to_string(),
        );
    }
    if require_auth {
        let given = req
            .headers
            .get("authorization")
            .and_then(|a| {
                a.strip_prefix("Bearer ")
                    .or_else(|| a.strip_prefix("bearer "))
            })
            .unwrap_or("");
        if !same(given, token) {
            return (401, vec![("WWW-Authenticate", "Bearer realm=\"becy\"".into())], json!({ "error": "missing or wrong bearer token (Becy ▸ Settings ▸ MCP / AI Integration)" }).to_string());
        }
    }
    match req.method.as_str() {
        "GET" => (405, vec![("Allow", "POST, DELETE".into())], String::new()),
        "DELETE" => (200, vec![], String::new()),
        "POST" => {
            let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
                return (
                    400,
                    vec![],
                    super::protocol::rpc_error(&Value::Null, -32700, "parse error").to_string(),
                );
            };
            let mut session = req.headers.get("mcp-session-id").cloned();
            let messages: Vec<Value> = match &body {
                Value::Array(a) => a.clone(),
                v => vec![v.clone()],
            };
            let mut new_session = None;
            if messages
                .iter()
                .any(|m| m.get("method").and_then(|x| x.as_str()) == Some("initialize"))
            {
                let sid = uuid::Uuid::new_v4().simple().to_string();
                session = Some(sid.clone());
                new_session = Some(sid);
            }
            let mut replies = Vec::new();
            for m in messages {
                let (tx, rx) = crossbeam_channel::bounded(1);
                if sender
                    .send(Inbound {
                        message: m.clone(),
                        session: session.clone(),
                        reply: tx,
                    })
                    .is_err()
                {
                    return (
                        503,
                        vec![],
                        json!({ "error": "the editor is shutting down" }).to_string(),
                    );
                }
                match rx.recv_timeout(REPLY_TIMEOUT) {
                    Ok(Some(r)) => replies.push(r),
                    Ok(None) => {}
                    Err(_) => {
                        if let Some(id) = m.get("id") {
                            replies.push(super::protocol::rpc_error(
                                id,
                                -32001,
                                "Becy did not answer in time (is the editor busy or paused?)",
                            ));
                        }
                    }
                }
            }
            let headers = new_session
                .map(|s| vec![("Mcp-Session-Id", s)])
                .unwrap_or_default();
            if replies.is_empty() {
                return (202, headers, String::new());
            }
            let body = if body.is_array() {
                Value::Array(replies).to_string()
            } else {
                replies.remove(0).to_string()
            };
            (200, headers, body)
        }
        _ => (405, vec![("Allow", "POST, DELETE".into())], String::new()),
    }
}

// =====================================================================
// A tiny client (stdio bridge, Test Connection)
// =====================================================================

pub struct HttpReply {
    pub status: u16,
    pub session: Option<String>,
    pub body: String,
}

/// POST a JSON-RPC message to the server.
pub fn post(
    port: u16,
    token: &str,
    session: Option<&str>,
    body: &str,
    timeout: Duration,
) -> Result<HttpReply, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s =
        TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    let mut head = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(sid) = session {
        head.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes())
        .and_then(|_| s.write_all(body.as_bytes()))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(s);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| e.to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or("bad HTTP response")?;
    let mut len = None;
    let mut session = None;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).map_err(|e| e.to_string())? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse::<usize>().ok(),
                "mcp-session-id" => session = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    let mut body = Vec::new();
    match len {
        Some(n) => {
            body.resize(n, 0);
            reader.read_exact(&mut body).map_err(|e| e.to_string())?;
        }
        None => {
            reader.read_to_end(&mut body).map_err(|e| e.to_string())?;
        }
    }
    Ok(HttpReply {
        status,
        session,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

/// Initialize + list tools against a running server.
pub fn test_connection(port: u16, token: &str) -> Result<String, String> {
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": super::PROTOCOL_VERSIONS[0], "capabilities": {}, "clientInfo": { "name": "becy-self-test", "version": env!("CARGO_PKG_VERSION") } } });
    let r = post(
        port,
        token,
        None,
        &init.to_string(),
        Duration::from_secs(10),
    )?;
    if r.status != 200 {
        return Err(format!("initialize: HTTP {} {}", r.status, r.body));
    }
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
    let r2 = post(
        port,
        token,
        r.session.as_deref(),
        &list.to_string(),
        Duration::from_secs(10),
    )?;
    let v: Value = serde_json::from_str(&r2.body).map_err(|e| e.to_string())?;
    let n = v
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .map(|t| t.len())
        .ok_or_else(|| format!("tools/list: {}", r2.body))?;
    Ok(format!(
        "OK — initialize and tools/list answered ({n} tools)"
    ))
}

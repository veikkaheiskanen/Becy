//! rust-analyzer's own diagnostics inside Becy, through the Language Server
//! Protocol (a stable, documented JSON-RPC format).
//!
//! Becy starts `rust-analyzer` as a language server for the workspace, opens
//! the game crate's `.rs` files and collects the `publishDiagnostics`
//! notifications: rust-analyzer's *native* diagnostics (unresolved modules
//! and imports, missing match arms, incorrect names, unused …), which
//! `cargo check` doesn't report. `checkOnSave` is turned off, so it never
//! competes with Becy's own `cargo check` for the build lock.
//!
//! The server runs on its own threads; the editor polls [`LspDiagnostics`].
//! Saved files are re-sent (`didChange`) so the results stay current.

use super::cargo::{Diagnostic, Severity};
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub enum LspState {
    Off,
    Starting,
    /// Running; `indexing` while rust-analyzer reports work in progress.
    Running {
        indexing: bool,
    },
    Failed(String),
}

#[derive(Default)]
struct Shared {
    /// file → diagnostics (latest publish for that file).
    by_file: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Open progress tokens (indexing, loading…).
    progress: HashMap<String, String>,
    /// Last progress title, for the status line.
    progress_title: String,
    failed: Option<String>,
    initialized: bool,
    /// Publishes received (for tests / status).
    publishes: usize,
    /// Pull requests in flight: request id → file.
    pending: HashMap<i64, PathBuf>,
}

struct Server {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    /// Opened files with their modification time and version.
    open: HashMap<PathBuf, (SystemTime, i32)>,
    last_poll: Instant,
    last_pull: Instant,
    /// Indexing was in progress at the last poll.
    was_busy: bool,
    next_id: i64,
}

/// rust-analyzer's diagnostics (a resource; the server runs in the background).
#[derive(Resource, Default)]
pub struct LspDiagnostics {
    shared: Arc<Mutex<Shared>>,
    server: Option<Server>,
    pub enabled: bool,
}

impl Drop for LspDiagnostics {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One JSON-RPC message with the LSP header.
pub fn frame(msg: &Value) -> Vec<u8> {
    let body = msg.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Read one framed message (`None` at end of stream).
pub fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0u8; len?];
    r.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// `file://` URI of a path (percent-encoding the few characters that need it).
pub fn path_to_uri(p: &Path) -> String {
    let mut s = String::from("file://");
    for c in p.to_string_lossy().chars() {
        match c {
            ' ' => s.push_str("%20"),
            '#' => s.push_str("%23"),
            '%' => s.push_str("%25"),
            '?' => s.push_str("%3F"),
            c => s.push(c),
        }
    }
    s
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut out = Vec::new();
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).ok()?, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// Diagnostics of one `textDocument/publishDiagnostics` notification.
pub fn parse_publish(params: &Value) -> Option<(PathBuf, Vec<Diagnostic>)> {
    let file = uri_to_path(params.get("uri")?.as_str()?)?;
    let list = params.get("diagnostics")?.as_array()?;
    let diags = list
        .iter()
        .filter_map(|d| {
            let message = d.get("message")?.as_str()?.to_string();
            let start = d.get("range")?.get("start")?;
            let line = start.get("line")?.as_u64()? as usize + 1;
            let column = start.get("character")?.as_u64()? as usize + 1;
            let severity = match d.get("severity").and_then(|s| s.as_u64()).unwrap_or(1) {
                1 => Severity::Error,
                2 => Severity::Warning,
                _ => Severity::Note,
            };
            let code = d.get("code").and_then(|c| {
                c.as_str()
                    .map(String::from)
                    .or_else(|| c.as_i64().map(|n| n.to_string()))
            });
            let source = d
                .get("source")
                .and_then(|s| s.as_str())
                .unwrap_or("rust-analyzer");
            let rendered = format!("{source}: {message}");
            Some(Diagnostic {
                severity,
                message,
                code,
                file: Some(file.clone()),
                line,
                column,
                rendered,
            })
        })
        .collect();
    Some((file, diags))
}

fn send(stdin: &Arc<Mutex<ChildStdin>>, msg: Value) -> std::io::Result<()> {
    let mut s = stdin.lock_ok();
    s.write_all(&frame(&msg))?;
    s.flush()
}

/// Handle one message from the server (notifications, and requests that
/// need an answer so the server doesn't wait).
fn handle(msg: &Value, shared: &Arc<Mutex<Shared>>, stdin: &Arc<Mutex<ChildStdin>>) {
    let method = msg.get("method").and_then(|m| m.as_str());
    let id = msg.get("id").cloned();
    match (method, id) {
        (Some("textDocument/publishDiagnostics"), _) => {
            if let Some((file, d)) = msg.get("params").and_then(parse_publish) {
                let mut sh = shared.lock_ok();
                sh.publishes += 1;
                if d.is_empty() {
                    sh.by_file.remove(&file);
                } else {
                    sh.by_file.insert(file, d);
                }
            }
        }
        (Some("$/progress"), _) => {
            let p = msg.get("params");
            let token = p
                .and_then(|p| p.get("token"))
                .map(|t| t.to_string())
                .unwrap_or_default();
            let value = p.and_then(|p| p.get("value"));
            let kind = value
                .and_then(|v| v.get("kind"))
                .and_then(|k| k.as_str())
                .unwrap_or("");
            let mut sh = shared.lock_ok();
            match kind {
                "begin" => {
                    let title = value
                        .and_then(|v| v.get("title"))
                        .and_then(|t| t.as_str())
                        .unwrap_or("working")
                        .to_string();
                    sh.progress_title = title.clone();
                    sh.progress.insert(token, title);
                }
                "end" => {
                    sh.progress.remove(&token);
                }
                _ => {}
            }
        }
        // Requests from the server: answer them.
        (Some("workspace/configuration"), Some(id)) => {
            let n = msg
                .get("params")
                .and_then(|p| p.get("items"))
                .and_then(|i| i.as_array())
                .map(|a| a.len())
                .unwrap_or(1);
            let cfg = server_config();
            let _ = send(
                stdin,
                json!({"jsonrpc": "2.0", "id": id, "result": vec![cfg; n]}),
            );
        }
        (Some(_), Some(id)) => {
            let _ = send(stdin, json!({"jsonrpc": "2.0", "id": id, "result": null}));
        }
        (None, Some(id)) => {
            let mut sh = shared.lock_ok();
            // A pulled diagnostic report (`textDocument/diagnostic`).
            if let Some(file) = id.as_i64().and_then(|i| sh.pending.remove(&i)) {
                if let Some(items) = msg.get("result").and_then(|r| r.get("items")) {
                    let params = json!({"uri": path_to_uri(&file), "diagnostics": items});
                    if let Some((f, d)) = parse_publish(&params) {
                        sh.publishes += 1;
                        if d.is_empty() {
                            sh.by_file.remove(&f);
                        } else {
                            sh.by_file.insert(f, d);
                        }
                    }
                }
                return;
            }
            // The response to initialize.
            if msg.get("error").is_some() {
                sh.failed = Some(format!("rust-analyzer: {}", msg["error"]));
            } else {
                sh.initialized = true;
            }
        }
        _ => {}
    }
}

/// Settings sent to rust-analyzer: native diagnostics on, no cargo check
/// (Becy runs that itself), its own target directory.
pub fn server_config() -> Value {
    json!({
        "checkOnSave": false,
        "check": { "command": "check" },
        "cargo": { "targetDir": true, "buildScripts": { "enable": true } },
        "procMacro": { "enable": true },
        "diagnostics": { "enable": true, "experimental": { "enable": false } }
    })
}

/// `.rs` files to open (the game crate's sources).
pub fn files_to_open(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|d| walkdir::WalkDir::new(d).into_iter().flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        .map(|e| e.path().to_path_buf())
        .collect();
    v.sort();
    v.truncate(400);
    v
}

impl LspDiagnostics {
    pub fn state(&self) -> LspState {
        let sh = self.shared.lock_ok();
        if let Some(f) = &sh.failed {
            return LspState::Failed(f.clone());
        }
        match &self.server {
            None => LspState::Off,
            Some(_) if !sh.initialized => LspState::Starting,
            Some(_) => LspState::Running {
                indexing: !sh.progress.is_empty(),
            },
        }
    }
    pub fn progress_title(&self) -> String {
        self.shared.lock_ok().progress_title.clone()
    }
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.shared
            .lock_ok()
            .by_file
            .values()
            .flatten()
            .cloned()
            .collect()
    }
    pub fn publishes(&self) -> usize {
        self.shared.lock_ok().publishes
    }
    pub fn count(&self, s: Severity) -> usize {
        self.shared
            .lock_ok()
            .by_file
            .values()
            .flatten()
            .filter(|d| d.severity == s)
            .count()
    }

    /// Start the server for `workspace`, opening the files of `dirs`.
    pub fn start(&mut self, workspace: &Path, dirs: &[PathBuf]) -> Result<(), String> {
        self.stop();
        *self.shared.lock_ok() = Shared::default();
        let mut child = Command::new("rust-analyzer")
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                format!(
                    "rust-analyzer: {e} (install it: {})",
                    super::analyzer::INSTALL_HINT
                )
            })?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("no stdin")?));
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let shared = self.shared.clone();
        let reply = stdin.clone();
        std::thread::Builder::new()
            .name("rust-analyzer reader".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                while let Some(msg) = read_message(&mut r) {
                    handle(&msg, &shared, &reply);
                }
                let mut sh = shared.lock_ok();
                if sh.failed.is_none() {
                    sh.failed = Some("rust-analyzer exited".into());
                }
            })
            .map_err(|e| e.to_string())?;
        let root = path_to_uri(workspace);
        send(
            &stdin,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "processId": std::process::id(),
                "rootUri": root,
                "workspaceFolders": [{"uri": root, "name": "workspace"}],
                "initializationOptions": server_config(),
                "capabilities": {
                    "textDocument": {"publishDiagnostics": {"relatedInformation": false}, "diagnostic": {"dynamicRegistration": false}, "synchronization": {"didSave": true}},
                    "window": {"workDoneProgress": true},
                    "workspace": {"configuration": true}
                }
            }}),
        )
        .map_err(|e| e.to_string())?;
        send(
            &stdin,
            json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        )
        .map_err(|e| e.to_string())?;
        let mut open = HashMap::new();
        for f in files_to_open(dirs) {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let mtime = std::fs::metadata(&f)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            send(&stdin, json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": path_to_uri(&f), "languageId": "rust", "version": 1, "text": text}}})).map_err(|e| e.to_string())?;
            open.insert(f, (mtime, 1));
        }
        self.server = Some(Server {
            child,
            stdin,
            open,
            last_poll: Instant::now(),
            last_pull: Instant::now(),
            was_busy: true,
            next_id: 100,
        });
        self.enabled = true;
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut s) = self.server.take() {
            let _ = send(
                &s.stdin,
                json!({"jsonrpc": "2.0", "id": 99, "method": "shutdown"}),
            );
            let _ = send(&s.stdin, json!({"jsonrpc": "2.0", "method": "exit"}));
            std::thread::sleep(Duration::from_millis(20));
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
        self.enabled = false;
    }

    /// Re-send files changed on disk, and ask for diagnostics (rust-analyzer
    /// serves them on request: LSP "pull" diagnostics) after indexing, after
    /// a change, and every 10 s. Every second at most.
    pub fn poll_changes(&mut self) {
        let shared = self.shared.clone();
        let Some(s) = self.server.as_mut() else {
            return;
        };
        if s.last_poll.elapsed() < Duration::from_secs(1) {
            return;
        }
        s.last_poll = Instant::now();
        let mut changed = Vec::new();
        for (f, (mtime, version)) in s.open.iter_mut() {
            let now = std::fs::metadata(f)
                .and_then(|m| m.modified())
                .unwrap_or(*mtime);
            if now != *mtime {
                *mtime = now;
                *version += 1;
                changed.push((f.clone(), *version));
            }
        }
        for (f, version) in &changed {
            let Ok(text) = std::fs::read_to_string(f) else {
                continue;
            };
            let uri = path_to_uri(f);
            let _ = send(
                &s.stdin,
                json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}}),
            );
            let _ = send(
                &s.stdin,
                json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {"textDocument": {"uri": uri}}}),
            );
        }
        let (ready, busy) = {
            let sh = shared.lock_ok();
            (sh.initialized, !sh.progress.is_empty())
        };
        let finished_indexing = s.was_busy && !busy;
        s.was_busy = busy;
        let periodic = s.last_pull.elapsed() >= Duration::from_secs(10);
        if !ready || busy || !(finished_indexing || periodic || !changed.is_empty()) {
            return;
        }
        s.last_pull = Instant::now();
        let files: Vec<PathBuf> = if finished_indexing || periodic {
            s.open.keys().cloned().collect()
        } else {
            changed.into_iter().map(|(f, _)| f).collect()
        };
        for f in files {
            let id = s.next_id;
            s.next_id += 1;
            shared.lock_ok().pending.insert(id, f.clone());
            let _ = send(
                &s.stdin,
                json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/diagnostic", "params": {"textDocument": {"uri": path_to_uri(&f)}}}),
            );
        }
    }
}

/// Keep the server's view of the files current.
pub fn poll_lsp(mut lsp: ResMut<LspDiagnostics>) {
    if lsp.enabled {
        lsp.bypass_change_detection().poll_changes();
    }
}

/// Start (or restart) diagnostics for the project's game crate.
pub fn start_for_project(world: &mut World) -> Result<(), String> {
    let project = world
        .get_resource::<super::RustProject>()
        .cloned()
        .ok_or("no Rust project")?;
    if !project.available {
        return Err("the project has no Cargo workspace".into());
    }
    let dirs = vec![project.game_crate.join("src")];
    world
        .resource_mut::<LspDiagnostics>()
        .start(&project.workspace, &dirs)
}

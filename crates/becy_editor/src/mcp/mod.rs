//! **Becy MCP** — the AI control and understanding layer for the editor.
//!
//! A Model Context Protocol server that lets AI clients (Claude Desktop,
//! Codex, any MCP client) *see, understand, edit, run, debug and verify*
//! Becy projects through the editor itself, rather than by generating code:
//!
//! ```text
//! AI client ──stdio──▶ `becy --mcp-bridge` ──HTTP (localhost, bearer token)──┐
//! AI client ──────────── Streamable HTTP (POST /mcp) ───────────────────────┤
//!                                                                            ▼
//!                   server thread ──channel──▶ [`pump`] (exclusive system, the editor World)
//!                                                   │
//!                         tools / resources ──▶ editor commands (history: undo, dirty, prefabs…)
//! ```
//!
//! Design rules (see `docs/mcp.md`):
//! * Every scene mutation is an editor command recorded in [`history`]:
//!   undoable, marks the scene dirty, respects prefab overrides and locked
//!   scenes, and is visible in the hierarchy/viewport immediately.
//! * Each mutating tool call is atomic (one undo step, rolled back on
//!   failure). Explicit transactions and batches group several calls.
//! * Tools are high-level and semantic (`inspect_entity`,
//!   `set_component_property`), never raw ECS internals.
//! * Errors are structured (`code`, `message`, `suggestion`, `details`).
//! * Permission levels (read / edit / dangerous), human confirmation for
//!   destructive operations, an audit log, localhost-only + token auth.

pub mod bridge;
pub mod capture;
pub mod protocol;
pub mod query;
pub mod reflect_json;
pub mod resources;
pub mod server;
pub mod tools;
pub mod ui;

use crate::history::{self, EditorHistory};
use crate::state::*;
use bevy::prelude::*;
use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use tools::{Category, Effects, Permission, ToolDef};

/// MCP protocol versions this server speaks (newest first).
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Default local port (the next free one is used if taken).
pub const DEFAULT_PORT: u16 = 47821;
const AUDIT_CAPACITY: usize = 500;
/// How long a dangerous operation waits for the user's decision.
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(180);

// =====================================================================
// Errors and results
// =====================================================================

/// A structured, actionable tool error.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolError {
    /// Stable machine-readable code (`ENTITY_NOT_FOUND`, `COMPONENT_NOT_FOUND`…).
    pub code: &'static str,
    pub message: String,
    pub suggestion: Option<String>,
    pub details: Value,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            suggestion: None,
            details: Value::Null,
        }
    }
    pub fn hint(mut self, s: impl Into<String>) -> Self {
        self.suggestion = Some(s.into());
        self
    }
    pub fn detail(mut self, key: &str, v: impl Into<Value>) -> Self {
        if !self.details.is_object() {
            self.details = json!({});
        }
        self.details[key] = v.into();
        self
    }
    pub fn to_json(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(s) = &self.suggestion {
            e["suggestion"] = json!(s);
        }
        if !self.details.is_null() {
            e["details"] = self.details.clone();
        }
        json!({ "ok": false, "error": e })
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }
}

impl From<String> for ToolError {
    fn from(s: String) -> Self {
        ToolError::new("OPERATION_FAILED", s)
    }
}

/// A PNG image returned to the client.
#[derive(Clone, Debug)]
pub struct ImageData {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A finished tool result.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub data: Value,
    pub images: Vec<ImageData>,
}

impl Reply {
    pub fn new(data: Value) -> Self {
        Self {
            data,
            images: Vec::new(),
        }
    }
}

/// Polled once per frame until it returns `Some`.
pub type Job = Box<dyn FnMut(&mut World) -> Option<Result<Reply, ToolError>> + Send + Sync>;

pub enum Outcome {
    Ready(Reply),
    /// Completes over later frames (screenshots, frame stepping, approvals).
    Pending(Job),
}

impl From<Value> for Outcome {
    fn from(v: Value) -> Self {
        Outcome::Ready(Reply::new(v))
    }
}

pub type ToolResult = Result<Outcome, ToolError>;

// =====================================================================
// Settings (Library/mcp/settings.ron)
// =====================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpSettings {
    /// Start the server when the editor opens this project.
    pub enabled: bool,
    pub port: u16,
    /// Require the bearer token (always on unless you know why not).
    pub require_auth: bool,
    /// Allow tools that create / modify / move / save.
    pub allow_edit: bool,
    /// Allow destructive or far-reaching tools (delete assets, apply to all
    /// prefab instances, builds…). Each still asks for confirmation.
    pub allow_dangerous: bool,
    /// Ask in the editor before every dangerous operation.
    pub confirm_dangerous: bool,
    /// Deleting more than this many objects in one call needs confirmation.
    pub bulk_delete_threshold: usize,
    /// Also write the audit log to `Library/mcp/audit.jsonl`.
    pub audit_to_file: bool,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            require_auth: true,
            allow_edit: true,
            allow_dangerous: false,
            confirm_dangerous: true,
            bulk_delete_threshold: 10,
            audit_to_file: true,
        }
    }
}

pub fn mcp_dir(project_root: &Path) -> PathBuf {
    project_root.join("Library").join("mcp")
}

/// What a running server publishes for the stdio bridge (`Library/mcp/endpoint.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EndpointInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub project: String,
}

impl EndpointInfo {
    pub fn path(project_root: &Path) -> PathBuf {
        mcp_dir(project_root).join("endpoint.json")
    }
    pub fn read(project_root: &Path) -> Option<Self> {
        serde_json::from_str(&std::fs::read_to_string(Self::path(project_root)).ok()?).ok()
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
}

/// The project's token (created once, kept in the git-ignored Library folder).
pub fn load_or_create_token(project_root: &Path) -> String {
    let path = mcp_dir(project_root).join("token");
    if let Ok(t) = std::fs::read_to_string(&path) {
        let t = t.trim().to_string();
        if t.len() >= 32 {
            return t;
        }
    }
    let token = format!(
        "becy_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let _ = std::fs::create_dir_all(mcp_dir(project_root));
    // Restricted before the secret goes in, not after.
    if std::fs::write(&path, "").is_ok() {
        restrict_permissions(&path);
        let _ = std::fs::write(&path, &token);
    }
    token
}

#[cfg(unix)]
pub(crate) fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
pub(crate) fn restrict_permissions(_path: &Path) {}

// =====================================================================
// State
// =====================================================================

/// One message from a transport. `reply` gets the JSON-RPC response
/// (`None` for notifications).
pub struct Inbound {
    pub message: Value,
    pub session: Option<String>,
    pub reply: Sender<Option<Value>>,
}

struct PendingCall {
    reply: Sender<Option<Value>>,
    id: Value,
    job: Job,
    audit: AuditDraft,
}

#[derive(Clone, Debug)]
struct AuditDraft {
    client: String,
    tool: String,
    target: String,
    started: Instant,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditEntry {
    /// Unix seconds.
    pub time: u64,
    pub client: String,
    pub tool: String,
    pub target: String,
    pub change: String,
    pub result: String,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServerStatus {
    Stopped,
    Running { port: u16 },
    Failed(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct ClientInfo {
    pub session: String,
    pub name: String,
    pub version: String,
    pub protocol: String,
    #[serde(skip)]
    pub last_seen: Option<Instant>,
    pub requests: u64,
}

/// A dangerous operation waiting for the user.
#[derive(Clone, Debug)]
pub struct Approval {
    pub id: u64,
    pub client: String,
    pub tool: String,
    pub summary: String,
    pub warnings: Vec<String>,
    pub created: Instant,
    /// `Some(true)` = allowed.
    pub decision: Option<bool>,
}

/// An open MCP transaction (one undo step when committed).
#[derive(Clone, Debug)]
pub struct McpTransaction {
    pub id: String,
    pub label: String,
    pub client: String,
    pub steps: Vec<String>,
    pub started: Instant,
    /// The document's dirty flag when the transaction began (restored on rollback).
    pub dirty_before: bool,
}

/// The AI's current task (`becy://task`), set by the client, plus what
/// happened while working on it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct TaskContext {
    pub task: String,
    pub status: String,
    pub relevant_scene: Option<String>,
    pub relevant_entities: Vec<String>,
    pub relevant_assets: Vec<String>,
    pub notes: Vec<String>,
    pub changes: VecDeque<String>,
    pub errors: VecDeque<String>,
    pub screenshots: VecDeque<Value>,
    pub validation: Option<Value>,
    pub result: Option<String>,
}

/// A runtime watch on one property.
#[derive(Clone, Debug)]
pub struct Watch {
    pub id: u32,
    pub entity: Entity,
    pub entity_label: String,
    pub component: std::any::TypeId,
    pub component_name: String,
    pub path: String,
    pub every_frames: u32,
    pub samples: VecDeque<(u64, f64, Value)>,
    pub last: Option<Value>,
    pub dropped: u64,
}

/// Everything the MCP layer keeps between requests.
#[derive(Resource)]
pub struct McpState {
    pub settings: McpSettings,
    pub status: ServerStatus,
    pub server: Option<server::ServerHandle>,
    pub token: String,
    inbox_tx: Sender<Inbound>,
    inbox_rx: Receiver<Inbound>,
    pending: Vec<PendingCall>,
    pub clients: Vec<ClientInfo>,
    pub audit: VecDeque<AuditEntry>,
    pub approvals: Vec<Approval>,
    next_approval: u64,
    pub transaction: Option<McpTransaction>,
    pub task: TaskContext,
    pub watches: Vec<Watch>,
    pub next_watch: u32,
    pub frame: u64,
    /// UI: the MCP window is open.
    pub ui_open: bool,
    /// UI: the result of "Test Connection".
    pub test_result: Arc<Mutex<Option<String>>>,
    pub project_root: PathBuf,
    /// When the last request arrived (frame pacing keeps full rate after it).
    pub last_activity: Option<Instant>,
}

impl McpState {
    /// A client sent a request within `grace`, or a call is still running.
    pub fn recently_active(&self, grace: std::time::Duration) -> bool {
        !self.pending.is_empty() || self.last_activity.is_some_and(|t| t.elapsed() < grace)
    }

    pub fn new(project_root: PathBuf) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self {
            settings: McpSettings::default(),
            status: ServerStatus::Stopped,
            server: None,
            token: String::new(),
            inbox_tx: tx,
            inbox_rx: rx,
            pending: Vec::new(),
            clients: Vec::new(),
            audit: VecDeque::new(),
            approvals: Vec::new(),
            next_approval: 1,
            transaction: None,
            task: TaskContext::default(),
            watches: Vec::new(),
            next_watch: 1,
            frame: 0,
            ui_open: false,
            test_result: Arc::new(Mutex::new(None)),
            project_root,
            last_activity: None,
        }
    }
    /// A sender into the editor (transports and tests use it).
    pub fn sender(&self) -> Sender<Inbound> {
        self.inbox_tx.clone()
    }
    pub fn pending_calls(&self) -> usize {
        self.pending.len()
    }
    pub fn settings_path(&self) -> PathBuf {
        mcp_dir(&self.project_root).join("settings.ron")
    }
    pub fn save_settings(&self) -> Result<(), String> {
        let _ = std::fs::create_dir_all(mcp_dir(&self.project_root));
        let text = ron::ser::to_string_pretty(&self.settings, Default::default())
            .map_err(|e| e.to_string())?;
        becy_runtime::fsio::write_atomic(self.settings_path(), text).map_err(|e| e.to_string())
    }
    pub fn client_name(&self, session: Option<&str>) -> String {
        let s = session.unwrap_or("local");
        self.clients
            .iter()
            .find(|c| c.session == s)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "mcp-client".into())
    }
    pub fn allows(&self, p: Permission) -> bool {
        match p {
            Permission::Read => true,
            Permission::Edit => self.settings.allow_edit,
            Permission::Dangerous => self.settings.allow_dangerous,
        }
    }
    /// Approve or deny a pending dangerous operation (the editor UI; tests).
    pub fn decide(&mut self, id: u64, allow: bool) {
        if let Some(a) = self.approvals.iter_mut().find(|a| a.id == id) {
            a.decision = Some(allow);
        }
    }
    pub fn push_task_change(&mut self, s: String) {
        if self.task.changes.len() >= 200 {
            self.task.changes.pop_front();
        }
        self.task.changes.push_back(s);
    }
}

// =====================================================================
// Plugin
// =====================================================================

pub(crate) fn register_core(app: &mut App) {
    let root = app
        .world()
        .resource::<EditorDocument>()
        .project_root
        .clone();
    let mut state = McpState::new(root.clone());
    if let Ok(text) = std::fs::read_to_string(state.settings_path()) {
        if let Ok(s) = ron::from_str::<McpSettings>(&text) {
            state.settings = s;
        }
    }
    app.insert_resource(state)
        .add_systems(Update, pump.after(becy_runtime::GameplaySet))
        .add_systems(Last, tools::runtime::sample_watches)
        .add_systems(PostStartup, autostart);
}

fn autostart(world: &mut World) {
    if world.resource::<McpState>().settings.enabled && std::env::var("BECY_MCP_DISABLE").is_err() {
        start_server(world);
    }
}

/// Start (or restart) the local server.
pub fn start_server(world: &mut World) {
    stop_server(world);
    let (root, port, require_auth) = {
        let s = world.resource::<McpState>();
        (
            s.project_root.clone(),
            s.settings.port,
            s.settings.require_auth,
        )
    };
    let token = load_or_create_token(&root);
    let sender = world.resource::<McpState>().sender();
    match server::start(port, token.clone(), require_auth, sender) {
        Ok(handle) => {
            let actual = handle.port;
            let info = EndpointInfo {
                port: actual,
                token: token.clone(),
                pid: std::process::id(),
                project: root.display().to_string(),
            };
            let path = EndpointInfo::path(&root);
            let _ = std::fs::create_dir_all(mcp_dir(&root));
            if becy_runtime::fsio::write_atomic(
                &path,
                serde_json::to_string_pretty(&info).unwrap_or_default(),
            )
            .is_ok()
            {
                restrict_permissions(&path);
            }
            let mut s = world.resource_mut::<McpState>();
            s.server = Some(handle);
            s.status = ServerStatus::Running { port: actual };
            s.token = token;
            world.resource::<ConsoleLog>().info(format!(
                "MCP server listening on http://127.0.0.1:{actual}/mcp"
            ));
        }
        Err(e) => {
            world.resource_mut::<McpState>().status = ServerStatus::Failed(e.clone());
            world
                .resource::<ConsoleLog>()
                .error(format!("MCP server could not start: {e}"));
        }
    }
}

pub fn stop_server(world: &mut World) {
    let mut s = world.resource_mut::<McpState>();
    let Some(handle) = s.server.take() else {
        return;
    };
    handle.stop();
    s.status = ServerStatus::Stopped;
    s.clients.clear();
    let root = s.project_root.clone();
    // Only remove the endpoint file if it is ours.
    if EndpointInfo::read(&root).is_some_and(|i| i.pid == std::process::id()) {
        let _ = std::fs::remove_file(EndpointInfo::path(&root));
    }
    world.resource::<ConsoleLog>().info("MCP server stopped");
}

impl Drop for McpState {
    fn drop(&mut self) {
        if let Some(h) = self.server.take() {
            h.stop();
            if EndpointInfo::read(&self.project_root).is_some_and(|i| i.pid == std::process::id()) {
                let _ = std::fs::remove_file(EndpointInfo::path(&self.project_root));
            }
        }
    }
}

// =====================================================================
// The pump: requests are executed on the main thread, inside the World
// =====================================================================

/// Drain the inbox, run requests, poll pending (multi-frame) calls.
pub fn pump(world: &mut World) {
    let rx = {
        let mut s = world.resource_mut::<McpState>();
        s.frame += 1;
        s.inbox_rx.clone()
    };
    for _ in 0..64 {
        let Ok(msg) = rx.try_recv() else { break };
        world.resource_mut::<McpState>().last_activity = Some(Instant::now());
        match protocol::handle(world, &msg.message, msg.session.as_deref()) {
            protocol::Handled::Reply(r) => {
                let _ = msg.reply.send(r);
            }
            protocol::Handled::Pending {
                id,
                job,
                tool,
                target,
            } => {
                let client = world
                    .resource::<McpState>()
                    .client_name(msg.session.as_deref());
                let call = PendingCall {
                    reply: msg.reply,
                    id,
                    job,
                    audit: AuditDraft {
                        client,
                        tool,
                        target,
                        started: Instant::now(),
                    },
                };
                world.resource_mut::<McpState>().pending.push(call);
            }
        }
    }
    let mut pending = std::mem::take(&mut world.resource_mut::<McpState>().pending);
    pending.retain_mut(|call| {
        let Some(result) = (call.job)(world) else {
            return true;
        };
        let ok = result.is_ok();
        let change = match &result {
            Ok(r) => r
                .data
                .get("summary")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            Err(e) => format!("{}: {}", e.code, e.message),
        };
        record_audit(world, &call.audit, &change, ok);
        let _ = call
            .reply
            .send(Some(protocol::tool_result_message(&call.id, result)));
        false
    });
    world.resource_mut::<McpState>().pending.extend(pending);
    // Decided or expired approvals are dropped once their call has seen them.
    let mut s = world.resource_mut::<McpState>();
    s.approvals
        .retain(|a| a.created.elapsed() < APPROVAL_TIMEOUT + Duration::from_secs(5));
}

/// Run one JSON-RPC message synchronously and return the response once it
/// is ready (`frames` bounds how many frames to wait). For tests and tools.
pub fn request_blocking(app: &mut App, message: Value, frames: usize) -> Option<Value> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let sender = app.world().resource::<McpState>().sender();
    sender
        .send(Inbound {
            message,
            session: None,
            reply: tx,
        })
        .ok()?;
    for _ in 0..frames {
        app.update();
        if let Ok(r) = rx.try_recv() {
            return r;
        }
    }
    None
}

// =====================================================================
// Tool execution: permissions, confirmation, atomicity, audit
// =====================================================================

/// Context of one tool call.
pub struct CallCx {
    pub client: String,
    /// Inside `preview_operations`: nothing is kept.
    pub dry_run: bool,
}

/// Run a tool by name with full policy (used by `tools/call`).
pub fn call_tool(world: &mut World, name: &str, args: &Value, client: &str) -> ToolResult {
    let Some(tool) = tools::find(name) else {
        let names: Vec<&str> = tools::all().iter().map(|t| t.name).collect();
        let near = names
            .iter()
            .filter_map(|n| crate::commands::fuzzy_score(name, n).map(|s| (s, *n)))
            .max_by_key(|(s, _)| *s)
            .map(|(_, n)| n);
        let mut e = ToolError::new("UNKNOWN_TOOL", format!("No tool named '{name}'"));
        if let Some(n) = near {
            e = e.hint(format!(
                "Did you mean '{n}'? Call tools/list for the catalog."
            ));
        }
        return Err(e);
    };
    if !args.is_object() && !args.is_null() {
        return Err(ToolError::invalid("arguments must be a JSON object"));
    }
    let empty = json!({});
    let args = if args.is_null() { &empty } else { args };
    {
        let s = world.resource::<McpState>();
        if !s.allows(tool.permission) {
            return Err(ToolError::new("PERMISSION_DENIED", format!("'{}' needs the {} permission, which is turned off for MCP clients in this project", tool.name, tool.permission.label()))
                .hint("Ask the user to enable it in Becy: Settings (gear) ▸ MCP / AI Integration ▸ Permissions.")
                .detail("required", tool.permission.label()));
        }
    }
    // Destructive operations: ask the human first.
    let risk = tools::assess_risk(world, tool, args)?;
    let needs_approval = risk.is_some() && world.resource::<McpState>().settings.confirm_dangerous;
    if let (Some(risk), true) = (risk.clone(), needs_approval) {
        let id = {
            let mut s = world.resource_mut::<McpState>();
            let id = s.next_approval;
            s.next_approval += 1;
            s.approvals.push(Approval {
                id,
                client: client.to_string(),
                tool: tool.name.to_string(),
                summary: risk.summary.clone(),
                warnings: risk.warnings.clone(),
                created: Instant::now(),
                decision: None,
            });
            s.ui_open = true;
            id
        };
        world.resource::<ConsoleLog>().warn(format!(
            "MCP: {client} asks to {} — approve or deny in the MCP window",
            risk.summary
        ));
        let tool_name = tool.name;
        let args = args.clone();
        let client = client.to_string();
        let mut done = false;
        let job: Job = Box::new(move |world: &mut World| {
            if done {
                return None;
            }
            let decision = {
                let s = world.resource::<McpState>();
                match s.approvals.iter().find(|a| a.id == id) {
                    Some(a) if a.created.elapsed() > APPROVAL_TIMEOUT => Some(None),
                    Some(a) => a.decision.map(Some),
                    None => Some(None),
                }
            };
            let decision = decision?;
            done = true;
            world
                .resource_mut::<McpState>()
                .approvals
                .retain(|a| a.id != id);
            match decision {
                Some(true) => {
                    let tool = tools::find(tool_name).expect("tool exists");
                    // (The pump records the audit entry when this job completes.)
                    let mut cx = CallCx { client: client.clone(), dry_run: false };
                    Some(match run_atomic(world, tool, &args, &mut cx) {
                        Ok(Outcome::Ready(r)) => {
                            let s = r.data.get("summary").and_then(|s| s.as_str()).unwrap_or("").to_string();
                            world.resource_mut::<McpState>().push_task_change(format!("{}: {s} (approved by the user)", tool.name));
                            Ok(r)
                        }
                        Ok(Outcome::Pending(_)) => Err(ToolError::new("INTERNAL", "confirmed operations must complete immediately")),
                        Err(e) => Err(e),
                    })
                }
                Some(false) => Some(Err(ToolError::new("USER_DENIED", format!("The user declined: {}", risk.summary)).hint("Do not retry the same operation; ask the user what they want instead."))),
                None => Some(Err(ToolError::new("CONFIRMATION_TIMEOUT", "Nobody approved the operation in Becy in time").hint("Tell the user that Becy is waiting for approval in Settings ▸ MCP / AI Integration, then retry."))),
            }
        });
        return Ok(Outcome::Pending(job));
    }
    execute_policy(world, tool, args, client)
}

/// Execute with atomicity (mutating tools) and audit.
fn execute_policy(
    world: &mut World,
    tool: &'static ToolDef,
    args: &Value,
    client: &str,
) -> ToolResult {
    let started = Instant::now();
    let target = tools::target_label(args);
    let mut cx = CallCx {
        client: client.to_string(),
        dry_run: false,
    };
    let result = run_atomic(world, tool, args, &mut cx);
    if let Ok(Outcome::Ready(r)) = &result {
        let change = r
            .data
            .get("summary")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        if tool.effects.modifies_scene() {
            world
                .resource_mut::<McpState>()
                .push_task_change(format!("{}: {}", tool.name, change));
        }
        record_audit(
            world,
            &AuditDraft {
                client: client.into(),
                tool: tool.name.into(),
                target,
                started,
            },
            &change,
            true,
        );
    } else if let Err(e) = &result {
        {
            let mut s = world.resource_mut::<McpState>();
            if s.task.errors.len() >= 50 {
                s.task.errors.pop_front();
            }
            s.task
                .errors
                .push_back(format!("{}: {} {}", tool.name, e.code, e.message));
        }
        record_audit(
            world,
            &AuditDraft {
                client: client.into(),
                tool: tool.name.into(),
                target,
                started,
            },
            &format!("{}: {}", e.code, e.message),
            false,
        );
    }
    result
}

/// Run a tool. Mutating tools run inside a history transaction: on error
/// everything the call did is undone, on success it is one undo step (or a
/// step of the open MCP transaction). The reply gets a `changes` list.
pub fn run_atomic(
    world: &mut World,
    tool: &'static ToolDef,
    args: &Value,
    cx: &mut CallCx,
) -> ToolResult {
    if !tool.effects.modifies_scene() {
        return (tool.handler)(world, args, cx);
    }
    let editing = crate::ops::is_editing(world);
    let in_tx = world.resource::<McpState>().transaction.is_some();
    if in_tx {
        check_transaction(world)?;
    }
    if !editing {
        // Play mode: changes apply to the running game only (restored on Stop).
        let r = (tool.handler)(world, args, cx);
        return r.map(|o| match o {
            Outcome::Ready(mut r) => {
                if r.data.is_object() {
                    r.data["runtime_only"] = json!(true);
                    r.data["note"] = json!("Play mode is running: this change affects the running game only and is discarded on Stop. Stop first to edit the scene.");
                }
                Outcome::Ready(r)
            }
            p => p,
        });
    }
    if in_tx {
        // Step-level atomicity inside the open transaction.
        let start = world
            .resource::<EditorHistory>()
            .open
            .as_ref()
            .map(|t| t.commands.len())
            .unwrap_or(0);
        let r = (tool.handler)(world, args, cx);
        let changes = commands_since(world, start);
        match r {
            Ok(Outcome::Ready(mut reply)) => {
                attach_changes(&mut reply, changes);
                if let Some(t) = world.resource_mut::<McpState>().transaction.as_mut() {
                    t.steps.push(tool.name.to_string());
                }
                Ok(Outcome::Ready(reply))
            }
            Ok(Outcome::Pending(_)) => Err(ToolError::new(
                "INTERNAL",
                "scene-editing tools must complete immediately",
            )),
            Err(e) => {
                undo_commands_since(world, start);
                Err(e.detail("rolled_back", true))
            }
        }
    } else {
        // Close any user gesture first so it stays its own undo step.
        history::commit(world);
        let dirty_before = world.resource::<EditorDocument>().dirty;
        history::hold(world, format!("AI: {}", tool.title()));
        let r = (tool.handler)(world, args, cx);
        let changes = commands_since(world, 0);
        match r {
            Ok(Outcome::Ready(mut reply)) => {
                // Name the undo step after what happened.
                if let (Some(open), Some(s)) = (
                    world.resource_mut::<EditorHistory>().open.as_mut(),
                    reply.data.get("summary").and_then(|s| s.as_str()),
                ) {
                    open.label = format!("AI: {s}");
                }
                let empty = changes.is_empty();
                history::release(world);
                if empty {
                    world.resource_mut::<EditorDocument>().dirty = dirty_before;
                } else {
                    reply.data["undoable"] = json!(true);
                }
                attach_changes(&mut reply, changes);
                Ok(Outcome::Ready(reply))
            }
            Ok(Outcome::Pending(_)) => {
                history::cancel(world);
                Err(ToolError::new(
                    "INTERNAL",
                    "scene-editing tools must complete immediately",
                ))
            }
            Err(e) => {
                history::cancel(world);
                world.resource_mut::<EditorDocument>().dirty = dirty_before;
                Err(e.detail("rolled_back", true))
            }
        }
    }
}

fn attach_changes(reply: &mut Reply, changes: Vec<Value>) {
    if !reply.data.is_object() {
        reply.data = json!({ "result": reply.data.take() });
    }
    reply.data["ok"] = json!(true);
    if reply.data.get("changes").is_none() {
        reply.data["changes"] = Value::Array(changes);
    }
}

/// The open MCP transaction must still be the history's open transaction.
fn check_transaction(world: &mut World) -> Result<(), ToolError> {
    let open = world.resource::<EditorHistory>().open.is_some();
    let held = world.resource::<EditorHistory>().hold > 0;
    if !open || !held {
        world.resource_mut::<McpState>().transaction = None;
        return Err(ToolError::new("TRANSACTION_LOST", "The open MCP transaction was closed by the editor (scene opened, Play started or history cleared)")
            .hint("Inspect the scene to see what was kept, then begin a new transaction."));
    }
    Ok(())
}

/// Describe the commands recorded in the open transaction from index `start`.
pub fn commands_since(world: &World, start: usize) -> Vec<Value> {
    let h = world.resource::<EditorHistory>();
    let Some(open) = &h.open else {
        return Vec::new();
    };
    open.commands
        .iter()
        .skip(start)
        .map(|c| describe_command(world, c.as_ref()))
        .collect()
}

fn undo_commands_since(world: &mut World, start: usize) {
    let cmds = {
        let mut h = world.resource_mut::<EditorHistory>();
        match h.open.as_mut() {
            Some(open) if open.commands.len() > start => open.commands.split_off(start),
            _ => return,
        }
    };
    for mut c in cmds.into_iter().rev() {
        if let Err(e) = c.undo(world) {
            world
                .resource::<ConsoleLog>()
                .error(format!("MCP rollback of {} failed: {e}", c.label()));
        }
    }
}

/// A command as a change record.
pub fn describe_command(world: &World, c: &dyn history::EditorCommand) -> Value {
    use crate::history::*;
    let any = c.as_any();
    let label = |id: becy_runtime::EditorId| query::id_label(world, id);
    if let Some(s) = any.downcast_ref::<SetComponent>() {
        let comp = query::type_short_name(world, s.type_id);
        let op = match (&s.before, &s.after) {
            (None, Some(_)) => "component_added",
            (Some(_), None) => "component_removed",
            _ => "component_modified",
        };
        return json!({ "op": op, "entity": label(s.target), "component": comp });
    }
    if let Some(s) = any.downcast_ref::<SpawnObjects>() {
        return json!({ "op": "entities_created", "label": s.label, "entities": s.roots.iter().map(|(id, _)| label(*id)).collect::<Vec<_>>() });
    }
    if let Some(s) = any.downcast_ref::<DespawnObjects>() {
        return json!({ "op": "entities_deleted", "entities": s.roots.iter().map(|(id, _)| json!(id.uuid().to_string())).collect::<Vec<_>>() });
    }
    if let Some(s) = any.downcast_ref::<Reparent>() {
        return json!({ "op": "reparented", "entity": label(s.child), "new_parent": s.new_parent.map(label) });
    }
    if let Some(s) = any.downcast_ref::<crate::prefabs::ReplaceSubtree>() {
        return json!({ "op": "subtree_replaced", "label": s.label, "entity": label(s.root) });
    }
    json!({ "op": "edit", "label": c.label() })
}

fn record_audit(world: &mut World, draft: &AuditDraft, change: &str, ok: bool) {
    let entry = AuditEntry {
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        client: draft.client.clone(),
        tool: draft.tool.clone(),
        target: draft.target.clone(),
        change: change.chars().take(300).collect(),
        result: if ok { "success".into() } else { "error".into() },
        duration_ms: draft.started.elapsed().as_millis() as u64,
    };
    let mut s = world.resource_mut::<McpState>();
    if s.settings.audit_to_file && s.server.is_some() {
        let path = mcp_dir(&s.project_root).join("audit.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            use std::io::Write;
            let _ = writeln!(f, "{}", serde_json::to_string(&entry).unwrap_or_default());
        }
    }
    if s.audit.len() >= AUDIT_CAPACITY {
        s.audit.pop_front();
    }
    s.audit.push_back(entry);
}

// =====================================================================
// Small helpers shared by tools
// =====================================================================

/// Standard base64 (RFC 4648) for image content.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}

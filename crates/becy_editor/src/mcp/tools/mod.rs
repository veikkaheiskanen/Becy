//! The MCP tool catalog: high-level, semantic editor operations grouped by
//! category. Each [`ToolDef`] documents purpose, inputs, side effects, undo
//! behaviour and examples; the JSON schema and the description clients see
//! are generated from it.

pub mod assets;
pub mod code;
pub mod diagnose;
pub mod entity;
pub mod runtime;
pub mod scene;
pub mod viewport;
pub mod workflow;

use super::{CallCx, ToolError, ToolResult};
use bevy::prelude::*;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Project,
    Scene,
    Entity,
    Component,
    Asset,
    Prefab,
    Viewport,
    Runtime,
    Debug,
    Profiling,
    Build,
    Code,
    Workflow,
}

impl Category {
    pub const ALL: [Category; 13] = [
        Category::Project,
        Category::Scene,
        Category::Entity,
        Category::Component,
        Category::Asset,
        Category::Prefab,
        Category::Viewport,
        Category::Runtime,
        Category::Debug,
        Category::Profiling,
        Category::Build,
        Category::Code,
        Category::Workflow,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Category::Project => "PROJECT",
            Category::Scene => "SCENE",
            Category::Entity => "ENTITY",
            Category::Component => "COMPONENT",
            Category::Asset => "ASSET",
            Category::Prefab => "PREFAB",
            Category::Viewport => "VIEWPORT",
            Category::Runtime => "RUNTIME",
            Category::Debug => "DEBUG",
            Category::Profiling => "PROFILING",
            Category::Build => "BUILD",
            Category::Code => "CODE",
            Category::Workflow => "WORKFLOW",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Permission {
    /// Inspect, search, screenshot, profile, debug.
    Read,
    /// Create, modify, move, configure, save.
    Edit,
    /// Delete assets, apply to all instances, overwrite, build, package.
    Dangerous,
}

impl Permission {
    pub fn label(self) -> &'static str {
        match self {
            Permission::Read => "read",
            Permission::Edit => "edit",
            Permission::Dangerous => "dangerous",
        }
    }
}

/// What a tool does to the world, for clients and for the policy layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effects {
    /// Reads only.
    ReadOnly,
    /// Editor view state (selection, camera, debug overlays): not saved, not undoable.
    EditorView,
    /// Scene data through editor commands: undoable, atomic, marks the scene
    /// dirty, not saved until `save_scene`. Allowed in transactions/batches.
    SceneEdit,
    /// Starts/stops/steps the game runtime; runtime state only.
    Runtime,
    /// Writes files on disk (save, create assets, apply prefabs).
    WritesFiles,
    /// Runs a background process (cargo, builds).
    Process,
}

impl Effects {
    pub fn modifies_scene(self) -> bool {
        self == Effects::SceneEdit
    }
    pub fn describe(self) -> &'static str {
        match self {
            Effects::ReadOnly => "Read-only.",
            Effects::EditorView => "Changes editor view state only (not saved, not undoable).",
            Effects::SceneEdit => {
                "Edits the scene through editor commands: atomic, ONE undo step (Ctrl+Z in Becy), marks the scene dirty, NOT saved until save_scene. In Play mode it affects the running game only."
            }
            Effects::Runtime => {
                "Controls the game runtime; runtime state only (the scene is restored on Stop)."
            }
            Effects::WritesFiles => {
                "Writes files on disk (not undoable through the editor history)."
            }
            Effects::Process => "Runs a background process; poll for the result.",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Ty {
    Str,
    Num,
    Int,
    Bool,
    Vec3,
    Obj,
    Any,
    Enum(&'static [&'static str]),
    StrList,
    ObjList,
}

#[derive(Clone, Copy, Debug)]
pub struct Param {
    pub name: &'static str,
    pub ty: Ty,
    pub required: bool,
    pub desc: &'static str,
}

pub const fn req(name: &'static str, ty: Ty, desc: &'static str) -> Param {
    Param {
        name,
        ty,
        required: true,
        desc,
    }
}
pub const fn opt(name: &'static str, ty: Ty, desc: &'static str) -> Param {
    Param {
        name,
        ty,
        required: false,
        desc,
    }
}

pub type Handler = fn(&mut World, &Value, &mut CallCx) -> ToolResult;
pub type RiskFn = fn(&mut World, &Value) -> Result<Option<Risk>, ToolError>;

/// Why an operation needs the user's confirmation.
#[derive(Clone, Debug)]
pub struct Risk {
    pub summary: String,
    pub warnings: Vec<String>,
}

pub struct ToolDef {
    pub name: &'static str,
    pub category: Category,
    pub permission: Permission,
    pub effects: Effects,
    pub purpose: &'static str,
    pub params: &'static [Param],
    pub returns: &'static str,
    pub example: &'static str,
    pub handler: Handler,
    /// Optional risk assessment (bulk deletes, prefab sources…). Tools with
    /// the Dangerous permission always need confirmation.
    pub risk: Option<RiskFn>,
}

impl ToolDef {
    pub fn title(&self) -> String {
        self.name.replace('_', " ")
    }
    /// The description clients see.
    pub fn description(&self) -> String {
        let mut d = format!(
            "[{}] {}\nReturns: {}\nEffects: {}",
            self.category.label(),
            self.purpose,
            self.returns,
            self.effects.describe()
        );
        if self.permission != Permission::Read {
            d.push_str(&format!(" Permission: {}.", self.permission.label()));
        }
        if self.permission == Permission::Dangerous {
            d.push_str(" The user must approve it in Becy.");
        }
        if !self.example.is_empty() {
            d.push_str(&format!("\nExample: {}", self.example));
        }
        d
    }
    pub fn input_schema(&self) -> Value {
        let mut props = Map::new();
        let mut required = Vec::new();
        for p in self.params {
            let mut s = match p.ty {
                Ty::Str => json!({ "type": "string" }),
                Ty::Num => json!({ "type": "number" }),
                Ty::Int => json!({ "type": "integer" }),
                Ty::Bool => json!({ "type": "boolean" }),
                Ty::Vec3 => {
                    json!({ "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 })
                }
                Ty::Obj => json!({ "type": "object" }),
                Ty::Any => json!({}),
                Ty::Enum(vs) => json!({ "type": "string", "enum": vs }),
                Ty::StrList => json!({ "type": "array", "items": { "type": "string" } }),
                Ty::ObjList => json!({ "type": "array", "items": { "type": "object" } }),
            };
            s["description"] = json!(p.desc);
            props.insert(p.name.to_string(), s);
            if p.required {
                required.push(json!(p.name));
            }
        }
        json!({ "type": "object", "properties": props, "required": required })
    }
    pub fn annotations(&self) -> Value {
        json!({
            "title": self.title(),
            "readOnlyHint": matches!(self.effects, Effects::ReadOnly),
            "destructiveHint": self.permission == Permission::Dangerous,
            "idempotentHint": matches!(self.effects, Effects::ReadOnly | Effects::EditorView),
            "openWorldHint": false,
        })
    }
}

static TOOLS: OnceLock<Vec<ToolDef>> = OnceLock::new();

/// Every tool.
pub fn all() -> &'static [ToolDef] {
    TOOLS.get_or_init(|| {
        let mut v = Vec::new();
        v.extend(scene::tools());
        v.extend(entity::tools());
        v.extend(assets::tools());
        v.extend(viewport::tools());
        v.extend(runtime::tools());
        v.extend(diagnose::tools());
        v.extend(workflow::tools());
        v.extend(code::tools());
        v
    })
}

pub fn find(name: &str) -> Option<&'static ToolDef> {
    all().iter().find(|t| t.name == name)
}

pub fn assess_risk(
    world: &mut World,
    tool: &ToolDef,
    args: &Value,
) -> Result<Option<Risk>, ToolError> {
    let mut risk = match tool.risk {
        Some(f) => f(world, args)?,
        None => None,
    };
    if risk.is_none() && tool.permission == Permission::Dangerous {
        risk = Some(Risk {
            summary: format!("{} {}", tool.title(), target_label(args))
                .trim()
                .to_string(),
            warnings: Vec::new(),
        });
    }
    Ok(risk)
}

/// A short label of what the call targets (for the audit log).
pub fn target_label(args: &Value) -> String {
    for k in [
        "entity", "entities", "asset", "path", "scene", "name", "query", "problem", "tool", "label",
    ] {
        if let Some(v) = args.get(k) {
            return match v {
                Value::String(s) => s.clone(),
                Value::Array(a) => format!("{} items", a.len()),
                other => other.to_string(),
            }
            .chars()
            .take(80)
            .collect();
        }
    }
    String::new()
}

// ---------------------------------------------------------------- argument helpers

pub fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

pub fn rs<'a>(a: &'a Value, k: &str) -> Result<&'a str, ToolError> {
    s(a, k).ok_or_else(|| ToolError::invalid(format!("'{k}' is required (string)")))
}

pub fn b(a: &Value, k: &str, default: bool) -> bool {
    a.get(k).and_then(|v| v.as_bool()).unwrap_or(default)
}

pub fn f(a: &Value, k: &str) -> Option<f32> {
    a.get(k).and_then(|v| v.as_f64()).map(|x| x as f32)
}

pub fn u(a: &Value, k: &str, default: usize) -> usize {
    a.get(k)
        .and_then(|v| v.as_u64())
        .map(|x| x as usize)
        .unwrap_or(default)
}

pub fn v3(a: &Value, k: &str) -> Result<Option<Vec3>, ToolError> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => super::reflect_json::parse_vec3(v)
            .map(Some)
            .ok_or_else(|| ToolError::invalid(format!("'{k}' must be [x, y, z]"))),
    }
}

/// A list of entity references: a string or an array of strings.
pub fn entity_list(world: &mut World, a: &Value, k: &str) -> Result<Vec<Entity>, ToolError> {
    let refs: Vec<String> = match a.get(k) {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(v)) => v
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        _ => {
            return Err(ToolError::invalid(format!(
                "'{k}' is required (an entity id/name or a list of them)"
            )));
        }
    };
    if refs.is_empty() {
        return Err(ToolError::invalid(format!("'{k}' is empty")));
    }
    refs.iter()
        .map(|r| super::query::resolve(world, r))
        .collect()
}

/// Pagination: (offset, limit) with sane bounds.
pub fn page(a: &Value, default_limit: usize) -> (usize, usize) {
    (
        u(a, "offset", 0),
        u(a, "limit", default_limit).clamp(1, 500),
    )
}

pub fn ok(summary: impl Into<String>, mut data: Value) -> ToolResult {
    if !data.is_object() {
        data = json!({ "result": data });
    }
    data["ok"] = json!(true);
    data["summary"] = json!(summary.into());
    Ok(data.into())
}

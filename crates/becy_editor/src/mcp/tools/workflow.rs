//! WORKFLOW tools: transactions, atomic batches, dry runs, the AI task
//! context, and high-level composite authoring (gameplay objects, camera
//! setup, placing/scattering content, snapping to the ground). Composites
//! are built from the same primitives the AI could call one by one.

use super::*;
use crate::history::{self, SetComponent};
use crate::mcp::{self, CallCx, McpState, McpTransaction, Outcome, query, resources};
use crate::state::*;
use becy_runtime::EditorId;
use bevy::ecs::system::SystemState;
use bevy::picking::mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings};
use std::time::Instant;

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "begin_transaction",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Start grouping scene edits: every following scene-editing call joins one transaction that becomes ONE undo step on commit_transaction, or is fully undone by rollback_transaction. A failing call inside it is rolled back on its own (the rest stays). Use for multi-step builds (create enemy + mesh + collider + health + transform + material).",
            params: const {
                &[req(
                    "label",
                    Ty::Str,
                    "what the transaction does (the undo step's name)",
                )]
            },
            returns: "{ transaction_id }",
            example: "{\"label\": \"Create enemy\"}",
            handler: begin,
            risk: None,
        },
        ToolDef {
            name: "commit_transaction",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Finish the open transaction as one undo step.",
            params: const { &[] },
            returns: "{ steps, changes }",
            example: "{}",
            handler: commit,
            risk: None,
        },
        ToolDef {
            name: "rollback_transaction",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Undo everything done in the open transaction (no half-applied state).",
            params: const { &[] },
            returns: "{ rolled_back }",
            example: "{}",
            handler: rollback,
            risk: None,
        },
        ToolDef {
            name: "apply_operations",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Run several scene-editing tool calls atomically: all succeed (one undo step) or nothing changes. Later operations can reference ids created by earlier ones with \"$alias\" (give the earlier op an \"as\": \"alias\").",
            params: const {
                &[
                    req(
                        "operations",
                        Ty::ObjList,
                        "[{ \"tool\": \"create_entity\", \"args\": {...}, \"as\": \"enemy\" }, { \"tool\": \"add_component\", \"args\": { \"entity\": \"$enemy\", … } }]",
                    ),
                    opt("label", Ty::Str, "undo step name"),
                ]
            },
            returns: "{ results, changes } or the failing operation's error",
            example: "{\"label\": \"Add enemy\", \"operations\": [{\"tool\": \"create_entity\", \"as\": \"e\", \"args\": {\"preset\": \"capsule\", \"name\": \"Enemy\"}}, {\"tool\": \"add_component\", \"args\": {\"entity\": \"$e\", \"component\": \"NavAgent\"}}]}",
            handler: apply_ops,
            risk: None,
        },
        ToolDef {
            name: "preview_operations",
            category: Category::Workflow,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Dry run: execute scene-editing operations, report exactly what they would change (entities created/modified/deleted, components added/removed, prefab overrides, other scenes touched, files that would change) and potential problems, then roll everything back. Nothing is kept.",
            params: const {
                &[req(
                    "operations",
                    Ty::ObjList,
                    "same format as apply_operations",
                )]
            },
            returns: "{ would_succeed, changes, entities_modified, potential_problems, validation }",
            example: "{\"operations\": [{\"tool\": \"delete_entities\", \"args\": {\"entities\": [\"Bridge\"]}}]}",
            handler: preview_ops,
            risk: None,
        },
        ToolDef {
            name: "set_task",
            category: Category::Workflow,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Record what you are working on (shown in Becy's MCP panel and becy://task): task, status, relevant scene/entities/assets, notes, final result. Changes, errors and screenshots are added automatically. Keep it short; no personal data.",
            params: const {
                &[
                    opt("task", Ty::Str, "the current task"),
                    opt(
                        "status",
                        Ty::Enum(&["investigating", "editing", "verifying", "done", "blocked"]),
                        "status",
                    ),
                    opt("relevant_scene", Ty::Str, "scene"),
                    opt("relevant_entities", Ty::StrList, "entities"),
                    opt("relevant_assets", Ty::StrList, "assets"),
                    opt("note", Ty::Str, "append a note"),
                    opt("result", Ty::Str, "final result summary"),
                    opt("reset", Ty::Bool, "start a fresh task context"),
                ]
            },
            returns: "the task context",
            example: "{\"task\": \"Fix enemy navigation\", \"status\": \"investigating\", \"relevant_entities\": [\"Enemy_03\", \"Player\"]}",
            handler: set_task,
            risk: None,
        },
        ToolDef {
            name: "create_gameplay_entity",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Create a ready-to-play object from Becy's built-in gameplay components (no code): player (capsule, character controller, collider, Player tag), enemy (capsule, collider, nav agent, AI controller chasing 'Player'), interactable, pickup, spawn_point, trigger. Extra components/values can be added. Inspect the result and adjust with set_component_property.",
            params: const {
                &[
                    req(
                        "role",
                        Ty::Enum(&[
                            "player",
                            "enemy",
                            "interactable",
                            "pickup",
                            "spawn_point",
                            "trigger",
                        ]),
                        "what to create",
                    ),
                    opt("name", Ty::Str, "name"),
                    opt("position", Ty::Vec3, "position"),
                    opt("parent", Ty::Str, "parent"),
                    opt(
                        "components",
                        Ty::Obj,
                        "extra components / value overrides { Type: {fields} }",
                    ),
                    opt("tags", Ty::StrList, "tags (replace the role's default)"),
                ]
            },
            returns: "{ id, entity }",
            example: "{\"role\": \"enemy\", \"name\": \"Enemy_04\", \"position\": [6, 0, -3]}",
            handler: gameplay_entity,
            risk: None,
        },
        ToolDef {
            name: "setup_camera",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Place the game camera relative to a target (behind it, above it, at its side, or an isometric angle) and aim it at the target. Uses the existing GameCamera (or the one given), creating one only if none exists.",
            params: const {
                &[
                    req("target", Ty::Str, "entity to frame"),
                    opt(
                        "mode",
                        Ty::Enum(&["behind", "above", "side", "isometric", "front"]),
                        "default behind",
                    ),
                    opt("distance", Ty::Num, "metres (default 6)"),
                    opt("height", Ty::Num, "metres above the target (default 2.5)"),
                    opt(
                        "camera",
                        Ty::Str,
                        "which camera (default: the first GameCamera)",
                    ),
                    opt(
                        "parent_to_target",
                        Ty::Bool,
                        "make the camera a child of the target so it follows it (default false)",
                    ),
                ]
            },
            returns: "{ camera, transform }",
            example: "{\"target\": \"Player\", \"mode\": \"behind\", \"distance\": 5}",
            handler: setup_camera,
            risk: None,
        },
        ToolDef {
            name: "place_objects",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Level dressing in one undo step: place copies of a prefab/model asset, a preset, a Create-menu template or an existing object at given positions or scattered around a point/object (deterministic seed, minimum spacing), optionally snapped to the ground with random yaw. Use existing assets (search_assets first); keep counts modest and verify with a screenshot.",
            params: const {
                &[
                    opt("asset", Ty::Str, "prefab/model path"),
                    opt("preset", Ty::Str, "preset (cube, point_light…)"),
                    opt("template", Ty::Str, "Create-menu path"),
                    opt("copy_of", Ty::Str, "duplicate this entity"),
                    opt("positions", Ty::ObjList, "explicit positions [[x,y,z], …]"),
                    opt(
                        "scatter",
                        Ty::Obj,
                        "{ \"around\": entity | \"center\": [x,y,z], \"radius\": 10, \"count\": 8, \"min_spacing\": 2, \"seed\": 1 }",
                    ),
                    opt(
                        "snap_to_ground",
                        Ty::Bool,
                        "drop each onto the surface below (default true for scatter)",
                    ),
                    opt("random_yaw", Ty::Bool, "random rotation around Y"),
                    opt("scale_range", Ty::Any, "[min, max] uniform random scale"),
                    opt("name_prefix", Ty::Str, "names: prefix_1, prefix_2…"),
                    opt("parent", Ty::Str, "parent for all (e.g. a 'Props' group)"),
                    opt(
                        "components",
                        Ty::Obj,
                        "components for each (presets/templates)",
                    ),
                    opt("tags", Ty::StrList, "tags for each (presets/templates)"),
                ]
            },
            returns: "{ created: [summary] }",
            example: "{\"preset\": \"empty\", \"name_prefix\": \"EnemySpawn\", \"components\": {\"SpawnPoint\": null}, \"scatter\": {\"around\": \"Village\", \"radius\": 30, \"count\": 20, \"min_spacing\": 4}}",
            handler: place_objects,
            risk: Some(place_risk),
        },
        ToolDef {
            name: "snap_to_ground",
            category: Category::Workflow,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Move objects straight down/up so their bottom rests on the surface below (mesh raycast, falling back to bounds). Fixes floating or sunken props.",
            params: const {
                &[
                    req("entities", Ty::StrList, "objects"),
                    opt("offset", Ty::Num, "gap to leave (default 0)"),
                ]
            },
            returns: "{ moved: [{ name, from_y, to_y, surface }] }",
            example: "{\"entities\": [\"Rock_01\", \"Rock_02\"]}",
            handler: snap,
            risk: None,
        },
    ]
}

// =====================================================================
// Transactions
// =====================================================================

pub fn begin_tx(world: &mut World, label: &str, client: &str) -> Result<String, ToolError> {
    if world.resource::<McpState>().transaction.is_some() {
        return Err(
            ToolError::new("TRANSACTION_OPEN", "A transaction is already open")
                .hint("commit_transaction or rollback_transaction first."),
        );
    }
    if !crate::ops::is_editing(world) {
        return Err(ToolError::new(
            "PLAY_MODE",
            "Transactions are for scene editing: stop Play mode first",
        ));
    }
    history::commit(world);
    let dirty_before = world.resource::<EditorDocument>().dirty;
    if !history::hold(world, format!("AI: {label}")) {
        return Err(ToolError::new(
            "HISTORY_BUSY",
            "The editor has an open edit (a drag in progress?)",
        )
        .hint("Try again in a moment."));
    }
    let id = format!("tx-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    world.resource_mut::<McpState>().transaction = Some(McpTransaction {
        id: id.clone(),
        label: label.to_string(),
        client: client.to_string(),
        steps: Vec::new(),
        started: Instant::now(),
        dirty_before,
    });
    Ok(id)
}

pub fn commit_tx(world: &mut World) -> Result<(McpTransaction, Vec<Value>), ToolError> {
    let tx = world
        .resource_mut::<McpState>()
        .transaction
        .take()
        .ok_or_else(|| ToolError::new("NO_TRANSACTION", "No transaction is open"))?;
    let h = world.resource::<history::EditorHistory>();
    if h.open.is_none() || h.hold == 0 {
        return Err(ToolError::new(
            "TRANSACTION_LOST",
            "The transaction was closed by the editor (scene opened, history cleared)",
        ));
    }
    let changes = mcp::commands_since(world, 0);
    history::release(world);
    if changes.is_empty() {
        world.resource_mut::<EditorDocument>().dirty = tx.dirty_before;
    }
    Ok((tx, changes))
}

pub fn rollback_tx(world: &mut World) -> Result<(McpTransaction, usize), ToolError> {
    let tx = world
        .resource_mut::<McpState>()
        .transaction
        .take()
        .ok_or_else(|| ToolError::new("NO_TRANSACTION", "No transaction is open"))?;
    let n = world
        .resource::<history::EditorHistory>()
        .open
        .as_ref()
        .map(|t| t.commands.len())
        .unwrap_or(0);
    if world.resource::<history::EditorHistory>().hold > 0 {
        history::cancel(world);
    }
    world.resource_mut::<EditorDocument>().dirty = tx.dirty_before;
    Ok((tx, n))
}

fn begin(world: &mut World, a: &Value, cx: &mut CallCx) -> ToolResult {
    let label = s(a, "label").unwrap_or("AI edit");
    let id = begin_tx(world, label, &cx.client)?;
    Ok(json!({ "ok": true, "transaction_id": id, "summary": format!("transaction '{label}' open") }).into())
}

fn commit(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let (tx, changes) = commit_tx(world)?;
    ok(
        format!("committed '{}' ({} steps)", tx.label, tx.steps.len()),
        json!({ "transaction_id": tx.id, "steps": tx.steps, "changes": changes, "undoable": !changes.is_empty() }),
    )
}

fn rollback(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let (tx, n) = rollback_tx(world)?;
    ok(
        format!("rolled back '{}' ({n} commands undone)", tx.label),
        json!({ "transaction_id": tx.id, "rolled_back": n }),
    )
}

// =====================================================================
// Batches and dry runs
// =====================================================================

fn substitute(v: &Value, aliases: &std::collections::HashMap<String, String>) -> Value {
    match v {
        Value::String(s) if s.starts_with('$') => aliases
            .get(&s[1..])
            .map(|id| json!(id))
            .unwrap_or_else(|| v.clone()),
        Value::Array(a) => Value::Array(a.iter().map(|x| substitute(x, aliases)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), substitute(x, aliases)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Run the operations inside the open transaction. Returns per-op results;
/// stops at the first failure.
fn run_ops(
    world: &mut World,
    ops: &[Value],
    cx: &mut CallCx,
) -> Result<Vec<Value>, (usize, ToolError, Vec<Value>)> {
    let mut aliases = std::collections::HashMap::new();
    let mut results = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let name = op.get("tool").and_then(|t| t.as_str()).unwrap_or("");
        let Some(tool) = super::find(name) else {
            return Err((
                i,
                ToolError::new("UNKNOWN_TOOL", format!("operation {i}: no tool '{name}'")),
                results,
            ));
        };
        let allowed = matches!(tool.effects, Effects::SceneEdit | Effects::ReadOnly)
            && tool.permission != Permission::Dangerous;
        if !allowed {
            return Err((
                i,
                ToolError::new(
                    "NOT_BATCHABLE",
                    format!(
                        "operation {i}: '{name}' cannot run in a batch ({})",
                        tool.effects.describe()
                    ),
                )
                .hint("Batches take scene-editing and read-only tools; run others separately."),
                results,
            ));
        }
        if !world.resource::<McpState>().allows(tool.permission) {
            return Err((
                i,
                ToolError::new(
                    "PERMISSION_DENIED",
                    format!(
                        "operation {i}: '{name}' needs the {} permission",
                        tool.permission.label()
                    ),
                ),
                results,
            ));
        }
        let args = substitute(op.get("args").unwrap_or(&json!({})), &aliases);
        match mcp::run_atomic(world, tool, &args, cx) {
            Ok(Outcome::Ready(r)) => {
                if let (Some(alias), Some(id)) = (
                    op.get("as").and_then(|x| x.as_str()),
                    r.data.get("id").and_then(|x| x.as_str()),
                ) {
                    aliases.insert(alias.to_string(), id.to_string());
                }
                let mut d = r.data;
                if let Some(m) = d.as_object_mut() {
                    m.remove("changes");
                }
                results.push(json!({ "tool": name, "result": d }));
            }
            Ok(Outcome::Pending(_)) => {
                return Err((
                    i,
                    ToolError::new(
                        "NOT_BATCHABLE",
                        format!("operation {i}: '{name}' completes over several frames"),
                    ),
                    results,
                ));
            }
            Err(e) => return Err((i, e, results)),
        }
    }
    Ok(results)
}

fn ops_arg(a: &Value) -> Result<Vec<Value>, ToolError> {
    let ops = a
        .get("operations")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ToolError::invalid("'operations' must be a list of { tool, args }"))?;
    if ops.is_empty() || ops.len() > 200 {
        return Err(ToolError::invalid("1–200 operations"));
    }
    Ok(ops.clone())
}

fn apply_ops(world: &mut World, a: &Value, cx: &mut CallCx) -> ToolResult {
    let ops = ops_arg(a)?;
    let nested = world.resource::<McpState>().transaction.is_some();
    let label = s(a, "label").unwrap_or("AI batch").to_string();
    if nested {
        // Inside the caller's transaction: the batch is still atomic.
        let start = world
            .resource::<history::EditorHistory>()
            .open
            .as_ref()
            .map(|t| t.commands.len())
            .unwrap_or(0);
        return match run_ops(world, &ops, cx) {
            Ok(results) => ok(format!("{} operations applied (in transaction)", results.len()), json!({ "results": results, "changes": mcp::commands_since(world, start) })),
            Err((i, e, _)) => Err(e.detail("failed_operation", i).hint("The operations before it were kept in the open transaction; rollback_transaction undoes them.")),
        };
    }
    begin_tx(world, &label, &cx.client)?;
    match run_ops(world, &ops, cx) {
        Ok(results) => {
            let (_, changes) = commit_tx(world)?;
            ok(
                format!(
                    "{label}: {} operations applied as one undo step",
                    results.len()
                ),
                json!({ "results": results, "changes": changes, "undoable": true }),
            )
        }
        Err((i, e, done)) => {
            rollback_tx(world)?;
            Err(e
                .detail("failed_operation", i)
                .detail("rolled_back_operations", done.len())
                .detail("rolled_back", true))
        }
    }
}

fn preview_ops(world: &mut World, a: &Value, cx: &mut CallCx) -> ToolResult {
    let ops = ops_arg(a)?;
    if world.resource::<McpState>().transaction.is_some() {
        return Err(
            ToolError::new("TRANSACTION_OPEN", "Preview needs no open transaction")
                .hint("commit or roll back first."),
        );
    }
    let selection = world.resource::<Selection>().ids().to_vec();
    begin_tx(world, "preview", &cx.client)?;
    cx.dry_run = true;
    let run = run_ops(world, &ops, cx);
    cx.dry_run = false;
    let changes = mcp::commands_since(world, 0);
    // Facts while the changes are applied.
    let primary = world
        .get_resource::<crate::multiscene::OpenScenes>()
        .map(|o| o.primary());
    let mut touched: Vec<Entity> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    for c in &changes {
        if let Some(id) = c
            .get("entity")
            .and_then(|e| e.get("id"))
            .and_then(|x| x.as_str())
        {
            if let Ok(e) = query::resolve(world, id) {
                touched.push(e);
            }
        }
    }
    touched.dedup();
    for &e in &touched {
        if world.get::<becy_runtime::prefab::PrefabLink>(e).is_some() {
            problems.push(format!("'{}' is part of a prefab instance: this becomes an instance override (the prefab file is unchanged).", query::name_of(world, e)));
        }
        if let (Some(p), Some(h)) = (primary, crate::multiscene::scene_of(world, e)) {
            if p != h {
                problems.push(format!(
                    "'{}' belongs to another open scene ({}).",
                    query::name_of(world, e),
                    query::scene_name(world, e).unwrap_or_default()
                ));
            }
        }
    }
    let results = match &run {
        Ok(r) => r.clone(),
        Err((_, _, r)) => r.clone(),
    };
    for r in &results {
        if let Some(w) = r["result"]["warnings"].as_array() {
            problems.extend(w.iter().filter_map(|x| x.as_str().map(str::to_string)));
        }
    }
    let validation = if touched.is_empty() {
        Value::Null
    } else {
        super::diagnose::validate(world, Some(touched.clone()), 20)
    };
    // Roll back and restore the editor state exactly.
    rollback_tx(world)?;
    world.resource_mut::<Selection>().set_many(selection);
    let count = |op: &str| changes.iter().filter(|c| c["op"] == op).count();
    let mut out = json!({
        "would_succeed": run.is_ok(),
        "changes": changes,
        "summary_counts": {
            "entities_created": changes.iter().filter(|c| c["op"] == "entities_created").map(|c| c["entities"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>(),
            "entities_deleted": changes.iter().filter(|c| c["op"] == "entities_deleted").map(|c| c["entities"].as_array().map(|a| a.len()).unwrap_or(0)).sum::<usize>(),
            "components_added": count("component_added"),
            "components_removed": count("component_removed"),
            "components_modified": count("component_modified"),
        },
        "entities_modified": touched.iter().map(|e| query::name_of(world, *e)).collect::<Vec<_>>(),
        "files_changed": [],
        "assets_modified": [],
        "potential_problems": problems,
        "validation_after": validation,
        "results": results,
        "note": "Nothing was kept: the scene, selection and dirty state are exactly as before. Use apply_operations to do it for real.",
    });
    if let Err((i, e, _)) = run {
        out["failed_operation"] = json!(i);
        out["error"] = e.to_json()["error"].clone();
    }
    out["summary"] = json!("dry run");
    Ok(out.into())
}

// =====================================================================
// Task context
// =====================================================================

fn set_task(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    {
        let mut st = world.resource_mut::<McpState>();
        if b(a, "reset", false) {
            st.task = Default::default();
        }
        let t = &mut st.task;
        if let Some(x) = s(a, "task") {
            t.task = x.chars().take(300).collect();
        }
        if let Some(x) = s(a, "status") {
            t.status = x.to_string();
        }
        if let Some(x) = s(a, "relevant_scene") {
            t.relevant_scene = Some(x.to_string());
        }
        let list = |k: &str| {
            a.get(k).and_then(|v| v.as_array()).map(|v| {
                v.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .take(30)
                    .collect::<Vec<_>>()
            })
        };
        if let Some(v) = list("relevant_entities") {
            t.relevant_entities = v;
        }
        if let Some(v) = list("relevant_assets") {
            t.relevant_assets = v;
        }
        if let Some(n) = s(a, "note") {
            if t.notes.len() >= 30 {
                t.notes.remove(0);
            }
            t.notes.push(n.chars().take(300).collect());
        }
        if let Some(r) = s(a, "result") {
            t.result = Some(r.chars().take(500).collect());
        }
    }
    Ok(resources::task(world).into())
}

// =====================================================================
// Composites
// =====================================================================

fn merge_components(base: Value, extra: Option<&Value>) -> Value {
    let mut base = base;
    if let Some(Value::Object(m)) = extra {
        for (k, v) in m {
            base[k] = v.clone();
        }
    }
    base
}

fn gameplay_entity(world: &mut World, a: &Value, cx: &mut CallCx) -> ToolResult {
    let role = rs(a, "role")?;
    let (preset, name, comps, tags): (&str, &str, Value, Vec<&str>) = match role {
        "player" => (
            "capsule",
            "Player",
            json!({ "CharacterBody": { "player_input": true }, "PhysicsCollider": { "shape": { "Capsule": { "radius": 0.5, "length": 1.0 } } } }),
            vec!["Player"],
        ),
        "enemy" => (
            "capsule",
            "Enemy",
            json!({ "PhysicsCollider": { "shape": { "Capsule": { "radius": 0.5, "length": 1.0 } } }, "NavAgent": null, "AiController": { "target_tag": "Player" } }),
            vec!["Enemy"],
        ),
        "interactable" => (
            "cube",
            "Interactable",
            json!({ "Interactable": null, "PhysicsCollider": null }),
            vec!["Interactable"],
        ),
        "pickup" => (
            "sphere",
            "Pickup",
            json!({ "Pickup": null, "PhysicsCollider": { "sensor": true } }),
            vec!["Pickup"],
        ),
        "spawn_point" => (
            "empty",
            "Spawn Point",
            json!({ "SpawnPoint": null }),
            vec!["SpawnPoint"],
        ),
        "trigger" => (
            "empty",
            "Trigger",
            json!({ "TriggerVolume": null }),
            vec!["Trigger"],
        ),
        other => return Err(ToolError::invalid(format!("unknown role '{other}'"))),
    };
    let mut args = json!({
        "preset": preset,
        "name": s(a, "name").unwrap_or(name),
        "components": merge_components(comps, a.get("components")),
        "tags": a.get("tags").cloned().unwrap_or(json!(tags)),
    });
    for k in ["position", "parent"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    let tool = super::find("create_entity").unwrap();
    let mut out = match (tool.handler)(world, &args, cx)? {
        Outcome::Ready(r) => r,
        Outcome::Pending(_) => unreachable!(),
    };
    out.data["role"] = json!(role);
    out.data["next"] = json!(match role {
        "enemy" =>
            "Make sure the player has the 'Player' tag and the level has a NavMeshSurface (validate_scene checks both). Tune AiController/NavAgent with set_component_property.",
        "player" => "Point the camera at it with setup_camera.",
        _ => "Inspect and tune with inspect_entity / set_component_property.",
    });
    Ok(Outcome::Ready(out))
}

fn setup_camera(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let target = query::resolve(world, rs(a, "target")?)?;
    let cam = match s(a, "camera") {
        Some(c) => query::resolve_editable(world, c)?.0,
        None => {
            let found = world
                .query_filtered::<Entity, With<becy_runtime::GameCamera>>()
                .iter(world)
                .find(|e| world.get::<EditorId>(*e).is_some());
            match found {
                Some(e) => e,
                None => {
                    let e = crate::ops::spawn_preset_raw(world, crate::ops::Preset::Camera, None);
                    world.entity_mut(e).insert(Name::new("Main Camera"));
                    let cmd = history::SpawnObjects::capture(world, "Create Main Camera", &[e]);
                    history::record(world, cmd);
                    e
                }
            }
        }
    };
    let cam_id = *world.get::<EditorId>(cam).unwrap();
    let tgt = world
        .get::<GlobalTransform>(target)
        .copied()
        .unwrap_or_default();
    let center = query::subtree_bounds(world, target)
        .map(|(lo, hi)| (lo + hi) / 2.0)
        .unwrap_or(tgt.translation());
    let fwd = {
        let f = tgt.forward().as_vec3();
        let flat = Vec3::new(f.x, 0.0, f.z);
        if flat.length_squared() > 1e-4 {
            flat.normalize()
        } else {
            Vec3::NEG_Z
        }
    };
    let right = fwd.cross(Vec3::Y).normalize_or_zero();
    let d = f(a, "distance").unwrap_or(6.0);
    let h = f(a, "height").unwrap_or(2.5);
    let pos = match s(a, "mode").unwrap_or("behind") {
        "above" => center + Vec3::Y * d.max(h) + fwd * -0.01,
        "side" => center + right * d + Vec3::Y * h,
        "front" => center + fwd * d + Vec3::Y * h,
        "isometric" => center + (-fwd + right).normalize() * d + Vec3::Y * d * 0.8,
        _ => center - fwd * d + Vec3::Y * h,
    };
    let world_t = Transform::from_translation(pos).looking_at(center, Vec3::Y);
    let parent_to_target = b(a, "parent_to_target", false);
    if parent_to_target {
        if let Some(tid) = world.get::<EditorId>(target).copied() {
            if world.get::<ChildOf>(cam).map(|c| c.parent()) != Some(target) {
                history::execute(world, history::Reparent::new(cam_id, Some(tid)))?;
            }
        }
    }
    let parent_gt = world
        .get::<ChildOf>(cam)
        .and_then(|p| world.get::<GlobalTransform>(p.parent()).copied())
        .unwrap_or_default();
    // GlobalTransform of a just-reparented object updates next frame: use the target's when parented to it.
    let parent_gt = if parent_to_target { tgt } else { parent_gt };
    let pt = parent_gt.compute_transform();
    let local = Transform {
        translation: parent_gt
            .affine()
            .inverse()
            .transform_point3(world_t.translation),
        rotation: pt.rotation.inverse() * world_t.rotation,
        scale: world
            .get::<Transform>(cam)
            .map(|t| t.scale)
            .unwrap_or(Vec3::ONE),
    };
    let cmd = SetComponent::typed(world, cam_id, local)?;
    history::execute(world, cmd)?;
    ok(
        format!(
            "camera '{}' placed {} '{}'",
            query::name_of(world, cam),
            s(a, "mode").unwrap_or("behind"),
            query::name_of(world, target)
        ),
        json!({ "camera": query::summary(world, cam), "world_position": query::vec3(pos), "looking_at": query::vec3(center) }),
    )
}

/// Deterministic pseudo-random numbers (xorshift).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn place_risk(world: &mut World, a: &Value) -> Result<Option<Risk>, ToolError> {
    let n = a
        .get("positions")
        .and_then(|p| p.as_array())
        .map(|p| p.len())
        .unwrap_or_else(|| {
            a.get("scatter")
                .and_then(|s| s.get("count"))
                .and_then(|c| c.as_u64())
                .unwrap_or(0) as usize
        });
    let _ = world;
    Ok((n > 100).then(|| Risk {
        summary: format!("place {n} objects"),
        warnings: vec!["Large placement (undoable as one step).".into()],
    }))
}

fn place_objects(world: &mut World, a: &Value, cx: &mut CallCx) -> ToolResult {
    let mut positions: Vec<Vec3> = Vec::new();
    if let Some(list) = a.get("positions").and_then(|p| p.as_array()) {
        for p in list {
            positions.push(
                crate::mcp::reflect_json::parse_vec3(p)
                    .ok_or_else(|| ToolError::invalid("positions must be [[x,y,z], …]"))?,
            );
        }
    }
    let scatter = a.get("scatter").filter(|s| s.is_object());
    if let Some(sc) = scatter {
        let center = match sc.get("around").and_then(|v| v.as_str()) {
            Some(r) => {
                let e = query::resolve(world, r)?;
                query::subtree_bounds(world, e)
                    .map(|(lo, hi)| (lo + hi) / 2.0)
                    .unwrap_or_default()
            }
            None => sc
                .get("center")
                .and_then(crate::mcp::reflect_json::parse_vec3)
                .ok_or_else(|| ToolError::invalid("scatter needs 'around' (entity) or 'center'"))?,
        };
        let radius = f(sc, "radius").unwrap_or(10.0).max(0.1);
        let count = u(sc, "count", 8).clamp(1, 500);
        let spacing = f(sc, "min_spacing").unwrap_or(0.0);
        let mut rng = Rng(sc
            .get("seed")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            | 1);
        let mut tries = 0;
        while positions.len() < count && tries < count * 200 {
            tries += 1;
            let ang = rng.next() * std::f32::consts::TAU;
            let r = radius * rng.next().sqrt();
            let p = center + Vec3::new(ang.cos() * r, 0.0, ang.sin() * r);
            if positions.iter().all(|q| q.xz().distance(p.xz()) >= spacing) {
                positions.push(p);
            }
        }
    }
    if positions.is_empty() {
        return Err(ToolError::invalid("give 'positions' or 'scatter'"));
    }
    if positions.len() > 500 {
        return Err(ToolError::invalid("at most 500 objects per call"));
    }
    let snap_ground = b(a, "snap_to_ground", scatter.is_some());
    let random_yaw = b(a, "random_yaw", false);
    let scale_range = a
        .get("scale_range")
        .and_then(|v| v.as_array())
        .and_then(|r| Some((r.first()?.as_f64()? as f32, r.get(1)?.as_f64()? as f32)));
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let prefix = s(a, "name_prefix");
    let mut created = Vec::new();
    for (i, p) in positions.iter().enumerate() {
        let mut args = json!({ "position": [p.x, p.y, p.z], "select": false });
        if let Some(parent) = a.get("parent") {
            args["parent"] = parent.clone();
        }
        if let Some(n) = prefix {
            args["name"] = json!(format!("{n}_{}", i + 1));
        }
        let mut rot = None;
        if random_yaw {
            rot = Some(json!({ "euler_deg": [0.0, rng.next() * 360.0, 0.0] }));
        }
        let tool_name = if a.get("asset").is_some() {
            args["asset"] = a["asset"].clone();
            "instantiate_prefab"
        } else if let Some(c) = s(a, "copy_of") {
            args = json!({ "entities": [c] });
            "duplicate_entities"
        } else {
            if let Some(t) = a.get("template") {
                args["template"] = t.clone();
            } else {
                args["preset"] = a.get("preset").cloned().unwrap_or(json!("empty"));
            }
            for k in ["components", "tags"] {
                if let Some(v) = a.get(k) {
                    args[k] = v.clone();
                }
            }
            "create_entity"
        };
        if let Some(r) = &rot {
            if tool_name != "duplicate_entities" {
                args["rotation"] = r.clone();
            }
        }
        let tool = super::find(tool_name).unwrap();
        let reply = match (tool.handler)(world, &args, cx)? {
            Outcome::Ready(r) => r,
            Outcome::Pending(_) => unreachable!(),
        };
        let id = reply
            .data
            .get("id")
            .and_then(|x| x.as_str())
            .map(str::to_string)
            .or_else(|| reply.data["created"][0]["id"].as_str().map(str::to_string))
            .ok_or_else(|| ToolError::new("CREATE_FAILED", "no object was created"))?;
        let e = query::resolve(world, &id)?;
        let eid = *world.get::<EditorId>(e).unwrap();
        // Copies: put them at the position (world space) with the yaw.
        if tool_name == "duplicate_entities" || scale_range.is_some() {
            let parent_gt = world
                .get::<ChildOf>(e)
                .and_then(|pp| world.get::<GlobalTransform>(pp.parent()).copied())
                .unwrap_or_default();
            let mut t = world.get::<Transform>(e).copied().unwrap_or_default();
            if tool_name == "duplicate_entities" {
                t.translation = parent_gt.affine().inverse().transform_point3(*p);
                if let Some(r) = &rot {
                    t.rotation = crate::mcp::reflect_json::parse_quat(r).unwrap_or_default();
                }
                if let Some(n) = prefix {
                    let cmd = SetComponent::typed(world, eid, Name::new(format!("{n}_{}", i + 1)))?;
                    history::execute(world, cmd)?;
                }
            }
            if let Some((lo, hi)) = scale_range {
                t.scale = Vec3::splat(lo + (hi - lo) * rng.next());
            }
            let cmd = SetComponent::typed(world, eid, t)?;
            history::execute(world, cmd)?;
        }
        created.push(e);
    }
    let mut snapped = Value::Null;
    if snap_ground {
        // Transforms must propagate before measuring bounds.
        propagate(world);
        snapped = snap_entities(world, &created, 0.0)?;
    }
    let ids = created
        .iter()
        .filter_map(|e| world.get::<EditorId>(*e).copied())
        .collect();
    world.resource_mut::<Selection>().set_many(ids);
    ok(
        format!("placed {} object(s)", created.len()),
        json!({ "created": created.iter().map(|e| query::summary(world, *e)).collect::<Vec<_>>(), "snapped": snapped }),
    )
}

/// Recompute GlobalTransforms now (so bounds reflect edits made this frame).
fn propagate(world: &mut World) {
    let mut state = SystemState::<(
        Query<(Entity, &Transform, Option<&ChildOf>)>,
        Query<&mut GlobalTransform>,
    )>::new(world);
    let Ok((q, mut g)) = state.get_mut(world) else {
        return;
    };
    let items: Vec<(Entity, Transform, Option<Entity>)> = q
        .iter()
        .map(|(e, t, p)| (e, *t, p.map(|p| p.parent())))
        .collect();
    let map: std::collections::HashMap<Entity, (Transform, Option<Entity>)> =
        items.iter().map(|(e, t, p)| (*e, (*t, *p))).collect();
    fn global(
        e: Entity,
        map: &std::collections::HashMap<Entity, (Transform, Option<Entity>)>,
        depth: usize,
    ) -> GlobalTransform {
        let Some((t, p)) = map.get(&e) else {
            return GlobalTransform::IDENTITY;
        };
        match p {
            Some(p) if depth < 64 => global(*p, map, depth + 1).mul_transform(*t),
            _ => GlobalTransform::from(*t),
        }
    }
    for (e, _, _) in &items {
        if let Ok(mut gt) = g.get_mut(*e) {
            *gt = global(*e, &map, 0);
        }
    }
}

fn ground_below(world: &mut World, e: Entity, lo: Vec3, hi: Vec3) -> Option<(f32, String)> {
    let mut own = Vec::new();
    crate::ops::descendants(world, e, &mut own);
    let center = (lo + hi) / 2.0;
    // Mesh raycast from above the object, ignoring it.
    let mut hit = None;
    {
        let mut state = SystemState::<MeshRayCast>::new(world);
        if let Ok(mut rc) = state.get_mut(world) {
            let filter = |x: Entity| !own.contains(&x);
            let settings = MeshRayCastSettings::default().with_filter(&filter);
            let origin = Vec3::new(center.x, hi.y + 0.5, center.z);
            if let Some((x, h)) = rc
                .cast_ray(Ray3d::new(origin, Dir3::NEG_Y), &settings)
                .first()
            {
                hit = Some((h.point.y, *x));
            }
        }
    }
    if let Some((y, x)) = hit {
        let mut cur = x;
        while world.get::<EditorId>(cur).is_none() {
            match world.get::<ChildOf>(cur) {
                Some(p) => cur = p.parent(),
                None => break,
            }
        }
        return Some((y, query::name_of(world, cur)));
    }
    // Fallback: the highest object top under the footprint centre.
    let all = query::scene_entities(world, false);
    let mut best: Option<(f32, Entity)> = None;
    for x in all {
        if own.contains(&x) {
            continue;
        }
        let Some((xl, xh)) = query::world_bounds(world, x) else {
            continue;
        };
        if xl == xh
            || xl.x > center.x
            || xh.x < center.x
            || xl.z > center.z
            || xh.z < center.z
            || xh.y > hi.y + 0.5
        {
            continue;
        }
        if best.is_none_or(|b| xh.y > b.0) {
            best = Some((xh.y, x));
        }
    }
    best.map(|(y, x)| (y, query::name_of(world, x)))
}

fn snap_entities(world: &mut World, entities: &[Entity], offset: f32) -> Result<Value, ToolError> {
    let mut moved = Vec::new();
    for &e in entities {
        let r = query::entity_id(world, e);
        let (e, id) = query::resolve_editable(world, &r)?;
        let Some((lo, hi)) = query::subtree_bounds(world, e) else {
            continue;
        };
        let Some((ground, surface)) = ground_below(world, e, lo, hi) else {
            moved.push(json!({ "name": query::name_of(world, e), "skipped": "no surface below" }));
            continue;
        };
        let dy = ground + offset - lo.y;
        if dy.abs() < 1e-4 {
            moved.push(json!({ "name": query::name_of(world, e), "already_on": surface }));
            continue;
        }
        let parent_gt = world
            .get::<ChildOf>(e)
            .and_then(|p| world.get::<GlobalTransform>(p.parent()).copied())
            .unwrap_or_default();
        let pt = parent_gt.compute_transform();
        let mut t = world.get::<Transform>(e).copied().unwrap_or_default();
        t.translation += pt.rotation.inverse() * Vec3::Y * dy / pt.scale.y.max(1e-6);
        let cmd = SetComponent::typed(world, id, t)?;
        history::execute(world, cmd)?;
        moved.push(json!({ "name": query::name_of(world, e), "from_bottom_y": query::round(lo.y), "to_bottom_y": query::round(lo.y + dy), "moved_by": query::round(dy), "surface": surface }));
    }
    Ok(json!(moved))
}

fn snap(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entities = entity_list(world, a, "entities")?;
    let moved = snap_entities(world, &entities, f(a, "offset").unwrap_or(0.0))?;
    let n = moved
        .as_array()
        .map(|m| m.iter().filter(|x| x.get("moved_by").is_some()).count())
        .unwrap_or(0);
    ok(
        format!("snapped {n} object(s) to the ground"),
        json!({ "moved": moved }),
    )
}

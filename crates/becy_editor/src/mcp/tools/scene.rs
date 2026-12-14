//! PROJECT and SCENE tools: orientation, scene inspection, documents,
//! scene-level settings, undo/redo and change history.

use super::*;
use crate::history::{EditorHistory, SetResource};
use crate::mcp::{McpState, query, reflect_json, resources};
use crate::state::*;
use becy_runtime::sync::LockExt as _;
use becy_runtime::{AudioMixer, PhysicsSettings, SceneEnvironment, SceneMetadata};

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "get_context",
            category: Category::Project,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "START HERE. One-call orientation: project, open scenes, active scene, selection, editor mode, play state, viewport camera, recent errors, unsaved state, recent changes and the current AI task. Same as resource becy://context.",
            params: const { &[] },
            returns: "context object",
            example: "{}",
            handler: |w, _, _| Ok(resources::context(w).into()),
            risk: None,
        },
        ToolDef {
            name: "get_capabilities",
            category: Category::Project,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "How Becy works: scene model, component catalog by category, asset kinds, prefab rules, runtime controls, debug layers, permissions and conventions. Read once per session (also resource becy://capabilities).",
            params: const { &[] },
            returns: "capabilities object",
            example: "{}",
            handler: |w, _, _| Ok(resources::capabilities(w).into()),
            risk: None,
        },
        ToolDef {
            name: "get_project_info",
            category: Category::Project,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Project name, Becy/Bevy versions, startup scene, scenes, asset counts by kind, build target, Rust crates and editor plugins.",
            params: const { &[] },
            returns: "project object",
            example: "{}",
            handler: |w, _, _| Ok(resources::project(w).into()),
            risk: None,
        },
        ToolDef {
            name: "inspect_scene",
            category: Category::Scene,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "The open scene's hierarchy (tree) or a filtered, paginated entity list. Use filters on large scenes instead of reading everything.",
            params: const {
                &[
                    opt(
                        "format",
                        Ty::Enum(&["tree", "list"]),
                        "tree (default without filters) or list",
                    ),
                    opt(
                        "name",
                        Ty::Str,
                        "name contains (case-insensitive); 'Enemy*' = starts with",
                    ),
                    opt(
                        "component",
                        Ty::Str,
                        "has this component type, e.g. PhysicsCollider",
                    ),
                    opt("tag", Ty::Str, "has this tag (Tags component)"),
                    opt(
                        "asset",
                        Ty::Str,
                        "uses an asset whose path contains this, e.g. weapon.glb",
                    ),
                    opt(
                        "prefab",
                        Ty::Str,
                        "is part of an instance of this prefab (path contains)",
                    ),
                    opt("under", Ty::Str, "only descendants of this entity"),
                    opt("depth", Ty::Int, "tree depth (default 3)"),
                    opt(
                        "include_runtime",
                        Ty::Bool,
                        "Play mode: include runtime-spawned entities",
                    ),
                    opt("offset", Ty::Int, "pagination offset"),
                    opt("limit", Ty::Int, "max entities (default 150)"),
                ]
            },
            returns: "{ scene, counts, hierarchy | entities, truncated, next_offset }",
            example: "{\"component\": \"PhysicsCollider\", \"format\": \"list\"}",
            handler: inspect_scene,
            risk: None,
        },
        ToolDef {
            name: "list_scenes",
            category: Category::Scene,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Scene files in the project, and which are open (multi-scene editing).",
            params: const { &[] },
            returns: "{ open, files }",
            example: "{}",
            handler: list_scenes,
            risk: None,
        },
        ToolDef {
            name: "open_scene",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Open a scene file in the editor (replaces the open scenes). Fails with UNSAVED_CHANGES unless saved or discard_unsaved is true (which asks the user).",
            params: const {
                &[
                    req(
                        "path",
                        Ty::Str,
                        "scene path relative to assets/, e.g. scenes/level01.scn.ron",
                    ),
                    opt(
                        "discard_unsaved",
                        Ty::Bool,
                        "discard unsaved changes (user confirms)",
                    ),
                ]
            },
            returns: "the new scene summary",
            example: "{\"path\": \"scenes/main.scn.ron\"}",
            handler: open_scene,
            risk: Some(discard_risk),
        },
        ToolDef {
            name: "new_scene",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Start a new untitled scene (ground, sun, camera, cube). Same unsaved-changes rule as open_scene.",
            params: const {
                &[opt(
                    "discard_unsaved",
                    Ty::Bool,
                    "discard unsaved changes (user confirms)",
                )]
            },
            returns: "the new scene summary",
            example: "{}",
            handler: new_scene,
            risk: Some(discard_risk),
        },
        ToolDef {
            name: "save_scene",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::WritesFiles,
            purpose: "Save the open scene(s) to disk (Edit mode only; prefab overrides are normalized). Verify with the returned 'dirty'.",
            params: const { &[] },
            returns: "{ saved, dirty }",
            example: "{}",
            handler: save_scene,
            risk: None,
        },
        ToolDef {
            name: "get_scene_settings",
            category: Category::Scene,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Scene-level settings: environment (sky, ambient, exposure, fog, bloom, atmosphere), physics (gravity, timestep), audio mixer, metadata.",
            params: const {
                &[opt(
                    "section",
                    Ty::Enum(&["environment", "physics", "audio", "metadata"]),
                    "one section (default: all)",
                )]
            },
            returns: "{ environment, physics, audio, metadata }",
            example: "{\"section\": \"environment\"}",
            handler: get_scene_settings,
            risk: None,
        },
        ToolDef {
            name: "set_scene_setting",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Change one scene-level setting (environment/physics/audio/metadata) by property path. Use for lighting mood, exposure, ambient light, fog, gravity.",
            params: const {
                &[
                    req(
                        "section",
                        Ty::Enum(&["environment", "physics", "audio", "metadata"]),
                        "which settings",
                    ),
                    req(
                        "path",
                        Ty::Str,
                        "property path, e.g. 'exposure' or 'ambient.brightness' (see get_scene_settings)",
                    ),
                    req(
                        "value",
                        Ty::Any,
                        "new value (numbers, [x,y,z], '#rrggbb', objects for partial updates)",
                    ),
                ]
            },
            returns: "{ before, after }",
            example: "{\"section\": \"environment\", \"path\": \"ambient_brightness\", \"value\": 400}",
            handler: set_scene_setting,
            risk: None,
        },
        ToolDef {
            name: "undo",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Undo the last editor step(s) (any author: user or AI). Not allowed inside a transaction (use rollback_transaction).",
            params: const { &[opt("steps", Ty::Int, "how many steps (default 1, max 20)")] },
            returns: "{ undone: [labels] }",
            example: "{}",
            handler: |w, a, _| undo_redo(w, a, true),
            risk: None,
        },
        ToolDef {
            name: "redo",
            category: Category::Scene,
            permission: Permission::Edit,
            effects: Effects::EditorView,
            purpose: "Redo undone step(s).",
            params: const { &[opt("steps", Ty::Int, "how many steps (default 1, max 20)")] },
            returns: "{ redone: [labels] }",
            example: "{}",
            handler: |w, a, _| undo_redo(w, a, false),
            risk: None,
        },
        ToolDef {
            name: "get_change_history",
            category: Category::Scene,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "What changed recently: the editor undo stack (user and AI steps, newest first), redo stack, recent MCP operations (audit) and editor log events (saves, imports). Use it to understand what happened right before a bug appeared.",
            params: const { &[opt("limit", Ty::Int, "entries per list (default 20)")] },
            returns: "{ undo, redo, ai_operations, editor_events }",
            example: "{}",
            handler: change_history,
            risk: None,
        },
    ]
}

// ---------------------------------------------------------------- inspect_scene

fn inspect_scene(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let filter = query::Filter::from_args(world, a)?;
    let runtime = b(a, "include_runtime", false);
    let (offset, limit) = page(a, 150);
    let all = query::scene_entities(world, runtime);
    let format = s(a, "format").unwrap_or(if filter.is_empty() { "tree" } else { "list" });
    let mut out = json!({
        "scene": resources::scene_brief(world),
        "counts": { "objects": all.len(), "roots": all.iter().filter(|e| world.get::<ChildOf>(**e).is_none()).count() },
    });
    if format == "tree" && filter.is_empty() {
        let depth = u(a, "depth", 3);
        let mut roots: Vec<Entity> = all
            .iter()
            .copied()
            .filter(|e| world.get::<ChildOf>(*e).is_none())
            .collect();
        roots.sort_by_key(|e| query::name_of(world, *e));
        let mut budget = limit;
        let total_roots = roots.len();
        let nodes: Vec<Value> = roots
            .into_iter()
            .skip(offset)
            .map_while(|r| (budget > 0).then(|| tree_node(world, r, depth, &mut budget)))
            .collect();
        let shown = nodes.len();
        out["hierarchy"] = Value::Array(nodes);
        if offset + shown < total_roots {
            out["truncated"] = json!(true);
            out["next_offset"] = json!(offset + shown);
            out["note"] =
                json!("More roots exist: call again with next_offset, or use filters / under.");
        }
    } else {
        let matching: Vec<Entity> = all
            .into_iter()
            .filter(|e| filter.matches(world, *e))
            .collect();
        let total = matching.len();
        out["matches"] = json!(total);
        out["entities"] = Value::Array(
            matching
                .iter()
                .skip(offset)
                .take(limit)
                .map(|e| query::summary(world, *e))
                .collect(),
        );
        if offset + limit < total {
            out["truncated"] = json!(true);
            out["next_offset"] = json!(offset + limit);
        }
    }
    Ok(out.into())
}

fn tree_node(world: &World, e: Entity, depth: usize, budget: &mut usize) -> Value {
    *budget = budget.saturating_sub(1);
    let comps: Vec<String> = query::components_of(world, e)
        .into_iter()
        .filter(|(_, s, _)| {
            !query::is_noise(s) && s != "Transform" && s != "Visibility" && s != "Name"
        })
        .map(|(_, s, _)| s)
        .collect();
    let mut n = json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e), "components": comps });
    if world
        .get::<becy_runtime::prefab::PrefabInstance>(e)
        .is_some()
    {
        n["prefab_instance"] = json!(true);
    }
    if let Some(children) = world.get::<Children>(e) {
        let kids: Vec<Entity> = children
            .iter()
            .filter(|c| world.get::<becy_runtime::SceneObject>(*c).is_some())
            .collect();
        if !kids.is_empty() {
            if depth == 0 || *budget == 0 {
                n["children_count"] = json!(kids.len());
            } else {
                let mut list = Vec::new();
                for c in &kids {
                    if *budget == 0 {
                        break;
                    }
                    list.push(tree_node(world, *c, depth - 1, budget));
                }
                if list.len() < kids.len() {
                    n["children_omitted"] = json!(kids.len() - list.len());
                }
                n["children"] = Value::Array(list);
            }
        }
    }
    n
}

fn list_scenes(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let open: Vec<Value> = world
        .get_resource::<crate::multiscene::OpenScenes>()
        .map(|o| o.scenes.iter().map(|s| json!({ "name": s.name(), "path": rel(world, &s.path), "primary": s.handle == o.primary(), "active": s.handle == o.active, "hidden": s.hidden, "locked": s.locked })).collect())
        .unwrap_or_default();
    let files: Vec<Value> = world
        .get_resource::<crate::assets::AssetDatabase>()
        .map(|db| {
            db.records()
                .filter(|r| r.kind == crate::assets::AssetKind::Scene)
                .map(|r| json!(r.path))
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({ "open": open, "files": files }).into())
}

pub fn rel(world: &World, p: &std::path::Path) -> String {
    let assets = world.resource::<EditorDocument>().assets_dir();
    becy_runtime::assets_rel(&assets, p).unwrap_or_else(|| p.display().to_string())
}

fn scene_path(world: &World, a: &Value) -> Result<std::path::PathBuf, ToolError> {
    let p = rs(a, "path")?;
    let assets = world.resource::<EditorDocument>().assets_dir();
    let rel = p.trim_start_matches("assets/");
    if rel.contains("..") {
        return Err(ToolError::new(
            "PATH_NOT_ALLOWED",
            "paths must stay inside the project's assets folder",
        ));
    }
    let abs = assets.join(rel);
    if !abs.is_file() {
        return Err(
            ToolError::new("SCENE_NOT_FOUND", format!("No scene file at assets/{rel}"))
                .hint("Use list_scenes to see the project's scenes."),
        );
    }
    Ok(abs)
}

fn discard_risk(world: &mut World, a: &Value) -> Result<Option<Risk>, ToolError> {
    let dirty = world.resource::<EditorDocument>().dirty;
    Ok((dirty && b(a, "discard_unsaved", false)).then(|| Risk {
        summary: "discard unsaved scene changes".into(),
        warnings: vec!["Unsaved edits in the open scene(s) will be lost.".into()],
    }))
}

fn ensure_no_tx(world: &World, what: &str) -> Result<(), ToolError> {
    if world.resource::<McpState>().transaction.is_some() {
        return Err(ToolError::new(
            "TRANSACTION_OPEN",
            format!("{what} is not allowed while an MCP transaction is open"),
        )
        .hint("commit_transaction or rollback_transaction first."));
    }
    Ok(())
}

fn check_unsaved(world: &World, a: &Value) -> Result<(), ToolError> {
    if world.resource::<EditorDocument>().dirty && !b(a, "discard_unsaved", false) {
        return Err(ToolError::new("UNSAVED_CHANGES", "The open scene has unsaved changes").hint("Call save_scene first, or pass discard_unsaved: true (the user will be asked to confirm)."));
    }
    Ok(())
}

fn open_scene(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    ensure_no_tx(world, "Opening a scene")?;
    let path = scene_path(world, a)?;
    check_unsaved(world, a)?;
    crate::ops::open_scene(world, &path);
    if world.resource::<EditorDocument>().scene_path != path {
        return Err(
            ToolError::new("OPEN_FAILED", "The scene could not be opened")
                .hint("Read get_logs (level: error) for the reason."),
        );
    }
    ok(
        format!("opened {}", rel(world, &path)),
        json!({ "scene": resources::scene_brief(world) }),
    )
}

fn new_scene(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    ensure_no_tx(world, "A new scene")?;
    check_unsaved(world, a)?;
    crate::ops::new_scene(world);
    ok(
        "new scene",
        json!({ "scene": resources::scene_brief(world) }),
    )
}

fn save_scene(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    ensure_no_tx(world, "Saving")?;
    if !crate::ops::is_editing(world) {
        return Err(ToolError::new(
            "PLAY_MODE",
            "Cannot save while Play mode is running (runtime changes are never saved)",
        )
        .hint("Call stop first."));
    }
    crate::ops::save_scene(world);
    let dirty = world.resource::<EditorDocument>().dirty;
    if dirty {
        return Err(
            ToolError::new("SAVE_FAILED", "The scene is still dirty after saving")
                .hint("Read get_logs (level: error)."),
        );
    }
    let path = world.resource::<EditorDocument>().scene_path.clone();
    ok(
        format!("saved {}", rel(world, &path)),
        json!({ "saved": rel(world, &path), "dirty": false }),
    )
}

// ---------------------------------------------------------------- scene settings

fn get_scene_settings(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let section = s(a, "section");
    let mut out = json!({});
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    macro_rules! sec {
        ($key:literal, $t:ty) => {
            if section.is_none_or(|s| s == $key) {
                out[$key] = match world.get_resource::<$t>() {
                    Some(r) => reflect_json::to_json(world, &registry, r),
                    None => Value::Null,
                };
            }
        };
    }
    sec!("environment", SceneEnvironment);
    sec!("physics", PhysicsSettings);
    sec!("audio", AudioMixer);
    sec!("metadata", SceneMetadata);
    Ok(out.into())
}

fn set_resource_path<T: Resource + Clone + Default + Reflect>(
    world: &mut World,
    path: &str,
    value: &Value,
    label: &str,
) -> ToolResult {
    let before = world.get_resource::<T>().cloned().unwrap_or_default();
    let mut after = before.clone();
    reflect_json::set_path(world, after.as_partial_reflect_mut(), path, value)?;
    let (bj, aj) = {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        (
            field_json(world, &registry, &before, path),
            field_json(world, &registry, &after, path),
        )
    };
    crate::history::execute(
        world,
        SetResource {
            before,
            after,
            label: label.to_string(),
        },
    )?;
    ok(
        format!("{label}: {path} = {aj}"),
        json!({ "path": path, "before": bj, "after": aj }),
    )
}

fn field_json(
    world: &World,
    registry: &bevy::reflect::TypeRegistry,
    v: &dyn Reflect,
    path: &str,
) -> Value {
    use bevy::reflect::ReflectPath;
    match path
        .trim_start_matches('.')
        .reflect_element(v.as_partial_reflect())
    {
        Ok(f) if !path.is_empty() => reflect_json::to_json(world, registry, f),
        _ => reflect_json::to_json(world, registry, v.as_partial_reflect()),
    }
}

fn set_scene_setting(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let section = rs(a, "section")?;
    let path = s(a, "path").unwrap_or("");
    let value = a
        .get("value")
        .ok_or_else(|| ToolError::invalid("'value' is required"))?;
    match section {
        "environment" => {
            set_resource_path::<SceneEnvironment>(world, path, value, "Edit environment")
        }
        "physics" => {
            set_resource_path::<PhysicsSettings>(world, path, value, "Edit physics settings")
        }
        "audio" => set_resource_path::<AudioMixer>(world, path, value, "Edit audio mixer"),
        "metadata" => set_resource_path::<SceneMetadata>(world, path, value, "Edit scene metadata"),
        other => Err(ToolError::invalid(format!("unknown section '{other}'"))),
    }
}

// ---------------------------------------------------------------- history

fn undo_redo(world: &mut World, a: &Value, undo: bool) -> ToolResult {
    ensure_no_tx(world, if undo { "Undo" } else { "Redo" })?;
    if !crate::ops::is_editing(world) {
        return Err(
            ToolError::new("PLAY_MODE", "Undo/redo is only available in Edit mode")
                .hint("Call stop first."),
        );
    }
    let steps = u(a, "steps", 1).clamp(1, 20);
    let mut done = Vec::new();
    for _ in 0..steps {
        let label = {
            let h = world.resource::<EditorHistory>();
            if undo { h.undo_label() } else { h.redo_label() }.map(str::to_string)
        };
        let Some(label) = label else { break };
        if undo {
            crate::ops::undo(world)
        } else {
            crate::ops::redo(world)
        }
        done.push(label);
    }
    if done.is_empty() {
        return Err(ToolError::new(
            "NOTHING_TO_UNDO",
            if undo {
                "Nothing to undo"
            } else {
                "Nothing to redo"
            },
        ));
    }
    let key = if undo { "undone" } else { "redone" };
    ok(format!("{key} {}", done.join(", ")), json!({ key: done }))
}

fn change_history(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let limit = u(a, "limit", 20).clamp(1, 200);
    let h = world.resource::<EditorHistory>();
    let undo: Vec<Value> = h.undo.iter().rev().take(limit).map(|t| json!({ "label": t.label, "commands": t.commands.iter().map(|c| crate::mcp::describe_command(world, c.as_ref())).take(8).collect::<Vec<_>>() })).collect();
    let redo: Vec<Value> = h
        .redo
        .iter()
        .rev()
        .take(limit)
        .map(|t| json!(t.label))
        .collect();
    let audit: Vec<Value> = world
        .resource::<McpState>()
        .audit
        .iter()
        .rev()
        .take(limit)
        .map(|e| serde_json::to_value(e).unwrap_or_default())
        .collect();
    let events: Vec<Value> = {
        let log = world.resource::<ConsoleLog>().0.lock_ok();
        log.iter()
            .rev()
            .filter(|l| l.source == LogSource::Editor || l.source == LogSource::Asset)
            .filter(|l| {
                [
                    "Saved",
                    "Opened",
                    "Imported",
                    "Undo",
                    "Redo",
                    "New scene",
                    "Play",
                    "Stop",
                    "Reimport",
                    "Deleted",
                    "Created",
                ]
                .iter()
                .any(|k| l.message.contains(k))
            })
            .take(limit)
            .map(|l| json!({ "time": (l.time * 10.0).round() / 10.0, "message": l.message }))
            .collect()
    };
    Ok(
        json!({ "undo": undo, "redo": redo, "ai_operations": audit, "editor_events": events })
            .into(),
    )
}

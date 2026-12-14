//! Read-only MCP resources (`becy://…`): cheap, current context so clients
//! can orient themselves without many tool calls.

use super::{McpState, query, tools};
use crate::state::*;
use becy_runtime::sync::LockExt as _;
use bevy::prelude::*;
use serde_json::{Value, json};

/// (uri, name, description)
pub const RESOURCES: &[(&str, &str, &str)] = &[
    (
        "becy://context",
        "Current context",
        "Start here: project, open/active scene, selection, editor mode, play state, viewport camera, recent errors, unsaved state, recent changes, AI task.",
    ),
    (
        "becy://capabilities",
        "Becy capabilities",
        "How Becy works: scene model, component catalog, asset kinds, prefab rules, runtime and debug features, MCP conventions and the editor-first workflow.",
    ),
    (
        "becy://guide",
        "AI workflow guide",
        "The decision tree: when to use editor operations vs Rust code, and the visual debugging loop.",
    ),
    (
        "becy://project",
        "Project",
        "Project name, versions, scenes, asset counts, build target, crates, plugins, settings.",
    ),
    (
        "becy://scene/current",
        "Current scene",
        "Concise summary of the open scene: roots, counts, cameras, lights, environment.",
    ),
    (
        "becy://scene/entities",
        "Scene entities",
        "First 200 objects of the open scene as compact summaries (use find_entities for more).",
    ),
    (
        "becy://selection",
        "Selection",
        "The selected objects, inspected.",
    ),
    (
        "becy://assets",
        "Assets",
        "Asset counts by kind and folder, failed imports.",
    ),
    (
        "becy://runtime",
        "Runtime",
        "Play state, primary runtime, time scale, watches.",
    ),
    (
        "becy://diagnostics",
        "Diagnostics",
        "Scene validation, recent warnings/errors, latest cargo diagnostics.",
    ),
    (
        "becy://build",
        "Build",
        "Build settings and the current/last build.",
    ),
    (
        "becy://history",
        "Change history",
        "Recent editor steps (user and AI) and AI operations.",
    ),
    (
        "becy://task",
        "AI task",
        "The current AI task: status, relevant objects/assets, changes, errors, screenshots, validation, result.",
    ),
    (
        "becy://audit",
        "MCP audit log",
        "Recent MCP operations: time, client, tool, target, change, result.",
    ),
];

pub fn read(world: &mut World, uri: &str) -> Option<Value> {
    Some(match uri {
        "becy://context" => context(world),
        "becy://capabilities" => capabilities(world),
        "becy://guide" => json!({ "guide": super::protocol::INSTRUCTIONS }),
        "becy://project" => project(world),
        "becy://scene/current" => scene_current(world),
        "becy://scene/entities" => {
            let all = query::scene_entities(world, false);
            json!({ "total": all.len(), "entities": all.iter().take(200).map(|e| query::summary(world, *e)).collect::<Vec<_>>() })
        }
        "becy://selection" => {
            let sel = selected_entities(world);
            json!({ "selection": sel.into_iter().take(10).map(|e| tools::entity::entity_report(world, e, &json!({}))).collect::<Vec<_>>() })
        }
        "becy://assets" => assets(world),
        "becy://runtime" => {
            let mut v = tools::runtime::runtime_json(world);
            v["watches"] = Value::Array(
                world
                    .resource::<McpState>()
                    .watches
                    .iter()
                    .map(|w| json!({ "id": w.id, "target": w.entity_label, "current": w.last }))
                    .collect(),
            );
            v
        }
        "becy://diagnostics" => {
            let v = tools::diagnose::validate(world, None, 50);
            let logs = recent_problems(world, 20);
            json!({ "scene_validation": v, "recent_warnings_and_errors": logs, "code": tools::code::cargo_summary(world, 20) })
        }
        "becy://build" => match tools::find("get_build_status").map(|t| {
            (t.handler)(
                world,
                &json!({}),
                &mut super::CallCx {
                    client: String::new(),
                    dry_run: false,
                },
            )
        }) {
            Some(Ok(super::Outcome::Ready(r))) => r.data,
            _ => Value::Null,
        },
        "becy://history" => match tools::find("get_change_history").map(|t| {
            (t.handler)(
                world,
                &json!({}),
                &mut super::CallCx {
                    client: String::new(),
                    dry_run: false,
                },
            )
        }) {
            Some(Ok(super::Outcome::Ready(r))) => r.data,
            _ => Value::Null,
        },
        "becy://task" => task(world),
        "becy://audit" => {
            json!({ "entries": world.resource::<McpState>().audit.iter().rev().take(100).collect::<Vec<_>>() })
        }
        _ => return None,
    })
}

fn recent_problems(world: &World, n: usize) -> Vec<Value> {
    let log = world.resource::<ConsoleLog>().0.lock_ok();
    log.iter()
        .rev()
        .filter(|l| matches!(l.level, LogLevel::Warn | LogLevel::Error))
        .take(n)
        .map(tools::runtime::log_line_json)
        .collect()
}

pub fn scene_brief(world: &World) -> Value {
    let doc = world.resource::<EditorDocument>();
    let path = tools::scene::rel(world, &doc.scene_path);
    let open: Vec<String> = world
        .get_resource::<crate::multiscene::OpenScenes>()
        .map(|o| o.scenes.iter().map(|s| s.name()).collect())
        .unwrap_or_default();
    json!({
        "name": doc.scene_path.file_name().map(|n| n.to_string_lossy().trim_end_matches(".scn.ron").to_string()),
        "path": path,
        "dirty": doc.dirty,
        "open_scenes": open,
        "editing_prefab": doc.return_to.is_some(),
    })
}

pub fn context(world: &mut World) -> Value {
    let editing = crate::ops::is_editing(world);
    let selection: Vec<Value> = selected_entities(world)
        .into_iter()
        .take(10)
        .map(|e| query::summary(world, e))
        .collect();
    let camera = {
        let mut q = world.query::<&crate::viewport::EditorCamera>();
        q.iter(world).next().map(|c| json!({ "focus": query::vec3(c.focus), "distance": query::round(c.distance), "position": query::vec3(c.transform().translation) }))
    };
    let objects = query::scene_entities(world, false).len();
    let history = world.resource::<crate::history::EditorHistory>();
    let recent_changes: Vec<String> = history
        .undo
        .iter()
        .rev()
        .take(8)
        .map(|t| t.label.clone())
        .collect();
    let can = json!({ "undo": history.undo_label(), "redo": history.redo_label() });
    let settings = world.get_resource::<becy_runtime::project::ProjectSettings>();
    let st = world.resource::<McpState>();
    let tx = st
        .transaction
        .as_ref()
        .map(|t| json!({ "id": t.id, "label": t.label, "steps": t.steps.len() }));
    let permissions = json!({ "read": true, "edit": st.settings.allow_edit, "dangerous": st.settings.allow_dangerous, "confirm_dangerous": st.settings.confirm_dangerous });
    let task = if st.task.task.is_empty() {
        Value::Null
    } else {
        json!({ "task": st.task.task, "status": st.task.status })
    };
    json!({
        "project": {
            "name": settings.map(|s| s.project.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| st.project_root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
            "root": st.project_root.display().to_string(),
        },
        "scene": scene_brief(world),
        "objects": objects,
        "selection": selection,
        "editor_mode": if editing { "edit" } else { "play" },
        "play_state": tools::runtime::runtime_json(world)["play_state"],
        "viewport_camera": camera,
        "undo": can,
        "recent_changes": recent_changes,
        "recent_errors": recent_problems(world, 8),
        "open_transaction": tx,
        "permissions": permissions,
        "ai_task": task,
        "next": "Read becy://capabilities once per session. Prefer editor tools (inspect_scene, find_entities, create_entity, set_component_property…) over writing Rust for anything the scene can represent.",
    })
}

pub fn project(world: &mut World) -> Value {
    let st = world.resource::<McpState>();
    let root = st.project_root.clone();
    let settings = world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .cloned();
    let crates: Vec<String> = std::fs::read_dir(root.join("crates"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("Cargo.toml").is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    let plugins: Vec<Value> = world.get_resource::<crate::plugins::PluginRegistry>().map(|r| r.plugins.iter().map(|p| json!({ "id": p.info.id, "name": p.info.name, "state": format!("{:?}", p.state) })).collect()).unwrap_or_default();
    let mut v = json!({
        "name": settings.as_ref().map(|s| s.project.name.clone()),
        "root": root.display().to_string(),
        "becy_version": env!("CARGO_PKG_VERSION"),
        "editor_api_version": crate::api::EDITOR_API_VERSION,
        "bevy_version": "0.20",
        "scenes": tools::find("list_scenes").and_then(|t| match (t.handler)(world, &json!({}), &mut super::CallCx { client: String::new(), dry_run: false }) { Ok(super::Outcome::Ready(r)) => Some(r.data), _ => None }),
        "crates": crates,
        "plugins": plugins,
        "assets": assets(world)["by_kind"].clone(),
    });
    if let Some(s) = settings {
        v["settings"] = json!({ "startup_scene": s.project.startup_scene, "build_target": s.build.target.label(), "build_profile": format!("{:?}", s.build.profile), "game_crate": s.project.game_crate });
    }
    v
}

fn assets(world: &World) -> Value {
    let Some(db) = world.get_resource::<crate::assets::AssetDatabase>() else {
        return json!({ "available": false });
    };
    let mut by_kind = std::collections::BTreeMap::<String, usize>::new();
    let mut by_folder = std::collections::BTreeMap::<String, usize>::new();
    let mut failed = Vec::new();
    for r in db.records() {
        *by_kind.entry(format!("{:?}", r.kind)).or_default() += 1;
        *by_folder
            .entry(r.path.split('/').next().unwrap_or("").to_string())
            .or_default() += 1;
        if let crate::assets::ImportStatus::Failed(e) = &r.status {
            failed.push(json!({ "path": r.path, "error": e }));
        }
    }
    json!({ "total": db.len(), "by_kind": by_kind, "top_folders": by_folder, "failed_imports": failed.into_iter().take(30).collect::<Vec<_>>() })
}

pub fn scene_current(world: &mut World) -> Value {
    let all = query::scene_entities(world, false);
    let roots: Vec<Value> = all.iter().filter(|e| world.get::<ChildOf>(**e).is_none()).take(60).map(|e| json!({ "id": query::entity_id(world, *e), "name": query::name_of(world, *e), "children": world.get::<Children>(*e).map(|c| c.len()).unwrap_or(0) })).collect();
    let cameras: Vec<Value> = all
        .iter()
        .filter(|e| world.get::<becy_runtime::GameCamera>(**e).is_some())
        .map(|e| query::summary(world, *e))
        .collect();
    let lights: Vec<Value> = all
        .iter()
        .filter_map(|e| query::light_summary(world, *e))
        .take(20)
        .collect();
    let prefab_instances = all
        .iter()
        .filter(|e| {
            world
                .get::<becy_runtime::prefab::PrefabInstance>(**e)
                .is_some()
        })
        .count();
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let env = world
        .get_resource::<becy_runtime::SceneEnvironment>()
        .map(|e| super::reflect_json::to_json(world, &registry, e));
    json!({
        "scene": scene_brief(world),
        "objects": all.len(),
        "roots": roots,
        "cameras": cameras,
        "lights": lights,
        "prefab_instances": prefab_instances,
        "environment": env,
    })
}

pub fn task(world: &World) -> Value {
    let t = &world.resource::<McpState>().task;
    let mut v = serde_json::to_value(t).unwrap_or_default();
    if let Some(tx) = &world.resource::<McpState>().transaction {
        v["open_transaction"] = json!({ "id": tx.id, "label": tx.label, "steps": tx.steps });
    }
    v
}

pub fn capabilities(world: &mut World) -> Value {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut cats = std::collections::BTreeMap::<String, Vec<String>>::new();
    for r in registry
        .iter()
        .filter(|r| r.data::<ReflectComponent>().is_some())
    {
        let info = r.type_info();
        let cat = becy_runtime::inspect::component_category(info);
        if cat == "Engine" || cat == "Window" {
            continue;
        }
        let short = info.type_path_table().short_path().to_string();
        if query::is_noise(&short) {
            continue;
        }
        cats.entry(cat).or_default().push(short);
    }
    for v in cats.values_mut() {
        v.sort();
        v.truncate(60);
    }
    drop(registry);
    let templates: Vec<String> = world
        .get_resource::<crate::create::CreateRegistry>()
        .map(|r| r.entries.iter().map(|e| e.path.clone()).collect())
        .unwrap_or_default();
    let tool_groups: serde_json::Map<String, Value> = tools::Category::ALL
        .iter()
        .map(|c| {
            (
                c.label().to_string(),
                json!(
                    tools::all()
                        .iter()
                        .filter(|t| t.category == *c)
                        .map(|t| t.name)
                        .collect::<Vec<_>>()
                ),
            )
        })
        .filter(|(_, v)| v.as_array().is_some_and(|a| !a.is_empty()))
        .collect();
    json!({
        "becy": "A visual game editor for Bevy 0.20 (Rust). The editor hosts the game: scenes are data (entities with reflected components), gameplay code lives in the project's Rust crates, and Play runs the real game.",
        "scene_model": {
            "project": "assets/ (scenes, prefabs, models, textures, materials, audio, animations, data) + crates/ (Rust: components, systems, resources, plugins)",
            "scene": "a .scn.ron file of scene objects. Several scenes can be open (multi-scene); one is primary. Objects of locked scenes are read-only.",
            "entity": "a scene object: stable id (UUID), Name, Transform, parent/children, and components. Address it by id, unique name or 'Parent/Child' path.",
            "components": "reflected Rust types; built-in (Becy runtime) or the game's own. Only 'authored' components are saved; derived ones (meshes, GlobalTransform, physics engine state) are regenerated.",
            "scene_settings": "environment (sky, ambient, exposure, fog, bloom), physics (gravity), audio mixer, metadata: get_scene_settings / set_scene_setting",
        },
        "component_catalog": cats,
        "presets": ["empty", "cube", "sphere", "plane", "cylinder", "capsule", "torus", "point_light", "directional_light", "spot_light", "area_light", "camera"],
        "create_templates": templates,
        "gameplay_roles": ["player", "enemy", "interactable", "pickup", "spawn_point", "trigger"],
        "asset_kinds": crate::assets::AssetKind::ALL.iter().map(|k| format!("{k:?}")).collect::<Vec<_>>(),
        "assets": "Every asset has a UUID (sidecar .becy file) and a path relative to assets/. Components reference assets by UUID; tools accept and return paths. Import status, dependencies and dependents are tracked.",
        "prefabs": {
            "model": "A prefab is an asset; instances link to it. Edits on an instance are overrides stored in the scene; the prefab file only changes via apply_prefab_overrides (affects every instance; needs user approval). Variants are prefabs based on another prefab.",
            "rule": "Never change a prefab source when the user asked for a change to one instance.",
        },
        "editing": {
            "atomic": "Every scene-editing tool call is one undo step and is rolled back entirely if it fails.",
            "transactions": "begin_transaction / commit_transaction / rollback_transaction group calls; apply_operations runs a batch atomically; preview_operations is a dry run.",
            "undo": "AI edits appear in the editor's undo history labelled 'AI: …' (the user can Ctrl+Z them).",
            "saving": "Edits mark the scene dirty; nothing is written until save_scene.",
            "play_mode": "Edits during Play affect the running game only and are discarded on Stop.",
        },
        "runtime": ["play", "simulate", "pause", "resume", "step {frames}", "stop", "set_time_scale", "watch_property / read_watches", "get_runtime_messages", "get_logs"],
        "visual": ["capture_viewport (quality, region, focus_entity, debug_layers, label)", "capture_viewport_region", "capture_game_window", "capture_game_region", "capture_debug_view", "investigate_visual_issue"],
        "debug_layers": tools::viewport::LAYERS.iter().map(|l| json!({ "name": l.0, "shows": l.1 })).collect::<Vec<_>>(),
        "build_targets": ["host desktop (macOS/Windows/Linux)", "web (wasm)"],
        "permissions": {
            "read": "inspect, search, screenshot, profile, debug (always on)",
            "edit": "create, modify, move, configure, save, play",
            "dangerous": "apply to prefab sources, builds/packaging — off by default; each needs the user's approval in Becy",
            "confirmation": "Large deletions/bulk edits and dangerous tools wait for the user to approve in Becy (CONFIRMATION_TIMEOUT / USER_DENIED otherwise).",
        },
        "errors": "Errors are { code, message, suggestion, details }: read the suggestion, don't retry blindly.",
        "tools_by_category": tool_groups,
        "workflow": super::protocol::INSTRUCTIONS,
    })
}

//! Becy MCP: every test drives the server through JSON-RPC (the same path
//! a real client takes) and then checks the *editor state* — the World,
//! the undo history, the dirty flag, files on disk — not just the reply.

use becy_editor::assets::db::AssetDatabase;
use becy_editor::assets::pipeline::AssetPipeline;
use becy_editor::history::EditorHistory;
use becy_editor::mcp::{self, McpState};
use becy_editor::state::*;
use becy_editor::{EditorCorePlugin, multiscene, ops};
use becy_runtime::prelude::*;
use becy_runtime::{AssetUuid, SceneObject};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use serde_json::{Value, json};
use std::path::PathBuf;

struct Project {
    app: App,
    root: PathBuf,
    next_id: u64,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A tool call's outcome: the parsed JSON text, and whether it is an error.
struct Res {
    v: Value,
    error: bool,
    images: usize,
}

impl Res {
    fn ok(&self) -> &Value {
        assert!(!self.error, "expected success, got {}", self.v);
        &self.v
    }
    fn code(&self) -> &str {
        assert!(self.error, "expected an error, got {}", self.v);
        self.v["error"]["code"].as_str().unwrap()
    }
}

impl Project {
    fn w(&mut self) -> &mut World {
        self.app.world_mut()
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.app.update();
        }
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let msg =
            json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params });
        mcp::request_blocking(&mut self.app, msg, 400)
            .unwrap_or_else(|| panic!("no reply to {method}"))
    }
    fn call(&mut self, tool: &str, args: Value) -> Res {
        let r = self.rpc("tools/call", json!({ "name": tool, "arguments": args }));
        let result = &r["result"];
        assert!(result.is_object(), "tools/call {tool}: {r}");
        let content = result["content"].as_array().unwrap();
        let text = content[0]["text"].as_str().unwrap();
        Res {
            v: serde_json::from_str(text).unwrap(),
            error: result["isError"].as_bool().unwrap(),
            images: content.iter().filter(|c| c["type"] == "image").count(),
        }
    }
    fn named(&mut self, name: &str) -> Option<Entity> {
        let mut q = self
            .w()
            .query_filtered::<(Entity, &Name), With<SceneObject>>();
        let v: Vec<Entity> = q
            .iter(self.w())
            .filter(|(_, n)| n.as_str() == name)
            .map(|(e, _)| e)
            .collect();
        v.first().copied()
    }
    fn objects(&mut self) -> usize {
        self.w()
            .query_filtered::<(), With<SceneObject>>()
            .iter(self.w())
            .count()
    }
    fn undo_len(&mut self) -> usize {
        self.w().resource::<EditorHistory>().undo.len()
    }
}

fn project() -> Project {
    // SAFETY: tests in this binary only read these variables.
    unsafe {
        std::env::set_var("BECY_NO_WELCOME", "1");
        std::env::set_var("BECY_MCP_DISABLE", "1");
    }
    let root = std::env::temp_dir().join(format!("becy_mcp_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    app.insert_resource(AssetPipeline::new(&root))
        .insert_resource(AssetDatabase::new(root.join("assets")));
    app.init_resource::<becy_editor::physics::PhysicsDebugView>()
        .init_resource::<becy_editor::nav_edit::NavDebugView>();
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    ops::populate_default_scene_raw(w);
    app.update();
    let mut p = Project {
        app,
        root,
        next_id: 0,
    };
    let init = p.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test-client", "version": "1" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "becy");
    p
}

// =====================================================================
// Phase 1 — foundation: protocol, discovery, resources, errors, audit
// =====================================================================

#[test]
fn protocol_discovery_and_resources() {
    let mut p = project();
    let init = p.rpc(
        "initialize",
        json!({ "protocolVersion": "2024-11-05", "clientInfo": { "name": "old" } }),
    );
    assert_eq!(
        init["result"]["protocolVersion"], "2024-11-05",
        "negotiates a supported version"
    );
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("DECISION TREE"),
        "teaches the editor-first workflow"
    );

    let tools = p.rpc("tools/list", json!({}));
    let list = tools["result"]["tools"].as_array().unwrap();
    assert!(list.len() >= 60, "a full catalog: {}", list.len());
    let names: Vec<&str> = list.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for n in [
        "get_context",
        "inspect_scene",
        "inspect_entity",
        "create_entity",
        "set_component_property",
        "add_component",
        "save_scene",
        "instantiate_prefab",
        "capture_viewport",
        "capture_viewport_region",
        "capture_game_window",
        "play",
        "step",
        "stop",
        "watch_property",
        "get_runtime_messages",
        "find_entities_in_region",
        "diagnose_scene_issue",
        "investigate_visual_issue",
        "begin_transaction",
        "preview_operations",
        "search_assets",
        "cargo_run_task",
        "set_debug_layers",
    ] {
        assert!(names.contains(&n), "tool {n} exists");
    }
    // Every tool documents itself and has a schema.
    for t in list {
        let d = t["description"].as_str().unwrap();
        assert!(
            d.contains("Effects:") && d.contains("Returns:"),
            "{} documents effects",
            t["name"]
        );
        assert_eq!(t["inputSchema"]["type"], "object");
    }

    let res = p.rpc("resources/list", json!({}));
    let uris: Vec<&str> = res["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    for u in [
        "becy://context",
        "becy://capabilities",
        "becy://project",
        "becy://scene/current",
        "becy://selection",
        "becy://runtime",
        "becy://diagnostics",
        "becy://task",
        "becy://assets",
        "becy://build",
    ] {
        assert!(uris.contains(&u), "{u}");
        let r = p.rpc("resources/read", json!({ "uri": u }));
        let text = r["result"]["contents"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{u}: {r}"));
        let _: Value = serde_json::from_str(text).unwrap();
    }
    let ctx = p.rpc("resources/read", json!({ "uri": "becy://context" }));
    let ctx: Value =
        serde_json::from_str(ctx["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ctx["editor_mode"], "edit");
    assert_eq!(ctx["objects"], 4);
    // Entity resource template.
    let cube = p.rpc("resources/read", json!({ "uri": "becy://entity/Cube" }));
    assert!(
        cube["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("SimpleMaterial")
    );
    let caps = p.call("get_capabilities", json!({}));
    assert!(caps.ok()["component_catalog"].as_object().unwrap().len() > 3);
    assert!(caps.ok()["tools_by_category"]["SCENE"].as_array().is_some());
    // Prompts.
    let pr = p.rpc(
        "prompts/get",
        json!({ "name": "fix_visual_bug", "arguments": { "problem": "the house is pink" } }),
    );
    assert!(
        pr["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("the house is pink")
    );
    // Unknown method / tool.
    assert_eq!(p.rpc("nope", json!({}))["error"]["code"], -32601);
    let r = p.call("creat_entity", json!({}));
    assert_eq!(r.code(), "UNKNOWN_TOOL");
    assert!(
        r.v["error"]["suggestion"]
            .as_str()
            .unwrap()
            .contains("create_entity")
    );
}

#[test]
fn structured_errors_are_actionable() {
    let mut p = project();
    let r = p.call(
        "set_component_property",
        json!({ "entity": "Ground", "component": "Health", "path": "current", "value": 1 }),
    );
    assert_eq!(r.code(), "UNKNOWN_COMPONENT_TYPE");
    let r = p.call(
        "set_component_property",
        json!({ "entity": "Ground", "component": "LightKind", "value": "Point" }),
    );
    assert_eq!(r.code(), "COMPONENT_NOT_FOUND");
    assert_eq!(r.v["error"]["details"]["component"], "LightKind");
    assert!(
        r.v["error"]["suggestion"]
            .as_str()
            .unwrap()
            .contains("does not currently contain")
    );
    let r = p.call("inspect_entity", json!({ "entity": "Grund" }));
    assert_eq!(r.code(), "ENTITY_NOT_FOUND");
    assert!(
        r.v["error"]["details"]["similar"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["path"] == "Ground")
    );
    p.call("duplicate_entities", json!({ "entities": ["Cube"] }))
        .ok();
    p.call(
        "rename_entity",
        json!({ "entity": "Cube (copy)", "name": "Cube" }),
    )
    .ok();
    let r = p.call("inspect_entity", json!({ "entity": "Cube" }));
    assert_eq!(r.code(), "AMBIGUOUS_ENTITY");
    assert_eq!(
        r.v["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let r = p.call(
        "set_component_property",
        json!({ "entity": "Ground", "component": "Transform", "path": "nonsense", "value": 1 }),
    );
    assert_eq!(r.code(), "FIELD_NOT_FOUND");
    // The audit log records successes and failures with the client name.
    let audit = &p.w().resource::<McpState>().audit;
    assert!(
        audit.iter().any(|e| e.client == "test-client"
            && e.tool == "rename_entity"
            && e.result == "success")
    );
    assert!(
        audit
            .iter()
            .any(|e| e.tool == "set_component_property" && e.result == "error")
    );
}

// =====================================================================
// Phase 2 — editor control through the editor's command system
// =====================================================================

#[test]
fn add_a_point_light_above_the_table() {
    let mut p = project();
    p.call(
        "rename_entity",
        json!({ "entity": "Cube", "name": "Table" }),
    )
    .ok();
    let undo_before = p.undo_len();
    let r = p.call("create_entity", json!({ "preset": "point_light", "name": "Table Light", "position": [0, 2.5, 0], "look_at": "Table", "components": { "LightKind": { "Point": { "intensity": 800000.0 } } } }));
    let id = r.ok()["id"].as_str().unwrap().to_string();
    assert!(
        r.ok()["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["op"] == "entities_created")
    );
    // Editor state: the entity exists with the light, transform, selection, dirty, one undo step.
    let e = p.named("Table Light").expect("entity created");
    match p.w().get::<LightKind>(e).unwrap() {
        LightKind::Point { intensity, .. } => assert_eq!(*intensity, 800000.0),
        _ => panic!("not a point light"),
    }
    assert_eq!(
        p.w().get::<Transform>(e).unwrap().translation,
        Vec3::new(0.0, 2.5, 0.0)
    );
    assert!(p.w().resource::<EditorDocument>().dirty, "scene dirty");
    assert_eq!(p.undo_len(), undo_before + 1, "one undo step");
    assert!(
        p.w()
            .resource::<EditorHistory>()
            .undo_label()
            .unwrap()
            .starts_with("AI: ")
    );
    assert_eq!(
        p.w()
            .resource::<Selection>()
            .primary()
            .map(|i| i.uuid().to_string()),
        Some(id)
    );
    // Undo through MCP removes it.
    p.call("undo", json!({})).ok();
    assert!(p.named("Table Light").is_none());
    p.call("redo", json!({})).ok();
    let e = p.named("Table Light").expect("redo restores it");
    assert!(
        matches!(p.w().get::<LightKind>(e), Some(LightKind::Point { intensity, .. }) if *intensity == 800000.0),
        "redo keeps the configured values"
    );
}

#[test]
fn move_the_enemy_closer_to_the_player() {
    let mut p = project();
    p.call(
        "create_gameplay_entity",
        json!({ "role": "player", "position": [0, 1, 0] }),
    )
    .ok();
    p.call(
        "create_gameplay_entity",
        json!({ "role": "enemy", "name": "Enemy_01", "position": [20, 1, 0] }),
    )
    .ok();
    let undo_before = p.undo_len();
    let r = p.call(
        "set_transform",
        json!({ "entities": ["Enemy_01"], "position": [3, 1, 0], "look_at": "Player" }),
    );
    assert_eq!(
        r.ok()["entities"][0]["after"]["translation"],
        json!([3.0, 1.0, 0.0])
    );
    let e = p.named("Enemy_01").unwrap();
    assert_eq!(
        p.w().get::<Transform>(e).unwrap().translation,
        Vec3::new(3.0, 1.0, 0.0)
    );
    let fwd = p.w().get::<Transform>(e).unwrap().forward();
    assert!(fwd.dot(Vec3::NEG_X) > 0.99, "faces the player");
    assert_eq!(p.undo_len(), undo_before + 1, "undo available");
    // Relative move.
    p.call(
        "set_transform",
        json!({ "entities": ["Enemy_01"], "by": [0, 0, 2] }),
    )
    .ok();
    assert_eq!(
        p.w().get::<Transform>(e).unwrap().translation,
        Vec3::new(3.0, 1.0, 2.0)
    );
    // Spatial query: within 5 m of the player.
    let near = p.call(
        "find_entities_in_region",
        json!({ "shape": "sphere", "near": "Player", "radius": 5 }),
    );
    assert!(
        near.ok()["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "Enemy_01")
    );
    let far = p.call(
        "find_entities_in_region",
        json!({ "shape": "sphere", "near": "Player", "radius": 1, "component": "NavAgent" }),
    );
    assert_eq!(far.ok()["matches"], 0);
}

#[test]
fn components_inspect_add_modify_remove() {
    let mut p = project();
    let r = p.call(
        "inspect_entity",
        json!({ "entity": "Cube", "schema": true }),
    );
    let v = r.ok();
    assert!(v["transform"]["translation"].is_array());
    let mat = v["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "SimpleMaterial")
        .unwrap();
    assert!(
        mat["value"]["base_color"]["hex"]
            .as_str()
            .unwrap()
            .starts_with('#')
    );
    assert!(
        mat["schema"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "base_color")
    );
    // Friendly values: hex colours, partial updates.
    p.call("set_component_property", json!({ "entity": "Cube", "component": "SimpleMaterial", "path": "base_color", "value": "#3366ff" })).ok();
    let e = p.named("Cube").unwrap();
    let c = p
        .w()
        .get::<SimpleMaterial>(e)
        .unwrap()
        .base_color
        .to_srgba();
    assert!((c.blue - 1.0).abs() < 0.01 && (c.red - 0.2).abs() < 0.01);
    p.call("set_component_property", json!({ "entity": "Cube", "component": "Transform", "value": { "scale": 2.0, "rotation": { "euler_deg": [0, 90, 0] } } })).ok();
    let t = *p.w().get::<Transform>(e).unwrap();
    assert_eq!(t.scale, Vec3::splat(2.0));
    assert!((t.rotation.to_euler(EulerRot::YXZ).0.to_degrees() - 90.0).abs() < 0.01);
    // Add with initial values; a duplicate add is a clear error; remove.
    let r = p.call(
        "add_component",
        json!({ "entity": "Cube", "component": "PhysicsCollider", "value": { "sensor": true } }),
    );
    assert_eq!(r.ok()["value"]["sensor"], true);
    assert!(
        p.w()
            .get::<becy_runtime::physics::PhysicsCollider>(e)
            .unwrap()
            .sensor
    );
    assert_eq!(
        p.call(
            "add_component",
            json!({ "entity": "Cube", "component": "PhysicsCollider" })
        )
        .code(),
        "COMPONENT_EXISTS"
    );
    p.call(
        "remove_component",
        json!({ "entity": "Cube", "component": "PhysicsCollider" }),
    )
    .ok();
    assert!(
        p.w()
            .get::<becy_runtime::physics::PhysicsCollider>(e)
            .is_none()
    );
    // Enum variant change with a bad variant → INVALID_VALUE listing the variants.
    let r = p.call(
        "set_component_property",
        json!({ "entity": "Directional Light", "component": "LightKind", "value": "Laser" }),
    );
    assert_eq!(r.code(), "INVALID_VALUE");
    assert!(
        r.v["error"]["details"]["variants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "Point")
    );
    // Type catalog.
    let types = p.call("list_component_types", json!({ "query": "collider" }));
    assert!(
        types.ok()["components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "PhysicsCollider")
    );
    let d = p.call(
        "describe_component_type",
        json!({ "component": "PhysicsCollider" }),
    );
    assert!(
        d.ok()["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "shape" && f["variants"].is_array())
    );
}

#[test]
fn scene_inspection_filters_and_pagination() {
    let mut p = project();
    for i in 0..12 {
        p.call("create_entity", json!({ "preset": "cube", "name": format!("Rock_{i}"), "position": [i as f32 * 2.0, 0, 0], "tags": ["Rock"] })).ok();
    }
    let tree = p.call("inspect_scene", json!({}));
    assert!(tree.ok()["hierarchy"].as_array().unwrap().len() >= 16);
    let page1 = p.call("inspect_scene", json!({ "tag": "rock", "limit": 5 }));
    assert_eq!(page1.ok()["matches"], 12);
    assert_eq!(page1.ok()["entities"].as_array().unwrap().len(), 5);
    assert_eq!(page1.ok()["next_offset"], 5);
    let found = p.call("find_entities", json!({ "name": "Rock_1*" }));
    assert_eq!(found.ok()["matches"], 3, "Rock_1, Rock_10, Rock_11");
    let lights = p.call("find_entities", json!({ "component": "LightKind" }));
    assert_eq!(lights.ok()["matches"], 1);
    let in_box = p.call(
        "find_entities_in_region",
        json!({ "shape": "box", "min": [-1, -1, -1], "max": [5, 2, 1], "tag": "Rock" }),
    );
    assert!(in_box.ok()["matches"].as_u64().unwrap() >= 3);
}

#[test]
fn save_and_reopen_scene() {
    let mut p = project();
    p.call(
        "create_entity",
        json!({ "preset": "sphere", "name": "Saved Sphere", "position": [1, 2, 3] }),
    )
    .ok();
    let r = p.call("save_scene", json!({}));
    assert_eq!(r.ok()["dirty"], false);
    let path = p.root.join("assets/scenes/main.scn.ron");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("Saved Sphere"),
        "written to disk"
    );
    assert!(!p.w().resource::<EditorDocument>().dirty);
    // Changing then opening without saving is refused…
    p.call(
        "rename_entity",
        json!({ "entity": "Saved Sphere", "name": "Renamed" }),
    )
    .ok();
    assert_eq!(
        p.call("open_scene", json!({ "path": "scenes/main.scn.ron" }))
            .code(),
        "UNSAVED_CHANGES"
    );
    // …and discarding asks the user.
    let (tx, rx) = crossbeam_channel::bounded(1);
    let sender = p.w().resource::<McpState>().sender();
    sender.send(mcp::Inbound { message: json!({ "jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": { "name": "open_scene", "arguments": { "path": "scenes/main.scn.ron", "discard_unsaved": true } } }), session: None, reply: tx }).unwrap();
    p.frames(2);
    let id = p
        .w()
        .resource::<McpState>()
        .approvals
        .first()
        .expect("asks for approval")
        .id;
    p.w().resource_mut::<McpState>().decide(id, true);
    p.frames(2);
    let reply = rx.try_recv().unwrap().unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(p.named("Saved Sphere").is_some(), "reloaded from disk");
    assert!(p.named("Renamed").is_none());
    let e = p.named("Saved Sphere").unwrap();
    assert_eq!(
        p.w().get::<Transform>(e).unwrap().translation,
        Vec3::new(1.0, 2.0, 3.0)
    );
    assert_eq!(
        p.call("open_scene", json!({ "path": "../../etc/passwd" }))
            .code(),
        "PATH_NOT_ALLOWED"
    );
}

#[test]
fn transactions_commit_and_rollback() {
    let mut p = project();
    let objects = p.objects();
    let undo_before = p.undo_len();
    p.call("begin_transaction", json!({ "label": "Create enemy" }))
        .ok();
    p.call(
        "create_entity",
        json!({ "preset": "capsule", "name": "Enemy" }),
    )
    .ok();
    p.call(
        "add_component",
        json!({ "entity": "Enemy", "component": "PhysicsCollider" }),
    )
    .ok();
    p.call(
        "set_transform",
        json!({ "entities": ["Enemy"], "position": [4, 1, 4] }),
    )
    .ok();
    // A failing step inside is rolled back alone.
    assert_eq!(
        p.call(
            "add_component",
            json!({ "entity": "Enemy", "component": "NoSuchThing" })
        )
        .code(),
        "UNKNOWN_COMPONENT_TYPE"
    );
    // Saving / undo are refused while open.
    assert_eq!(p.call("save_scene", json!({})).code(), "TRANSACTION_OPEN");
    assert_eq!(p.call("undo", json!({})).code(), "TRANSACTION_OPEN");
    let r = p.call("commit_transaction", json!({}));
    assert_eq!(r.ok()["steps"].as_array().unwrap().len(), 3);
    assert_eq!(
        p.undo_len(),
        undo_before + 1,
        "the whole transaction is one undo step"
    );
    assert_eq!(p.objects(), objects + 1);
    assert_eq!(
        p.w().resource::<EditorHistory>().undo_label(),
        Some("AI: Create enemy")
    );
    p.call("undo", json!({})).ok();
    assert_eq!(p.objects(), objects, "one undo removes everything");

    // Rollback leaves no half-applied state, and restores the dirty flag.
    p.w().resource_mut::<EditorDocument>().dirty = false;
    p.call("begin_transaction", json!({ "label": "Try" })).ok();
    p.call("create_entity", json!({ "preset": "cube", "name": "Temp" }))
        .ok();
    p.call(
        "set_transform",
        json!({ "entities": ["Ground"], "position": [0, -5, 0] }),
    )
    .ok();
    p.call("rollback_transaction", json!({})).ok();
    assert!(p.named("Temp").is_none());
    let g = p.named("Ground").unwrap();
    assert_eq!(p.w().get::<Transform>(g).unwrap().translation, Vec3::ZERO);
    assert!(!p.w().resource::<EditorDocument>().dirty);
    assert_eq!(
        p.call("commit_transaction", json!({})).code(),
        "NO_TRANSACTION"
    );
}

#[test]
fn batches_are_atomic_and_previews_change_nothing() {
    let mut p = project();
    let objects = p.objects();
    let undo_before = p.undo_len();
    // Second op fails → the first is undone too.
    let r = p.call("apply_operations", json!({ "operations": [
        { "tool": "create_entity", "as": "e", "args": { "preset": "cube", "name": "Batch Cube" } },
        { "tool": "set_component_property", "args": { "entity": "$e", "component": "Transform", "path": "nope", "value": 1 } },
    ] }));
    assert_eq!(r.code(), "FIELD_NOT_FOUND");
    assert_eq!(r.v["error"]["details"]["failed_operation"], 1);
    assert_eq!(p.objects(), objects, "no half-applied state");
    assert_eq!(p.undo_len(), undo_before);
    // Success: aliases resolve, one undo step.
    let r = p.call("apply_operations", json!({ "label": "Enemy setup", "operations": [
        { "tool": "create_entity", "as": "e", "args": { "preset": "capsule", "name": "Batch Enemy" } },
        { "tool": "add_component", "args": { "entity": "$e", "component": "NavAgent" } },
        { "tool": "set_transform", "args": { "entities": ["$e"], "position": [2, 1, 2] } },
    ] }));
    r.ok();
    assert_eq!(p.undo_len(), undo_before + 1);
    let e = p.named("Batch Enemy").unwrap();
    assert!(p.w().get::<becy_runtime::navigation::NavAgent>(e).is_some());
    // Only scene edits are batchable.
    assert_eq!(
        p.call(
            "apply_operations",
            json!({ "operations": [{ "tool": "save_scene", "args": {} }] })
        )
        .code(),
        "NOT_BATCHABLE"
    );

    // Preview: reports, then restores everything exactly.
    p.w().resource_mut::<EditorDocument>().dirty = false;
    let undo_now = p.undo_len();
    let objects_now = p.objects();
    let r = p.call(
        "preview_operations",
        json!({ "operations": [
        { "tool": "delete_entities", "args": { "entities": ["Ground"] } },
        { "tool": "create_entity", "args": { "preset": "cube", "name": "Ghost" } },
    ] }),
    );
    let v = r.ok();
    assert_eq!(v["would_succeed"], true);
    assert_eq!(v["summary_counts"]["entities_deleted"], 1);
    assert_eq!(v["summary_counts"]["entities_created"], 1);
    assert_eq!(p.objects(), objects_now, "nothing kept");
    assert!(p.named("Ground").is_some() && p.named("Ghost").is_none());
    assert_eq!(p.undo_len(), undo_now);
    assert!(!p.w().resource::<EditorDocument>().dirty);
}

#[test]
fn prefab_aware_editing() {
    let mut p = project();
    p.call("create_entity", json!({ "preset": "cube", "name": "Lamp" }))
        .ok();
    p.call(
        "create_entity",
        json!({ "preset": "point_light", "name": "Bulb", "parent": "Lamp", "position": [0, 1, 0] }),
    )
    .ok();
    let r = p.call(
        "create_prefab",
        json!({ "entity": "Lamp", "path": "prefabs/lamp.prefab.ron" }),
    );
    assert_eq!(r.ok()["asset"], "prefabs/lamp.prefab.ron");
    assert!(p.root.join("assets/prefabs/lamp.prefab.ron").is_file());
    // Editing the instance is an override, flagged as such; the file is untouched.
    let before = std::fs::read_to_string(p.root.join("assets/prefabs/lamp.prefab.ron")).unwrap();
    let r = p.call("set_component_property", json!({ "entity": "Lamp/Bulb", "component": "Transform", "path": "translation.y", "value": 2.0 }));
    assert_eq!(r.ok()["results"][0]["prefab_override"], true);
    assert!(
        r.ok()["note"]
            .as_str()
            .unwrap()
            .contains("prefab file is unchanged")
    );
    assert_eq!(
        std::fs::read_to_string(p.root.join("assets/prefabs/lamp.prefab.ron")).unwrap(),
        before
    );
    let info = p.call("inspect_entity", json!({ "entity": "Lamp/Bulb" }));
    assert_eq!(info.ok()["prefab"]["is_root"], false);
    assert!(
        info.ok()["prefab"]["edit_rule"]
            .as_str()
            .unwrap()
            .contains("instance overrides")
    );
    // Applying to the source needs the dangerous permission (off by default)…
    assert_eq!(
        p.call("apply_prefab_overrides", json!({ "entity": "Lamp" }))
            .code(),
        "PERMISSION_DENIED"
    );
    // …and then the user's approval; denial is reported and nothing changes.
    p.w().resource_mut::<McpState>().settings.allow_dangerous = true;
    let (tx, rx) = crossbeam_channel::bounded(1);
    let sender = p.w().resource::<McpState>().sender();
    sender.send(mcp::Inbound { message: json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": "apply_prefab_overrides", "arguments": { "entity": "Lamp" } } }), session: None, reply: tx }).unwrap();
    p.frames(2);
    let approval = p
        .w()
        .resource::<McpState>()
        .approvals
        .first()
        .cloned()
        .expect("pending approval");
    assert!(approval.summary.contains("lamp.prefab.ron"));
    assert!(approval.warnings.iter().any(|w| w.contains("instance")));
    p.w().resource_mut::<McpState>().decide(approval.id, false);
    p.frames(2);
    let reply = rx.try_recv().unwrap().unwrap();
    let text: Value =
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["error"]["code"], "USER_DENIED");
    assert_eq!(
        std::fs::read_to_string(p.root.join("assets/prefabs/lamp.prefab.ron")).unwrap(),
        before
    );
    // Revert the override.
    p.call("revert_prefab_overrides", json!({ "entity": "Lamp" }))
        .ok();
    let b = p.named("Bulb").unwrap();
    assert_eq!(p.w().get::<Transform>(b).unwrap().translation.y, 1.0);
}

#[test]
fn large_deletions_need_confirmation() {
    let mut p = project();
    p.call("place_objects", json!({ "preset": "cube", "name_prefix": "Crate", "positions": (0..15).map(|i| json!([i as f32, 0.5, 5.0])).collect::<Vec<_>>() })).ok();
    let names: Vec<String> = (1..=15).map(|i| format!("Crate_{i}")).collect();
    let objects = p.objects();
    let (tx, rx) = crossbeam_channel::bounded(1);
    let sender = p.w().resource::<McpState>().sender();
    sender.send(mcp::Inbound { message: json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "delete_entities", "arguments": { "entities": names } } }), session: None, reply: tx }).unwrap();
    p.frames(2);
    assert_eq!(p.objects(), objects, "nothing deleted before approval");
    let a = p
        .w()
        .resource::<McpState>()
        .approvals
        .first()
        .cloned()
        .unwrap();
    assert!(a.summary.contains("delete 15 objects"));
    p.w().resource_mut::<McpState>().decide(a.id, true);
    p.frames(2);
    let reply = rx.try_recv().unwrap().unwrap();
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(p.objects(), objects - 15);
    // Undoable as one step.
    p.call("undo", json!({})).ok();
    assert_eq!(p.objects(), objects);
    // Small deletions are routine: no confirmation.
    p.call("delete_entities", json!({ "entities": ["Crate_1"] }))
        .ok();
    assert_eq!(p.objects(), objects - 1);
}

#[test]
fn permissions_gate_editing() {
    let mut p = project();
    p.w().resource_mut::<McpState>().settings.allow_edit = false;
    let r = p.call("create_entity", json!({ "preset": "cube" }));
    assert_eq!(r.code(), "PERMISSION_DENIED");
    assert!(
        r.v["error"]["suggestion"]
            .as_str()
            .unwrap()
            .contains("MCP / AI Integration")
    );
    p.call("inspect_scene", json!({})).ok(); // reads still work
}

// =====================================================================
// Phase 3 — visual AI and runtime
// =====================================================================

#[test]
fn screenshots_report_headless_sessions_clearly_and_debug_layers_toggle() {
    let mut p = project();
    let r = p.call("capture_viewport", json!({ "quality": "low" }));
    assert_eq!(r.code(), "CAPTURE_UNAVAILABLE");
    assert_eq!(r.images, 0);
    // Overlays requested for a capture are restored even when it fails.
    let before = p
        .w()
        .resource::<becy_editor::physics::PhysicsDebugView>()
        .clone();
    let _ = p.call(
        "capture_viewport",
        json!({ "debug_layers": ["contacts", "bounds"] }),
    );
    assert_eq!(
        *p.w().resource::<becy_editor::physics::PhysicsDebugView>(),
        before
    );
    let r = p.call(
        "set_debug_layers",
        json!({ "layers": { "bounds": true, "navmesh": false } }),
    );
    assert_eq!(r.ok()["layers"]["bounds"], true);
    assert!(
        p.w()
            .resource::<becy_editor::physics::PhysicsDebugView>()
            .bounds
    );
    assert!(
        !p.w()
            .resource::<becy_editor::nav_edit::NavDebugView>()
            .nav_mesh
    );
    assert_eq!(
        p.call("set_debug_layers", json!({ "layers": { "xray": true } }))
            .code(),
        "UNKNOWN_LAYER"
    );
    // Investigation still returns the facts without a picture.
    let r = p.call(
        "investigate_visual_issue",
        json!({ "problem": "The Cube is floating above the Ground" }),
    );
    let v = r.ok();
    assert_eq!(v["capture_error"]["code"], "CAPTURE_UNAVAILABLE");
    assert!(
        v["areas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "physics")
    );
    assert_eq!(v["entities"][0]["name"], "Cube");
}

#[test]
fn play_step_watch_and_stop() {
    let mut p = project();
    let r = p.call("play", json!({}));
    assert_eq!(r.ok()["play_state"], "playing");
    assert_eq!(p.call("save_scene", json!({})).code(), "PLAY_MODE");
    // Edits in Play mode are runtime-only.
    let r = p.call(
        "set_transform",
        json!({ "entities": ["Cube"], "position": [0, 9, 0] }),
    );
    assert_eq!(r.ok()["runtime_only"], true);
    let r = p.call(
        "watch_property",
        json!({ "entity": "Cube", "component": "Transform", "path": "translation.y" }),
    );
    let watch = r.ok()["watch_id"].as_u64().unwrap();
    assert_eq!(r.ok()["current"], 9.0);
    p.call(
        "set_transform",
        json!({ "entities": ["Cube"], "by": [0, -1, 0] }),
    )
    .ok();
    p.frames(2);
    let w = p.call("read_watches", json!({ "watch_id": watch }));
    let samples = w.ok()["watches"][0]["samples"].as_array().unwrap().clone();
    assert!(samples.iter().any(|s| s["value"] == 8.0), "{samples:?}");
    p.call("pause", json!({})).ok();
    let r = p.call("step", json!({ "frames": 3 }));
    assert_eq!(r.ok()["play_state"], "paused");
    let r = p.call("set_time_scale", json!({ "scale": 0.5 }));
    assert_eq!(r.ok()["time_scale"], 0.5);
    let state = p.call("get_runtime_state", json!({}));
    assert_eq!(state.ok()["primary"]["profile"], "Play");
    let m = p.call("get_runtime_messages", json!({}));
    assert!(
        m.ok()["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == "CollisionStart")
    );
    let r = p.call("stop", json!({}));
    assert_eq!(r.ok()["play_state"], "edit");
    let e = p.named("Cube").unwrap();
    assert_eq!(
        p.w().get::<Transform>(e).unwrap().translation.y,
        0.5,
        "the scene is restored on stop"
    );
    p.call("remove_watch", json!({})).ok();
    let logs = p.call("get_logs", json!({ "level": "info", "contains": "stop" }));
    assert!(!logs.ok()["lines"].as_array().unwrap().is_empty());
}

// =====================================================================
// Phase 4/5 — diagnostics and authoring
// =====================================================================

#[test]
fn validation_and_diagnosis_find_real_problems() {
    let mut p = project();
    p.call("create_entity", json!({ "preset": "sphere", "name": "Ball", "position": [0, 3, 0], "components": { "PhysicsBody": null } })).ok();
    p.call(
        "create_gameplay_entity",
        json!({ "role": "enemy", "name": "Enemy_03", "position": [5, 1, 0], "tags": [] }),
    )
    .ok();
    let r = p.call("validate_scene", json!({}));
    let codes: Vec<String> = r.ok()["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap().to_string())
        .collect();
    assert!(
        codes.contains(&"BODY_WITHOUT_COLLIDER".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"AI_TARGET_TAG_UNUSED".to_string()),
        "{codes:?}"
    );
    assert!(codes.contains(&"NO_NAVMESH".to_string()), "{codes:?}");
    // Diagnosis gathers the navigation facts for the AI to reason about.
    let d = p.call(
        "diagnose_scene_issue",
        json!({ "problem": "Enemy_03 is not walking toward the player" }),
    );
    let v = d.ok();
    assert!(
        v["areas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a == "navigation")
    );
    assert_eq!(v["entities"][0]["name"], "Enemy_03");
    assert_eq!(v["facts"]["agents"][0]["target_tag"], "Player");
    assert_eq!(
        v["facts"]["agents"][0]["objects_with_target_tag"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "nobody carries the target tag"
    );
    // Fix it editor-natively, verify.
    p.call(
        "create_gameplay_entity",
        json!({ "role": "player", "position": [0, 1, 0] }),
    )
    .ok();
    p.call(
        "add_component",
        json!({ "entity": "Ground", "component": "NavMeshSurface" }),
    )
    .ok();
    let r = p.call("validate_scene", json!({}));
    let codes: Vec<String> = r.ok()["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap().to_string())
        .collect();
    assert!(
        !codes.contains(&"AI_TARGET_TAG_UNUSED".to_string())
            && !codes.contains(&"NO_NAVMESH".to_string()),
        "{codes:?}"
    );
    // Floating: support below is measured.
    p.call(
        "set_transform",
        json!({ "entities": ["Cube"], "position": [0, 3, 0] }),
    )
    .ok();
    p.frames(1);
    let d = p.call(
        "diagnose_scene_issue",
        json!({ "problem": "the Cube is floating", "entities": ["Cube"] }),
    );
    let support = &d.ok()["entities"][0]["support_below"];
    assert_eq!(
        support["reading"], "floating above the surface",
        "{support}"
    );
    // The task context follows the work.
    let t = p.rpc("resources/read", json!({ "uri": "becy://task" }));
    let task: Value =
        serde_json::from_str(t["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert!(!task["changes"].as_array().unwrap().is_empty());
}

#[test]
fn level_design_place_scatter_and_camera() {
    let mut p = project();
    let objects = p.objects();
    let undo_before = p.undo_len();
    let r = p.call("place_objects", json!({ "preset": "empty", "name_prefix": "EnemySpawn", "components": { "SpawnPoint": null }, "scatter": { "center": [0, 0, 0], "radius": 4, "count": 20, "min_spacing": 0.5, "seed": 3 }, "random_yaw": true }));
    assert_eq!(r.ok()["created"].as_array().unwrap().len(), 20);
    assert_eq!(p.objects(), objects + 20);
    assert_eq!(
        p.undo_len(),
        undo_before + 1,
        "one undo step for the whole placement"
    );
    let spawns = p.call("find_entities", json!({ "component": "SpawnPoint" }));
    assert_eq!(spawns.ok()["matches"], 20);
    // Deterministic.
    p.call("undo", json!({})).ok();
    assert_eq!(p.objects(), objects);
    // Camera behind the player.
    p.call(
        "create_gameplay_entity",
        json!({ "role": "player", "position": [0, 1, 0] }),
    )
    .ok();
    p.frames(1);
    let r = p.call(
        "setup_camera",
        json!({ "target": "Player", "mode": "behind", "distance": 5, "height": 2 }),
    );
    let pos = r.ok()["world_position"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap() as f32)
        .collect::<Vec<_>>();
    assert!(pos[2] > 4.0, "behind (the player faces -Z): {pos:?}");
    let cam = p.named("Camera").unwrap();
    assert!(
        p.w().get::<Transform>(cam).unwrap().forward().z < 0.0,
        "looks at the player"
    );
}

#[test]
fn snap_to_ground_fixes_floating_props() {
    let mut p = project();
    p.call(
        "create_entity",
        json!({ "preset": "cube", "name": "Rock", "position": [2, 4, 2] }),
    )
    .ok();
    p.frames(2); // bounds
    let r = p.call("snap_to_ground", json!({ "entities": ["Rock"] }));
    let moved = r.ok()["moved"][0].clone();
    assert_eq!(moved["surface"], "Ground", "{moved}");
    let e = p.named("Rock").unwrap();
    assert!(
        (p.w().get::<Transform>(e).unwrap().translation.y - 0.5).abs() < 0.05,
        "{moved}"
    );
    // Undoable.
    p.call("undo", json!({})).ok();
    assert_eq!(p.w().get::<Transform>(e).unwrap().translation.y, 4.0);
}

// =====================================================================
// Transport — real HTTP, auth, and the stdio bridge
// =====================================================================

#[test]
fn http_transport_end_to_end() {
    let mut p = project();
    let token = "becy_test_token_0123456789abcdef0123456789".to_string();
    let sender = p.w().resource::<McpState>().sender();
    let handle = mcp::server::start(0, token.clone(), true, sender).expect("server starts");
    let port = handle.port;
    let t2 = token.clone();
    let client = std::thread::spawn(move || {
        let ok = mcp::server::test_connection(port, &t2);
        let wrong = mcp::server::post(port, "nope", None, "{}", std::time::Duration::from_secs(5))
            .map(|r| r.status);
        let call = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "create_entity", "arguments": { "preset": "cube", "name": "From HTTP" } } });
        let created = mcp::server::post(
            port,
            &t2,
            None,
            &call.to_string(),
            std::time::Duration::from_secs(10),
        )
        .map(|r| r.body);
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let notified = mcp::server::post(
            port,
            &t2,
            None,
            &note.to_string(),
            std::time::Duration::from_secs(10),
        )
        .map(|r| r.status);
        (ok, wrong, created, notified)
    });
    while !client.is_finished() {
        p.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let (ok, wrong, created, notified) = client.join().unwrap();
    assert!(
        ok.unwrap().starts_with("OK"),
        "initialize + tools/list over HTTP"
    );
    assert_eq!(wrong.unwrap(), 401, "token required");
    assert!(created.unwrap().contains("From HTTP"));
    assert_eq!(
        notified.unwrap(),
        202,
        "notifications are accepted without a body"
    );
    assert!(
        p.named("From HTTP").is_some(),
        "the HTTP call edited the editor's scene"
    );
    assert!(
        p.w()
            .resource::<McpState>()
            .clients
            .iter()
            .any(|c| c.name == "becy-self-test")
    );
    handle.stop();
}

#[test]
fn bridge_answers_when_becy_is_not_running() {
    let dir = std::env::temp_dir().join(format!("becy_bridge_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(&dir).unwrap();
    let session = std::sync::Mutex::new(None);
    let init = mcp::bridge::forward(&dir, &session, &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }).to_string()).unwrap();
    let v: Value = serde_json::from_str(&init).unwrap();
    assert_eq!(v["result"]["serverInfo"]["name"], "becy");
    assert!(
        v["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("not running")
    );
    let call = mcp::bridge::forward(&dir, &session, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "get_context" } }).to_string()).unwrap();
    assert!(call.contains("BECY_NOT_RUNNING"));
    assert!(
        mcp::bridge::forward(
            &dir,
            &session,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string()
        )
        .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

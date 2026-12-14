//! MCP over JSON-RPC 2.0: lifecycle, tools, resources, prompts. Transport
//! independent (the HTTP server and the tests feed messages through the
//! [`super::pump`]).

use super::{ClientInfo, Job, McpState, Outcome, Reply, ToolError, resources, tools};
use bevy::prelude::*;
use serde_json::{Value, json};
use std::time::Instant;

/// Taught to every client at `initialize` (and in becy://guide).
pub const INSTRUCTIONS: &str = r#"You are connected to Becy, a visual game editor for Rust + Bevy. Becy is the source of truth: operate the editor, don't just write files.

DECISION TREE
1. Project/scene/editor operation (create/move/configure objects, lights, cameras, colliders, materials, prefab instances, UI layout, audio sources, terrain, animation configuration, level design)? → Use Becy tools. Do NOT write Rust that spawns or configures things the scene can represent.
2. Gameplay logic that does not exist yet (new behaviour, system, custom component, procedural generation, custom AI)? → Rust: search_source / find_definition / read_source_file, edit code, cargo_run_task {task: check, wait: true}, then configure the scene with Becy tools and playtest.
3. Mixed (e.g. "an enemy that chases the player")? → Editor first (create/configure with built-in components such as NavAgent + AiController), code only for behaviour that is genuinely missing, then configure + test.

WORKFLOW
- Orient: get_context (or becy://context). Read get_capabilities once per session.
- Inspect before changing: inspect_scene (filters!), find_entities, find_entities_in_region, inspect_entity, get_entity_relationships, search_assets.
- Reuse existing content: search_assets → instantiate_prefab / assign_asset. Create new assets only if nothing fits.
- Edit with editor operations: create_entity, set_transform, add_component, set_component_property, set_scene_setting… Each call is atomic and one undo step ('AI: …' in the user's history). Group multi-step work with begin_transaction/commit_transaction or apply_operations; use preview_operations to dry-run risky changes.
- Prefabs: edits on instances are overrides. Only apply_prefab_overrides changes the prefab for all instances — only when the user asked for that.
- Verify, don't trust 'ok': inspect again, validate_scene, play/step + watch_property, capture_viewport. Save with save_scene when the work is done (or when the user wants it saved).
- Report exactly what changed (the 'changes' lists) and how to undo.

VISUAL BUGS: capture (low quality) → diagnose_scene_issue / investigate_visual_issue → inspect → smallest editor-native fix → capture again (label 'after') → compare → report. Turn on debug layers (colliders, navmesh, ai…) before capturing physics/navigation problems. Use regions for close-ups; high quality only for final verification.

RUNTIME BUGS: play {frames: N} or step {frames: N}, watch_property, get_runtime_messages, get_logs, diagnose_runtime_issue, then stop and fix the scene/config; write code only if behaviour is missing.

SAFETY: Large deletions, prefab source changes and builds need the user's approval in Becy (wait; don't retry on USER_DENIED). Errors carry {code, message, suggestion}: follow the suggestion. Keep set_task updated on long tasks."#;

pub enum Handled {
    Reply(Option<Value>),
    Pending {
        id: Value,
        job: Job,
        tool: String,
        target: String,
    },
}

fn ok(id: &Value, result: Value) -> Handled {
    Handled::Reply(Some(
        json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    ))
}

pub fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A finished tool call as a JSON-RPC response.
pub fn tool_result_message(id: &Value, result: Result<Reply, ToolError>) -> Value {
    let result = match result {
        Ok(reply) => {
            let mut data = reply.data;
            if data.is_object() && data.get("ok").is_none() {
                data["ok"] = json!(true);
            }
            let mut content = vec![json!({ "type": "text", "text": data.to_string() })];
            for img in reply.images {
                content.push(json!({ "type": "image", "data": super::base64(&img.png), "mimeType": "image/png" }));
            }
            json!({ "content": content, "isError": false })
        }
        Err(e) => {
            json!({ "content": [{ "type": "text", "text": e.to_json().to_string() }], "isError": true })
        }
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn handle(world: &mut World, msg: &Value, session: Option<&str>) -> Handled {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    // Responses from the client (we send no requests) and notifications.
    let Some(id) = id else {
        return Handled::Reply(None);
    };
    if msg.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") || method.is_empty() {
        return Handled::Reply(Some(rpc_error(&id, -32600, "invalid JSON-RPC request")));
    }
    if let Some(s) = session {
        let mut st = world.resource_mut::<McpState>();
        if let Some(c) = st.clients.iter_mut().find(|c| c.session == s) {
            c.last_seen = Some(Instant::now());
            c.requests += 1;
        }
    }
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(super::PROTOCOL_VERSIONS[0]);
            let version = if super::PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                super::PROTOCOL_VERSIONS[0]
            };
            let name = params
                .pointer("/clientInfo/name")
                .and_then(|v| v.as_str())
                .unwrap_or("mcp-client")
                .chars()
                .take(60)
                .collect::<String>();
            let cv = params
                .pointer("/clientInfo/version")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(30)
                .collect::<String>();
            {
                let mut st = world.resource_mut::<McpState>();
                let sid = session.unwrap_or("local").to_string();
                st.clients.retain(|c| c.session != sid);
                st.clients.push(ClientInfo {
                    session: sid,
                    name: name.clone(),
                    version: cv,
                    protocol: version.to_string(),
                    last_seen: Some(Instant::now()),
                    requests: 1,
                });
                if st.clients.len() > 16 {
                    st.clients.remove(0);
                }
            }
            world
                .resource::<crate::state::ConsoleLog>()
                .info(format!("MCP: {name} connected"));
            ok(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false }, "resources": { "listChanged": false, "subscribe": false }, "prompts": { "listChanged": false }, "logging": {} },
                    "serverInfo": { "name": "becy", "title": "Becy Editor", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => ok(&id, json!({})),
        "logging/setLevel" => ok(&id, json!({})),
        "tools/list" => {
            let list: Vec<Value> = tools::all().iter().map(|t| json!({ "name": t.name, "title": t.title(), "description": t.description(), "inputSchema": t.input_schema(), "annotations": t.annotations() })).collect();
            ok(&id, json!({ "tools": list }))
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(|n| n.as_str()) else {
                return Handled::Reply(Some(rpc_error(&id, -32602, "tools/call needs 'name'")));
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let client = world.resource::<McpState>().client_name(session);
            match super::call_tool(world, name, &args, &client) {
                Ok(Outcome::Ready(r)) => Handled::Reply(Some(tool_result_message(&id, Ok(r)))),
                Ok(Outcome::Pending(job)) => Handled::Pending {
                    id,
                    job,
                    tool: name.to_string(),
                    target: tools::target_label(&args),
                },
                Err(e) => Handled::Reply(Some(tool_result_message(&id, Err(e)))),
            }
        }
        "resources/list" => {
            let list: Vec<Value> = resources::RESOURCES.iter().map(|(uri, name, desc)| json!({ "uri": uri, "name": name, "description": desc, "mimeType": "application/json" })).collect();
            ok(&id, json!({ "resources": list }))
        }
        "resources/templates/list" => ok(
            &id,
            json!({ "resourceTemplates": [
                { "uriTemplate": "becy://entity/{id}", "name": "Entity", "description": "inspect_entity for an id, name or path", "mimeType": "application/json" },
                { "uriTemplate": "becy://asset/{path}", "name": "Asset", "description": "inspect_asset for a path relative to assets/", "mimeType": "application/json" },
            ] }),
        ),
        "resources/read" => {
            let Some(uri) = params.get("uri").and_then(|u| u.as_str()) else {
                return Handled::Reply(Some(rpc_error(&id, -32602, "resources/read needs 'uri'")));
            };
            let value = if let Some(r) = uri.strip_prefix("becy://entity/") {
                let r = percent_decode(r);
                match super::query::resolve(world, &r) {
                    Ok(e) => Some(tools::entity::entity_report(world, e, &json!({}))),
                    Err(e) => Some(e.to_json()),
                }
            } else if let Some(p) = uri.strip_prefix("becy://asset/") {
                let p = percent_decode(p);
                match tools::find("inspect_asset").map(|t| {
                    (t.handler)(
                        world,
                        &json!({ "asset": p }),
                        &mut super::CallCx {
                            client: String::new(),
                            dry_run: false,
                        },
                    )
                }) {
                    Some(Ok(Outcome::Ready(r))) => Some(r.data),
                    Some(Err(e)) => Some(e.to_json()),
                    _ => None,
                }
            } else {
                resources::read(world, uri)
            };
            match value {
                Some(v) => ok(
                    &id,
                    json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": v.to_string() }] }),
                ),
                None => Handled::Reply(Some(rpc_error(
                    &id,
                    -32002,
                    &format!("resource not found: {uri}"),
                ))),
            }
        }
        "prompts/list" => ok(
            &id,
            json!({ "prompts": [
                { "name": "becy_workflow", "title": "Work in Becy", "description": "How to work on this project through Becy (editor-first decision tree)." },
                { "name": "fix_visual_bug", "title": "Fix a visual bug", "description": "Screenshot → diagnose → smallest fix → screenshot → verify.", "arguments": [{ "name": "problem", "description": "what looks wrong", "required": true }] },
                { "name": "build_scene", "title": "Build a scene from existing assets", "description": "Search assets, place and arrange, light, add colliders, verify.", "arguments": [{ "name": "request", "description": "what to build", "required": true }] },
                { "name": "debug_gameplay", "title": "Debug gameplay", "description": "Run, observe, inspect runtime state, fix configuration.", "arguments": [{ "name": "problem", "description": "what goes wrong", "required": true }] },
            ] }),
        ),
        "prompts/get" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let arg = |k: &str| {
                params
                    .pointer(&format!("/arguments/{k}"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            let text = match name {
                "becy_workflow" => INSTRUCTIONS.to_string(),
                "fix_visual_bug" => format!(
                    "In Becy: {}\n\nFollow the visual debugging loop: 1) investigate_visual_issue with the problem (or capture_viewport quality low + diagnose_scene_issue). 2) Inspect the involved objects, their transforms, materials/assets, lights, cameras and environment as relevant. 3) Decide the most likely cause from the facts. 4) Apply the smallest editor-native fix (no Rust unless behaviour is missing). 5) capture_viewport with label 'after' and compare. 6) validate_scene. 7) Report exactly what changed and how to undo it.",
                    arg("problem")
                ),
                "build_scene" => format!(
                    "In Becy: {}\n\nUse existing content: search_assets (prefabs, models, materials) and get_asset_preview to choose. begin_transaction, then instantiate_prefab / place_objects / create_entity, arrange with set_transform and snap_to_ground, add lights (create_entity presets) and colliders (add_component PhysicsCollider) and interaction points (create_gameplay_entity), commit_transaction. capture_viewport to check the composition, iterate with small changes, validate_scene, then save_scene.",
                    arg("request")
                ),
                "debug_gameplay" => format!(
                    "In Becy: {}\n\nInspect the involved objects and their configuration (inspect_entity, diagnose_runtime_issue). play {{frames: 120}} or step, watch_property on the relevant values, get_runtime_messages and get_logs, capture_debug_view for physics/navigation/AI. pause and inspect. Stop, fix the scene/configuration, and retest. Only write Rust if the behaviour itself is missing.",
                    arg("problem")
                ),
                _ => {
                    return Handled::Reply(Some(rpc_error(
                        &id,
                        -32602,
                        &format!("unknown prompt '{name}'"),
                    )));
                }
            };
            ok(
                &id,
                json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": text } }] }),
            )
        }
        _ => Handled::Reply(Some(rpc_error(
            &id,
            -32601,
            &format!("method not found: {method}"),
        ))),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

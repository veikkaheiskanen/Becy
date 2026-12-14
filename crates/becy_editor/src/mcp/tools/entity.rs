//! ENTITY, COMPONENT and PREFAB tools: inspect, query, create, edit through
//! editor commands (undoable, dirty-tracked, prefab-aware).

use super::*;
use crate::history::{self, DespawnObjects, Reparent, SetComponent, SpawnObjects};
use crate::mcp::{McpState, query, reflect_json};
use crate::state::*;
use becy_runtime::prefab::{PrefabInstance, PrefabLink};
use becy_runtime::{EditorId, EntityIndex, SceneObject, Tags};
use std::any::TypeId;

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "inspect_entity",
            category: Category::Entity,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Everything about one object without reading scene files: id, name, path, parent, children, scene, transform (local + world), components with values, asset references, prefab source and overrides, runtime state.",
            params: const {
                &[
                    req(
                        "entity",
                        Ty::Str,
                        "id, unique name, or hierarchy path 'Parent/Child'",
                    ),
                    opt("components", Ty::StrList, "only these component types"),
                    opt(
                        "values",
                        Ty::Bool,
                        "include component values (default true)",
                    ),
                    opt(
                        "schema",
                        Ty::Bool,
                        "include each component's editable field schema (default false)",
                    ),
                ]
            },
            returns: "entity object",
            example: "{\"entity\": \"Player\"}",
            handler: inspect_entity,
            risk: None,
        },
        ToolDef {
            name: "find_entities",
            category: Category::Entity,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Find objects by name / component / tag / asset / prefab, paginated. Prefer this over reading whole scenes.",
            params: const {
                &[
                    opt(
                        "name",
                        Ty::Str,
                        "name contains (case-insensitive); 'Rock*' = starts with",
                    ),
                    opt("component", Ty::Str, "has this component"),
                    opt("tag", Ty::Str, "has this tag"),
                    opt("asset", Ty::Str, "uses an asset whose path contains this"),
                    opt("prefab", Ty::Str, "instance of this prefab (path contains)"),
                    opt("under", Ty::Str, "descendants of this entity"),
                    opt(
                        "include_runtime",
                        Ty::Bool,
                        "Play mode: include runtime spawns",
                    ),
                    opt("offset", Ty::Int, "pagination offset"),
                    opt("limit", Ty::Int, "max results (default 50)"),
                ]
            },
            returns: "{ matches, entities: [summary], next_offset }",
            example: "{\"name\": \"Enemy\", \"component\": \"NavAgent\"}",
            handler: find_entities,
            risk: None,
        },
        ToolDef {
            name: "find_entities_in_region",
            category: Category::Entity,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Spatial query: objects within a radius of a point or entity, inside a box, or visible in the camera frustum. Sorted by distance. Essential for map debugging ('everything within 10 m of the player').",
            params: const {
                &[
                    req(
                        "shape",
                        Ty::Enum(&["sphere", "box", "frustum"]),
                        "region shape",
                    ),
                    opt("near", Ty::Str, "sphere centre = this entity"),
                    opt("center", Ty::Vec3, "sphere centre (world)"),
                    opt("radius", Ty::Num, "sphere radius in metres (default 10)"),
                    opt("min", Ty::Vec3, "box min corner"),
                    opt("max", Ty::Vec3, "box max corner"),
                    opt(
                        "camera",
                        Ty::Enum(&["editor", "game"]),
                        "frustum of the editor (default) or the active game camera",
                    ),
                    opt("component", Ty::Str, "also filter by component"),
                    opt("name", Ty::Str, "also filter by name"),
                    opt("include_runtime", Ty::Bool, "include runtime spawns"),
                    opt("limit", Ty::Int, "max results (default 50)"),
                ]
            },
            returns: "{ matches, entities: [summary + distance] }",
            example: "{\"shape\": \"sphere\", \"near\": \"Player\", \"radius\": 10}",
            handler: in_region,
            risk: None,
        },
        ToolDef {
            name: "get_entity_relationships",
            category: Category::Entity,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "How an object connects to the rest: parent chain, children, prefab source and sibling instances, objects it references, objects that reference it, assets it uses.",
            params: const { &[req("entity", Ty::Str, "entity")] },
            returns: "{ ancestors, children, prefab, references, referenced_by, assets }",
            example: "{\"entity\": \"Enemy_03\"}",
            handler: relationships,
            risk: None,
        },
        ToolDef {
            name: "create_entity",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Create a scene object from a preset (empty, cube, sphere, plane, cylinder, capsule, torus, point_light, directional_light, spot_light, area_light, camera) or a Create-menu template (e.g. 'Gameplay/Enemy', see get_capabilities), with name, parent, transform, components and tags — all one undo step. Use this instead of writing spawn code.",
            params: const {
                &[
                    opt("name", Ty::Str, "object name"),
                    opt("preset", Ty::Str, "preset (default empty)"),
                    opt(
                        "template",
                        Ty::Str,
                        "Create-menu entry path instead of a preset",
                    ),
                    opt("parent", Ty::Str, "parent entity"),
                    opt("position", Ty::Vec3, "local position"),
                    opt(
                        "rotation",
                        Ty::Any,
                        "{\"euler_deg\": [x,y,z]} or quaternion",
                    ),
                    opt("scale", Ty::Any, "number or [x,y,z]"),
                    opt(
                        "look_at",
                        Ty::Any,
                        "point [x,y,z] or entity to face (lights, cameras)",
                    ),
                    opt(
                        "components",
                        Ty::Obj,
                        "{ \"ComponentType\": {field values} | null for defaults }",
                    ),
                    opt("tags", Ty::StrList, "tags"),
                    opt("select", Ty::Bool, "select it in the editor (default true)"),
                ]
            },
            returns: "{ id, entity summary, changes }",
            example: "{\"preset\": \"point_light\", \"name\": \"Table Light\", \"position\": [0, 2.5, 0], \"components\": {\"LightKind\": {\"Point\": {\"intensity\": 800000}}}}",
            handler: create_entity,
            risk: None,
        },
        ToolDef {
            name: "duplicate_entities",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Duplicate objects (with children, prefab links kept), optionally offset and repeated.",
            params: const {
                &[
                    req("entities", Ty::StrList, "entities to duplicate"),
                    opt(
                        "offset",
                        Ty::Vec3,
                        "move each copy by this (cumulative for count > 1)",
                    ),
                    opt("count", Ty::Int, "copies per object (default 1, max 50)"),
                ]
            },
            returns: "{ created: [summary] }",
            example: "{\"entities\": [\"Crate\"], \"offset\": [1.5, 0, 0], \"count\": 3}",
            handler: duplicate,
            risk: None,
        },
        ToolDef {
            name: "delete_entities",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Delete objects and their children (undoable). Warns about objects referenced by others and prefab-instance parts. Large deletions need the user's confirmation.",
            params: const { &[req("entities", Ty::StrList, "entities to delete")] },
            returns: "{ deleted, warnings }",
            example: "{\"entities\": [\"Old Crate\"]}",
            handler: delete,
            risk: Some(delete_risk),
        },
        ToolDef {
            name: "reparent_entity",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Move an object under another parent (or to the root with parent null), keeping its world transform.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity"),
                    opt(
                        "parent",
                        Ty::Str,
                        "new parent; omit/null for the scene root",
                    ),
                    opt("index", Ty::Int, "position among siblings"),
                ]
            },
            returns: "{ entity }",
            example: "{\"entity\": \"Weapon\", \"parent\": \"Player/Hand\"}",
            handler: reparent,
            risk: None,
        },
        ToolDef {
            name: "rename_entity",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Rename an object.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity"),
                    req("name", Ty::Str, "new name"),
                ]
            },
            returns: "{ entity }",
            example: "{\"entity\": \"Cube\", \"name\": \"Table\"}",
            handler: rename,
            risk: None,
        },
        ToolDef {
            name: "set_transform",
            category: Category::Entity,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Move / rotate / scale objects, in local or world space, absolutely or relatively (by), or turn them to face a point/entity. Gizmos and viewport update immediately.",
            params: const {
                &[
                    req("entities", Ty::StrList, "one or more entities"),
                    opt("position", Ty::Vec3, "new position"),
                    opt(
                        "rotation",
                        Ty::Any,
                        "{\"euler_deg\": [x,y,z]} or quaternion",
                    ),
                    opt("scale", Ty::Any, "number or [x,y,z]"),
                    opt("by", Ty::Vec3, "move by this offset (relative)"),
                    opt(
                        "rotate_by_deg",
                        Ty::Vec3,
                        "rotate by these Euler degrees (relative)",
                    ),
                    opt("look_at", Ty::Any, "point [x,y,z] or entity to face"),
                    opt(
                        "space",
                        Ty::Enum(&["local", "world"]),
                        "position/rotation space (default world)",
                    ),
                ]
            },
            returns: "{ entities: [{ id, before, after }] }",
            example: "{\"entities\": [\"Enemy_01\"], \"position\": [4, 0, -2], \"look_at\": \"Player\"}",
            handler: set_transform,
            risk: Some(bulk_risk),
        },
        ToolDef {
            name: "add_component",
            category: Category::Component,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Add a component (any reflected type: built-in or the game's own) with optional initial field values.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity"),
                    req(
                        "component",
                        Ty::Str,
                        "component type, e.g. PhysicsCollider, Health",
                    ),
                    opt(
                        "value",
                        Ty::Any,
                        "initial field values (partial object), applied over the default",
                    ),
                ]
            },
            returns: "{ component value }",
            example: "{\"entity\": \"Enemy_01\", \"component\": \"PhysicsCollider\", \"value\": {\"shape\": {\"Capsule\": {\"radius\": 0.4, \"length\": 1.0}}}}",
            handler: add_component,
            risk: None,
        },
        ToolDef {
            name: "remove_component",
            category: Category::Component,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Remove a component from an object.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity"),
                    req("component", Ty::Str, "component type"),
                ]
            },
            returns: "{ removed }",
            example: "{\"entity\": \"Crate\", \"component\": \"PhysicsBody\"}",
            handler: remove_component,
            risk: None,
        },
        ToolDef {
            name: "set_component_property",
            category: Category::Component,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Set one property of a component by path (empty path = partial update of the whole component). On prefab instances this creates an instance override (the prefab file is NOT changed). Values: numbers, [x,y,z], '#rrggbb' colours, {\"euler_deg\": [...]} rotations, asset paths for asset fields, entity names/ids for object references, enum variants as \"Variant\" or {\"Variant\": {...}}.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity (or use 'entities' for several)"),
                    opt(
                        "entities",
                        Ty::StrList,
                        "apply the same change to several entities",
                    ),
                    req("component", Ty::Str, "component type"),
                    opt(
                        "path",
                        Ty::Str,
                        "property path, e.g. 'maximum', 'translation.y', 'shape.radius', 'base_color'",
                    ),
                    req("value", Ty::Any, "new value"),
                ]
            },
            returns: "{ before, after, prefab_override }",
            example: "{\"entity\": \"Enemy_03\", \"component\": \"Health\", \"path\": \"maximum\", \"value\": 200}",
            handler: set_property,
            risk: Some(bulk_risk),
        },
        ToolDef {
            name: "list_component_types",
            category: Category::Component,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "The component catalog (built-in and game components), by category, with one-line docs.",
            params: const {
                &[
                    opt("query", Ty::Str, "name contains"),
                    opt(
                        "category",
                        Ty::Str,
                        "category prefix, e.g. Physics, Rendering, Gameplay",
                    ),
                    opt("limit", Ty::Int, "max (default 100)"),
                ]
            },
            returns: "{ components: [{ type, category, doc }] }",
            example: "{\"query\": \"light\"}",
            handler: list_types,
            risk: None,
        },
        ToolDef {
            name: "describe_component_type",
            category: Category::Component,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Field schema of a component type: names, types, docs, ranges, units, enum variants, which fields are read-only, and its default value.",
            params: const { &[req("component", Ty::Str, "component type")] },
            returns: "{ type, fields, default }",
            example: "{\"component\": \"PhysicsCollider\"}",
            handler: describe_type,
            risk: None,
        },
        // ---------------------------------------------------------------- prefabs
        ToolDef {
            name: "instantiate_prefab",
            category: Category::Prefab,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Place an instance of a prefab (or a scene/model file) in the scene, linked to its source. Prefer reusing existing prefabs over building objects by hand.",
            params: const {
                &[
                    req("asset", Ty::Str, "prefab/model path (see search_assets)"),
                    opt("position", Ty::Vec3, "world position"),
                    opt("rotation", Ty::Any, "rotation"),
                    opt("parent", Ty::Str, "parent entity"),
                    opt("name", Ty::Str, "rename the instance"),
                ]
            },
            returns: "{ id, entity }",
            example: "{\"asset\": \"prefabs/enemy.prefab.ron\", \"position\": [3, 0, 5]}",
            handler: instantiate_prefab,
            risk: None,
        },
        ToolDef {
            name: "revert_prefab_overrides",
            category: Category::Prefab,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Revert an instance's overrides back to the prefab: one property (component + path) or everything.",
            params: const {
                &[
                    req("entity", Ty::Str, "an object in the instance"),
                    opt("component", Ty::Str, "only this component's override"),
                    opt("path", Ty::Str, "only this property path"),
                ]
            },
            returns: "{ reverted }",
            example: "{\"entity\": \"Enemy_02\"}",
            handler: revert_overrides,
            risk: None,
        },
        ToolDef {
            name: "apply_prefab_overrides",
            category: Category::Prefab,
            permission: Permission::Dangerous,
            effects: Effects::WritesFiles,
            purpose: "Write an instance's overrides INTO THE PREFAB FILE, changing every instance in every scene. Only when the user asked to change the prefab itself, never for an instance-only change.",
            params: const {
                &[
                    req("entity", Ty::Str, "an object in the instance"),
                    opt("component", Ty::Str, "only this component's override"),
                    opt("path", Ty::Str, "only this property path"),
                ]
            },
            returns: "{ prefab, instances_affected }",
            example: "{\"entity\": \"Enemy_02\", \"component\": \"Health\", \"path\": \"maximum\"}",
            handler: apply_overrides,
            risk: Some(apply_risk),
        },
        ToolDef {
            name: "unpack_prefab",
            category: Category::Prefab,
            permission: Permission::Edit,
            effects: Effects::SceneEdit,
            purpose: "Turn a prefab instance into plain objects (no longer updated from the prefab).",
            params: const { &[req("entity", Ty::Str, "an object in the instance")] },
            returns: "{ entity }",
            example: "{\"entity\": \"Enemy_02\"}",
            handler: unpack,
            risk: None,
        },
        ToolDef {
            name: "create_prefab",
            category: Category::Prefab,
            permission: Permission::Edit,
            effects: Effects::WritesFiles,
            purpose: "Save an object (with children) as a new prefab asset and link the object to it. Fails if the file exists.",
            params: const {
                &[
                    req("entity", Ty::Str, "root object"),
                    opt(
                        "path",
                        Ty::Str,
                        "new file under assets/, e.g. prefabs/lamp.prefab.ron (default: prefabs/<name>.prefab.ron)",
                    ),
                ]
            },
            returns: "{ asset }",
            example: "{\"entity\": \"Street Lamp\"}",
            handler: create_prefab,
            risk: None,
        },
    ]
}

// =====================================================================
// Inspection
// =====================================================================

fn inspect_entity(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = query::resolve(world, rs(a, "entity")?)?;
    Ok(entity_report(world, e, a).into())
}

pub fn entity_report(world: &mut World, e: Entity, a: &Value) -> Value {
    let values = b(a, "values", true);
    let schema = b(a, "schema", false);
    let only: Option<Vec<String>> = a.get("components").and_then(|v| v.as_array()).map(|v| {
        v.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_lowercase()))
            .collect()
    });
    let mut out = query::summary(world, e);
    if let Some(p) = world.get::<ChildOf>(e) {
        out["parent"] = json!({ "id": query::entity_id(world, p.parent()), "name": query::name_of(world, p.parent()) });
    }
    if let Some(children) = world.get::<Children>(e) {
        out["children"] = Value::Array(children.iter().take(100).map(|c| json!({ "id": query::entity_id(world, c), "name": query::name_of(world, c) })).collect());
    }
    if let Some(scene) = query::scene_name(world, e) {
        out["scene"] = json!(scene);
    }
    out["editable"] =
        json!(world.get::<EditorId>(e).is_some() && crate::multiscene::is_editable(world, e));
    if let Some(t) = world.get::<Transform>(e) {
        out["transform"] = reflect_json::transform_json(t);
    }
    if let Some(gt) = world.get::<GlobalTransform>(e) {
        let t = gt.compute_transform();
        out["world_transform"] =
            json!({ "translation": query::vec3(t.translation), "scale": query::vec3(t.scale) });
    }
    if let Some((lo, hi)) = query::subtree_bounds(world, e) {
        if lo != hi {
            out["world_bounds"] = json!({ "min": query::vec3(lo), "max": query::vec3(hi), "size": query::vec3(hi - lo) });
        }
    }
    // Components with values.
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut comps = Vec::new();
    let mut other = Vec::new();
    for (tid, short, authored) in query::components_of(world, e) {
        if query::is_noise(&short) || short == "Transform" {
            continue;
        }
        if let Some(only) = &only {
            if !only.contains(&short.to_lowercase()) {
                continue;
            }
        }
        if !authored && only.is_none() {
            other.push(short);
            continue;
        }
        let mut c = json!({ "type": short });
        let reg = registry.get(tid);
        if let Some(reg) = reg {
            c["category"] = json!(becy_runtime::inspect::component_category(reg.type_info()));
        }
        if values {
            if let (Some(reg), Ok(entity)) = (reg, world.get_entity(e)) {
                if let Some(v) = reg
                    .data::<ReflectComponent>()
                    .and_then(|rc| rc.reflect(entity))
                {
                    let j = reflect_json::to_json(world, &registry, v.as_partial_reflect());
                    let text = j.to_string();
                    c["value"] = if text.len() > 6000 {
                        json!(format!(
                            "(large value, {} bytes: request this component alone)",
                            text.len()
                        ))
                    } else {
                        j
                    };
                }
            }
        }
        if schema {
            if let Some(reg) = reg {
                c["schema"] =
                    reflect_json::describe_type(&registry, reg.type_info(), 0)["fields"].clone();
            }
        }
        if !authored {
            c["runtime_derived"] = json!(true);
        }
        comps.push(c);
    }
    drop(registry);
    out["components"] = Value::Array(comps);
    if !other.is_empty() {
        out["derived_components"] = json!(other);
        out["derived_note"] = json!(
            "Derived/engine components (regenerated from the authored ones; editing them has no lasting effect)."
        );
    }
    let assets: Vec<Value> = crate::introspect::entity_assets(world, e)
        .into_iter()
        .map(|(k, p)| json!({ "use": k, "path": p }))
        .collect();
    if !assets.is_empty() {
        out["assets"] = Value::Array(assets);
    }
    if let Some(p) = prefab_info(world, e) {
        out["prefab"] = p;
    }
    if let Some(tags) = world.get::<Tags>(e) {
        out["tags"] = json!(tags.0);
    }
    out["runtime"] = runtime_info(world, e);
    out
}

fn runtime_info(world: &World, e: Entity) -> Value {
    let editing = crate::ops::is_editing(world);
    let mut r = json!({ "mode": if editing { "edit" } else { "play" } });
    if !editing {
        let session = world.get_resource::<crate::runtime_session::PlaySession>();
        r["spawned_at_runtime"] = json!(session.is_some_and(|s| !s.existed_at_start(e)));
        if let Some(v) = world.get::<becy_runtime::avian3d::prelude::LinearVelocity>(e) {
            r["linear_velocity"] = query::vec3(v.0);
        }
        if let Some(v) = world.get::<becy_runtime::navigation::NavAgentState>(e) {
            r["nav_agent_state"] = json!(format!("{v:?}"));
        }
        if let Some(v) = world.get::<becy_runtime::navigation::AiState>(e) {
            r["ai_state"] = json!(format!("{v:?}"));
        }
    }
    r
}

pub fn prefab_info(world: &mut World, e: Entity) -> Option<Value> {
    let link = world.get::<PrefabLink>(e).cloned();
    let root = crate::prefabs::instance_root(world, e)?;
    let instance = world.get::<PrefabInstance>(root)?.clone();
    let mut v = json!({
        "asset": query::asset_path(world, instance.prefab),
        "instance_root": { "id": query::entity_id(world, root), "name": query::name_of(world, root) },
        "is_root": root == e,
    });
    if let Some(l) = link {
        v["source_object"] = json!(query::id_string(l.source));
    }
    if let Some(status) = crate::prefabs::instance_status(world, e) {
        let diff = &status.0;
        let entity_source = world.get::<PrefabLink>(e).map(|l| l.source);
        let overrides: Vec<Value> = diff
            .overrides
            .iter()
            .filter(|o| root == e || Some(o.source) == entity_source)
            .take(50)
            .map(|o| json!({ "component": o.component, "path": if o.path.is_empty() { "(whole component)".to_string() } else { o.path.trim_start_matches('.').to_string() }, "value": o.value.chars().take(160).collect::<String>() }))
            .collect();
        v["overrides"] = Value::Array(overrides);
        v["override_count"] = json!(diff.count());
        if !diff.removed_components.is_empty() {
            v["removed_components"] = json!(
                diff.removed_components
                    .iter()
                    .map(|c| c.component.clone())
                    .collect::<Vec<_>>()
            );
        }
        if !diff.removed_objects.is_empty() {
            v["removed_objects"] = json!(diff.removed_objects.len());
        }
    }
    let prefab = instance.prefab;
    let roots: Vec<Entity> = world
        .query::<(Entity, &PrefabInstance)>()
        .iter(world)
        .filter(|(_, i)| i.prefab == prefab)
        .map(|(e, _)| e)
        .collect();
    v["instances_in_open_scenes"] = json!(roots.len());
    v["edit_rule"] = json!(
        "Edits on this object are instance overrides. Changing the prefab for every instance needs apply_prefab_overrides (user confirmation)."
    );
    Some(v)
}

fn find_entities(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let filter = query::Filter::from_args(world, a)?;
    let (offset, limit) = page(a, 50);
    let all = query::scene_entities(world, b(a, "include_runtime", false));
    let matching: Vec<Entity> = all
        .into_iter()
        .filter(|e| filter.matches(world, *e))
        .collect();
    let total = matching.len();
    let mut out = json!({ "matches": total, "entities": matching.iter().skip(offset).take(limit).map(|e| query::summary(world, *e)).collect::<Vec<_>>() });
    if offset + limit < total {
        out["next_offset"] = json!(offset + limit);
    }
    Ok(out.into())
}

fn in_region(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let filter = query::Filter::from_args(world, a)?;
    let limit = u(a, "limit", 50).clamp(1, 500);
    let all = query::scene_entities(world, b(a, "include_runtime", false));
    let shape = rs(a, "shape")?;
    let mut exclude = None;
    let origin: Vec3;
    let test: Box<dyn Fn(Vec3, Vec3) -> bool> = match shape {
        "sphere" => {
            let center = match s(a, "near") {
                Some(n) => {
                    let e = query::resolve(world, n)?;
                    exclude = Some(e);
                    world
                        .get::<GlobalTransform>(e)
                        .map(|g| g.translation())
                        .unwrap_or_default()
                }
                None => v3(a, "center")?.ok_or_else(|| {
                    ToolError::invalid("sphere needs 'near' (entity) or 'center'")
                })?,
            };
            origin = center;
            let r = f(a, "radius").unwrap_or(10.0);
            Box::new(move |lo, hi| center.clamp(lo, hi).distance(center) <= r)
        }
        "box" => {
            let (mn, mx) = (
                v3(a, "min")?.ok_or_else(|| ToolError::invalid("box needs min"))?,
                v3(a, "max")?.ok_or_else(|| ToolError::invalid("box needs max"))?,
            );
            let (mn, mx) = (mn.min(mx), mn.max(mx));
            origin = (mn + mx) / 2.0;
            Box::new(move |lo, hi| lo.cmple(mx).all() && hi.cmpge(mn).all())
        }
        "frustum" => {
            let game = s(a, "camera") == Some("game");
            let frustum = camera_frustum(world, game).ok_or_else(|| ToolError::new("NO_CAMERA", "No such camera is active").hint("For 'game' a GameCamera must exist; the editor camera always exists in the full editor."))?;
            origin = frustum.1;
            let fr = frustum.0;
            Box::new(move |lo, hi| {
                let aabb = bevy::camera::primitives::Aabb::from_min_max(lo, hi);
                fr.intersects_obb(&aabb, &bevy::math::Affine3A::IDENTITY, true, true)
            })
        }
        other => return Err(ToolError::invalid(format!("unknown shape '{other}'"))),
    };
    let mut hits: Vec<(f32, Entity)> = all
        .into_iter()
        .filter(|e| Some(*e) != exclude && filter.matches(world, *e))
        .filter_map(|e| {
            let (lo, hi) = query::world_bounds(world, e)?;
            test(lo, hi).then(|| (origin.clamp(lo, hi).distance(origin), e))
        })
        .collect();
    hits.sort_by(|x, y| x.0.total_cmp(&y.0));
    let total = hits.len();
    let list: Vec<Value> = hits
        .into_iter()
        .take(limit)
        .map(|(d, e)| {
            let mut s = query::summary(world, e);
            s["distance"] = json!(query::round(d));
            s
        })
        .collect();
    Ok(json!({ "matches": total, "origin": query::vec3(origin), "entities": list }).into())
}

fn camera_frustum(
    world: &mut World,
    game: bool,
) -> Option<(bevy::camera::primitives::Frustum, Vec3)> {
    if game {
        let mut q = world.query_filtered::<(
            &bevy::camera::primitives::Frustum,
            &GlobalTransform,
            &Camera,
        ), With<becy_runtime::GameCamera>>();
        let best = q
            .iter(world)
            .filter(|(_, _, c)| c.is_active)
            .max_by_key(|(_, _, c)| c.order)
            .or_else(|| q.iter(world).next())?;
        return Some((*best.0, best.1.translation()));
    }
    let mut q = world.query_filtered::<(&bevy::camera::primitives::Frustum, &GlobalTransform), With<crate::viewport::EditorCamera>>();
    q.iter(world).next().map(|(f, g)| (*f, g.translation()))
}

fn relationships(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = query::resolve(world, rs(a, "entity")?)?;
    let mut ancestors = Vec::new();
    let mut cur = e;
    while let Some(p) = world.get::<ChildOf>(cur) {
        cur = p.parent();
        ancestors.push(
            json!({ "id": query::entity_id(world, cur), "name": query::name_of(world, cur) }),
        );
    }
    let children: Vec<Value> = world
        .get::<Children>(e)
        .map(|c| {
            c.iter()
                .take(200)
                .map(|c| query::summary(world, c))
                .collect()
        })
        .unwrap_or_default();
    let references: Vec<Value> = query::object_refs(world, e)
        .into_iter()
        .map(|(comp, id)| json!({ "via": comp, "target": query::id_label(world, id) }))
        .collect();
    let referenced_by: Vec<Value> = match world.get::<EditorId>(e).copied() {
        Some(id) => query::referenced_by(world, id).into_iter().map(|(x, comp)| json!({ "id": query::entity_id(world, x), "name": query::name_of(world, x), "via": comp })).collect(),
        None => Vec::new(),
    };
    let assets: Vec<Value> = crate::introspect::entity_assets(world, e)
        .into_iter()
        .map(|(k, p)| json!({ "use": k, "path": p }))
        .collect();
    let mut out = json!({ "entity": query::summary(world, e), "ancestors": ancestors, "children": children, "references": references, "referenced_by": referenced_by, "assets": assets });
    if let Some(p) = prefab_info(world, e) {
        out["prefab"] = p;
    }
    Ok(out.into())
}

// =====================================================================
// Creation and deletion
// =====================================================================

pub fn preset_by_name(name: &str) -> Option<crate::ops::Preset> {
    use crate::ops::Preset::*;
    let n = name.to_lowercase().replace([' ', '-'], "_");
    Some(match n.as_str() {
        "empty" | "" => Empty,
        "cube" | "box" => Cube,
        "sphere" => Sphere,
        "plane" | "ground" => Plane,
        "cylinder" => Cylinder,
        "capsule" => Capsule,
        "torus" => Torus,
        "point_light" | "light" | "pointlight" => PointLight,
        "directional_light" | "sun" | "directionallight" => DirectionalLight,
        "spot_light" | "spotlight" => SpotLight,
        "area_light" | "rect_light" | "arealight" => AreaLight,
        "camera" | "game_camera" => Camera,
        _ => return None,
    })
}

/// Insert a reflected component (default + partial JSON) directly (used
/// before an object is captured for undo).
fn insert_component_json(
    world: &mut World,
    e: Entity,
    type_id: TypeId,
    value: &Value,
) -> Result<(), ToolError> {
    let mut v = match reflect_json::default_value(world, type_id) {
        Ok(v) => v,
        Err(err) if !value.is_null() => full_value(world, type_id, value).map_err(|_| err)?,
        Err(err) => return Err(err),
    };
    if !value.is_null() {
        reflect_json::apply_json(
            world,
            v.as_mut(),
            value,
            &crate::mcp::query::type_short_name(world, type_id),
        )?;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let rc = registry
        .get(type_id)
        .and_then(|r| r.data::<ReflectComponent>())
        .ok_or_else(|| ToolError::new("NOT_A_COMPONENT", "type is not a reflected component"))?
        .clone();
    let mut ewm = world.entity_mut(e);
    rc.insert(&mut ewm, v.as_ref(), &registry);
    Ok(())
}

fn full_value(
    world: &World,
    type_id: TypeId,
    v: &Value,
) -> Result<Box<dyn PartialReflect>, ToolError> {
    use serde::de::DeserializeSeed;
    let registry = world.resource::<AppTypeRegistry>().read();
    let reg = registry
        .get(type_id)
        .ok_or_else(|| ToolError::invalid("type not registered"))?;
    bevy::reflect::serde::TypedReflectDeserializer::new(reg, &registry)
        .deserialize(v.clone())
        .map_err(|e| ToolError::new("INVALID_VALUE", e.to_string()))
}

fn resolve_look_at(world: &mut World, v: &Value) -> Result<Vec3, ToolError> {
    match v {
        Value::String(s) => {
            let e = query::resolve(world, s)?;
            Ok(world
                .get::<GlobalTransform>(e)
                .map(|g| g.translation())
                .unwrap_or_default())
        }
        other => reflect_json::parse_vec3(other)
            .ok_or_else(|| ToolError::invalid("look_at must be [x, y, z] or an entity")),
    }
}

fn parse_scale(v: &Value) -> Option<Vec3> {
    v.as_f64()
        .map(|s| Vec3::splat(s as f32))
        .or_else(|| reflect_json::parse_vec3(v))
}

fn create_entity(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let parent = match s(a, "parent") {
        Some(p) => Some(query::resolve_editable(world, p)?.0),
        None => None,
    };
    let e = if let Some(template) = s(a, "template") {
        let exists = world
            .resource::<crate::create::CreateRegistry>()
            .entries
            .iter()
            .any(|x| x.path == template);
        if !exists {
            let entries: Vec<String> = world
                .resource::<crate::create::CreateRegistry>()
                .entries
                .iter()
                .map(|x| x.path.clone())
                .collect();
            return Err(ToolError::new(
                "UNKNOWN_TEMPLATE",
                format!("No Create-menu entry '{template}'"),
            )
            .detail("templates", entries));
        }
        // Build it directly so the creation and the properties below are recorded as one object.
        let entry = world
            .resource::<crate::create::CreateRegistry>()
            .entries
            .iter()
            .find(|x| x.path == template)
            .cloned()
            .unwrap();
        let e = (entry.build)(world, parent);
        if world.get::<EditorId>(e).is_none() {
            world
                .entity_mut(e)
                .insert((EditorId::default(), SceneObject));
        }
        if s(a, "name").is_none() {
            world.entity_mut(e).insert(Name::new(
                template.rsplit('/').next().unwrap_or(template).to_string(),
            ));
        }
        e
    } else {
        let preset_name = s(a, "preset").unwrap_or("empty");
        let preset = preset_by_name(preset_name).ok_or_else(|| ToolError::invalid(format!("unknown preset '{preset_name}'")).hint("Presets: empty, cube, sphere, plane, cylinder, capsule, torus, point_light, directional_light, spot_light, area_light, camera."))?;
        crate::ops::spawn_preset_raw(world, preset, parent)
    };
    // Properties.
    let mut t = world.get::<Transform>(e).copied().unwrap_or_default();
    if let Some(p) = v3(a, "position")? {
        t.translation = p;
    }
    if let Some(r) = a.get("rotation").filter(|v| !v.is_null()) {
        t.rotation = reflect_json::parse_quat(r).ok_or_else(|| {
            ToolError::invalid("rotation must be {\"euler_deg\": [x,y,z]} or [x,y,z,w]")
        })?;
    }
    if let Some(sc) = a.get("scale").filter(|v| !v.is_null()) {
        t.scale = parse_scale(sc)
            .ok_or_else(|| ToolError::invalid("scale must be a number or [x,y,z]"))?;
    }
    if let Some(target) = a.get("look_at").filter(|v| !v.is_null()) {
        let target = resolve_look_at(world, target)?;
        let parent_gt = parent
            .and_then(|p| world.get::<GlobalTransform>(p).copied())
            .unwrap_or_default();
        let world_pos = parent_gt.transform_point(t.translation);
        if target.distance(world_pos) > 1e-4 {
            let up = if (target - world_pos).normalize().abs().dot(Vec3::Y) > 0.99 {
                Vec3::Z
            } else {
                Vec3::Y
            };
            let world_rot = Transform::from_translation(world_pos)
                .looking_at(target, up)
                .rotation;
            t.rotation = parent_gt.compute_transform().rotation.inverse() * world_rot;
        }
    }
    let mut created_components = Vec::new();
    let result = (|| -> Result<(), ToolError> {
        world.entity_mut(e).insert(t);
        if let Some(name) = s(a, "name") {
            world.entity_mut(e).insert(Name::new(name.to_string()));
        }
        if let Some(Value::Object(m)) = a.get("components") {
            for (k, v) in m {
                let (tid, short) = query::resolve_component(world, k)?;
                insert_component_json(world, e, tid, v)
                    .map_err(|err| err.detail("component", short.clone()))?;
                created_components.push(short);
            }
        }
        if let Some(tags) = a.get("tags").and_then(|v| v.as_array()) {
            world.entity_mut(e).insert(Tags(
                tags.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect(),
            ));
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut subtree = Vec::new();
        crate::ops::descendants(world, e, &mut subtree);
        world.entity_mut(e).despawn();
        return Err(err);
    }
    let id = *world.get::<EditorId>(e).unwrap();
    let label = format!("Create {}", query::name_of(world, e));
    let cmd = SpawnObjects::capture(world, label, &[e]);
    history::record(world, cmd);
    if b(a, "select", true) {
        world.resource_mut::<Selection>().set(id);
    }
    let name = query::name_of(world, e);
    ok(
        format!("created '{name}'"),
        json!({ "id": query::id_string(id), "entity": query::summary(world, e), "components_added": created_components }),
    )
}

fn duplicate(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entities = entity_list(world, a, "entities")?;
    for e in &entities {
        let r = query::entity_id(world, *e);
        query::resolve_editable(world, &r)?;
    }
    let offset = v3(a, "offset")?.unwrap_or(Vec3::ZERO);
    let count = u(a, "count", 1).clamp(1, 50);
    let mut created = Vec::new();
    for e in crate::ops::top_level(world, &entities) {
        let parent = world.get::<ChildOf>(e).map(|c| c.parent());
        let template = history::extract_subtrees(world, &[e]);
        for i in 1..=count {
            let roots = crate::ops::instantiate(world, &template, parent)?;
            for r in &roots {
                if let Some(mut t) = world.get_mut::<Transform>(*r) {
                    t.translation += offset * i as f32;
                }
                let base = query::name_of(world, e);
                world
                    .entity_mut(*r)
                    .insert(Name::new(if count > 1 || offset != Vec3::ZERO {
                        format!("{base} ({i})")
                    } else {
                        format!("{base} (copy)")
                    }));
            }
            created.extend(roots);
        }
    }
    let cmd = SpawnObjects::capture(world, "Duplicate", &created);
    history::record(world, cmd);
    let ids = created
        .iter()
        .filter_map(|e| world.get::<EditorId>(*e).copied())
        .collect();
    world.resource_mut::<Selection>().set_many(ids);
    ok(
        format!("duplicated into {} object(s)", created.len()),
        json!({ "created": created.iter().map(|e| query::summary(world, *e)).collect::<Vec<_>>() }),
    )
}

fn delete_risk(world: &mut World, a: &Value) -> Result<Option<Risk>, ToolError> {
    let entities = entity_list(world, a, "entities")?;
    let mut all = Vec::new();
    for e in crate::ops::top_level(world, &entities) {
        crate::ops::descendants(world, e, &mut all);
    }
    let threshold = world.resource::<McpState>().settings.bulk_delete_threshold;
    if all.len() <= threshold {
        return Ok(None);
    }
    let names: Vec<String> = entities
        .iter()
        .take(8)
        .map(|e| query::name_of(world, *e))
        .collect();
    Ok(Some(Risk {
        summary: format!(
            "delete {} objects ({}{})",
            all.len(),
            names.join(", "),
            if entities.len() > 8 { ", …" } else { "" }
        ),
        warnings: vec![format!(
            "Large-scale deletion: {} objects including children (undoable with Ctrl+Z).",
            all.len()
        )],
    }))
}

fn delete(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entities = entity_list(world, a, "entities")?;
    let mut ids = Vec::new();
    for e in &entities {
        let r = query::entity_id(world, *e);
        ids.push(query::resolve_editable(world, &r)?.1);
    }
    // Warnings: references from objects that survive, prefab parts.
    let mut doomed = Vec::new();
    for e in crate::ops::top_level(world, &entities) {
        crate::ops::descendants(world, e, &mut doomed);
    }
    let doomed_ids: Vec<EditorId> = doomed
        .iter()
        .filter_map(|e| world.get::<EditorId>(*e).copied())
        .collect();
    let mut warnings = Vec::new();
    for id in &doomed_ids {
        for (x, comp) in query::referenced_by(world, *id) {
            if !doomed.contains(&x) {
                warnings.push(format!(
                    "'{}' references '{}' through {comp}; that reference will be empty.",
                    query::name_of(world, x),
                    query::id_label(world, *id)["name"].as_str().unwrap_or("?")
                ));
            }
        }
    }
    for e in &entities {
        if world.get::<PrefabLink>(*e).is_some() && world.get::<PrefabInstance>(*e).is_none() {
            warnings.push(format!("'{}' is part of a prefab instance: deleting it is recorded as an instance override.", query::name_of(world, *e)));
        }
    }
    let names: Vec<String> = entities.iter().map(|e| query::name_of(world, *e)).collect();
    let cmd = DespawnObjects::new(world, &ids);
    history::execute(world, cmd)?;
    world.resource_mut::<Selection>().clear();
    ok(
        format!("deleted {} object(s): {}", doomed.len(), names.join(", ")),
        json!({ "deleted": doomed.len(), "roots": names, "warnings": warnings }),
    )
}

fn reparent(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (e, id) = query::resolve_editable(world, rs(a, "entity")?)?;
    let parent = match s(a, "parent") {
        Some(p) => Some(query::resolve_editable(world, p)?),
        None => None,
    };
    if world.get::<ChildOf>(e).map(|c| c.parent()) != parent.map(|p| p.0) {
        history::execute(world, Reparent::new(id, parent.map(|p| p.1)))?;
    }
    if let Some(i) = a.get("index").and_then(|v| v.as_u64()) {
        history::execute(world, history::SetSiblingIndex::new(id, i as usize))?;
    }
    ok(
        format!(
            "'{}' is now under {}",
            query::name_of(world, e),
            parent
                .map(|p| query::name_of(world, p.0))
                .unwrap_or_else(|| "the scene root".into())
        ),
        json!({ "entity": query::summary(world, e) }),
    )
}

fn rename(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (e, id) = query::resolve_editable(world, rs(a, "entity")?)?;
    let old = query::name_of(world, e);
    let name = rs(a, "name")?.to_string();
    let cmd = SetComponent::typed(world, id, Name::new(name.clone()))?;
    history::execute(world, cmd)?;
    ok(
        format!("renamed '{old}' to '{name}'"),
        json!({ "entity": query::summary(world, e) }),
    )
}

fn bulk_risk(world: &mut World, a: &Value) -> Result<Option<Risk>, ToolError> {
    let n = match a.get("entities") {
        Some(Value::Array(v)) => v.len(),
        _ => 1,
    };
    let threshold = world
        .resource::<McpState>()
        .settings
        .bulk_delete_threshold
        .max(10)
        * 2;
    Ok((n > threshold).then(|| Risk {
        summary: format!("bulk-modify {n} objects"),
        warnings: vec![format!(
            "{n} objects will be changed in one step (undoable)."
        )],
    }))
}

fn set_transform(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entities =
        entity_list(world, a, "entities").or_else(|_| entity_list(world, a, "entity"))?;
    let world_space = s(a, "space") != Some("local");
    let mut results = Vec::new();
    for e in entities {
        let r = query::entity_id(world, e);
        let (e, id) = query::resolve_editable(world, &r)?;
        let before = world.get::<Transform>(e).copied().unwrap_or_default();
        let parent_gt = world
            .get::<ChildOf>(e)
            .and_then(|p| world.get::<GlobalTransform>(p.parent()).copied())
            .unwrap_or_default();
        let parent_t = parent_gt.compute_transform();
        let mut t = before;
        if let Some(p) = v3(a, "position")? {
            t.translation = if world_space {
                parent_gt.affine().inverse().transform_point3(p)
            } else {
                p
            };
        }
        if let Some(by) = v3(a, "by")? {
            t.translation += if world_space {
                parent_t.rotation.inverse() * by / parent_t.scale
            } else {
                by
            };
        }
        if let Some(r) = a.get("rotation").filter(|v| !v.is_null()) {
            let q = reflect_json::parse_quat(r).ok_or_else(|| {
                ToolError::invalid("rotation must be {\"euler_deg\": [x,y,z]} or [x,y,z,w]")
            })?;
            t.rotation = if world_space {
                parent_t.rotation.inverse() * q
            } else {
                q
            };
        }
        if let Some(d) = v3(a, "rotate_by_deg")? {
            let q = Quat::from_euler(
                EulerRot::YXZ,
                d.y.to_radians(),
                d.x.to_radians(),
                d.z.to_radians(),
            );
            t.rotation = if world_space {
                parent_t.rotation.inverse() * q * parent_t.rotation * t.rotation
            } else {
                t.rotation * q
            };
        }
        if let Some(sc) = a.get("scale").filter(|v| !v.is_null()) {
            t.scale = parse_scale(sc)
                .ok_or_else(|| ToolError::invalid("scale must be a number or [x,y,z]"))?;
        }
        if let Some(target) = a.get("look_at").filter(|v| !v.is_null()) {
            let target = resolve_look_at(world, target)?;
            let world_pos = parent_gt.transform_point(t.translation);
            if target.distance(world_pos) > 1e-4 {
                let up = if (target - world_pos).normalize().abs().dot(Vec3::Y) > 0.99 {
                    Vec3::Z
                } else {
                    Vec3::Y
                };
                let world_rot = Transform::from_translation(world_pos)
                    .looking_at(target, up)
                    .rotation;
                t.rotation = parent_t.rotation.inverse() * world_rot;
            }
        }
        if !t.translation.is_finite() || !t.scale.is_finite() || !t.rotation.is_finite() {
            return Err(ToolError::invalid("the resulting transform is not finite"));
        }
        let cmd = SetComponent::typed(world, id, t)?;
        history::execute(world, cmd)?;
        results.push(json!({ "id": query::id_string(id), "name": query::name_of(world, e), "before": reflect_json::transform_json(&before), "after": reflect_json::transform_json(&t) }));
    }
    let n = results.len();
    ok(
        format!("transformed {n} object(s)"),
        json!({ "entities": results }),
    )
}

// =====================================================================
// Components
// =====================================================================

fn add_component(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (e, id) = query::resolve_editable(world, rs(a, "entity")?)?;
    let (tid, short) = query::resolve_component(world, rs(a, "component")?)?;
    if history::read_component(world, e, tid).is_some() {
        return Err(ToolError::new(
            "COMPONENT_EXISTS",
            format!("'{}' already has {short}", query::name_of(world, e)),
        )
        .hint("Use set_component_property to change it."));
    }
    let value = a.get("value").cloned().unwrap_or(Value::Null);
    let mut v = match reflect_json::default_value(world, tid) {
        Ok(v) => v,
        Err(err) if !value.is_null() => full_value(world, tid, &value).map_err(|_| err)?,
        Err(err) => return Err(err),
    };
    if !value.is_null() {
        reflect_json::apply_json(world, v.as_mut(), &value, &short)?;
    }
    let cmd = SetComponent::new(world, id, tid, Some(v))?;
    history::execute(world, cmd)?;
    let after = history::read_component(world, e, tid)
        .map(|v| reflect_json::to_json_simple(world, v.as_ref()))
        .unwrap_or(Value::Null);
    let mut out = json!({ "entity": query::summary(world, e), "component": short, "value": after });
    if world.get::<PrefabLink>(e).is_some() {
        out["prefab_override"] = json!(true);
    }
    ok(
        format!("added {short} to '{}'", query::name_of(world, e)),
        out,
    )
}

fn remove_component(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (e, id) = query::resolve_editable(world, rs(a, "entity")?)?;
    let (tid, short) = query::resolve_component(world, rs(a, "component")?)?;
    if history::read_component(world, e, tid).is_none() {
        return Err(component_missing(world, e, &short));
    }
    if matches!(short.as_str(), "EditorId" | "SceneObject" | "Transform") {
        return Err(ToolError::new(
            "REQUIRED_COMPONENT",
            format!("{short} is required on scene objects"),
        ));
    }
    let cmd = SetComponent::new(world, id, tid, None)?;
    history::execute(world, cmd)?;
    ok(
        format!("removed {short} from '{}'", query::name_of(world, e)),
        json!({ "removed": short }),
    )
}

fn component_missing(world: &World, e: Entity, short: &str) -> ToolError {
    let has: Vec<String> = query::components_of(world, e)
        .into_iter()
        .filter(|(_, s, a)| *a && !query::is_noise(s))
        .map(|(_, s, _)| s)
        .collect();
    ToolError::new(
        "COMPONENT_NOT_FOUND",
        format!("'{}' has no {short}", query::name_of(world, e)),
    )
    .hint(format!(
        "Entity does not currently contain {short}. Add it with add_component, or edit one it has."
    ))
    .detail("entity", query::name_of(world, e))
    .detail("component", short)
    .detail("has", has)
}

fn set_property(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let targets: Vec<String> = match a.get("entities").and_then(|v| v.as_array()) {
        Some(list) => list
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        None => vec![rs(a, "entity")?.to_string()],
    };
    let (tid, short) = query::resolve_component(world, rs(a, "component")?)?;
    let path = s(a, "path").unwrap_or("").to_string();
    let value = a
        .get("value")
        .ok_or_else(|| ToolError::invalid("'value' is required"))?
        .clone();
    let mut results = Vec::new();
    for r in targets {
        let (e, id) = query::resolve_editable(world, &r)?;
        let current = history::read_component(world, e, tid)
            .ok_or_else(|| component_missing(world, e, &short))?;
        let mut next = crate::history::clone_value(current.as_ref()).ok_or_else(|| {
            ToolError::new(
                "NOT_CLONEABLE",
                format!("{short} cannot be copied for editing"),
            )
        })?;
        reflect_json::set_path(world, next.as_mut(), &path, &value).map_err(|err| {
            err.detail("entity", query::name_of(world, e))
                .detail("component", short.clone())
        })?;
        let (before, after) = {
            let registry = world.resource::<AppTypeRegistry>().clone();
            let registry = registry.read();
            let pick = |v: &dyn PartialReflect| -> Value {
                use bevy::reflect::ReflectPath;
                let p = path.trim_start_matches('.');
                if p.is_empty() {
                    return reflect_json::to_json(world, &registry, v);
                }
                p.reflect_element(v)
                    .map(|f| reflect_json::to_json(world, &registry, f))
                    .unwrap_or(Value::Null)
            };
            (pick(current.as_ref()), pick(next.as_ref()))
        };
        let cmd = SetComponent::new(world, id, tid, Some(next))?;
        history::execute(world, cmd)?;
        let mut res = json!({ "id": query::id_string(id), "name": query::name_of(world, e), "before": before, "after": after });
        if world.get::<PrefabLink>(e).is_some() {
            res["prefab_override"] = json!(true);
        }
        results.push(res);
    }
    let summary = if results.len() == 1 {
        format!(
            "{}.{}{} = {} on '{}'",
            short,
            path.trim_start_matches('.'),
            "",
            results[0]["after"],
            results[0]["name"].as_str().unwrap_or("")
        )
    } else {
        format!("set {short}.{path} on {} objects", results.len())
    };
    let mut out = json!({ "component": short, "path": path, "results": results });
    if out["results"]
        .as_array()
        .is_some_and(|r| r.iter().any(|x| x.get("prefab_override").is_some()))
    {
        out["note"] = json!(
            "Changed prefab instance(s) only (instance override). The prefab file is unchanged."
        );
    }
    ok(summary, out)
}

fn list_types(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let q = s(a, "query").map(str::to_lowercase);
    let cat = s(a, "category").map(str::to_lowercase);
    let limit = u(a, "limit", 100).clamp(1, 1000);
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut list: Vec<(String, String, Value)> = registry
        .iter()
        .filter(|r| r.data::<ReflectComponent>().is_some())
        .filter_map(|r| {
            let info = r.type_info();
            let short = info.type_path_table().short_path().to_string();
            let category = becy_runtime::inspect::component_category(info);
            if category == "Engine" || category == "Window" || query::is_noise(&short) {
                return None;
            }
            if q.as_ref().is_some_and(|q| {
                !short.to_lowercase().contains(q) && !info.type_path().to_lowercase().contains(q)
            }) {
                return None;
            }
            if cat
                .as_ref()
                .is_some_and(|c| !category.to_lowercase().starts_with(c))
            {
                return None;
            }
            let mut v = json!({ "type": short, "category": category });
            if let Some(d) = becy_runtime::inspect::type_summary(info) {
                v["doc"] = json!(d);
            }
            Some((category, short, v))
        })
        .collect();
    list.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let total = list.len();
    Ok(json!({ "total": total, "components": list.into_iter().take(limit).map(|x| x.2).collect::<Vec<_>>() }).into())
}

fn describe_type(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let (tid, _) = query::resolve_component(world, rs(a, "component")?)?;
    let default = reflect_json::default_value(world, tid)
        .ok()
        .map(|v| reflect_json::to_json_simple(world, v.as_ref()));
    let registry = world.resource::<AppTypeRegistry>().read();
    let reg = registry.get(tid).unwrap();
    let mut out = reflect_json::describe_type(&registry, reg.type_info(), 1);
    out["category"] = json!(becy_runtime::inspect::component_category(reg.type_info()));
    out["default"] = default.unwrap_or(Value::Null);
    out["saved_with_scene"] = json!(becy_runtime::persistence_filter().is_allowed_by_id(tid));
    Ok(out.into())
}

// =====================================================================
// Prefabs
// =====================================================================

fn instantiate_prefab(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let asset = reflect_json::parse_asset(world, &json!(rs(a, "asset")?))?;
    let rec = world
        .resource::<crate::assets::AssetDatabase>()
        .get(asset)
        .cloned()
        .ok_or_else(|| ToolError::new("ASSET_NOT_FOUND", "asset not in the database"))?;
    let parent = match s(a, "parent") {
        Some(p) => Some(query::resolve_editable(world, p)?.0),
        None => None,
    };
    let root = match rec.kind {
        crate::assets::AssetKind::Prefab | crate::assets::AssetKind::Scene => crate::prefabs::instantiate(world, asset)?,
        crate::assets::AssetKind::Model => {
            let name = crate::assets::db::split_name(rec.file_name()).0.to_string();
            let e = world.spawn((SceneObject, EditorId::default(), Name::new(name.clone()), Visibility::default(), Transform::default(), becy_runtime::ModelInstance { model: asset, scene_index: 0 })).id();
            let cmd = SpawnObjects::capture(world, format!("Place {name}"), &[e]);
            history::record(world, cmd);
            e
        }
        other => return Err(ToolError::new("WRONG_ASSET_KIND", format!("{} is a {}, not a prefab or model", rec.path, other.label())).hint("Textures and materials are assigned with set_component_property (e.g. MaterialRef.material).")),
    };
    let id = *world
        .get::<EditorId>(root)
        .ok_or_else(|| ToolError::new("CREATE_FAILED", "instance has no id"))?;
    if let Some(p) = parent {
        let pid = *world.get::<EditorId>(p).unwrap();
        history::execute(world, Reparent::new(id, Some(pid)))?;
    }
    let mut t = world.get::<Transform>(root).copied().unwrap_or_default();
    let mut changed = false;
    if let Some(p) = v3(a, "position")? {
        let parent_gt = parent
            .and_then(|p| world.get::<GlobalTransform>(p).copied())
            .unwrap_or_default();
        t.translation = parent_gt.affine().inverse().transform_point3(p);
        changed = true;
    }
    if let Some(r) = a.get("rotation").filter(|v| !v.is_null()) {
        t.rotation =
            reflect_json::parse_quat(r).ok_or_else(|| ToolError::invalid("bad rotation"))?;
        changed = true;
    }
    if changed {
        let cmd = SetComponent::typed(world, id, t)?;
        history::execute(world, cmd)?;
    }
    if let Some(n) = s(a, "name") {
        let cmd = SetComponent::typed(world, id, Name::new(n.to_string()))?;
        history::execute(world, cmd)?;
    }
    world.resource_mut::<Selection>().set(id);
    ok(
        format!("placed {} as '{}'", rec.path, query::name_of(world, root)),
        json!({ "id": query::id_string(id), "entity": query::summary(world, root) }),
    )
}

fn prefab_target(world: &mut World, a: &Value) -> Result<Entity, ToolError> {
    let e = query::resolve(world, rs(a, "entity")?)?;
    if crate::prefabs::instance_root(world, e).is_none() {
        return Err(ToolError::new(
            "NOT_A_PREFAB_INSTANCE",
            format!(
                "'{}' is not part of a prefab instance",
                query::name_of(world, e)
            ),
        ));
    }
    Ok(e)
}

fn override_component_name(world: &World, a: &Value) -> Result<Option<String>, ToolError> {
    match s(a, "component") {
        Some(c) => Ok(Some(
            query::resolve_component(world, c)
                .map(|(_, s)| s)
                .unwrap_or_else(|_| c.to_string()),
        )),
        None => Ok(None),
    }
}

fn revert_overrides(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = prefab_target(world, a)?;
    match override_component_name(world, a)? {
        Some(c) => {
            let path = s(a, "path")
                .map(|p| {
                    if p.starts_with('.') {
                        p.to_string()
                    } else {
                        format!(".{p}")
                    }
                })
                .unwrap_or_default();
            crate::prefabs::revert_property(world, e, &c, &path)?;
            ok(
                format!("reverted {c}{path} on '{}'", query::name_of(world, e)),
                json!({ "reverted": format!("{c}{path}") }),
            )
        }
        None => {
            crate::prefabs::revert_all(world, e)?;
            ok(
                format!("reverted all overrides of '{}'", query::name_of(world, e)),
                json!({ "reverted": "all" }),
            )
        }
    }
}

fn apply_risk(world: &mut World, a: &Value) -> Result<Option<Risk>, ToolError> {
    let e = prefab_target(world, a)?;
    let root = crate::prefabs::instance_root(world, e).unwrap();
    let prefab = world.get::<PrefabInstance>(root).unwrap().prefab;
    let path = query::asset_path(world, prefab);
    let n = world
        .query::<&PrefabInstance>()
        .iter(world)
        .filter(|i| i.prefab == prefab)
        .count();
    Ok(Some(Risk {
        summary: format!(
            "overwrite prefab {} with the overrides of '{}'",
            path.as_str().unwrap_or("?"),
            query::name_of(world, e)
        ),
        warnings: vec![
            format!(
                "Changes the prefab source file: {n} instance(s) in the open scenes (and instances in other scenes) will update."
            ),
            "Writing the prefab file cannot be undone from the editor history.".into(),
        ],
    }))
}

fn apply_overrides(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    if world.resource::<McpState>().transaction.is_some() {
        return Err(ToolError::new(
            "TRANSACTION_OPEN",
            "Applying to a prefab file is not allowed inside a transaction",
        ));
    }
    let e = prefab_target(world, a)?;
    let root = crate::prefabs::instance_root(world, e).unwrap();
    let prefab = world.get::<PrefabInstance>(root).unwrap().prefab;
    match override_component_name(world, a)? {
        Some(c) => {
            let path = s(a, "path")
                .map(|p| {
                    if p.starts_with('.') {
                        p.to_string()
                    } else {
                        format!(".{p}")
                    }
                })
                .unwrap_or_default();
            crate::prefabs::apply_property(world, e, &c, &path)?;
        }
        None => crate::prefabs::apply_all(world, e)?,
    }
    let n = world
        .query::<&PrefabInstance>()
        .iter(world)
        .filter(|i| i.prefab == prefab)
        .count();
    ok(
        format!(
            "applied overrides to prefab {}",
            query::asset_path(world, prefab)
        ),
        json!({ "prefab": query::asset_path(world, prefab), "instances_in_open_scenes": n }),
    )
}

fn unpack(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = prefab_target(world, a)?;
    crate::prefabs::unpack(world, e)?;
    ok(
        format!("unpacked '{}'", query::name_of(world, e)),
        json!({ "entity": query::summary(world, e) }),
    )
}

fn create_prefab(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    if world.resource::<McpState>().transaction.is_some() {
        return Err(ToolError::new(
            "TRANSACTION_OPEN",
            "Creating a prefab file is not allowed inside a transaction",
        ));
    }
    let (e, _) = query::resolve_editable(world, rs(a, "entity")?)?;
    let assets = world.resource::<EditorDocument>().assets_dir();
    let path = match s(a, "path") {
        Some(p) => {
            let rel = p.trim_start_matches("assets/");
            if rel.contains("..") {
                return Err(ToolError::new(
                    "PATH_NOT_ALLOWED",
                    "paths must stay inside the assets folder",
                ));
            }
            assets.join(rel)
        }
        None => crate::prefabs::default_prefab_path(world, e),
    };
    let id = crate::prefabs::create_prefab(world, e, &path)?;
    let rel = super::scene::rel(world, &path);
    let _ = world.resource::<EntityIndex>();
    ok(
        format!("created prefab {rel}"),
        json!({ "asset": rel, "uuid": id.uuid().to_string(), "entity": query::summary(world, e) }),
    )
}

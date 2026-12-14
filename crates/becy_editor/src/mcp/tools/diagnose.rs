//! DEBUG tools for investigation: scene/project validation and structured
//! context gathering for problems ("the player floats", "the enemy won't
//! chase me"). The server collects facts; the AI makes the diagnosis.

use super::*;
use crate::assets::{AssetDatabase, ImportStatus};
use crate::mcp::capture::{self, CaptureSpec, Source};
use crate::mcp::{Outcome, Reply, query, reflect_json};
use crate::state::*;
use becy_runtime::navigation::{AiController, NavAgent, NavMeshSurface, PatrolRoute};
use becy_runtime::physics::{CharacterBody, PhysicsBody, PhysicsCollider};
use becy_runtime::prefab::PrefabInstance;
use becy_runtime::sync::LockExt as _;
use becy_runtime::{EntityIndex, GameCamera, LightKind, SceneEnvironment, Tags};

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "validate_scene",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Check the open scene for problems: missing/broken assets, broken prefab links, invalid transforms, zero scale, objects fallen far below, dynamic bodies without colliders, dangling object references, AI targets nobody has, nav agents without a nav mesh, missing camera or lights. Run after edits to verify them.",
            params: const {
                &[
                    opt(
                        "entities",
                        Ty::StrList,
                        "only check these objects (and children)",
                    ),
                    opt("limit", Ty::Int, "max issues (default 100)"),
                ]
            },
            returns: "{ ok, counts, issues: [{ severity, code, entity, message, suggestion }] }",
            example: "{}",
            handler: validate_scene,
            risk: None,
        },
        ToolDef {
            name: "validate_project",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Project-wide health: scene validation, failed asset imports, missing dependencies, the startup scene, the latest cargo diagnostics, and build target readiness.",
            params: const { &[] },
            returns: "{ scene, assets, code, build }",
            example: "{}",
            handler: validate_project,
            risk: None,
        },
        ToolDef {
            name: "diagnose_scene_issue",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Gather the structured facts relevant to a described problem in one call: the objects it mentions (or the selection), their components, the relevant subsystem state (physics support below objects, colliders, lighting/environment, materials and asset import errors, navigation/AI targets, UI canvases, animation), recent errors, messages and changes, plus suggested next investigation steps. It does NOT decide the cause: you do.",
            params: const {
                &[
                    req(
                        "problem",
                        Ty::Str,
                        "the user's description, e.g. 'The player is floating above the floor'",
                    ),
                    opt(
                        "entities",
                        Ty::StrList,
                        "objects involved (default: names found in the problem text, else the selection)",
                    ),
                    opt(
                        "areas",
                        Ty::StrList,
                        "force areas: physics, lighting, material, navigation, ui, animation, audio, transform",
                    ),
                ]
            },
            returns: "{ areas, entities, facts, recent, suggested_next_steps }",
            example: "{\"problem\": \"The enemy is not walking toward the player\"}",
            handler: diagnose,
            risk: None,
        },
        ToolDef {
            name: "diagnose_runtime_issue",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Like diagnose_scene_issue but focused on the running game: runtime state of the involved objects (velocity, AI and navigation state), recent gameplay messages that mention them, runtime warnings/errors. Play or step first.",
            params: const {
                &[
                    req("problem", Ty::Str, "description"),
                    opt("entities", Ty::StrList, "objects involved"),
                ]
            },
            returns: "{ runtime, entities, messages, logs }",
            example: "{\"problem\": \"The player falls through the floor\", \"entities\": [\"Player\"]}",
            handler: diagnose_runtime,
            risk: None,
        },
        ToolDef {
            name: "investigate_visual_issue",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Signature visual-debugging step: frames the involved object, enables the overlays relevant to the problem, captures the viewport and returns the image together with the diagnose_scene_issue facts. Then make the smallest fix, and capture again (label 'after') to verify.",
            params: const {
                &[
                    req("problem", Ty::Str, "what looks wrong"),
                    opt("entities", Ty::StrList, "objects involved"),
                    opt(
                        "quality",
                        Ty::Enum(&["thumbnail", "low", "medium", "high"]),
                        "capture size (default medium)",
                    ),
                    opt(
                        "overlays",
                        Ty::Bool,
                        "enable relevant debug overlays for the capture (default true)",
                    ),
                ]
            },
            returns: "PNG image + { facts, capture metadata }",
            example: "{\"problem\": \"This building is pink\", \"entities\": [\"Town Hall\"]}",
            handler: investigate,
            risk: None,
        },
    ]
}

// =====================================================================
// Validation
// =====================================================================

struct Issues(Vec<Value>, usize);

impl Issues {
    fn push(
        &mut self,
        world: &World,
        severity: &str,
        code: &str,
        e: Option<Entity>,
        message: String,
        suggestion: &str,
    ) {
        if self.0.len() >= self.1 {
            return;
        }
        let mut v = json!({ "severity": severity, "code": code, "message": message });
        if let Some(e) = e {
            v["entity"] =
                json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e) });
        }
        if !suggestion.is_empty() {
            v["suggestion"] = json!(suggestion);
        }
        self.0.push(v);
    }
}

pub fn validate(world: &mut World, only: Option<Vec<Entity>>, limit: usize) -> Value {
    let all = query::scene_entities(world, false);
    let scope: Vec<Entity> = match &only {
        Some(roots) => {
            let mut v = Vec::new();
            for r in roots {
                crate::ops::descendants(world, *r, &mut v);
            }
            v
        }
        None => all.clone(),
    };
    let mut issues = Issues(Vec::new(), limit);
    let db_failed: std::collections::HashMap<String, String> = world
        .get_resource::<AssetDatabase>()
        .map(|db| {
            db.records()
                .filter_map(|r| {
                    if let ImportStatus::Failed(e) = &r.status {
                        Some((r.path.clone(), e.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // Who carries which tags (AI targets).
    let tags: std::collections::HashSet<String> = all
        .iter()
        .filter_map(|e| world.get::<Tags>(*e))
        .flat_map(|t| t.0.iter().map(|s| s.to_lowercase()))
        .collect();
    let has_nav_surface = all
        .iter()
        .any(|e| world.get::<NavMeshSurface>(*e).is_some());
    for &e in &scope {
        if let Some(t) = world.get::<Transform>(e) {
            if !t.translation.is_finite() || !t.rotation.is_finite() || !t.scale.is_finite() {
                issues.push(
                    world,
                    "error",
                    "INVALID_TRANSFORM",
                    Some(e),
                    "transform contains NaN or infinity".into(),
                    "set_transform with valid values",
                );
            } else if t.scale.abs().min_element() < 1e-5 {
                issues.push(
                    world,
                    "warning",
                    "ZERO_SCALE",
                    Some(e),
                    format!("scale {:?} makes the object invisible/degenerate", t.scale),
                    "set_transform scale",
                );
            }
        }
        if let Some(gt) = world.get::<GlobalTransform>(e) {
            if gt.translation().y < -100.0 {
                issues.push(
                    world,
                    "warning",
                    "FAR_BELOW_WORLD",
                    Some(e),
                    format!("at y = {:.1}, far below the scene", gt.translation().y),
                    "move it back up (set_transform) or delete it",
                );
            }
        }
        for (use_, path) in crate::introspect::entity_assets(world, e) {
            if path.starts_with("missing") {
                issues.push(world, "error", "MISSING_ASSET", Some(e), format!("{use_} references an asset that no longer exists ({path})"), "assign an existing asset (search_assets) with set_component_property / assign_asset");
            } else if let Some(err) = db_failed.get(&path) {
                issues.push(
                    world,
                    "error",
                    "ASSET_IMPORT_FAILED",
                    Some(e),
                    format!("{use_} uses {path}, which failed to import: {err}"),
                    "inspect_asset for details; fix the file or use another asset",
                );
            }
        }
        if let Some(p) = world.get::<PrefabInstance>(e) {
            if let Some(path) = query::asset_path(world, p.prefab).as_str() {
                if path.starts_with("missing:") {
                    issues.push(
                        world,
                        "error",
                        "PREFAB_SOURCE_MISSING",
                        Some(e),
                        "prefab instance whose prefab file is missing".into(),
                        "unpack_prefab to keep the objects, or delete the instance",
                    );
                }
            }
        }
        if let Some(body) = world.get::<PhysicsBody>(e) {
            if body.body_type != becy_runtime::physics::BodyType::Static
                && !has_collider_in_subtree(world, e)
            {
                issues.push(world, "warning", "BODY_WITHOUT_COLLIDER", Some(e), format!("{:?} body with no collider on it or its children: it has no shape and falls through everything", body.body_type), "add_component PhysicsCollider (fit its shape to the mesh)");
            }
        }
        if world.get::<CharacterBody>(e).is_some() && !has_collider_in_subtree(world, e) {
            issues.push(
                world,
                "warning",
                "CHARACTER_WITHOUT_COLLIDER",
                Some(e),
                "character body without a collider".into(),
                "add_component PhysicsCollider with a capsule",
            );
        }
        for (comp, target) in query::object_refs(world, e) {
            if world.resource::<EntityIndex>().get(target).is_none() {
                issues.push(
                    world,
                    "warning",
                    "DANGLING_REFERENCE",
                    Some(e),
                    format!("{comp} references an object that no longer exists"),
                    "set the reference to an existing object (or null) with set_component_property",
                );
            }
        }
        if let Some(ai) = world.get::<AiController>(e) {
            let t = ai.target_tag.to_lowercase();
            if !t.is_empty() && !tags.contains(&t) {
                issues.push(
                    world,
                    "warning",
                    "AI_TARGET_TAG_UNUSED",
                    Some(e),
                    format!(
                        "AiController targets tag '{}' but no object has that tag",
                        ai.target_tag
                    ),
                    "add the tag to the target (e.g. the player's Tags) or change target_tag",
                );
            }
        }
        if world.get::<NavAgent>(e).is_some() && !has_nav_surface {
            issues.push(
                world,
                "warning",
                "NO_NAVMESH",
                Some(e),
                "navigation agent, but the scene has no NavMeshSurface to bake a nav mesh from"
                    .into(),
                "add a NavMeshSurface component to the ground/level object",
            );
        }
        if let Some(route) = world.get::<PatrolRoute>(e) {
            let dangling = route
                .waypoints
                .iter()
                .filter(|w| w.0.is_none() || w.resolve(world.resource::<EntityIndex>()).is_none())
                .count();
            if dangling > 0 {
                issues.push(
                    world,
                    "warning",
                    "PATROL_WAYPOINT_MISSING",
                    Some(e),
                    format!("{dangling} patrol waypoint(s) are empty or deleted"),
                    "point waypoints at existing objects",
                );
            }
        }
        if let Some(l) = world.get::<LightKind>(e) {
            let zero = match l {
                LightKind::Directional { illuminance, .. } => *illuminance <= 0.0,
                LightKind::Point { intensity, .. }
                | LightKind::Spot { intensity, .. }
                | LightKind::Area { intensity, .. } => *intensity <= 0.0,
                #[allow(unreachable_patterns)]
                _ => false,
            };
            if zero {
                issues.push(
                    world,
                    "info",
                    "LIGHT_OFF",
                    Some(e),
                    "light with zero intensity".into(),
                    "",
                );
            }
        }
    }
    if only.is_none() {
        if !all.iter().any(|e| world.get::<GameCamera>(*e).is_some()) {
            issues.push(
                world,
                "warning",
                "NO_GAME_CAMERA",
                None,
                "the scene has no GameCamera: Play shows nothing".into(),
                "create_entity preset camera (or setup_camera)",
            );
        }
        let lights = all
            .iter()
            .filter(|e| world.get::<LightKind>(**e).is_some())
            .count();
        let env = world.get_resource::<SceneEnvironment>();
        if lights == 0 && env.is_some_and(|e| e.ambient_brightness < 200.0 && !e.sky_lighting) {
            issues.push(
                world,
                "warning",
                "NO_LIGHTS",
                None,
                "no lights and little ambient light: the scene renders dark".into(),
                "create_entity preset directional_light, or raise environment ambient_brightness",
            );
        }
    }
    let count = |s: &str| issues.0.iter().filter(|i| i["severity"] == s).count();
    json!({
        "ok": count("error") == 0,
        "checked_objects": scope.len(),
        "counts": { "errors": count("error"), "warnings": count("warning"), "info": count("info") },
        "issues": issues.0,
    })
}

fn has_collider_in_subtree(world: &World, e: Entity) -> bool {
    let mut v = Vec::new();
    crate::ops::descendants(world, e, &mut v);
    v.iter().any(|x| {
        world.get::<PhysicsCollider>(*x).is_some()
            || world.get::<becy_runtime::physics::Terrain>(*x).is_some()
    })
}

fn validate_scene(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let only = match a.get("entities") {
        Some(_) => Some(entity_list(world, a, "entities")?),
        None => None,
    };
    let v = validate(world, only, u(a, "limit", 100).clamp(1, 1000));
    world.resource_mut::<crate::mcp::McpState>().task.validation = Some(v["counts"].clone());
    Ok(v.into())
}

fn validate_project(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    let scene = validate(world, None, 50);
    let mut assets = json!({});
    if let Some(db) = world.get_resource::<AssetDatabase>() {
        let failed: Vec<Value> = db
            .records()
            .filter_map(|r| {
                if let ImportStatus::Failed(e) = &r.status {
                    Some(json!({ "path": r.path, "error": e }))
                } else {
                    None
                }
            })
            .take(50)
            .collect();
        let missing: Vec<Value> = db
            .records()
            .filter(|r| !r.missing_dependencies.is_empty())
            .take(50)
            .map(|r| json!({ "path": r.path, "missing": r.missing_dependencies }))
            .collect();
        assets =
            json!({ "total": db.len(), "failed_imports": failed, "missing_dependencies": missing });
    }
    let code = super::code::cargo_summary(world, 20);
    let settings = world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .cloned();
    let build = settings.map(|s| {
        let startup = world.resource::<EditorDocument>().assets_dir().join(&s.project.startup_scene);
        json!({ "startup_scene": s.project.startup_scene, "startup_scene_exists": startup.is_file(), "target": s.build.target.label(), "profile": format!("{:?}", s.build.profile) })
    });
    Ok(json!({ "scene": scene, "assets": assets, "code": code, "build": build }).into())
}

// =====================================================================
// Diagnosis context
// =====================================================================

const AREAS: &[(&str, &[&str])] = &[
    (
        "physics",
        &[
            "float",
            "floor",
            "fall",
            "fell",
            "collid",
            "collision",
            "physics",
            "ground",
            "sink",
            "through",
            "bounce",
            "stuck",
            "inside",
            "clip",
            "gravity",
            "push",
        ],
    ),
    (
        "transform",
        &[
            "position",
            "wrong place",
            "rotated",
            "upside",
            "scale",
            "huge",
            "tiny",
            "inside",
            "floating",
            "offset",
            "misplaced",
            "wall",
        ],
    ),
    (
        "lighting",
        &[
            "dark", "bright", "light", "shadow", "exposure", "black", "washed", "night", "sun",
            "fog", "glow", "bloom",
        ],
    ),
    (
        "material",
        &[
            "pink",
            "magenta",
            "material",
            "texture",
            "stretched",
            "color",
            "colour",
            "transparent",
            "shader",
            "missing texture",
            "uv",
            "looks",
        ],
    ),
    (
        "navigation",
        &[
            "nav",
            "chase",
            "walk",
            "path",
            "follow",
            "patrol",
            "stuck",
            "move toward",
            "ai",
            "enemy",
            "agent",
        ],
    ),
    (
        "ui",
        &[
            "ui",
            "hud",
            "health bar",
            "button",
            "anchor",
            "16:9",
            "resolution",
            "text",
            "canvas",
            "menu",
        ],
    ),
    (
        "animation",
        &[
            "anim",
            "feet",
            "slide",
            "pose",
            "walk cycle",
            "clip",
            "blend",
            "root motion",
            "t-pose",
        ],
    ),
    (
        "audio",
        &["sound", "audio", "music", "volume", "hear", "silent"],
    ),
];

fn areas_for(problem: &str) -> Vec<&'static str> {
    let p = problem.to_lowercase();
    AREAS
        .iter()
        .filter(|(_, kws)| kws.iter().any(|k| p.contains(k)))
        .map(|(a, _)| *a)
        .collect()
}

/// Objects whose names appear in the problem text.
fn mentioned(world: &mut World, problem: &str) -> Vec<Entity> {
    let p = problem.to_lowercase();
    let all = query::scene_entities(world, true);
    // (exact full name?, position of the first mention): full names first, then in text order.
    let mut hits: Vec<((bool, usize), Entity)> = all
        .into_iter()
        .filter_map(|e| {
            let n = query::name_of(world, e).to_lowercase();
            let base = n
                .split(['_', ' ', '(', '.'])
                .next()
                .unwrap_or(&n)
                .trim()
                .to_string();
            if n.len() >= 3 && p.contains(&n) {
                Some(((false, p.find(&n).unwrap_or(0)), e))
            } else if base.len() >= 3
                && p.split(|c: char| !c.is_alphanumeric())
                    .any(|w| w == base || w.trim_end_matches('s') == base)
            {
                Some(((true, p.find(&base).unwrap_or(usize::MAX)), e))
            } else {
                None
            }
        })
        .collect();
    hits.sort_by_key(|h| h.0);
    // Prefer exact full-name matches; cap the rest.
    hits.into_iter().take(6).map(|h| h.1).collect()
}

fn involved(world: &mut World, a: &Value) -> Result<Vec<Entity>, ToolError> {
    if a.get("entities").is_some() {
        return entity_list(world, a, "entities");
    }
    let problem = s(a, "problem").unwrap_or("");
    let mut v = mentioned(world, problem);
    if v.is_empty() {
        v = selected_entities(world);
    }
    Ok(v)
}

/// What is directly below an object: the nearest surface whose bounds
/// overlap it horizontally, and the vertical gap (positive = floating).
fn support_below(world: &mut World, e: Entity) -> Value {
    let Some((lo, hi)) = query::subtree_bounds(world, e) else {
        return Value::Null;
    };
    let mut own = Vec::new();
    crate::ops::descendants(world, e, &mut own);
    let all = query::scene_entities(world, true);
    let mut best: Option<(f32, Entity)> = None;
    for x in all {
        if own.contains(&x) {
            continue;
        }
        let Some((xl, xh)) = query::world_bounds(world, x) else {
            continue;
        };
        if xl == xh {
            continue;
        }
        let overlap = xl.x <= hi.x && xh.x >= lo.x && xl.z <= hi.z && xh.z >= lo.z;
        if !overlap || xh.y > hi.y {
            continue;
        }
        let gap = lo.y - xh.y;
        if gap > -0.5 && best.is_none_or(|b| gap.abs() < b.0.abs()) {
            best = Some((gap, x));
        }
    }
    match best {
        Some((gap, x)) => json!({
            "object_bottom_y": query::round(lo.y),
            "surface": { "id": query::entity_id(world, x), "name": query::name_of(world, x), "top_y": query::round(lo.y - gap), "has_collider": world.get::<PhysicsCollider>(x).is_some() || world.get::<becy_runtime::physics::Terrain>(x).is_some() },
            "gap": query::round(gap),
            "reading": if gap > 0.05 { "floating above the surface" } else if gap < -0.05 { "sunk into the surface" } else { "resting on the surface" },
            "note": "Bounds-based (render bounds); compare with collider offsets/sizes.",
        }),
        None => {
            json!({ "object_bottom_y": query::round(lo.y), "surface": null, "reading": "no object found below (nothing to stand on?)" })
        }
    }
}

fn component_values(world: &World, e: Entity, names: &[&str]) -> Value {
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut out = json!({});
    for (tid, short, _) in query::components_of(world, e) {
        if names.iter().any(|n| {
            short == *n || (n.ends_with('*') && short.starts_with(n.trim_end_matches('*')))
        }) {
            if let Some(v) = crate::history::read_component(world, e, tid) {
                out[short] = reflect_json::to_json(world, &registry, v.as_ref());
            }
        }
    }
    out
}

pub fn diagnose_context(world: &mut World, a: &Value) -> Result<Value, ToolError> {
    let problem = rs(a, "problem")?.to_string();
    let mut areas: Vec<&str> = match a.get("areas").and_then(|v| v.as_array()) {
        Some(list) => list
            .iter()
            .filter_map(|x| x.as_str())
            .filter_map(|x| AREAS.iter().find(|a| a.0 == x).map(|a| a.0))
            .collect(),
        None => areas_for(&problem),
    };
    if areas.is_empty() {
        areas = vec!["transform", "physics", "material", "lighting"];
    }
    let entities = involved(world, a)?;
    let mut facts = json!({});
    let mut ents = Vec::new();
    for &e in entities.iter().take(5) {
        let mut rep = super::entity::entity_report(world, e, &json!({ "values": true }));
        if areas.contains(&"physics") || areas.contains(&"transform") {
            rep["support_below"] = support_below(world, e);
            let near: Vec<Value> = {
                let (lo, hi) = query::subtree_bounds(world, e).unwrap_or_default();
                let all = query::scene_entities(world, true);
                let mut own = Vec::new();
                crate::ops::descendants(world, e, &mut own);
                all.into_iter()
                    .filter(|x| !own.contains(x))
                    .filter_map(|x| {
                        let (xl, xh) = query::world_bounds(world, x)?;
                        (xl != xh && xl.cmple(hi).all() && xh.cmpge(lo).all()).then(|| json!({ "id": query::entity_id(world, x), "name": query::name_of(world, x), "has_collider": world.get::<PhysicsCollider>(x).is_some() }))
                    })
                    .take(10)
                    .collect()
            };
            rep["overlapping_objects"] = json!(near);
        }
        ents.push(rep);
    }
    // Area facts.
    let all = query::scene_entities(world, true);
    if areas.contains(&"physics") {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        facts["physics_settings"] = world
            .get_resource::<becy_runtime::PhysicsSettings>()
            .map(|p| reflect_json::to_json(world, &registry, p))
            .unwrap_or(Value::Null);
        facts["collision_layers"] = world
            .get_resource::<becy_runtime::project::ProjectSettings>()
            .map(|p| reflect_json::to_json(world, &registry, &p.physics))
            .unwrap_or(Value::Null);
        drop(registry);
        let ground: Vec<Value> = all
            .iter()
            .filter(|e| {
                world.get::<becy_runtime::physics::Terrain>(**e).is_some()
                    || (world.get::<PhysicsCollider>(**e).is_some()
                        && world
                            .get::<PhysicsBody>(**e)
                            .is_none_or(|b| b.body_type == becy_runtime::physics::BodyType::Static))
            })
            .take(15)
            .map(|e| query::summary(world, *e))
            .collect();
        facts["static_colliders"] = json!(ground);
        facts["hint"] = json!(
            "Floating/sinking: compare support_below.gap with collider shape/offset vs the mesh bounds. Falling through: missing collider on the floor, sensor=true, collision layers that don't collide, or a body without collider."
        );
    }
    if areas.contains(&"lighting") {
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        facts["environment"] = world
            .get_resource::<SceneEnvironment>()
            .map(|e| reflect_json::to_json(world, &registry, e))
            .unwrap_or(Value::Null);
        drop(registry);
        facts["lights"] = Value::Array(
            all.iter()
                .filter_map(|e| query::light_summary(world, *e))
                .take(30)
                .collect(),
        );
        facts["cameras"] = Value::Array(all.iter().filter(|e| world.get::<GameCamera>(**e).is_some()).map(|e| json!({ "id": query::entity_id(world, *e), "name": query::name_of(world, *e), "camera": component_values(world, *e, &["GameCamera"])["GameCamera"].clone() })).collect());
        facts["hint"] = json!(
            "Too dark: check exposure_ev100, ambient_brightness, sky_lighting, light intensities/ranges and their distance to the area, and whether materials are very dark. Change the smallest thing (set_scene_setting / set_component_property)."
        );
    }
    if areas.contains(&"material") {
        let mut mats = Vec::new();
        for &e in entities.iter().take(5) {
            let mut list = Vec::new();
            crate::ops::descendants(world, e, &mut list);
            for x in list.into_iter().take(20) {
                let v = component_values(
                    world,
                    x,
                    &[
                        "SimpleMaterial",
                        "MaterialRef",
                        "ModelInstance",
                        "MeshShape",
                    ],
                );
                if v.as_object().is_some_and(|m| !m.is_empty()) {
                    let assets: Vec<Value> = crate::introspect::entity_assets(world, x)
                        .into_iter()
                        .map(|(k, p)| {
                            let status = world
                                .get_resource::<AssetDatabase>()
                                .and_then(|db| db.by_path(&p))
                                .map(|r| format!("{:?}", r.status));
                            json!({ "use": k, "path": p, "import_status": status })
                        })
                        .collect();
                    mats.push(json!({ "id": query::entity_id(world, x), "name": query::name_of(world, x), "material": v, "assets": assets }));
                }
            }
        }
        facts["materials"] = json!(mats);
        facts["hint"] = json!(
            "Pink/magenta usually means a missing or failed texture/shader/material asset: check import_status and missing assets, then reassign an existing asset (search_assets + assign_asset). Stretched textures: check UV tiling in the material and the object's non-uniform scale."
        );
    }
    if areas.contains(&"navigation") {
        let mut nav = Vec::new();
        for &e in entities.iter().take(5) {
            let v = component_values(
                world,
                e,
                &[
                    "NavAgent",
                    "AiController",
                    "PatrolRoute",
                    "AiState",
                    "NavAgentState",
                ],
            );
            if v.as_object().is_some_and(|m| !m.is_empty()) {
                let target_tag = world.get::<AiController>(e).map(|a| a.target_tag.clone());
                let holders: Vec<Value> = target_tag.as_ref().map(|t| all.iter().filter(|x| world.get::<Tags>(**x).is_some_and(|tg| tg.0.iter().any(|s| s.eq_ignore_ascii_case(t)))).map(|x| json!({ "id": query::entity_id(world, *x), "name": query::name_of(world, *x), "position": world.get::<GlobalTransform>(*x).map(|g| query::vec3(g.translation())) })).collect()).unwrap_or_default();
                nav.push(json!({ "entity": query::name_of(world, e), "components": v, "target_tag": target_tag, "objects_with_target_tag": holders }));
            }
        }
        facts["agents"] = json!(nav);
        facts["nav_surfaces"] = Value::Array(
            all.iter()
                .filter(|e| world.get::<NavMeshSurface>(**e).is_some())
                .take(10)
                .map(|e| query::summary(world, *e))
                .collect(),
        );
        facts["navmesh_baked"] = json!(
            world
                .query::<&becy_runtime::navigation::NavMesh>()
                .iter(world)
                .next()
                .is_some()
        );
        facts["hint"] = json!(
            "Not chasing: no object carries the AI's target_tag, detection_radius/field_of_view too small, no NavMeshSurface/baked nav mesh, the agent is off the nav mesh, or speed is 0. Verify at runtime: play, then read AiState/NavAgentState (watch_property) and capture_debug_view topic 'ai'."
        );
    }
    if areas.contains(&"ui") {
        facts["canvases"] = Value::Array(all.iter().filter(|e| world.get::<becy_runtime::ui::UiCanvas>(**e).is_some()).take(10).map(|e| json!({ "id": query::entity_id(world, *e), "name": query::name_of(world, *e), "canvas": component_values(world, *e, &["UiCanvas"])["UiCanvas"].clone() })).collect());
        for (i, &e) in entities.iter().take(5).enumerate() {
            facts["ui_nodes"][i] = json!({ "name": query::name_of(world, e), "layout": component_values(world, e, &["Node", "Ui*"]) });
        }
        facts["game_resolution"] = world
            .get_resource::<becy_runtime::project::ProjectSettings>()
            .map(|p| json!(format!("{:?}", p.window().resolution.size())))
            .unwrap_or(Value::Null);
        facts["hint"] = json!(
            "Layout problems on other aspect ratios are anchors/positioning (Node left/right/top/bottom, percent vs px) and the canvas scale mode, not code. Fix the UI data with set_component_property."
        );
    }
    if areas.contains(&"animation") {
        for (i, &e) in entities.iter().take(5).enumerate() {
            facts["animation"][i] = json!({ "name": query::name_of(world, e), "components": component_values(world, e, &["Anim*", "CharacterBody", "NavAgent"]) });
        }
        facts["hint"] = json!(
            "Foot sliding: compare the clip's authored speed (and playback speed) with the movement speed of the controller/agent; root motion settings. Usually configuration, not code."
        );
    }
    if areas.contains(&"audio") {
        for (i, &e) in entities.iter().take(5).enumerate() {
            facts["audio"][i] = json!({ "name": query::name_of(world, e), "components": component_values(world, e, &["Audio*"]) });
        }
        let registry = world.resource::<AppTypeRegistry>().clone();
        let registry = registry.read();
        facts["mixer"] = world
            .get_resource::<becy_runtime::AudioMixer>()
            .map(|m| reflect_json::to_json(world, &registry, m))
            .unwrap_or(Value::Null);
    }
    // Recent context.
    let recent_logs: Vec<Value> = {
        let log = world.resource::<ConsoleLog>().0.lock_ok();
        log.iter()
            .rev()
            .filter(|l| matches!(l.level, LogLevel::Warn | LogLevel::Error))
            .take(15)
            .map(super::runtime::log_line_json)
            .collect()
    };
    let recent_changes: Vec<String> = world
        .resource::<crate::history::EditorHistory>()
        .undo
        .iter()
        .rev()
        .take(10)
        .map(|t| t.label.clone())
        .collect();
    let validation = if entities.is_empty() {
        validate(world, None, 20)
    } else {
        validate(world, Some(entities.clone()), 20)
    };
    let mut next = Vec::new();
    for area in &areas {
        next.push(match *area {
            "physics" => "capture_debug_view {topic: physics, focus_entity} → play {frames: 60} → inspect_entity runtime / watch_property Transform.translation → stop",
            "transform" => "capture_viewport {focus_entity} → compare transform/world_bounds with neighbours → set_transform (smallest fix) → capture again",
            "lighting" => "capture_viewport {quality: medium} → adjust exposure/ambient/light intensity (set_scene_setting / set_component_property) → capture again",
            "material" => "capture_viewport {focus_entity} → inspect_asset on the referenced material/texture → search_assets for a replacement → assign_asset → capture",
            "navigation" => "capture_debug_view {topic: ai} → play → watch_property AiState → get_runtime_messages {kind: AiEvent} → pause → fix configuration (tags, radius, nav surface)",
            "ui" => "capture_viewport (Play) or capture_game_window → inspect UI nodes → fix anchors/sizes with set_component_property",
            "animation" => "play → capture_viewport → compare clip speed vs movement speed → adjust configuration",
            _ => "inspect_entity on the involved objects",
        });
    }
    Ok(json!({
        "problem": problem,
        "areas": areas,
        "entities": ents,
        "involved_from": if a.get("entities").is_some() { "argument" } else if entities.is_empty() { "nothing matched: pass entities" } else { "names in the problem text / selection" },
        "facts": facts,
        "validation": validation,
        "recent": { "warnings_and_errors": recent_logs, "changes": recent_changes, "play_state": format!("{:?}", crate::runtime_host::transport_state(world)) },
        "suggested_next_steps": next,
        "reminder": "Determine the cause from these facts, apply the smallest editor-native fix (not Rust code unless behaviour is missing), then verify (capture/validate/run).",
    }))
}

fn diagnose(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let v = diagnose_context(world, a)?;
    remember(world, a, &v);
    Ok(v.into())
}

fn remember(world: &mut World, a: &Value, v: &Value) {
    let ids: Vec<String> = v["entities"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|e| e["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut st = world.resource_mut::<crate::mcp::McpState>();
    if st.task.task.is_empty() {
        st.task.task = s(a, "problem").unwrap_or("").to_string();
        st.task.status = "investigating".into();
    }
    for id in ids {
        if !st.task.relevant_entities.contains(&id) && st.task.relevant_entities.len() < 20 {
            st.task.relevant_entities.push(id);
        }
    }
}

fn diagnose_runtime(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entities = involved(world, a)?;
    let mut ents = Vec::new();
    let mut patterns = Vec::new();
    for &e in entities.iter().take(5) {
        patterns.push(format!("{e:?}"));
        let mut r = json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e) });
        r["runtime"] =
            super::entity::entity_report(world, e, &json!({ "values": false }))["runtime"].clone();
        r["state"] = component_values(
            world,
            e,
            &[
                "Transform",
                "AiState",
                "NavAgentState",
                "LinearVelocity",
                "AngularVelocity",
                "CharacterBody",
                "PhysicsBody",
                "Health",
            ],
        );
        r["support_below"] = support_below(world, e);
        ents.push(r);
    }
    let messages: Vec<Value> = world
        .get_resource::<becy_runtime::message_log::MessageLog>()
        .map(|log| log.entries.iter().rev().filter(|m| patterns.is_empty() || patterns.iter().any(|p| m.text.contains(p.as_str()))).take(30).map(|m| json!({ "frame": m.frame, "kind": m.kind, "text": m.text.chars().take(300).collect::<String>() })).collect())
        .unwrap_or_default();
    let logs: Vec<Value> = {
        let log = world.resource::<ConsoleLog>().0.lock_ok();
        log.iter()
            .rev()
            .filter(|l| {
                l.source == LogSource::Runtime
                    && matches!(l.level, LogLevel::Warn | LogLevel::Error)
            })
            .take(20)
            .map(super::runtime::log_line_json)
            .collect()
    };
    let mut out = json!({ "problem": s(a, "problem"), "runtime": super::runtime::runtime_json(world), "entities": ents, "messages": messages, "runtime_warnings": logs });
    if crate::ops::is_editing(world) {
        out["hint"] = json!(
            "The game is not running: play (or step {frames: N}) and call this again while paused to see live state."
        );
    }
    Ok(out.into())
}

fn investigate(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let facts = diagnose_context(world, a)?;
    remember(world, a, &facts);
    let areas: Vec<String> = facts["areas"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut layers = serde_json::Map::new();
    if b(a, "overlays", true) {
        if areas.iter().any(|x| x == "physics") {
            layers.insert("colliders".into(), json!(true));
            layers.insert("contacts".into(), json!(true));
        }
        if areas.iter().any(|x| x == "navigation") {
            layers.insert("navmesh".into(), json!(true));
            layers.insert("paths".into(), json!(true));
            layers.insert("ai".into(), json!(true));
        }
    }
    let restore = if layers.is_empty() {
        Vec::new()
    } else {
        super::viewport::apply_layers(world, &layers).unwrap_or_default()
    };
    let mut settle = 2;
    let first = facts["entities"]
        .as_array()
        .and_then(|l| l.first())
        .and_then(|e| e["id"].as_str())
        .map(str::to_string);
    if let Some(id) = &first {
        if let Ok(e) = query::resolve(world, id) {
            super::viewport::focus_on(world, e);
            settle = 3;
        }
    }
    let after: Option<Box<dyn FnOnce(&mut World) + Send + Sync>> =
        (!restore.is_empty()).then(|| {
            Box::new(move |w: &mut World| {
                let m: serde_json::Map<String, Value> =
                    restore.into_iter().map(|(k, v)| (k, json!(v))).collect();
                let _ = super::viewport::apply_layers(w, &m);
            }) as Box<dyn FnOnce(&mut World) + Send + Sync>
        });
    let spec = CaptureSpec {
        source: Source::Viewport,
        region: None,
        max_size: capture::max_size_for(s(a, "quality").unwrap_or("medium")),
        settle_frames: settle,
        after,
        label: Some("investigate".into()),
        include_metadata: true,
    };
    let mut job = match capture::start(world, spec) {
        Ok(j) => j,
        Err(e) => {
            // Still useful without a picture.
            let mut f = facts;
            f["capture_error"] = e.to_json()["error"].clone();
            return Ok(f.into());
        }
    };
    let mut facts = Some(facts);
    Ok(Outcome::Pending(Box::new(move |world: &mut World| {
        let r = job(world)?;
        let facts = facts.take().unwrap_or_default();
        Some(Ok(match r {
            Ok(reply) => {
                let mut data = facts;
                data["capture"] = reply.data;
                data["summary"] = json!("captured and gathered facts");
                Reply {
                    data,
                    images: reply.images,
                }
            }
            Err(e) => {
                let mut data = facts;
                data["capture_error"] = e.to_json()["error"].clone();
                Reply::new(data)
            }
        }))
    })))
}

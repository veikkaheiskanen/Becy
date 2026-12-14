//! VIEWPORT tools: screenshots (viewport, window, game window, regions,
//! focused entities, debug views), selection, camera framing and debug
//! overlays. These prepare the editor for investigation; none change the scene.

use super::*;
use crate::mcp::capture::{self, CaptureSpec, Region, Source};
use crate::mcp::{Outcome, query, reflect_json};
use crate::nav_edit::NavDebugView;
use crate::physics::PhysicsDebugView;
use crate::state::*;
use crate::viewport::{EditorCamera, ViewPreset};

const CAPTURE_PARAMS: &[Param] = &[
    opt(
        "quality",
        Ty::Enum(&["thumbnail", "low", "medium", "high", "full"]),
        "longest side 320/640/1024/1600/native (default low: use the cheapest that answers the question)",
    ),
    opt(
        "max_size",
        Ty::Int,
        "longest side in pixels (overrides quality)",
    ),
    opt(
        "region",
        Ty::Obj,
        "{x, y, width, height} crop in pixels of the source, or fractions 0–1 with \"units\": \"fraction\"",
    ),
    opt(
        "focus_entity",
        Ty::Str,
        "frame this entity in the editor camera first",
    ),
    opt(
        "debug_layers",
        Ty::StrList,
        "enable these overlays just for this capture (e.g. colliders, navmesh)",
    ),
    opt(
        "label",
        Ty::Str,
        "name for before/after comparisons, e.g. 'before-fix'",
    ),
    opt(
        "include_metadata",
        Ty::Bool,
        "attach camera/scene/selection/play state/overlays (default true)",
    ),
];

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "capture_viewport",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Screenshot of the scene viewport (in Play mode it shows the game camera), optionally a region, after framing an entity, or with debug overlays; with the editor state that explains it. Use low quality to diagnose, high for final verification.",
            params: const {
                &[
                    opt(
                        "source",
                        Ty::Enum(&["viewport", "editor_window"]),
                        "viewport (default) or the whole editor window",
                    ),
                    CAPTURE_PARAMS[0],
                    CAPTURE_PARAMS[1],
                    CAPTURE_PARAMS[2],
                    CAPTURE_PARAMS[3],
                    CAPTURE_PARAMS[4],
                    CAPTURE_PARAMS[5],
                    CAPTURE_PARAMS[6],
                ]
            },
            returns: "PNG image + { source_size, captured_region, state }",
            example: "{\"quality\": \"low\", \"focus_entity\": \"Player\"}",
            handler: |w, a, _| {
                capture_tool(
                    w,
                    a,
                    if s(a, "source") == Some("editor_window") {
                        Source::EditorWindow
                    } else {
                        Source::Viewport
                    },
                )
            },
            risk: None,
        },
        ToolDef {
            name: "capture_viewport_region",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Screenshot of one region of the viewport (x, y, width, height in viewport pixels, or fractions) for close-up visual investigation without re-capturing the whole view.",
            params: const {
                &[
                    req("x", Ty::Num, "left"),
                    req("y", Ty::Num, "top"),
                    req("width", Ty::Num, "width"),
                    req("height", Ty::Num, "height"),
                    opt(
                        "units",
                        Ty::Enum(&["pixels", "fraction"]),
                        "pixels (default) or 0–1 fractions",
                    ),
                    CAPTURE_PARAMS[0],
                    CAPTURE_PARAMS[6],
                ]
            },
            returns: "PNG image + metadata",
            example: "{\"x\": 0.25, \"y\": 0.25, \"width\": 0.5, \"height\": 0.5, \"units\": \"fraction\"}",
            handler: |w, a, _| {
                let mut a = a.clone();
                a["region"] = json!({ "x": a["x"], "y": a["y"], "width": a["width"], "height": a["height"], "units": a.get("units").cloned().unwrap_or(json!("pixels")) });
                capture_tool(w, &a, Source::Viewport)
            },
            risk: None,
        },
        ToolDef {
            name: "capture_game_window",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Screenshot of the running game's own window (Play in Window), optionally a region. Compare with capture_viewport to tell editor-view issues from runtime issues.",
            params: const {
                &[
                    CAPTURE_PARAMS[0],
                    CAPTURE_PARAMS[1],
                    CAPTURE_PARAMS[2],
                    CAPTURE_PARAMS[5],
                    CAPTURE_PARAMS[6],
                ]
            },
            returns: "PNG image + metadata",
            example: "{\"quality\": \"medium\"}",
            handler: |w, a, _| capture_tool(w, a, Source::GameWindow),
            risk: None,
        },
        ToolDef {
            name: "capture_game_region",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Screenshot of a region of the game window.",
            params: const {
                &[
                    req("x", Ty::Num, "left"),
                    req("y", Ty::Num, "top"),
                    req("width", Ty::Num, "width"),
                    req("height", Ty::Num, "height"),
                    opt(
                        "units",
                        Ty::Enum(&["pixels", "fraction"]),
                        "pixels (default) or fractions",
                    ),
                    CAPTURE_PARAMS[0],
                ]
            },
            returns: "PNG image + metadata",
            example: "{\"x\": 0, \"y\": 0, \"width\": 0.3, \"height\": 0.2, \"units\": \"fraction\"}",
            handler: |w, a, _| {
                let mut a = a.clone();
                a["region"] = json!({ "x": a["x"], "y": a["y"], "width": a["width"], "height": a["height"], "units": a.get("units").cloned().unwrap_or(json!("pixels")) });
                capture_tool(w, &a, Source::GameWindow)
            },
            risk: None,
        },
        ToolDef {
            name: "select_entities",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Select objects in the editor (hierarchy, inspector and gizmos follow), add to the selection, or clear it.",
            params: const {
                &[
                    opt("entities", Ty::StrList, "objects to select"),
                    opt(
                        "mode",
                        Ty::Enum(&["replace", "add", "clear"]),
                        "default replace",
                    ),
                ]
            },
            returns: "{ selection }",
            example: "{\"entities\": [\"Enemy_01\"]}",
            handler: select,
            risk: None,
        },
        ToolDef {
            name: "focus_entity",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Select an object and frame it in the editor camera (like pressing F).",
            params: const { &[req("entity", Ty::Str, "object to frame")] },
            returns: "{ camera }",
            example: "{\"entity\": \"Player\"}",
            handler: focus,
            risk: None,
        },
        ToolDef {
            name: "set_camera_view",
            category: Category::Viewport,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Point the editor camera: orbit around a point or entity at a distance/yaw/pitch, use an axis view (top, front…), or look through a scene camera. Does not move scene cameras (use set_transform for that).",
            params: const {
                &[
                    opt("focus", Ty::Any, "point [x,y,z] or entity to orbit"),
                    opt("distance", Ty::Num, "metres from the focus"),
                    opt("yaw_deg", Ty::Num, "horizontal angle"),
                    opt("pitch_deg", Ty::Num, "vertical angle (negative looks down)"),
                    opt(
                        "preset",
                        Ty::Enum(&[
                            "perspective",
                            "top",
                            "bottom",
                            "front",
                            "back",
                            "right",
                            "left",
                        ]),
                        "axis view",
                    ),
                    opt(
                        "look_through",
                        Ty::Str,
                        "align the view with this camera/object",
                    ),
                ]
            },
            returns: "{ camera }",
            example: "{\"focus\": \"Village Square\", \"distance\": 40, \"pitch_deg\": -35}",
            handler: camera_view,
            risk: None,
        },
        ToolDef {
            name: "get_debug_layers",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Which debug overlays exist and which are on.",
            params: const { &[] },
            returns: "{ layers }",
            example: "{}",
            handler: |w, _, _| {
                Ok(json!({ "layers": debug_layers_json(w), "available": LAYERS.iter().map(|l| json!({ "name": l.0, "shows": l.1 })).collect::<Vec<_>>() }).into())
            },
            risk: None,
        },
        ToolDef {
            name: "set_debug_layers",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Turn debug overlays on/off before capturing: colliders, bodies, contacts, rays, joints, bounds, physics_in_game_view, navmesh, paths, ai.",
            params: const {
                &[req(
                    "layers",
                    Ty::Obj,
                    "{ \"colliders\": true, \"navmesh\": false, … }",
                )]
            },
            returns: "{ layers }",
            example: "{\"layers\": {\"colliders\": true, \"contacts\": true}}",
            handler: set_layers,
            risk: None,
        },
        ToolDef {
            name: "capture_debug_view",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "One call: enable the overlays relevant to a topic (physics, navigation, ai, bounds), frame an entity, capture, then restore the overlays as they were.",
            params: const {
                &[
                    req(
                        "topic",
                        Ty::Enum(&["physics", "navigation", "ai", "bounds", "all"]),
                        "what to visualize",
                    ),
                    opt("focus_entity", Ty::Str, "frame this entity"),
                    CAPTURE_PARAMS[0],
                    CAPTURE_PARAMS[5],
                ]
            },
            returns: "PNG image + metadata",
            example: "{\"topic\": \"physics\", \"focus_entity\": \"Player\"}",
            handler: debug_view,
            risk: None,
        },
    ]
}

/// (name, what it shows)
pub const LAYERS: &[(&str, &str)] = &[
    (
        "colliders",
        "physics collider shapes (incl. triggers/sensors)",
    ),
    ("bodies", "rigid body axes; sleeping bodies dimmed"),
    ("contacts", "contact points and normals"),
    ("rays", "physics rays and hits"),
    ("joints", "joints"),
    ("bounds", "physics AABBs"),
    (
        "physics_in_game_view",
        "also draw physics overlays in the game view (Play)",
    ),
    ("navmesh", "baked navigation mesh"),
    ("paths", "agent paths"),
    ("ai", "AI controller state and targets"),
];

pub fn debug_layers_json(world: &World) -> Value {
    let mut v = json!({});
    if let Some(p) = world.get_resource::<PhysicsDebugView>() {
        v["colliders"] = json!(p.colliders);
        v["bodies"] = json!(p.bodies);
        v["contacts"] = json!(p.contacts);
        v["rays"] = json!(p.rays);
        v["joints"] = json!(p.joints);
        v["bounds"] = json!(p.bounds);
        v["physics_in_game_view"] = json!(p.in_game_view);
    }
    if let Some(n) = world.get_resource::<NavDebugView>() {
        v["navmesh"] = json!(n.nav_mesh);
        v["paths"] = json!(n.paths);
        v["ai"] = json!(n.ai);
    }
    v
}

/// Set layers; returns the previous values of the ones changed.
pub fn apply_layers(
    world: &mut World,
    layers: &serde_json::Map<String, Value>,
) -> Result<Vec<(String, bool)>, ToolError> {
    let mut previous = Vec::new();
    for (k, v) in layers {
        let on = v
            .as_bool()
            .ok_or_else(|| ToolError::invalid(format!("layer '{k}' must be true or false")))?;
        let key = k.to_lowercase().replace([' ', '-'], "_");
        let key = match key.as_str() {
            "physics" | "collider" | "triggers" => "colliders",
            "nav" | "nav_mesh" | "navigation" => "navmesh",
            "path" => "paths",
            other => other,
        }
        .to_string();
        let old = match key.as_str() {
            "colliders"
            | "bodies"
            | "contacts"
            | "rays"
            | "joints"
            | "bounds"
            | "physics_in_game_view" => {
                let mut p = world
                    .get_resource_mut::<PhysicsDebugView>()
                    .ok_or_else(|| {
                        ToolError::new(
                            "UNAVAILABLE",
                            "physics overlays are not available in this session",
                        )
                    })?;
                let field = match key.as_str() {
                    "colliders" => &mut p.colliders,
                    "bodies" => &mut p.bodies,
                    "contacts" => &mut p.contacts,
                    "rays" => &mut p.rays,
                    "joints" => &mut p.joints,
                    "bounds" => &mut p.bounds,
                    _ => &mut p.in_game_view,
                };
                std::mem::replace(field, on)
            }
            "navmesh" | "paths" | "ai" => {
                let mut n = world.get_resource_mut::<NavDebugView>().ok_or_else(|| {
                    ToolError::new(
                        "UNAVAILABLE",
                        "navigation overlays are not available in this session",
                    )
                })?;
                let field = match key.as_str() {
                    "navmesh" => &mut n.nav_mesh,
                    "paths" => &mut n.paths,
                    _ => &mut n.ai,
                };
                std::mem::replace(field, on)
            }
            other => {
                return Err(
                    ToolError::new("UNKNOWN_LAYER", format!("No debug layer '{other}'"))
                        .hint("See get_debug_layers.")
                        .detail("available", LAYERS.iter().map(|l| l.0).collect::<Vec<_>>()),
                );
            }
        };
        previous.push((key, old));
    }
    Ok(previous)
}

fn set_layers(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let layers = a
        .get("layers")
        .and_then(|v| v.as_object())
        .ok_or_else(|| ToolError::invalid("'layers' must be an object of name → bool"))?
        .clone();
    apply_layers(world, &layers)?;
    Ok(json!({ "ok": true, "layers": debug_layers_json(world) }).into())
}

fn parse_region(a: &Value) -> Result<Option<Region>, ToolError> {
    let Some(r) = a.get("region").filter(|r| !r.is_null()) else {
        return Ok(None);
    };
    let g = |k: &str, alt: &str| {
        r.get(k)
            .or_else(|| r.get(alt))
            .and_then(|v| v.as_f64())
            .map(|x| x as f32)
    };
    let (x, y, w, h) = (
        g("x", "left"),
        g("y", "top"),
        g("width", "w"),
        g("height", "h"),
    );
    let (Some(x), Some(y), Some(w), Some(h)) = (x, y, w, h) else {
        return Err(ToolError::invalid("region needs x, y, width, height"));
    };
    let fraction = r.get("units").and_then(|u| u.as_str()) == Some("fraction")
        || (w <= 1.0 && h <= 1.0 && x <= 1.0 && y <= 1.0 && r.get("units").is_none());
    Ok(Some(Region {
        x,
        y,
        w,
        h,
        fraction,
    }))
}

fn capture_tool(world: &mut World, a: &Value, source: Source) -> ToolResult {
    let max_size = a
        .get("max_size")
        .and_then(|v| v.as_u64())
        .map(|x| x as u32)
        .unwrap_or_else(|| capture::max_size_for(s(a, "quality").unwrap_or("low")));
    let region = parse_region(a)?;
    let mut settle = 1;
    let mut restore: Vec<(String, bool)> = Vec::new();
    if let Some(list) = a.get("debug_layers").and_then(|v| v.as_array()) {
        let m: serde_json::Map<String, Value> = list
            .iter()
            .filter_map(|x| x.as_str())
            .map(|k| (k.to_string(), json!(true)))
            .collect();
        restore = apply_layers(world, &m)?;
        settle = 2;
    }
    if let Some(e) = s(a, "focus_entity") {
        let e = query::resolve(world, e)?;
        focus_on(world, e);
        settle = 3;
    }
    let after: Option<Box<dyn FnOnce(&mut World) + Send + Sync>> = if restore.is_empty() {
        None
    } else {
        Some(Box::new(move |w: &mut World| {
            let m: serde_json::Map<String, Value> =
                restore.into_iter().map(|(k, v)| (k, json!(v))).collect();
            let _ = apply_layers(w, &m);
        }))
    };
    let spec = CaptureSpec {
        source,
        region,
        max_size,
        settle_frames: settle,
        after,
        label: s(a, "label").map(str::to_string),
        include_metadata: b(a, "include_metadata", true),
    };
    Ok(Outcome::Pending(capture::start(world, spec)?))
}

fn debug_view(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let layers: &[&str] = match rs(a, "topic")? {
        "physics" => &["colliders", "contacts", "bodies"],
        "navigation" => &["navmesh", "paths"],
        "ai" => &["ai", "paths", "navmesh"],
        "bounds" => &["bounds", "colliders"],
        _ => &["colliders", "contacts", "bodies", "navmesh", "paths", "ai"],
    };
    let mut args = a.clone();
    args["debug_layers"] = json!(layers);
    if args.get("label").is_none() {
        args["label"] = json!(format!("debug:{}", rs(a, "topic")?));
    }
    capture_tool(world, &args, Source::Viewport)
}

fn select(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let mode = s(a, "mode").unwrap_or("replace");
    if mode == "clear" {
        world.resource_mut::<Selection>().clear();
        return Ok(json!({ "ok": true, "selection": [] }).into());
    }
    let entities = entity_list(world, a, "entities")?;
    let ids: Vec<becy_runtime::EditorId> = entities
        .iter()
        .filter_map(|e| world.get::<becy_runtime::EditorId>(*e).copied())
        .collect();
    if ids.is_empty() {
        return Err(ToolError::new(
            "NOT_A_SCENE_OBJECT",
            "only scene objects can be selected",
        ));
    }
    {
        let mut sel = world.resource_mut::<Selection>();
        if mode == "add" {
            for id in ids {
                sel.add(id);
            }
        } else {
            sel.set_many(ids);
        }
    }
    let selection: Vec<Value> = selected_entities(world)
        .into_iter()
        .map(|e| json!({ "id": query::entity_id(world, e), "name": query::name_of(world, e) }))
        .collect();
    Ok(json!({ "ok": true, "selection": selection }).into())
}

/// Frame `e`: centre on its bounds at a distance that fits them.
pub fn focus_on(world: &mut World, e: Entity) {
    if let Some(id) = world.get::<becy_runtime::EditorId>(e).copied() {
        world.resource_mut::<Selection>().set(id);
    }
    let bounds = query::subtree_bounds(world, e);
    let mut q = world.query::<&mut EditorCamera>();
    if let Ok(mut cam) = q.single_mut(world) {
        match bounds {
            Some((lo, hi)) => {
                cam.focus = (lo + hi) / 2.0;
                cam.distance = ((hi - lo).length() * 1.2).max(2.5);
            }
            None => {}
        }
        cam.axis_view = None;
    }
}

fn editor_camera_json(world: &mut World) -> Value {
    let mut q = world.query::<&EditorCamera>();
    match q.iter(world).next() {
        Some(c) => {
            json!({ "focus": query::vec3(c.focus), "distance": query::round(c.distance), "yaw_deg": query::round(c.yaw.to_degrees()), "pitch_deg": query::round(c.pitch.to_degrees()), "orthographic": c.ortho, "position": query::vec3(c.transform().translation) })
        }
        None => Value::Null,
    }
}

fn focus(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = query::resolve(world, rs(a, "entity")?)?;
    if world.query::<&EditorCamera>().iter(world).next().is_none() {
        return Err(ToolError::new(
            "UNAVAILABLE",
            "no editor camera in this session",
        ));
    }
    focus_on(world, e);
    Ok(json!({ "ok": true, "entity": query::summary(world, e), "camera": editor_camera_json(world) }).into())
}

fn camera_view(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    if world.query::<&EditorCamera>().iter(world).next().is_none() {
        return Err(ToolError::new(
            "UNAVAILABLE",
            "no editor camera in this session",
        ));
    }
    if let Some(p) = s(a, "preset") {
        let preset = ViewPreset::ALL
            .into_iter()
            .find(|v| format!("{v:?}").eq_ignore_ascii_case(p))
            .ok_or_else(|| ToolError::invalid(format!("unknown preset '{p}'")))?;
        crate::viewport::set_view(world, preset);
    }
    if let Some(cam) = s(a, "look_through") {
        let e = query::resolve(world, cam)?;
        let t = world
            .get::<GlobalTransform>(e)
            .map(|g| g.compute_transform())
            .unwrap_or_default();
        let mut q = world.query::<&mut EditorCamera>();
        if let Ok(mut c) = q.single_mut(world) {
            c.look_through(&t, false);
        }
    }
    let focus = match a.get("focus") {
        Some(Value::String(n)) => {
            let e = query::resolve(world, n)?;
            Some(
                query::subtree_bounds(world, e)
                    .map(|(lo, hi)| (lo + hi) / 2.0)
                    .unwrap_or_default(),
            )
        }
        Some(v) if !v.is_null() => Some(
            reflect_json::parse_vec3(v)
                .ok_or_else(|| ToolError::invalid("focus must be [x,y,z] or an entity"))?,
        ),
        _ => None,
    };
    {
        let mut q = world.query::<&mut EditorCamera>();
        let mut c = q
            .single_mut(world)
            .map_err(|_| ToolError::new("UNAVAILABLE", "no editor camera"))?;
        if let Some(f) = focus {
            c.focus = f;
        }
        if let Some(d) = f_(a, "distance") {
            c.distance = d.clamp(0.5, 5000.0);
        }
        if let Some(y) = f_(a, "yaw_deg") {
            c.yaw = y.to_radians();
            c.axis_view = None;
        }
        if let Some(p) = f_(a, "pitch_deg") {
            c.pitch = p.clamp(-89.0, 89.0).to_radians();
            c.axis_view = None;
        }
    }
    Ok(json!({ "ok": true, "camera": editor_camera_json(world) }).into())
}

fn f_(a: &Value, k: &str) -> Option<f32> {
    super::f(a, k)
}

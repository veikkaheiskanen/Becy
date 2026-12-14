//! RUNTIME and PROFILING tools: Play / Simulate / Pause / Step / Stop, time
//! scale, property watches, gameplay messages, structured logs, performance.

use super::*;
use crate::mcp::{Job, McpState, Outcome, Reply, Watch, query, reflect_json};
use crate::runtime_host::{self as host, RuntimeManager};
use crate::state::*;
use becy_runtime::host::{RuntimeCommand, RuntimeState};
use becy_runtime::message_log::MessageLog;
use becy_runtime::sync::LockExt as _;
use becy_runtime::{PlayClock, PlayState};

pub fn tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "get_runtime_state",
            category: Category::Runtime,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Play state (edit / playing / paused), the primary runtime (profile, isolation, frame, recent events, crashes), time scale and other runtimes.",
            params: const { &[] },
            returns: "runtime object",
            example: "{}",
            handler: |w, _, _| Ok(runtime_json(w).into()),
            risk: None,
        },
        ToolDef {
            name: "play",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Enter Play mode (the game runs, game input and camera), or resume. The edited scene is snapshotted and restored exactly on stop. in_window: true runs it in a separate game window (its own process when available).",
            params: const {
                &[
                    opt(
                        "in_window",
                        Ty::Bool,
                        "play in a separate game window (default: the editor viewport)",
                    ),
                    opt(
                        "frames",
                        Ty::Int,
                        "run this many frames, then pause (for observation)",
                    ),
                ]
            },
            returns: "runtime state once running",
            example: "{\"frames\": 120}",
            handler: |w, a, _| start(w, a, false),
            risk: None,
        },
        ToolDef {
            name: "simulate",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Run gameplay/physics while staying in the scene view with editor tools (no game input/camera). Stop restores the scene.",
            params: const { &[opt("frames", Ty::Int, "run this many frames, then pause")] },
            returns: "runtime state",
            example: "{\"frames\": 60}",
            handler: |w, a, _| start(w, a, true),
            risk: None,
        },
        ToolDef {
            name: "pause",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Pause the running game (inspect it while frozen).",
            params: const { &[] },
            returns: "runtime state",
            example: "{}",
            handler: |w, _, _| transport(w, RuntimeCommand::Pause),
            risk: None,
        },
        ToolDef {
            name: "resume",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Resume a paused game.",
            params: const { &[] },
            returns: "runtime state",
            example: "{}",
            handler: |w, _, _| transport(w, RuntimeCommand::Resume),
            risk: None,
        },
        ToolDef {
            name: "step",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Advance exactly N gameplay frames while paused (enters Play paused if in Edit mode). Ideal for physics and animation debugging with watches.",
            params: const {
                &[opt(
                    "frames",
                    Ty::Int,
                    "frames to advance (default 1, max 600)",
                )]
            },
            returns: "runtime state after stepping",
            example: "{\"frames\": 10}",
            handler: step,
            risk: None,
        },
        ToolDef {
            name: "stop",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Leave Play/Simulate: runtime spawns are removed and the scene is restored exactly as before Play.",
            params: const { &[] },
            returns: "runtime state",
            example: "{}",
            handler: stop,
            risk: None,
        },
        ToolDef {
            name: "set_time_scale",
            category: Category::Runtime,
            permission: Permission::Edit,
            effects: Effects::Runtime,
            purpose: "Slow down or speed up game time (0.1 = slow motion, 1 = normal). Also the step length for single-frame stepping.",
            params: const {
                &[
                    req("scale", Ty::Num, "time scale 0–10"),
                    opt(
                        "step_seconds",
                        Ty::Num,
                        "length of one stepped frame (default 1/60)",
                    ),
                ]
            },
            returns: "{ time_scale, step_seconds }",
            example: "{\"scale\": 0.25}",
            handler: time_scale,
            risk: None,
        },
        ToolDef {
            name: "watch_property",
            category: Category::Runtime,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Record a component property over time (e.g. Player.Transform.translation, Enemy.AiState.mode, Player.Health.current). Only changes are stored. Read with read_watches.",
            params: const {
                &[
                    req("entity", Ty::Str, "entity"),
                    req("component", Ty::Str, "component type"),
                    opt("path", Ty::Str, "property path (empty = whole component)"),
                    opt("every_frames", Ty::Int, "sample interval (default 1)"),
                ]
            },
            returns: "{ watch_id, current }",
            example: "{\"entity\": \"Player\", \"component\": \"Transform\", \"path\": \"translation.y\"}",
            handler: add_watch,
            risk: None,
        },
        ToolDef {
            name: "read_watches",
            category: Category::Runtime,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Value changes recorded by watches (frame, seconds, value), optionally since a frame.",
            params: const {
                &[
                    opt("watch_id", Ty::Int, "one watch (default: all)"),
                    opt(
                        "since_frame",
                        Ty::Int,
                        "only changes after this editor frame",
                    ),
                    opt(
                        "limit",
                        Ty::Int,
                        "max samples per watch (default 50, newest)",
                    ),
                ]
            },
            returns: "{ watches: [{ id, target, samples }] }",
            example: "{}",
            handler: read_watches,
            risk: None,
        },
        ToolDef {
            name: "remove_watch",
            category: Category::Runtime,
            permission: Permission::Read,
            effects: Effects::EditorView,
            purpose: "Stop a watch (or all).",
            params: const { &[opt("watch_id", Ty::Int, "watch id; omit for all")] },
            returns: "{ removed }",
            example: "{\"watch_id\": 1}",
            handler: remove_watch,
            risk: None,
        },
        ToolDef {
            name: "get_runtime_messages",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Recent gameplay messages/events (collisions, triggers, interactions, AI events, UI events, animation events, audio commands, and game-registered types), filterable by type, entity, text and frame.",
            params: const {
                &[
                    opt(
                        "kind",
                        Ty::Str,
                        "message type, e.g. CollisionStart, AiEvent",
                    ),
                    opt("entity", Ty::Str, "only messages mentioning this entity"),
                    opt("contains", Ty::Str, "text filter"),
                    opt("since_frame", Ty::Int, "only after this frame"),
                    opt("limit", Ty::Int, "max (default 50, newest)"),
                ]
            },
            returns: "{ kinds, messages: [{ frame, kind, text }] }",
            example: "{\"kind\": \"CollisionStart\", \"entity\": \"Player\"}",
            handler: messages,
            risk: None,
        },
        ToolDef {
            name: "get_logs",
            category: Category::Debug,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Structured console log: level, source (editor/system/asset/runtime/build), target (module/system), message, code location, repeat count, runtime id. Filter by level, source, text and time.",
            params: const {
                &[
                    opt(
                        "level",
                        Ty::Enum(&["error", "warn", "info", "debug", "trace"]),
                        "minimum level (default info)",
                    ),
                    opt(
                        "source",
                        Ty::Enum(&["editor", "system", "asset", "runtime", "build"]),
                        "only this source",
                    ),
                    opt("contains", Ty::Str, "text filter (message or target)"),
                    opt(
                        "since",
                        Ty::Num,
                        "only after this time (seconds, see latest_time)",
                    ),
                    opt("limit", Ty::Int, "max lines (default 50, newest)"),
                ]
            },
            returns: "{ lines, latest_time }",
            example: "{\"level\": \"warn\", \"source\": \"runtime\"}",
            handler: logs,
            risk: None,
        },
        ToolDef {
            name: "get_performance",
            category: Category::Profiling,
            permission: Permission::Read,
            effects: Effects::ReadOnly,
            purpose: "Frame rate and frame time, entity count, and (when the profiler is on) the most expensive systems.",
            params: const {
                &[
                    opt(
                        "enable_profiler",
                        Ty::Bool,
                        "turn the system profiler on (results after a few frames)",
                    ),
                    opt("top", Ty::Int, "how many systems (default 15)"),
                ]
            },
            returns: "{ fps, frame_ms, entities, systems }",
            example: "{\"enable_profiler\": true}",
            handler: performance,
            risk: None,
        },
    ]
}

pub fn runtime_json(world: &World) -> Value {
    let state = host::transport_state(world);
    let mut v = json!({
        "play_state": match state { PlayState::Edit => "edit", PlayState::Playing => "playing", PlayState::Paused => "paused" },
        "scene_editing": crate::ops::is_editing(world),
    });
    if let Some(c) = world.get_resource::<PlayClock>() {
        v["time_scale"] = json!(c.time_scale);
        v["step_seconds"] = json!(c.step.as_secs_f64());
    }
    if let Some(m) = world.get_resource::<RuntimeManager>() {
        if let Some(h) = m.primary() {
            let events: Vec<String> = h
                .events
                .iter()
                .rev()
                .take(10)
                .map(|e| format!("{e:?}").chars().take(160).collect())
                .collect();
            v["primary"] = json!({
                "id": format!("{:?}", h.id),
                "profile": format!("{:?}", h.config.profile),
                "isolation": format!("{:?}", h.isolation()),
                "state": format!("{:?}", h.state),
                "frame": h.frame,
                "running_seconds": h.started_at.map(|t| (t.elapsed().as_secs_f64() * 10.0).round() / 10.0),
                "recent_events": events,
            });
            if let RuntimeState::Crashed(msg) | RuntimeState::Failed(msg) = &h.state {
                v["primary"]["error"] = json!(msg);
            }
        }
        v["runtimes"] = json!(m.len());
    }
    if let Some(s) = world.get_resource::<crate::runtime_session::PlaySession>() {
        v["session_frames"] = json!(s.frames);
    }
    if let Some(gw) = world.get_resource::<crate::game_window::GameWindow>() {
        v["game_window"] = json!({ "enabled": gw.enabled, "open": gw.window.is_some() });
    }
    v
}

fn after_frames(frames: u32, pause_after: Option<u32>) -> Job {
    let mut left = frames;
    let mut pause_left = pause_after;
    Box::new(move |world: &mut World| {
        if let Some(n) = pause_left.as_mut() {
            if *n > 0 {
                *n -= 1;
                return None;
            }
            if let Some(id) = host::primary(world) {
                host::command(world, id, RuntimeCommand::Pause);
            }
            pause_left = None;
            left = 2;
            return None;
        }
        if left > 0 {
            left -= 1;
            return None;
        }
        let mut v = runtime_json(world);
        v["summary"] = json!(format!(
            "runtime {}",
            v["play_state"].as_str().unwrap_or("")
        ));
        Some(Ok(Reply::new(v)))
    })
}

fn guard_tx(world: &World) -> Result<(), ToolError> {
    if world.resource::<McpState>().transaction.is_some() {
        return Err(ToolError::new(
            "TRANSACTION_OPEN",
            "Play/Stop is not allowed while an MCP transaction is open",
        )
        .hint("commit_transaction or rollback_transaction first."));
    }
    Ok(())
}

fn start(world: &mut World, a: &Value, simulate: bool) -> ToolResult {
    guard_tx(world)?;
    if let Some(w) = a.get("in_window").and_then(|v| v.as_bool()) {
        if let Some(mut gw) = world.get_resource_mut::<crate::game_window::GameWindow>() {
            gw.enabled = w;
        }
    }
    if simulate {
        crate::ops::simulate(world)
    } else {
        crate::ops::play(world)
    }
    if host::primary(world).is_none() {
        return Err(ToolError::new("PLAY_FAILED", "The runtime could not start")
            .hint("Read get_logs (level: error)."));
    }
    let frames = a
        .get("frames")
        .and_then(|v| v.as_u64())
        .map(|n| n.min(3600) as u32);
    Ok(Outcome::Pending(after_frames(3, frames)))
}

fn transport(world: &mut World, cmd: RuntimeCommand) -> ToolResult {
    let Some(id) = host::primary(world) else {
        return Err(ToolError::new("NOT_PLAYING", "No game is running")
            .hint("Call play or simulate first."));
    };
    host::command(world, id, cmd);
    Ok(Outcome::Pending(after_frames(2, None)))
}

fn step(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    guard_tx(world)?;
    let n = u(a, "frames", 1).clamp(1, 600) as u32;
    if host::primary(world).is_none() {
        crate::ops::step(world);
        if n > 1 {
            if let Some(id) = host::primary(world) {
                host::command(world, id, RuntimeCommand::Step(n - 1));
            }
        }
    } else {
        let id = host::primary(world).unwrap();
        if host::primary_state(world) == Some(RuntimeState::Running) {
            host::command(world, id, RuntimeCommand::Pause);
        }
        host::command(world, id, RuntimeCommand::Step(n));
    }
    Ok(Outcome::Pending(after_frames(n + 2, None)))
}

fn stop(world: &mut World, _: &Value, _: &mut CallCx) -> ToolResult {
    guard_tx(world)?;
    if host::primary(world).is_none() && crate::ops::is_editing(world) {
        return Ok(
            json!({ "ok": true, "play_state": "edit", "note": "already in Edit mode" }).into(),
        );
    }
    crate::ops::stop(world);
    Ok(Outcome::Pending(after_frames(2, None)))
}

fn time_scale(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let scale = f(a, "scale")
        .ok_or_else(|| ToolError::invalid("'scale' is required"))?
        .clamp(0.0, 10.0);
    let mut c = world
        .get_resource_mut::<PlayClock>()
        .ok_or_else(|| ToolError::new("UNAVAILABLE", "no game clock"))?;
    c.time_scale = scale;
    if let Some(st) = f(a, "step_seconds") {
        c.step = std::time::Duration::from_secs_f32(st.clamp(0.0001, 1.0));
    }
    let (ts, st) = (c.time_scale, c.step.as_secs_f64());
    Ok(json!({ "ok": true, "time_scale": ts, "step_seconds": st, "note": "Applies to the embedded Play/Simulate runtime." }).into())
}

// ---------------------------------------------------------------- watches

fn read_path(world: &World, e: Entity, tid: std::any::TypeId, path: &str) -> Option<Value> {
    let v = crate::history::read_component(world, e, tid)?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let p = path.trim_start_matches('.');
    if p.is_empty() {
        return Some(reflect_json::to_json(world, &registry, v.as_ref()));
    }
    use bevy::reflect::ReflectPath;
    p.reflect_element(v.as_ref())
        .ok()
        .map(|f| reflect_json::to_json(world, &registry, f))
}

fn add_watch(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let e = query::resolve(world, rs(a, "entity")?)?;
    let (tid, short) = query::resolve_component(world, rs(a, "component")?)?;
    let path = s(a, "path").unwrap_or("").to_string();
    let current = read_path(world, e, tid, &path).ok_or_else(|| {
        ToolError::new(
            "PROPERTY_NOT_FOUND",
            format!(
                "'{}' has no {short}{}",
                query::name_of(world, e),
                if path.is_empty() {
                    String::new()
                } else {
                    format!(".{path}")
                }
            ),
        )
        .hint("Check the component and path with inspect_entity.")
    })?;
    let label = format!(
        "{}.{short}{}",
        query::name_of(world, e),
        if path.is_empty() {
            String::new()
        } else {
            format!(".{}", path.trim_start_matches('.'))
        }
    );
    let frame = world.resource::<McpState>().frame;
    let mut st = world.resource_mut::<McpState>();
    if st.watches.len() >= 32 {
        return Err(ToolError::new("TOO_MANY_WATCHES", "At most 32 watches")
            .hint("remove_watch some first."));
    }
    let id = st.next_watch;
    st.next_watch += 1;
    let mut samples = std::collections::VecDeque::new();
    samples.push_back((frame, log_clock(), current.clone()));
    st.watches.push(Watch {
        id,
        entity: e,
        entity_label: label.clone(),
        component: tid,
        component_name: short,
        path,
        every_frames: u(a, "every_frames", 1).max(1) as u32,
        samples,
        last: Some(current.clone()),
        dropped: 0,
    });
    Ok(json!({ "ok": true, "watch_id": id, "target": label, "current": current }).into())
}

/// Sample watches (Last): store a value when it changes.
pub fn sample_watches(world: &mut World) {
    let Some(state) = world.get_resource::<McpState>() else {
        return;
    };
    if state.watches.is_empty() {
        return;
    }
    let frame = state.frame;
    let watches: Vec<(usize, Entity, std::any::TypeId, String, u32)> = state
        .watches
        .iter()
        .enumerate()
        .map(|(i, w)| (i, w.entity, w.component, w.path.clone(), w.every_frames))
        .collect();
    let mut updates = Vec::new();
    for (i, e, tid, path, every) in watches {
        if frame % every as u64 != 0 {
            continue;
        }
        let v = if world.get_entity(e).is_ok() {
            read_path(world, e, tid, &path).unwrap_or(json!("(component missing)"))
        } else {
            json!("(entity despawned)")
        };
        updates.push((i, v));
    }
    let now = log_clock();
    let mut st = world.resource_mut::<McpState>();
    for (i, v) in updates {
        let w = &mut st.watches[i];
        if w.last.as_ref() != Some(&v) {
            if w.samples.len() >= 500 {
                w.samples.pop_front();
                w.dropped += 1;
            }
            w.samples.push_back((frame, now, v.clone()));
            w.last = Some(v);
        }
    }
}

fn read_watches(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let only = a.get("watch_id").and_then(|v| v.as_u64()).map(|x| x as u32);
    let since = a.get("since_frame").and_then(|v| v.as_u64()).unwrap_or(0);
    let limit = u(a, "limit", 50).clamp(1, 500);
    let st = world.resource::<McpState>();
    let list: Vec<Value> = st
        .watches
        .iter()
        .filter(|w| only.is_none_or(|id| id == w.id))
        .map(|w| {
            let samples: Vec<&(u64, f64, Value)> = w.samples.iter().filter(|s| s.0 > since || since == 0).collect();
            let start = samples.len().saturating_sub(limit);
            json!({
                "id": w.id,
                "target": w.entity_label,
                "changes": samples.len(),
                "dropped": w.dropped,
                "samples": samples[start..].iter().map(|(f, t, v)| json!({ "frame": f, "time": (t * 1000.0).round() / 1000.0, "value": v })).collect::<Vec<_>>(),
                "current": w.last,
            })
        })
        .collect();
    Ok(json!({ "frame": st.frame, "watches": list }).into())
}

fn remove_watch(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let only = a.get("watch_id").and_then(|v| v.as_u64()).map(|x| x as u32);
    let mut st = world.resource_mut::<McpState>();
    let before = st.watches.len();
    st.watches.retain(|w| only.is_some_and(|id| id != w.id));
    Ok(json!({ "ok": true, "removed": before - st.watches.len() }).into())
}

// ---------------------------------------------------------------- messages, logs, performance

fn messages(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let entity_pat = match s(a, "entity") {
        Some(r) => Some(format!("{:?}", query::resolve(world, r)?)),
        None => None,
    };
    let kind = s(a, "kind").map(str::to_lowercase);
    let contains = s(a, "contains").map(str::to_lowercase);
    let since = a.get("since_frame").and_then(|v| v.as_u64()).unwrap_or(0);
    let limit = u(a, "limit", 50).clamp(1, 500);
    let Some(log) = world.get_resource::<MessageLog>() else {
        return Err(ToolError::new(
            "UNAVAILABLE",
            "message recording is not available",
        ));
    };
    let mut list: Vec<Value> = log
        .entries
        .iter()
        .rev()
        .filter(|m| m.frame > since || since == 0)
        .filter(|m| kind.as_ref().is_none_or(|k| m.kind.to_lowercase() == *k))
        .filter(|m| entity_pat.as_ref().is_none_or(|p| m.text.contains(p.as_str())))
        .filter(|m| contains.as_ref().is_none_or(|c| m.text.to_lowercase().contains(c)))
        .take(limit)
        .map(|m| json!({ "frame": m.frame, "kind": m.kind, "text": m.text.chars().take(400).collect::<String>() }))
        .collect();
    list.reverse();
    let mut out = json!({ "frame": log.frame, "kinds": log.kinds, "messages": list });
    if crate::ops::is_editing(world) && out["messages"].as_array().is_some_and(|m| m.is_empty()) {
        out["hint"] = json!("Messages are produced while the game runs: play or step first.");
    }
    Ok(out.into())
}

fn level_rank(l: LogLevel) -> u8 {
    match l {
        LogLevel::Trace => 0,
        LogLevel::Debug => 1,
        LogLevel::Info => 2,
        LogLevel::Warn => 3,
        LogLevel::Error => 4,
    }
}

pub fn log_line_json(l: &LogLine) -> Value {
    let mut v = json!({
        "time": (l.time * 1000.0).round() / 1000.0,
        "level": format!("{:?}", l.level).to_lowercase(),
        "source": l.source.label().to_lowercase(),
        "target": l.target,
        "message": l.message.chars().take(600).collect::<String>(),
    });
    if l.count > 1 {
        v["repeated"] = json!(l.count);
    }
    if let Some((f, line)) = &l.location {
        v["location"] = json!(format!("{f}:{line}"));
    }
    if let Some(r) = l.runtime {
        v["runtime"] = json!(r);
    }
    v
}

fn logs(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    let min = match s(a, "level").unwrap_or("info") {
        "error" => 4,
        "warn" | "warning" => 3,
        "debug" => 1,
        "trace" => 0,
        _ => 2,
    };
    let source = s(a, "source").map(str::to_uppercase);
    let contains = s(a, "contains").map(str::to_lowercase);
    let since = a.get("since").and_then(|v| v.as_f64()).unwrap_or(-1.0);
    let limit = u(a, "limit", 50).clamp(1, 500);
    let log = world.resource::<ConsoleLog>().0.lock_ok();
    let mut lines: Vec<Value> = log
        .iter()
        .rev()
        .filter(|l| level_rank(l.level) >= min && l.time > since)
        .filter(|l| source.as_ref().is_none_or(|s| l.source.label() == s))
        .filter(|l| {
            contains.as_ref().is_none_or(|c| {
                l.message.to_lowercase().contains(c) || l.target.to_lowercase().contains(c)
            })
        })
        .take(limit)
        .map(log_line_json)
        .collect();
    lines.reverse();
    let latest = log
        .last()
        .map(|l| (l.time * 1000.0).round() / 1000.0)
        .unwrap_or(0.0);
    Ok(json!({ "lines": lines, "latest_time": latest }).into())
}

fn performance(world: &mut World, a: &Value, _: &mut CallCx) -> ToolResult {
    use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
    let mut out = json!({ "entities": world.entities().len() });
    if let Some(store) = world.get_resource::<DiagnosticsStore>() {
        if let Some(fps) = store
            .get(&FrameTimeDiagnosticsPlugin::FPS)
            .and_then(|d| d.smoothed())
        {
            out["fps"] = json!((fps * 10.0).round() / 10.0);
        }
        if let Some(ft) = store
            .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
            .and_then(|d| d.smoothed())
        {
            out["frame_ms"] = json!((ft * 100.0).round() / 100.0);
        }
    }
    if let Some(h) = world
        .get_resource::<RuntimeManager>()
        .and_then(|m| m.primary())
    {
        if let Some((fps, entities, resources)) = h.performance {
            out["runtime"] = json!({ "fps": fps, "entities": entities, "resources": resources });
        }
    }
    let top = u(a, "top", 15).clamp(1, 100);
    if let Some(mut p) = world.get_resource_mut::<crate::profiler::Profiler>() {
        if b(a, "enable_profiler", false) && !p.enabled {
            p.enabled = true;
            out["profiler"] = json!("enabled: call again in a second for system timings");
        }
        let mut systems: Vec<(&String, &crate::profiler::SystemStat)> = p.systems.iter().collect();
        systems.sort_by(|x, y| y.1.avg_ms.total_cmp(&x.1.avg_ms));
        if !systems.is_empty() {
            out["systems"] = Value::Array(systems.into_iter().take(top).map(|(n, s)| json!({ "system": crate::introspect::short(n), "avg_ms": (s.avg_ms * 1000.0).round() / 1000.0, "max_ms": (s.max_ms * 1000.0).round() / 1000.0 })).collect());
        } else if !p.enabled {
            out["hint"] = json!("Pass enable_profiler: true to collect per-system timings.");
        }
    }
    Ok(out.into())
}

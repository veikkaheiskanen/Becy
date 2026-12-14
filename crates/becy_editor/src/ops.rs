//! High-level editor operations. Each one is expressed as [`history`]
//! commands, so undo/redo, dirty tracking and play-mode rules are uniform.

use crate::history::{self, DespawnObjects, Reparent, SpawnObjects};
use crate::state::*;
use becy_runtime::prefab::PrefabLink;
use becy_runtime::prelude::*;
use becy_runtime::{restore_scene, scene_io};
use bevy::prelude::*;
use bevy::world_serialization::DynamicWorld;
use std::path::Path;

/// Edit mode = no play session. (The `PlayState` switches at the next state
/// transition; the session starts/ends immediately, so it's authoritative.)
pub fn is_editing(world: &World) -> bool {
    !world.contains_resource::<crate::runtime_session::PlaySession>()
}

fn log(world: &World) -> ConsoleLog {
    world.resource::<ConsoleLog>().clone()
}

pub fn undo(world: &mut World) {
    history::undo(world);
}

pub fn redo(world: &mut World) {
    history::redo(world);
}

// ---------------------------------------------------------------- creation

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Empty,
    Cube,
    Sphere,
    Plane,
    Cylinder,
    Capsule,
    Torus,
    PointLight,
    DirectionalLight,
    SpotLight,
    AreaLight,
    Camera,
}

impl Preset {
    pub const MESHES: [Preset; 6] = [
        Preset::Cube,
        Preset::Sphere,
        Preset::Plane,
        Preset::Cylinder,
        Preset::Capsule,
        Preset::Torus,
    ];
    pub const LIGHTS: [Preset; 4] = [
        Preset::PointLight,
        Preset::DirectionalLight,
        Preset::SpotLight,
        Preset::AreaLight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Empty => "Empty",
            Preset::Cube => "Cube",
            Preset::Sphere => "Sphere",
            Preset::Plane => "Plane",
            Preset::Cylinder => "Cylinder",
            Preset::Capsule => "Capsule",
            Preset::Torus => "Torus",
            Preset::PointLight => "Point Light",
            Preset::DirectionalLight => "Directional Light",
            Preset::SpotLight => "Spot Light",
            Preset::AreaLight => "Area Light",
            Preset::Camera => "Camera",
        }
    }
}

/// Spawn the components for a preset (no undo record; see [`spawn_preset`]).
pub fn spawn_preset_raw(world: &mut World, preset: Preset, parent: Option<Entity>) -> Entity {
    let mut transform = Transform::default();
    let mut ec = world.spawn((
        SceneObject,
        EditorId::default(),
        Name::new(preset.label()),
        Visibility::default(),
    ));
    match preset {
        Preset::Empty => {}
        Preset::Cube => {
            ec.insert((
                MeshShape::Cuboid { size: Vec3::ONE },
                SimpleMaterial::default(),
            ));
            transform.translation.y = 0.5;
        }
        Preset::Sphere => {
            ec.insert((MeshShape::Sphere { radius: 0.5 }, SimpleMaterial::default()));
            transform.translation.y = 0.5;
        }
        Preset::Plane => {
            ec.insert((
                MeshShape::Plane {
                    size: Vec2::splat(10.0),
                },
                SimpleMaterial::default(),
            ));
        }
        Preset::Cylinder => {
            ec.insert((
                MeshShape::Cylinder {
                    radius: 0.5,
                    height: 1.0,
                },
                SimpleMaterial::default(),
            ));
            transform.translation.y = 0.5;
        }
        Preset::Capsule => {
            ec.insert((
                MeshShape::Capsule {
                    radius: 0.5,
                    length: 1.0,
                },
                SimpleMaterial::default(),
            ));
            transform.translation.y = 1.0;
        }
        Preset::Torus => {
            ec.insert((
                MeshShape::Torus {
                    minor_radius: 0.15,
                    major_radius: 0.5,
                },
                SimpleMaterial::default(),
            ));
            transform.translation.y = 0.5;
        }
        Preset::PointLight => {
            ec.insert(LightKind::default());
            transform.translation = Vec3::new(0.0, 4.0, 0.0);
        }
        Preset::DirectionalLight => {
            ec.insert(LightKind::Directional {
                color: Color::WHITE,
                illuminance: 8000.0,
                shadows: true,
            });
            transform = Transform::from_xyz(4.0, 8.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
        Preset::SpotLight => {
            ec.insert(LightKind::Spot {
                color: Color::WHITE,
                intensity: 2_000_000.0,
                range: 30.0,
                outer_angle: 0.6,
                shadows: true,
                inner_angle: 0.0,
                radius: 0.0,
            });
            transform = Transform::from_xyz(0.0, 6.0, 0.0).looking_at(Vec3::ZERO, Vec3::Z);
        }
        Preset::AreaLight => {
            ec.insert(LightKind::Area {
                color: Color::WHITE,
                intensity: 200_000.0,
                range: 20.0,
                width: 2.0,
                height: 1.0,
            });
            transform = Transform::from_xyz(0.0, 3.0, 0.0).looking_at(Vec3::ZERO, Vec3::Z);
        }
        Preset::Camera => {
            ec.insert(GameCamera::default());
            transform = Transform::from_xyz(0.0, 3.0, 8.0).looking_at(Vec3::ZERO, Vec3::Y);
        }
    }
    ec.insert(transform);
    let id = ec.id();
    if let Some(p) = parent {
        world.entity_mut(id).insert(ChildOf(p));
        // Children live in their parent's scene.
        if let Some(h) = crate::multiscene::scene_of(world, p) {
            world
                .entity_mut(id)
                .insert(crate::multiscene::SceneMember(h));
        }
    }
    id
}

/// Create a preset object as one undoable step and select it.
pub fn spawn_preset(world: &mut World, preset: Preset, parent: Option<Entity>) -> Entity {
    let e = spawn_preset_raw(world, preset, parent);
    let id = *world.get::<EditorId>(e).unwrap();
    world.resource_mut::<Selection>().set(id);
    let cmd = SpawnObjects::capture(world, format!("Create {}", preset.label()), &[e]);
    history::record(world, cmd);
    e
}

// ---------------------------------------------------------------- hierarchy

pub fn descendants(world: &World, root: Entity, out: &mut Vec<Entity>) {
    out.push(root);
    if let Some(children) = world.get::<Children>(root) {
        for c in children.iter() {
            descendants(world, c, out);
        }
    }
}

pub fn reparent(world: &mut World, child: Entity, new_parent: Option<Entity>) {
    if world.get::<ChildOf>(child).map(|c| c.parent()) == new_parent {
        return;
    }
    let Some(child_id) = world.get::<EditorId>(child).copied() else {
        return;
    };
    let parent_id = new_parent.and_then(|p| world.get::<EditorId>(p).copied());
    let _ = history::execute(world, Reparent::new(child_id, parent_id));
}

pub fn delete_selected(world: &mut World) {
    let ids = world.resource::<Selection>().ids().to_vec();
    if ids.is_empty() {
        return;
    }
    let what = crate::feedback::objects_phrase(world, &ids);
    let cmd = DespawnObjects::new(world, &ids);
    if history::execute(world, cmd).is_ok() {
        world.resource_mut::<Selection>().clear();
        crate::feedback::report(
            world,
            crate::design::Tone::Neutral,
            crate::icons::TRASH,
            format!("Deleted {what}"),
        );
        // Not while an outer transaction (MCP) is open: there is no step to undo yet.
        if let Some(revision) = world
            .get_resource::<history::EditorHistory>()
            .filter(|h| h.open.is_none() && h.can_undo())
            .map(|h| h.revision)
        {
            crate::ui::toasts::push(
                world,
                crate::design::Tone::Neutral,
                crate::icons::TRASH,
                format!("Deleted {what}"),
                Some(crate::ui::toasts::ToastAction::Undo { revision }),
            );
        }
    }
}

/// Spawn a copy of `template` with fresh [`EditorId`]s. Returns the new roots.
pub fn instantiate(
    world: &mut World,
    template: &DynamicWorld,
    parent: Option<Entity>,
) -> Result<Vec<Entity>, String> {
    let spawned = history::spawn_template(world, template)?;
    let mut roots = Vec::new();
    let mut remap: std::collections::HashMap<EditorId, EditorId> = Default::default();
    for e in &spawned {
        let new_id = EditorId::default();
        if let Some(old) = world.get::<EditorId>(*e).copied() {
            remap.insert(old, new_id);
        }
        world.entity_mut(*e).insert((new_id, SceneObject));
        if world.get::<ChildOf>(*e).is_none() {
            roots.push(*e);
        }
    }
    // Copies of prefab instances must point at their *own* new root.
    for e in &spawned {
        if let Some(mut link) = world.get_mut::<PrefabLink>(*e) {
            if let Some(new) = remap.get(&link.instance) {
                link.instance = *new;
            }
        }
    }
    if let Some(p) = parent {
        for r in &roots {
            world.entity_mut(*r).insert(ChildOf(p));
        }
    }
    Ok(roots)
}

pub fn duplicate_selected(world: &mut World) {
    let entities = top_level(world, &selected_entities(world));
    if entities.is_empty() {
        return;
    }
    let mut new_roots = Vec::new();
    for e in entities {
        let parent = world.get::<ChildOf>(e).map(|c| c.parent());
        let template = history::extract_subtrees(world, &[e]);
        match instantiate(world, &template, parent) {
            Ok(roots) => new_roots.extend(roots),
            Err(err) => log(world).error(format!("Duplicate failed: {err}")),
        }
    }
    let ids: Vec<EditorId> = new_roots
        .iter()
        .filter_map(|r| world.get::<EditorId>(*r).copied())
        .collect();
    if !ids.is_empty() {
        let what = crate::feedback::objects_phrase(world, &ids);
        crate::feedback::report(
            world,
            crate::design::Tone::Success,
            crate::icons::COPY,
            format!("Duplicated {what}"),
        );
    }
    world.resource_mut::<Selection>().set_many(ids);
    let cmd = SpawnObjects::capture(world, "Duplicate", &new_roots);
    history::record(world, cmd);
}

/// Remove entities whose ancestor is also in the list (so operations on a
/// selection don't apply twice to children).
pub fn top_level(world: &World, entities: &[Entity]) -> Vec<Entity> {
    entities
        .iter()
        .copied()
        .filter(|e| {
            let mut cur = *e;
            while let Some(p) = world.get::<ChildOf>(cur) {
                cur = p.parent();
                if entities.contains(&cur) {
                    return false;
                }
            }
            true
        })
        .collect()
}

// ---------------------------------------------------------------- prefabs

/// "Create Prefab": save the object as a prefab asset and link it.
pub fn save_prefab(world: &mut World, root: Entity, path: &Path) {
    if let Err(e) = crate::prefabs::create_prefab(world, root, path) {
        log(world).error(format!("Create prefab failed: {e}"));
    }
}

/// Instantiate a prefab/scene file into the current scene (one undo step).
/// Returns the new root entities.
pub fn instantiate_prefab(world: &mut World, path: &Path) -> Vec<Entity> {
    // Known asset → linked prefab instance.
    let asset = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| {
            let rel = becy_runtime::assets_rel(&db.root, path)?;
            db.uuid_of(&rel)
        });
    if let Some(id) = asset {
        match crate::prefabs::instantiate(world, id) {
            Ok(root) => return vec![root],
            Err(e) => {
                log(world).error(format!("Prefab instantiate failed: {e}"));
                return Vec::new();
            }
        }
    }
    let template = match scene_io::read_scene(world, path) {
        Ok(t) => t,
        Err(e) => {
            log(world).error(format!("Prefab load failed: {e}"));
            return Vec::new();
        }
    };
    match instantiate(world, &template, None) {
        Ok(roots) => {
            let ids = roots
                .iter()
                .filter_map(|r| world.get::<EditorId>(*r).copied())
                .collect();
            world.resource_mut::<Selection>().set_many(ids);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let cmd = SpawnObjects::capture(world, format!("Instantiate {name}"), &roots);
            history::record(world, cmd);
            roots
        }
        Err(e) => {
            log(world).error(format!("Prefab instantiate failed: {e}"));
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------- documents

pub fn save_scene(world: &mut World) {
    let path = world.resource::<EditorDocument>().scene_path.clone();
    if !is_editing(world) {
        crate::feedback::report(
            world,
            crate::design::Tone::Warning,
            crate::icons::WARNING,
            "Stop playing to save (runtime changes are not saved)",
        );
        return log(world).error("Stop Play mode before saving (runtime changes are not saved)");
    }
    history::commit(world);
    // Store each instance's overrides (vs the prefab version the editor knows).
    let _ = crate::prefabs::with_source(world, false, |w, src, reg| {
        becy_runtime::prefab::normalize_overrides(w, src, reg)
    });
    match crate::multiscene::save_all(world) {
        Ok(n) => {
            world.resource_mut::<EditorDocument>().dirty = false;
            log(world).info(if n == 1 {
                format!("Saved {}", path.display())
            } else {
                format!("Saved {} and {} additive scene(s)", path.display(), n - 1)
            });
            let name = path
                .file_name()
                .map(|f| {
                    f.to_string_lossy()
                        .trim_end_matches(".scn.ron")
                        .trim_end_matches(".prefab.ron")
                        .to_string()
                })
                .unwrap_or_default();
            let text = if n == 1 {
                format!("Saved {name}")
            } else {
                format!("Saved {name} and {} more", n - 1)
            };
            crate::feedback::report(
                world,
                crate::design::Tone::Success,
                crate::icons::CHECK_CIRCLE,
                text,
            );
        }
        Err(e) => {
            crate::feedback::report(
                world,
                crate::design::Tone::Error,
                crate::icons::X_CIRCLE,
                format!("Save failed: {e}"),
            );
            log(world).error(format!("Save failed: {e}"));
        }
    }
}

pub fn open_scene(world: &mut World, path: &Path) {
    if !is_editing(world) {
        stop(world);
    }
    match scene_io::read_scene(world, path) {
        Ok(scene) => {
            // Metadata and environment come from the file (or start at defaults).
            world.insert_resource(becy_runtime::SceneMetadata::default());
            world.insert_resource(becy_runtime::SceneEnvironment::default());
            world.insert_resource(becy_runtime::PhysicsSettings::default());
            world.insert_resource(becy_runtime::AudioMixer::default());
            // Any additive scenes are closed: open replaces the whole set.
            world.insert_resource(crate::multiscene::OpenScenes::default());
            if let Err(e) = restore_scene(world, &scene) {
                return log(world).error(format!("Open failed: {e}"));
            }
            crate::multiscene::reset_to_single(world, path);
            let mut doc = world.resource_mut::<EditorDocument>();
            doc.scene_path = path.to_path_buf();
            doc.scene_path_input = path.display().to_string();
            doc.dirty = false;
            // Bring instances up to date with prefab files changed since the scene was saved.
            if world.contains_resource::<crate::prefabs::PrefabCache>() {
                crate::prefabs::resync_all(world, true);
            }
            world.resource_mut::<EditorDocument>().dirty = false;
            history::clear(world);
            world.resource_mut::<Selection>().clear();
            log(world).info(format!("Opened {}", path.display()));
        }
        Err(e) => log(world).error(format!("Open failed: {e}")),
    }
}

pub fn new_scene(world: &mut World) {
    if !is_editing(world) {
        stop(world);
    }
    becy_runtime::clear_scene(world);
    world.resource_mut::<Selection>().clear();
    world.insert_resource(becy_runtime::SceneMetadata::default());
    world.insert_resource(becy_runtime::SceneEnvironment::default());
    world.insert_resource(becy_runtime::PhysicsSettings::default());
    world.insert_resource(becy_runtime::AudioMixer::default());
    world.insert_resource(crate::multiscene::OpenScenes::default());
    populate_default_scene_raw(world);
    // A new document: fresh untitled path (never overwrite the previous scene).
    let dir = world
        .resource::<EditorDocument>()
        .assets_dir()
        .join("scenes");
    let mut n = 0;
    let path = loop {
        let p = dir.join(if n == 0 {
            "Untitled.scn.ron".to_string()
        } else {
            format!("Untitled {n}.scn.ron")
        });
        if !p.exists() {
            break p;
        }
        n += 1;
    };
    crate::multiscene::reset_to_single(world, &path);
    let mut doc = world.resource_mut::<EditorDocument>();
    doc.scene_path_input = path.display().to_string();
    doc.scene_path = path;
    doc.dirty = false;
    history::clear(world);
    log(world).info("New scene");
}

/// The starter scene: ground, sun, camera, a cube. Not recorded in history.
pub fn populate_default_scene_raw(world: &mut World) {
    let ground = spawn_preset_raw(world, Preset::Plane, None);
    world.entity_mut(ground).insert(Name::new("Ground"));
    spawn_preset_raw(world, Preset::DirectionalLight, None);
    spawn_preset_raw(world, Preset::Camera, None);
    let cube = spawn_preset_raw(world, Preset::Cube, None);
    world.entity_mut(cube).insert(SimpleMaterial {
        base_color: Color::srgb(0.9, 0.45, 0.2),
        ..default()
    });
}

// ---------------------------------------------------------------- play mode

//
// Play mode is a runtime managed by `runtime_host`: Play/Simulate create the
// *primary* runtime from a `RuntimeConfig` preset, and Pause/Step/Stop are
// commands to it. The editor itself is never torn down.

use becy_runtime::host::{RuntimeCommand, RuntimeConfig};

pub fn play(world: &mut World) {
    let config = crate::runtime_host::play_config(world);
    start(world, config);
}

/// Run gameplay but stay in the scene view with editor tools.
pub fn simulate(world: &mut World) {
    start(world, RuntimeConfig::simulate());
}

fn start(world: &mut World, config: RuntimeConfig) {
    use crate::runtime_host as host;
    let label = match config.profile {
        becy_runtime::host::RuntimeProfile::Simulate => "▶ Simulate",
        _ => "▶ Play",
    };
    match host::primary(world) {
        None => match host::create_primary(world, config) {
            Ok(_) => log(world).info(label),
            Err(e) => log(world).error(format!("Could not start: {e}")),
        },
        Some(id) => {
            let current = world
                .resource::<host::RuntimeManager>()
                .get(id)
                .map(|h| h.config.isolation);
            if current == Some(config.isolation) {
                // Resume, and/or switch between Play and Simulate live.
                host::set_primary_profile(world, config);
                host::command(world, id, RuntimeCommand::Start);
            } else {
                // Another kind of runtime (e.g. Simulate in the editor → Play
                // in a window): replace it.
                stop(world);
                match host::create_primary(world, config) {
                    Ok(_) => log(world).info(label),
                    Err(e) => log(world).error(format!("Could not start: {e}")),
                }
            }
        }
    }
}

pub fn pause(world: &mut World) {
    use becy_runtime::host::RuntimeState;
    let Some(id) = crate::runtime_host::primary(world) else {
        return;
    };
    let cmd = match crate::runtime_host::primary_state(world) {
        Some(RuntimeState::Running) => RuntimeCommand::Pause,
        Some(RuntimeState::Paused | RuntimeState::Ready) => RuntimeCommand::Resume,
        _ => return,
    };
    crate::runtime_host::command(world, id, cmd);
}

/// Advance exactly one gameplay tick (enters Play paused if in Edit).
pub fn step(world: &mut World) {
    let id = match crate::runtime_host::primary(world) {
        Some(id) => id,
        None => match crate::runtime_host::create_primary(
            world,
            RuntimeConfig {
                autostart: false,
                ..crate::runtime_host::play_config(world)
            },
        ) {
            Ok(id) => id,
            Err(e) => return log(world).error(format!("Could not step: {e}")),
        },
    };
    crate::runtime_host::command(world, id, RuntimeCommand::Step(1));
}

/// Leave Play mode: the primary runtime runs `GameStop`, its spawns are
/// removed, game resources and the exact pre-play scene are restored, and
/// the runtime is destroyed.
pub fn stop(world: &mut World) {
    match crate::runtime_host::primary(world) {
        Some(id) => crate::runtime_host::stop_and_destroy(world, id),
        // A session begun outside the runtime manager (older code paths).
        None if world.contains_resource::<crate::runtime_session::PlaySession>() => {
            if let Err(e) = crate::runtime_session::end(world) {
                log(world).error(format!("Failed to restore scene after play: {e}"));
            }
            world
                .resource_mut::<NextState<PlayState>>()
                .set(PlayState::Edit);
        }
        None => return,
    }
    // Hand the viewport back to the editor camera now: the camera switch ran
    // earlier this frame, and with the game camera gone nothing would draw
    // the viewport until the next frame (a black flash on every Stop).
    if let Ok(mut cam) = world
        .query_filtered::<&mut Camera, With<crate::viewport::EditorCamera>>()
        .single_mut(world)
        && !cam.is_active
    {
        cam.is_active = true;
    }
    log(world).info("■ Stop — scene restored");
}

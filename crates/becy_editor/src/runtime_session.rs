//! Play / Simulate sessions: the isolation layer of the *embedded* runtime
//! backend (`runtime_host`, `Isolation::Embedded`). Start/stop them through
//! `ops::play` / `ops::stop` (or `runtime_host`), not directly.
//!
//! The game runs in the editor's World (instant start, embedded view), so a
//! session must isolate everything a game can change and undo it on Stop:
//!
//! | Game can…                         | Session handles it by…                                   |
//! |-----------------------------------|----------------------------------------------------------|
//! | change scene objects              | reflected snapshot of all scene objects, restored on Stop |
//! | spawn its own entities            | recording the entity set at start; runtime spawns are despawned on Stop |
//! | insert / mutate game resources    | snapshot of user-crate resources; restored, new ones removed |
//! | depend on time                    | virtual time: paused outside Play, scaled, stepped exactly (`PlayClock`) |
//! | need setup / teardown             | `GameStart` / `GameStop` schedules                        |
//! | break the editor camera           | editor camera re-created on Stop if missing               |
//!
//! A runtime in its own World or process is available from the Debugger's
//! **Runtimes** section (`runtime_host`, `Isolation::World` / `Isolation::Process`).

use crate::state::*;
use becy_runtime::prelude::*;
use becy_runtime::{ModelContent, SceneObject, restore_scene, snapshot_scene};
use bevy::ecs::component::ComponentId;
use bevy::ecs::entity::EntityHashSet;
use bevy::prelude::*;
use bevy::world_serialization::DynamicWorld;
use std::any::TypeId;
use std::collections::HashSet;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionKind {
    /// Through the game camera, like the shipped game.
    Play,
    /// Gameplay runs, but you stay in the scene view with editor tools.
    Simulate,
}

/// Marks entities that belong to the editor (cameras, previews). They are
/// never cleaned up as "runtime spawns", and neither are their descendants.
#[derive(Component, Default)]
pub struct EditorOwned;

#[derive(Resource)]
pub struct PlaySession {
    pub kind: SessionKind,
    /// Simulate only: pass keyboard/mouse/gamepad input to the game.
    pub game_input: bool,
    snapshot: DynamicWorld,
    entities_at_start: EntityHashSet,
    resources_at_start: HashSet<ComponentId>,
    saved_resources: Vec<(ComponentId, TypeId, Box<dyn PartialReflect>)>,
    selection: Vec<EditorId>,
    dirty: bool,
    environment: Option<becy_runtime::SceneEnvironment>,
    physics: Option<becy_runtime::PhysicsSettings>,
    mixer: Option<becy_runtime::AudioMixer>,
    pub virtual_start: Duration,
    pub frames: u64,
}

impl PlaySession {
    pub fn existed_at_start(&self, e: Entity) -> bool {
        self.entities_at_start.contains(&e)
    }
}

/// Crates whose types belong to the engine/editor rather than the game.
pub use becy_runtime::host::is_engine_type;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntityCategory {
    /// Authored scene object (restored on Stop).
    Scene,
    /// Spawned by the game during this session (despawned on Stop).
    Runtime,
    /// Editor infrastructure (cameras, previews).
    Editor,
    /// Engine plumbing (windows, observers, resource entities, …).
    Engine,
}

impl EntityCategory {
    pub fn label(self) -> &'static str {
        match self {
            EntityCategory::Scene => "Scene",
            EntityCategory::Runtime => "Runtime",
            EntityCategory::Editor => "Editor",
            EntityCategory::Engine => "Engine",
        }
    }
}

fn editor_owned(world: &World, mut e: Entity) -> bool {
    loop {
        // Edit-mode previews belong to the editing session, not to the game.
        if world.get::<EditorOwned>(e).is_some()
            || world
                .get::<becy_runtime::preview::PreviewContent>(e)
                .is_some()
        {
            return true;
        }
        match world.get::<ChildOf>(e) {
            Some(p) => e = p.parent(),
            None => return false,
        }
    }
}

fn has_user_component(world: &World, e: Entity) -> bool {
    world
        .inspect_entity(e)
        .map(|mut it| it.any(|(_, info)| !is_engine_type(&info.name().to_string())))
        .unwrap_or(false)
}

/// Classify an entity for the debugger and for session cleanup.
pub fn categorize(world: &World, e: Entity) -> EntityCategory {
    if world.get::<SceneObject>(e).is_some() || world.get::<ModelContent>(e).is_some() {
        return EntityCategory::Scene;
    }
    if editor_owned(world, e) {
        return EntityCategory::Editor;
    }
    // Resources are components on resource entities in Bevy 0.20; they are
    // snapshotted/restored as resources, never despawned as entities.
    if world.get::<bevy::ecs::resource::IsResource>(e).is_some() {
        return EntityCategory::Engine;
    }
    let spatial = world.get::<Transform>(e).is_some() || world.get::<bevy::ui::Node>(e).is_some();
    if spatial || has_user_component(world, e) {
        // Game-like entity. Inside a session, those that existed at start are
        // treated as editor/engine state the game merely touched.
        let new = world
            .get_resource::<PlaySession>()
            .is_some_and(|s| !s.existed_at_start(e));
        if new || world.get_resource::<PlaySession>().is_none() && has_user_component(world, e) {
            return EntityCategory::Runtime;
        }
    }
    EntityCategory::Engine
}

/// Entities spawned by the game during the current session.
pub fn runtime_spawned(world: &mut World) -> Vec<Entity> {
    let Some(session) = world.get_resource::<PlaySession>() else {
        return Vec::new();
    };
    let candidates: Vec<Entity> = world
        .iter_entities()
        .map(|e| e.id())
        .filter(|e| !session.existed_at_start(*e))
        .collect();
    candidates
        .into_iter()
        .filter(|e| categorize(world, *e) == EntityCategory::Runtime)
        .collect()
}

fn user_resources(world: &World) -> Vec<(ComponentId, TypeId, Entity)> {
    let registry = world.resource::<AppTypeRegistry>().read();
    world
        .resource_entities()
        .iter()
        .filter_map(|(cid, entity)| {
            let info = world.components().get_info(cid)?;
            let tid = info.type_id()?;
            (!is_engine_type(&info.name().to_string())
                && registry.get(tid)?.data::<ReflectComponent>().is_some())
            .then_some((cid, tid, entity))
        })
        .collect()
}

fn reflect_rc(world: &World, tid: TypeId) -> Option<ReflectComponent> {
    world
        .resource::<AppTypeRegistry>()
        .read()
        .get(tid)?
        .data::<ReflectComponent>()
        .cloned()
}

/// Begin a session (from Edit). Runs `GameStart`.
pub fn begin(world: &mut World, kind: SessionKind) {
    // An animation preview poses objects temporarily: put them back first.
    crate::animation::end_preview(world);
    crate::history::commit(world);
    let snapshot = snapshot_scene(world);
    let entities_at_start: EntityHashSet = world.iter_entities().map(|e| e.id()).collect();
    let resources_at_start: HashSet<ComponentId> =
        world.resource_entities().iter().map(|(c, _)| c).collect();
    let saved_resources = user_resources(world)
        .into_iter()
        .filter_map(|(cid, tid, entity)| {
            let rc = reflect_rc(world, tid)?;
            let v = rc
                .reflect(world.entity(entity))?
                .reflect_clone()
                .ok()?
                .into_partial_reflect();
            Some((cid, tid, v))
        })
        .collect();
    let virtual_start = world.resource::<Time<Virtual>>().elapsed();
    world.insert_resource(PlaySession {
        kind,
        game_input: false,
        snapshot,
        entities_at_start,
        resources_at_start,
        saved_resources,
        selection: world.resource::<Selection>().ids().to_vec(),
        dirty: world.resource::<EditorDocument>().dirty,
        environment: world
            .get_resource::<becy_runtime::SceneEnvironment>()
            .cloned(),
        physics: world
            .get_resource::<becy_runtime::PhysicsSettings>()
            .cloned(),
        mixer: world.get_resource::<becy_runtime::AudioMixer>().cloned(),
        virtual_start,
        frames: 0,
    });
    world.try_run_schedule(GameStart).ok();
}

/// End the session now: `GameStop`, remove runtime spawns, restore
/// resources and the scene, re-create editor infrastructure if needed.
pub fn end(world: &mut World) -> Result<(), String> {
    let Some(_) = world.get_resource::<PlaySession>() else {
        return Ok(());
    };
    world.try_run_schedule(GameStop).ok();
    let spawned = runtime_spawned(world);
    let n_spawned = spawned.len();
    for e in spawned {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
    let session = world.remove_resource::<PlaySession>().unwrap();

    // Resources: restore user-crate values, remove the ones the game added.
    let mut restored = 0;
    for (cid, tid, value) in &session.saved_resources {
        let Some(entity) = world.resource_entities().get(*cid) else {
            continue;
        };
        if let Some(rc) = reflect_rc(world, *tid) {
            let registry = world.resource::<AppTypeRegistry>().clone();
            rc.insert(
                &mut world.entity_mut(entity),
                value.as_ref(),
                &registry.read(),
            );
            restored += 1;
        }
    }
    // Every game resource inserted during the session goes, reflected or not
    // (a game's world, its vehicle state, an audio engine handle…).
    let added: Vec<ComponentId> = world
        .resource_entities()
        .iter()
        .map(|(c, _)| c)
        .filter(|c| !session.resources_at_start.contains(c))
        .filter(|c| {
            world
                .components()
                .get_info(*c)
                .is_some_and(|info| !is_engine_type(&info.name().to_string()))
        })
        .collect();
    for cid in &added {
        world.remove_resource_by_id(*cid);
    }

    if let Some(env) = session.environment.clone() {
        if world.get_resource::<becy_runtime::SceneEnvironment>() != Some(&env) {
            world.insert_resource(env);
        }
    }
    if let Some(p) = session.physics.clone() {
        if world.get_resource::<becy_runtime::PhysicsSettings>() != Some(&p) {
            world.insert_resource(p);
        }
    }
    if let Some(m) = session.mixer.clone() {
        if world.get_resource::<becy_runtime::AudioMixer>() != Some(&m) {
            world.insert_resource(m);
        }
    }
    let result = restore_scene(world, &session.snapshot);
    world
        .resource_mut::<Selection>()
        .set_many(session.selection);
    world.resource_mut::<EditorDocument>().dirty = session.dirty;
    crate::viewport::ensure_editor_camera(world);
    let log = world.resource::<ConsoleLog>().clone();
    log.push(
        LogLevel::Debug,
        "runtime",
        format!("Session ended: removed {n_spawned} runtime entities, restored {restored} and removed {} game resources", added.len()),
    );
    result
}

/// Input reaches the game when the primary runtime's config says so (Play
/// always, Simulate only when switched on).
pub fn route_game_input(
    runtimes: Option<Res<crate::runtime_host::RuntimeManager>>,
    game_input: Option<ResMut<becy_runtime::input::GameInput>>,
) {
    // (Absent when the runtime's input plugin isn't added, e.g. editor-only tests.)
    let Some(mut game_input) = game_input else {
        return;
    };
    let on = runtimes.is_none_or(|r| r.game_input());
    if game_input.0 != on {
        game_input.0 = on;
    }
}

/// Counts frames and session time (for the debugger header).
pub fn tick_session(mut session: Option<ResMut<PlaySession>>, state: Res<State<PlayState>>) {
    if let Some(s) = session.as_mut() {
        if *state.get() == PlayState::Playing {
            s.frames += 1;
        }
    }
}

/// Give a non-scene entity a transient `EditorId` so the Inspector can show
/// it (runtime spawns are removed on Stop, along with the id).
pub fn inspect_entity(world: &mut World, e: Entity) {
    let id = match world.get::<EditorId>(e) {
        Some(id) => *id,
        None => {
            let id = EditorId::default();
            world.entity_mut(e).insert(id);
            id
        }
    };
    world.resource_mut::<Selection>().set(id);
    if let Some(mut a) = world.get_resource_mut::<crate::assets::AssetSelection>() {
        a.inspect = false;
    }
}

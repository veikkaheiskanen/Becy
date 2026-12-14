//! Milestone D: play sessions (isolation of spawns, resources, time,
//! lifecycle), Simulate, step, runtime inspection helpers, multi-scene.

use becy_editor::EditorCorePlugin;
use becy_editor::history::{self, Reparent};
use becy_editor::multiscene::{self, OpenScenes, SceneMember};
use becy_editor::ops::{self, Preset};
use becy_editor::runtime_session::{self, EditorOwned, EntityCategory, PlaySession, SessionKind};
use becy_editor::state::*;
use becy_editor::viewport::EditorCamera;
use becy_runtime::{
    AssetUuid, EditorId, GameStart, GameStop, GameplaySet, PlayClock, PlayState, RuntimePlugin,
    SceneObject,
};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use std::path::PathBuf;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Bullet;

#[derive(Resource, Reflect, Default, Clone, Debug, PartialEq)]
#[reflect(Resource, Default)]
struct Score(u32);

#[derive(Resource, Reflect, Default, Clone)]
#[reflect(Resource, Default)]
struct SpawnedDuringPlay;

#[derive(Resource, Default)]
struct LastDelta(f32);

/// Lifecycle counters. Deliberately *not* reflected, so the session doesn't
/// snapshot/restore them (only reflected game resources are restored).
#[derive(Resource, Default)]
struct Lifecycle {
    starts: usize,
    stops: usize,
}

fn game_start(mut commands: Commands, mut life: ResMut<Lifecycle>) {
    life.starts += 1;
    commands.insert_resource(SpawnedDuringPlay);
    commands.spawn((Name::new("Player Ship"), Transform::default()));
}

fn game_stop(mut life: ResMut<Lifecycle>) {
    life.stops += 1;
}

fn gameplay(
    mut commands: Commands,
    mut score: ResMut<Score>,
    time: Res<Time>,
    mut last: ResMut<LastDelta>,
    cubes: Query<Entity, With<Name>>,
) {
    score.0 += 1;
    last.0 = time.delta_secs();
    commands.spawn((Bullet, Transform::default()));
    let _ = cubes;
}

struct Project {
    app: App,
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_d_{}", AssetUuid::new_v4().short()));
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
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    })
    .register_type::<Bullet>()
    .register_type::<Score>()
    .register_type::<SpawnedDuringPlay>()
    .init_resource::<Score>()
    .init_resource::<LastDelta>()
    .init_resource::<Lifecycle>()
    .add_systems(GameStart, game_start)
    .add_systems(GameStop, game_stop)
    .add_systems(Update, gameplay.in_set(GameplaySet));
    app.finish(); // as App::run does (plugins such as Avian finish setup here)
    app.update();
    let w = app.world_mut();
    ops::populate_default_scene_raw(w);
    multiscene::reset_to_single(w, &root.join("assets/scenes/main.scn.ron"));
    w.resource_mut::<EditorDocument>().scene_path = root.join("assets/scenes/main.scn.ron");
    w.spawn((
        Name::new("Editor Camera"),
        EditorOwned,
        EditorCamera::default(),
        Transform::default(),
    ));
    app.update();
    Project { app, root }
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
    fn count<F: bevy::ecs::query::QueryFilter>(&mut self) -> usize {
        self.w().query_filtered::<(), F>().iter(self.w()).count()
    }
    fn state(&self) -> PlayState {
        *self.app.world().resource::<State<PlayState>>().get()
    }
}

#[test]
fn session_removes_runtime_spawns_and_restores_resources() {
    let mut p = project();
    p.w().insert_resource(Score(7));
    let scene_objects = p.count::<With<SceneObject>>();
    let starts = p.w().resource::<Lifecycle>().starts;
    ops::play(p.w());
    p.frames(5);
    assert_eq!(p.state(), PlayState::Playing);
    assert_eq!(
        p.w().resource::<Lifecycle>().starts,
        starts + 1,
        "GameStart ran once"
    );
    assert!(p.count::<With<Bullet>>() >= 3, "gameplay spawned bullets");
    assert!(p.w().resource::<Score>().0 > 7);
    assert!(p.w().contains_resource::<SpawnedDuringPlay>());
    let spawned = runtime_session::runtime_spawned(p.w());
    assert!(
        spawned.len() >= 4,
        "ship + bullets are runtime spawns: {}",
        spawned.len()
    );
    assert_eq!(
        runtime_session::categorize(p.w(), spawned[0]),
        EntityCategory::Runtime
    );
    // The editor spawns something during play: it must survive.
    let editor_thing = p.w().spawn((EditorOwned, Transform::default())).id();

    let stops = p.w().resource::<Lifecycle>().stops;
    ops::stop(p.w());
    p.frames(1);
    assert_eq!(
        p.w().resource::<Lifecycle>().stops,
        stops + 1,
        "GameStop ran"
    );
    assert_eq!(p.count::<With<Bullet>>(), 0, "runtime spawns removed");
    assert!(
        p.w()
            .query::<&Name>()
            .iter(p.w())
            .all(|n| n.as_str() != "Player Ship")
    );
    assert_eq!(
        *p.w().resource::<Score>(),
        Score(7),
        "game resource restored"
    );
    assert!(
        !p.w().contains_resource::<SpawnedDuringPlay>(),
        "resources added by the game removed"
    );
    assert_eq!(p.count::<With<SceneObject>>(), scene_objects);
    assert!(
        p.w().get_entity(editor_thing).is_ok(),
        "editor-owned entities survive"
    );
    assert!(!p.w().contains_resource::<PlaySession>());
}

#[test]
fn game_time_is_paused_in_edit_and_steps_exactly() {
    let mut p = project();
    p.frames(3);
    assert!(
        p.w().resource::<Time<Virtual>>().is_paused(),
        "game time is paused in Edit mode"
    );
    let before = p.w().resource::<Score>().0;
    ops::step(p.w());
    p.frames(1);
    assert_eq!(p.state(), PlayState::Paused);
    assert_eq!(
        p.w().resource::<Score>().0,
        before + 1,
        "exactly one gameplay tick"
    );
    let step = p.w().resource::<PlayClock>().step.as_secs_f32();
    assert!(
        (p.w().resource::<LastDelta>().0 - step).abs() < 1e-6,
        "delta == one fixed step, even on the first step from Edit"
    );
    p.frames(3);
    assert_eq!(
        p.w().resource::<Score>().0,
        before + 1,
        "paused: no more ticks"
    );
    ops::step(p.w());
    p.frames(1);
    assert_eq!(p.w().resource::<Score>().0, before + 2);
    assert!((p.w().resource::<LastDelta>().0 - step).abs() < 1e-6);
    p.w().resource_mut::<PlayClock>().time_scale = 2.0;
    ops::pause(p.w()); // resume
    p.frames(2);
    assert_eq!(p.w().resource::<Time<Virtual>>().relative_speed(), 2.0);
    ops::stop(p.w());
    p.frames(1);
    assert!(p.w().resource::<Time<Virtual>>().is_paused());
}

#[test]
fn simulate_runs_gameplay_and_can_switch_to_play() {
    let mut p = project();
    ops::simulate(p.w());
    p.frames(3);
    assert_eq!(p.w().resource::<PlaySession>().kind, SessionKind::Simulate);
    assert!(
        p.count::<With<Bullet>>() > 0,
        "gameplay runs while simulating"
    );
    ops::play(p.w());
    assert_eq!(
        p.w().resource::<PlaySession>().kind,
        SessionKind::Play,
        "switch live without restarting"
    );

    ops::stop(p.w());
    p.frames(1);
    assert_eq!(p.count::<With<Bullet>>(), 0);
}

#[test]
fn stop_restores_scene_and_heals_the_editor_camera() {
    let mut p = project();
    let ids: Vec<EditorId> = p.w().query::<&EditorId>().iter(p.w()).copied().collect();
    ops::play(p.w());
    p.frames(1);
    // A careless game script despawns everything with a Transform.
    let all: Vec<Entity> = p
        .w()
        .query_filtered::<Entity, With<Transform>>()
        .iter(p.w())
        .collect();
    for e in all {
        p.w().entity_mut(e).despawn();
    }
    ops::stop(p.w());
    p.frames(1);
    for id in ids {
        assert!(find_by_id(p.w(), id).is_some(), "scene object restored");
    }
    assert_eq!(
        p.count::<With<EditorCamera>>(),
        1,
        "editor camera re-created"
    );
}

#[test]
fn runtime_entities_can_be_inspected() {
    let mut p = project();
    ops::play(p.w());
    p.frames(2);
    let bullet = p
        .w()
        .query_filtered::<Entity, With<Bullet>>()
        .iter(p.w())
        .next()
        .unwrap();
    runtime_session::inspect_entity(p.w(), bullet);
    assert_eq!(
        primary_entity(p.w()),
        Some(bullet),
        "selectable through a transient id"
    );
    ops::stop(p.w());
    p.frames(1);
    assert!(primary_entity(p.w()).is_none() || primary_entity(p.w()) != Some(bullet));
}

fn write_scene_file(p: &mut Project, rel: &str, names: &[&str]) -> PathBuf {
    let path = p.root.join("assets").join(rel);
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let mut w = World::new();
    w.insert_resource(reg.clone());
    for n in names {
        w.spawn((
            SceneObject,
            EditorId::default(),
            Name::new(n.to_string()),
            Transform::default(),
        ));
    }
    let ents: Vec<Entity> = w
        .query_filtered::<Entity, With<SceneObject>>()
        .iter(&w)
        .collect();
    let dw = bevy::world_serialization::DynamicWorldBuilder::from_world(&w, &reg.read())
        .with_component_filter(becy_runtime::persistence_filter())
        .extract_entities(ents.into_iter())
        .build();
    std::fs::write(&path, dw.serialize(&reg.read()).unwrap()).unwrap();
    path
}

fn names_in(path: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let mut v: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"bevy_ecs::name::Name\": \""))
        .map(|s| s.trim_end_matches("\",").to_string())
        .collect();
    v.sort();
    v
}

#[test]
fn additive_scenes_load_save_and_unload_separately() {
    let mut p = project();
    let lighting = write_scene_file(&mut p, "scenes/lighting.scn.ron", &["Sun", "Fill"]);
    let h = multiscene::open_additive(p.w(), &lighting).unwrap();
    p.frames(1);
    let sun = p
        .w()
        .query::<(Entity, &Name)>()
        .iter(p.w())
        .find(|(_, n)| n.as_str() == "Sun")
        .unwrap()
        .0;
    assert_eq!(p.w().get::<SceneMember>(sun), Some(&SceneMember(h)));
    assert!(
        multiscene::open_additive(p.w(), &lighting).is_err(),
        "can't open twice"
    );

    // New objects go to the active scene.
    p.w().resource_mut::<OpenScenes>().active = h;
    let lamp = ops::spawn_preset(p.w(), Preset::PointLight, None);
    p.w().entity_mut(lamp).insert(Name::new("Lamp"));
    p.frames(1);
    assert_eq!(p.w().get::<SceneMember>(lamp), Some(&SceneMember(h)));

    ops::save_scene(p.w());
    let main = p.w().resource::<EditorDocument>().scene_path.clone();
    assert_eq!(names_in(&lighting), vec!["Fill", "Lamp", "Sun"]);
    assert!(
        !names_in(&main).contains(&"Sun".to_string()),
        "each file gets only its own objects"
    );
    assert!(
        !std::fs::read_to_string(&main)
            .unwrap()
            .contains("SceneMember"),
        "editor-only membership is not saved"
    );

    multiscene::unload(p.w(), h).unwrap();
    assert!(
        p.w()
            .query::<&Name>()
            .iter(p.w())
            .all(|n| n.as_str() != "Sun")
    );
    let primary = p.w().resource::<OpenScenes>().primary();
    assert!(
        multiscene::unload(p.w(), primary).is_err(),
        "primary can't be unloaded"
    );
}

#[test]
fn reparenting_across_scenes_moves_membership_and_undoes() {
    let mut p = project();
    let other = write_scene_file(&mut p, "scenes/other.scn.ron", &["Holder"]);
    let h = multiscene::open_additive(p.w(), &other).unwrap();
    p.frames(1);
    let holder = p
        .w()
        .query::<(Entity, &Name)>()
        .iter(p.w())
        .find(|(_, n)| n.as_str() == "Holder")
        .unwrap()
        .0;
    let cube = ops::spawn_preset(p.w(), Preset::Cube, None);
    let child = ops::spawn_preset(p.w(), Preset::Sphere, Some(cube));
    p.frames(1);
    let primary = p.w().resource::<OpenScenes>().primary();
    assert_eq!(
        p.w().get::<SceneMember>(child),
        Some(&SceneMember(primary)),
        "children live in their parent's scene"
    );
    let (cube_id, holder_id) = (
        *p.w().get::<EditorId>(cube).unwrap(),
        *p.w().get::<EditorId>(holder).unwrap(),
    );
    history::execute(p.w(), Reparent::new(cube_id, Some(holder_id))).unwrap();
    assert_eq!(p.w().get::<SceneMember>(cube), Some(&SceneMember(h)));
    assert_eq!(
        p.w().get::<SceneMember>(child),
        Some(&SceneMember(h)),
        "whole subtree moves"
    );
    ops::undo(p.w());
    assert_eq!(p.w().get::<SceneMember>(cube), Some(&SceneMember(primary)));
    // Explicit "Move Selection Here" (undoable).
    multiscene::move_to_scene(p.w(), &[cube], h);
    assert_eq!(p.w().get::<SceneMember>(child), Some(&SceneMember(h)));
    ops::undo(p.w());
    assert_eq!(p.w().get::<SceneMember>(child), Some(&SceneMember(primary)));
}

#[test]
fn hidden_and_locked_scenes_are_not_editable() {
    let mut p = project();
    let other = write_scene_file(&mut p, "scenes/props.scn.ron", &["Crate"]);
    let h = multiscene::open_additive(p.w(), &other).unwrap();
    p.frames(1);
    let crate_e = p
        .w()
        .query::<(Entity, &Name)>()
        .iter(p.w())
        .find(|(_, n)| n.as_str() == "Crate")
        .unwrap()
        .0;
    assert!(multiscene::is_editable(p.w(), crate_e));
    p.w()
        .resource_mut::<OpenScenes>()
        .get_mut(h)
        .unwrap()
        .locked = true;
    assert!(!multiscene::is_editable(p.w(), crate_e));
    p.w()
        .resource_mut::<OpenScenes>()
        .get_mut(h)
        .unwrap()
        .locked = false;
    p.w()
        .resource_mut::<OpenScenes>()
        .get_mut(h)
        .unwrap()
        .hidden = true;
    assert!(!multiscene::is_editable(p.w(), crate_e));
}

#[test]
fn play_session_covers_all_open_scenes() {
    let mut p = project();
    let other = write_scene_file(&mut p, "scenes/extra.scn.ron", &["Extra"]);
    multiscene::open_additive(p.w(), &other).unwrap();
    p.frames(1);
    let extra = p
        .w()
        .query::<(Entity, &Name)>()
        .iter(p.w())
        .find(|(_, n)| n.as_str() == "Extra")
        .unwrap()
        .0;
    let id = *p.w().get::<EditorId>(extra).unwrap();
    let member = *p.w().get::<SceneMember>(extra).unwrap();
    ops::play(p.w());
    p.frames(1);
    p.w().entity_mut(extra).despawn();
    ops::stop(p.w());
    p.frames(1);
    let back = find_by_id(p.w(), id).expect("object of the additive scene restored");
    assert_eq!(
        p.w().get::<SceneMember>(back),
        Some(&member),
        "membership survives play"
    );
}

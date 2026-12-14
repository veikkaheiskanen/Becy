//! Milestone L: navigation (bake, paths, agents, patrols) and AI.

use becy_editor::EditorCorePlugin;
use becy_editor::multiscene;
use becy_editor::ops::{self, Preset, spawn_preset_raw};
use becy_editor::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::navigation::{AiEvent, NavMesh, bake, bake_all, can_see, gather_triangles};
use becy_runtime::prelude::*;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use std::path::PathBuf;
use std::time::Duration;

struct Project {
    app: App,
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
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
    fn pos(&mut self, id: EditorId) -> Vec3 {
        let e = find_by_id(self.w(), id).unwrap();
        self.w().get::<Transform>(e).unwrap().translation
    }
    fn id(&mut self, e: Entity) -> EditorId {
        *self.w().get::<EditorId>(e).unwrap()
    }
    fn mesh(&mut self) -> NavMesh {
        self.w()
            .query::<&NavMesh>()
            .iter(self.w())
            .next()
            .cloned()
            .expect("baked")
    }
}

/// AI events seen so far (messages only live two frames).
#[derive(Resource, Default)]
struct Seen(Vec<AiEvent>);

fn record(mut r: MessageReader<AiEvent>, mut seen: ResMut<Seen>) {
    seen.0.extend(r.read().cloned());
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_l_{}", AssetUuid::new_v4().short()));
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
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / 30.0,
    )))
    .init_resource::<Seen>()
    .add_systems(Update, record);
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn cube(p: &mut Project, name: &str, size: Vec3, at: Vec3) -> Entity {
    let e = spawn_preset_raw(p.w(), Preset::Cube, None);
    p.w().entity_mut(e).insert((
        Name::new(name.to_string()),
        MeshShape::Cuboid { size },
        Transform::from_translation(at),
    ));
    e
}

/// A 20×20 floor (top at y=0) with a wall along z ∈ [-5, 5] at x = 0, and a
/// tall block (an unreachable island on top) at (6, 0, 6).
fn level(p: &mut Project) {
    cube(
        p,
        "Floor",
        Vec3::new(20.0, 1.0, 20.0),
        Vec3::new(0.0, -0.5, 0.0),
    );
    cube(
        p,
        "Wall",
        Vec3::new(1.0, 3.0, 10.0),
        Vec3::new(0.0, 1.5, 0.0),
    );
    cube(
        p,
        "Tower",
        Vec3::new(3.0, 3.0, 3.0),
        Vec3::new(6.0, 1.5, 6.0),
    );
    let s = becy_editor::create::empty_object(p.w(), "NavMesh", None);
    p.w().entity_mut(s).insert(NavMeshSurface {
        size: Vec3::new(20.0, 8.0, 20.0),
        ..default()
    });
    p.frames(2);
}

#[test]
fn baking_marks_walkable_cells() {
    let mut p = project();
    level(&mut p);
    let stats = bake_all(p.w());
    assert_eq!(stats.len(), 1);
    let m = p.mesh();
    assert_eq!((m.width, m.depth), (80, 80));
    let walk = |x: f32, z: f32| m.cell_of(Vec3::new(x, 0.0, z)).and_then(|c| m.height(c));
    assert_eq!(walk(-5.0, 0.0), Some(0.0), "open floor");
    assert_ne!(
        walk(0.0, 0.0),
        Some(0.0),
        "no floor under the wall (its 1 m top may be a separate strip)"
    );
    assert_eq!(walk(0.8, 0.0), None, "within the agent radius of the wall");
    assert_eq!(
        walk(-9.9, 0.0),
        None,
        "within the agent radius of the floor's edge"
    );
    assert_eq!(
        walk(6.0, 6.0),
        Some(3.0),
        "the tower's top is flat with head room…"
    );
    let r = |x, z| m.regions[m.index(m.cell_of(Vec3::new(x, 0.0, z)).unwrap())];
    assert_ne!(
        r(6.0, 6.0),
        r(-5.0, 0.0),
        "…but a separate region (step too high)"
    );
    // Too steep to walk: a 60° ramp; a 20° ramp is fine (counter-clockwise from above = facing up).
    let tri = |deg: f32| {
        let t = deg.to_radians().tan();
        becy_runtime::navigation::BakeInput {
            triangles: vec![
                [
                    Vec3::new(-2.0, 0.0, -2.0),
                    Vec3::new(2.0, 4.0 * t, 2.0),
                    Vec3::new(2.0, 4.0 * t, -2.0),
                ],
                [
                    Vec3::new(-2.0, 0.0, -2.0),
                    Vec3::new(-2.0, 0.0, 2.0),
                    Vec3::new(2.0, 4.0 * t, 2.0),
                ],
            ],
            areas: Vec::new(),
            links: Vec::new(),
        }
    };
    let s = NavMeshSurface {
        size: Vec3::new(4.0, 20.0, 4.0),
        agent_radius: 0.0,
        ..default()
    };
    assert!(bake(&s, Vec3::ZERO, &tri(20.0)).walkable_count() > 200);
    assert_eq!(bake(&s, Vec3::ZERO, &tri(60.0)).walkable_count(), 0);
}

#[test]
fn paths_go_around_walls_and_report_unreachable() {
    let mut p = project();
    level(&mut p);
    bake_all(p.w());
    let m = p.mesh();
    let path = m
        .find_path(Vec3::new(-5.0, 0.0, 0.0), Vec3::new(5.0, 0.0, 0.0))
        .expect("a way around the wall");
    assert!(path.len() <= 4, "smoothed to a few corners: {path:?}");
    let mut prev = Vec3::new(-5.0, 0.0, 0.0);
    let mut length = 0.0;
    for q in &path {
        // No segment crosses the wall (x = 0 between z = -5.4 and 5.4).
        if (prev.x < 0.0) != (q.x < 0.0) {
            let t = -prev.x / (q.x - prev.x);
            let z = prev.z + (q.z - prev.z) * t;
            assert!(z.abs() > 5.3, "crossed the wall at z = {z}");
        }
        length += prev.distance(*q);
        prev = *q;
    }
    assert!(length > 14.0, "detour length {length}");
    assert!(
        prev.distance(Vec3::new(5.0, 0.0, 0.0)) < 0.01,
        "ends at the destination"
    );
    assert!(
        m.find_path(Vec3::new(-5.0, 0.0, 0.0), Vec3::new(6.0, 3.0, 6.0))
            .is_none(),
        "the tower top is unreachable"
    );
    assert!(m.line_of_sight(Vec3::new(-5.0, 0.0, -2.0), Vec3::new(-5.0, 0.0, 2.0)));
    assert!(
        !m.line_of_sight(Vec3::new(-3.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 0.0)),
        "the wall blocks sight"
    );
}

#[test]
fn agents_walk_paths_and_patrol() {
    let mut p = project();
    level(&mut p);
    let a = becy_editor::create::empty_object(p.w(), "Walker", None);
    p.w().entity_mut(a).insert((
        NavAgent {
            speed: 6.0,
            ..default()
        },
        Transform::from_xyz(-5.0, 0.0, 0.0),
    ));
    let wp: Vec<Entity> = [Vec3::new(-5.0, 0.0, -7.0), Vec3::new(-8.0, 0.0, 7.0)]
        .iter()
        .map(|v| {
            let e = becy_editor::create::empty_object(p.w(), "Waypoint", None);
            p.w().entity_mut(e).insert(Transform::from_translation(*v));
            e
        })
        .collect();
    let guard = becy_editor::create::empty_object(p.w(), "Guard", None);
    let route = PatrolRoute {
        waypoints: wp
            .iter()
            .map(|e| ObjectRef::to(*p.w().get::<EditorId>(*e).unwrap()))
            .collect(),
        ping_pong: false,
        wait: 0.0,
    };
    p.w().entity_mut(guard).insert((
        NavAgent {
            speed: 8.0,
            ..default()
        },
        AiController::default(),
        route,
        Transform::from_xyz(-5.0, 0.0, 3.0),
    ));
    let (aid, gid) = (p.id(a), p.id(guard));
    p.frames(2);
    ops::play(p.w());
    p.frames(2);
    {
        let e = find_by_id(p.w(), aid).unwrap();
        p.w()
            .get_mut::<NavAgentState>(e)
            .unwrap()
            .set_destination(Vec3::new(5.0, 0.0, 0.0));
    }
    let mut crossed_safely = true;
    for _ in 0..150 {
        p.frames(1);
        let q = p.pos(aid);
        if q.x.abs() < 0.5 && q.z.abs() < 5.0 {
            crossed_safely = false;
        }
    }
    let e = find_by_id(p.w(), aid).unwrap();
    assert_eq!(
        p.w().get::<NavAgentState>(e).unwrap().status,
        NavStatus::Arrived
    );
    assert!(
        p.pos(aid).distance(Vec3::new(5.0, 0.0, 0.0)) < 0.3,
        "arrived: {}",
        p.pos(aid)
    );
    assert!(crossed_safely, "never walked through the wall");
    // The guard patrols waypoint 1 → 2 → 1…
    let ge = find_by_id(p.w(), gid).unwrap();
    let st = p.w().get::<AiState>(ge).unwrap().clone();
    assert_eq!(st.mode, AiMode::Patrol);
    assert!(st.decision.starts_with("patrolling"), "{}", st.decision);
    // Unreachable destination.
    p.w()
        .get_mut::<NavAgentState>(e)
        .unwrap()
        .set_destination(Vec3::new(6.0, 3.0, 6.0));
    p.frames(2);
    assert_eq!(
        p.w().get::<NavAgentState>(e).unwrap().status,
        NavStatus::Unreachable
    );
}

#[test]
fn ai_spots_chases_attacks_and_gives_up() {
    let mut p = project();
    level(&mut p);
    let enemy = becy_editor::create::empty_object(p.w(), "Enemy", None);
    p.w().entity_mut(enemy).insert((
        NavAgent {
            speed: 4.0,
            ..default()
        },
        AiController {
            detection_radius: 8.0,
            field_of_view: 120.0,
            attack_range: 1.5,
            ..default()
        },
        Transform::from_xyz(-5.0, 0.0, 4.0),
    ));
    let player = becy_editor::create::empty_object(p.w(), "Player", None);
    // Behind the enemy (it faces -Z): not seen yet.
    p.w().entity_mut(player).insert((
        Tags(vec!["player".into()]),
        Transform::from_xyz(-5.0, 0.0, 7.0),
    ));
    let (eid, pid) = (p.id(enemy), p.id(player));
    p.frames(2);
    ops::play(p.w());
    p.frames(10);
    let mode = |p: &mut Project| {
        let e = find_by_id(p.w(), eid).unwrap();
        p.w().get::<AiState>(e).unwrap().mode
    };
    assert_eq!(mode(&mut p), AiMode::Idle, "outside the field of view");
    // In front, 5 m away.
    let pe = find_by_id(p.w(), pid).unwrap();
    p.w()
        .entity_mut(pe)
        .insert(Transform::from_xyz(-5.0, 0.0, -1.0));
    p.frames(3);
    assert_eq!(mode(&mut p), AiMode::Chase);
    p.frames(60);
    assert_eq!(mode(&mut p), AiMode::Attack, "caught up");
    let events = p.w().resource::<Seen>().0.clone();
    assert!(
        matches!(events.first(), Some(AiEvent::Spotted { .. })),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, AiEvent::Attack { .. })),
        "{events:?}"
    );
    // Teleport away (behind the wall, far): lost after `forget_after`.
    let pe = find_by_id(p.w(), pid).unwrap();
    p.w()
        .entity_mut(pe)
        .insert(Transform::from_xyz(8.0, 0.0, -8.0));
    p.frames(150);
    assert!(
        matches!(mode(&mut p), AiMode::Return | AiMode::Idle),
        "gave up: {:?}",
        mode(&mut p)
    );
    assert!(
        p.w()
            .resource::<Seen>()
            .0
            .iter()
            .any(|e| matches!(e, AiEvent::Lost { .. }))
    );
    // Senses unit check.
    let ai = AiController::default();
    assert!(can_see(
        &ai,
        Vec3::ZERO,
        Vec3::NEG_Z,
        Vec3::new(0.0, 0.0, -5.0),
        None
    ));
    assert!(
        !can_see(&ai, Vec3::ZERO, Vec3::NEG_Z, Vec3::new(0.0, 0.0, 5.0), None),
        "behind"
    );
    assert!(
        !can_see(
            &ai,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::new(0.0, 0.0, -20.0),
            None
        ),
        "too far"
    );
}

#[test]
fn navigation_runtime_data_is_not_saved() {
    let mut p = project();
    level(&mut p);
    let e = becy_editor::create::empty_object(p.w(), "Agent", None);
    p.w()
        .entity_mut(e)
        .insert((NavAgent::default(), AiController::default()));
    bake_all(p.w());
    p.frames(2);
    let snap = becy_runtime::snapshot_scene(p.w());
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let text = snap.serialize(&reg.read()).unwrap();
    assert!(
        text.contains("NavMeshSurface")
            && text.contains("NavAgent")
            && text.contains("AiController")
    );
    assert!(
        !text.contains("NavMesh(") && !text.contains("heights"),
        "baked data stays out of the file"
    );
    assert!(
        gather_triangles(p.w()).triangles.len() >= 36,
        "floor, wall, tower"
    );
}

#[test]
fn editor_navigation_tools() {
    use becy_editor::create::{self, CreateItem, CreateRegistry};
    use becy_editor::nav_edit;
    let mut p = project();
    let entries = p.w().resource::<CreateRegistry>().entries.clone();
    for path in [
        "Navigation/Nav Mesh Surface",
        "Navigation/Agent",
        "Navigation/Waypoint",
        "Navigation/Enemy AI",
    ] {
        let i = entries
            .iter()
            .position(|e| e.path == path)
            .unwrap_or_else(|| panic!("{path}"));
        create::perform(p.w(), CreateItem::Entry(i), None).unwrap();
    }
    let route = p
        .w()
        .query::<&PatrolRoute>()
        .iter(p.w())
        .next()
        .cloned()
        .unwrap();
    assert_eq!(
        route.waypoints.len(),
        3,
        "the enemy preset comes with a patrol route"
    );
    let index = p.w().resource::<EntityIndex>();
    assert!(route.waypoints.iter().all(|w| w.resolve(index).is_some()));
    cube(
        &mut p,
        "Floor",
        Vec3::new(20.0, 1.0, 20.0),
        Vec3::new(0.0, -0.5, 0.0),
    );
    p.frames(3);
    // The overlay view bakes automatically and shows walkable cells.
    let m = p.mesh();
    assert!(m.walkable_count() > 1000);
    let overlay = nav_edit::overlay_mesh(&m);
    assert_eq!(overlay.count_vertices(), m.walkable_count() * 4);
    assert_eq!(
        p.w().query::<&nav_edit::OverlayFor>().iter(p.w()).count(),
        1
    );
    nav_edit::bake_now(p.w());
    let log = p
        .w()
        .resource::<ConsoleLog>()
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.message.contains("walkable cells"));
    assert!(log, "bake stats in the console");
    // Deleting the surface removes its overlay.
    let s = p
        .w()
        .query_filtered::<Entity, With<NavMeshSurface>>()
        .iter(p.w())
        .next()
        .unwrap();
    p.w().entity_mut(s).despawn();
    p.frames(2);
    assert_eq!(
        p.w().query::<&nav_edit::OverlayFor>().iter(p.w()).count(),
        0
    );
    // Labels draw.
    let ctx = bevy_egui::egui::Context::default();
    let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
        nav_edit::overlay(
            p.w(),
            ui.ctx(),
            bevy_egui::egui::Rect::from_min_size(
                bevy_egui::egui::Pos2::ZERO,
                bevy_egui::egui::vec2(1280.0, 720.0),
            ),
        )
    });
    out.textures_delta.clear();
}

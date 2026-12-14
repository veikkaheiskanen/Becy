//! Milestone G: physics authoring (Avian), collider fitting, character
//! controller, joints, sensors and the physics settings.

use becy_editor::EditorCorePlugin;
use becy_editor::history::{self, SetResource};
use becy_editor::multiscene;
use becy_editor::ops::{self, Preset, spawn_preset_raw};
use becy_editor::physics::{self, fit_to_bounds, fitted_collider};
use becy_editor::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::avian3d::prelude::{Collider, CollisionStart, RigidBody, Sensor};
use becy_runtime::physics::{JointError, JointParts};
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
    fn y(&mut self, e: Entity) -> f32 {
        self.w().get::<Transform>(e).unwrap().translation.y
    }
    fn id(&mut self, e: Entity) -> EditorId {
        *self.w().get::<EditorId>(e).unwrap()
    }
}

#[derive(Resource, Default)]
struct SeenCollisions(Vec<CollisionStart>);

fn record_collisions(mut reader: MessageReader<CollisionStart>, mut out: ResMut<SeenCollisions>) {
    out.0.extend(reader.read().copied());
}

/// Request a Stop from inside `Update` (like the toolbar button).
#[derive(Resource)]
struct StopInUpdate(bool);

fn stop_in_update(world: &mut World) {
    if world.get_resource::<StopInUpdate>().is_some_and(|s| s.0) {
        world.insert_resource(StopInUpdate(false));
        ops::stop(world);
    }
}

/// An empty scene, 60 fps simulated time.
fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_g_{}", AssetUuid::new_v4().short()));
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
        1.0 / 60.0,
    )))
    .init_resource::<SeenCollisions>()
    .add_systems(Update, (record_collisions, stop_in_update));
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn floor(w: &mut World) -> Entity {
    let e = spawn_preset_raw(w, Preset::Cube, None);
    let size = Vec3::new(20.0, 1.0, 20.0);
    w.entity_mut(e).insert((
        Name::new("Floor"),
        MeshShape::Cuboid { size },
        PhysicsCollider::new(ColliderShape::Box { size }),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
    e
}

fn crate_at(w: &mut World, y: f32) -> Entity {
    let e = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(e).insert((
        Name::new("Crate"),
        PhysicsBody::default(),
        PhysicsCollider::new(ColliderShape::Box { size: Vec3::ONE }),
        Transform::from_xyz(0.0, y, 0.0),
    ));
    e
}

#[test]
fn authoring_resolves_to_avian_and_engine_state_is_never_saved() {
    let mut p = project();
    floor(p.w());
    let c = crate_at(p.w(), 3.0);
    p.frames(2);
    assert_eq!(p.app.world().get::<RigidBody>(c), Some(&RigidBody::Dynamic));
    assert!(p.app.world().get::<Collider>(c).is_some());
    let snapshot = becy_runtime::snapshot_scene(p.w());
    let registry = p.w().resource::<AppTypeRegistry>().clone();
    let text = snapshot.serialize(&registry.read()).unwrap();
    assert!(text.contains("PhysicsBody") && text.contains("PhysicsCollider"));
    assert!(
        !text.contains("avian3d::"),
        "Avian components leaked into the scene:\n{text}"
    );
    // Avian types are hidden from the Inspector's component list as engine-derived.
    assert!(!becy_runtime::persistence_filter().is_allowed::<RigidBody>());

    // Changing the authoring component updates the engine component.
    p.w().get_mut::<PhysicsBody>(c).unwrap().body_type = BodyType::Kinematic;
    p.frames(1);
    assert_eq!(
        p.app.world().get::<RigidBody>(c),
        Some(&RigidBody::Kinematic)
    );
    // Without its body the collider is static level geometry.
    p.w().entity_mut(c).remove::<PhysicsBody>();
    p.frames(1);
    assert_eq!(p.app.world().get::<RigidBody>(c), Some(&RigidBody::Static));
    p.w().entity_mut(c).remove::<PhysicsCollider>();
    p.frames(1);
    assert!(
        p.app.world().get::<RigidBody>(c).is_none() && p.app.world().get::<Collider>(c).is_none()
    );
}

#[test]
fn bodies_rest_in_edit_mode_fall_in_play_and_stop_restores() {
    let mut p = project();
    floor(p.w());
    let c = crate_at(p.w(), 3.0);
    p.frames(30);
    assert_eq!(p.y(c), 3.0, "nothing simulates while editing");

    ops::play(p.w());
    p.frames(150);
    let landed = p.y(c);
    assert!(
        (landed - 0.5).abs() < 0.05,
        "the crate rests on the floor: y = {landed}"
    );

    let cid = p.id(c);
    // Long frames guarantee a fixed tick in the frame after Stop, when virtual
    // time hasn't been paused yet: physics must not step the restored scene.
    // Stop from inside Update, as the editor UI does (after this frame's clock update).
    p.w()
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 20.0,
        )));
    p.w().insert_resource(StopInUpdate(true));
    p.frames(1);
    let c = find_by_id(p.w(), cid).unwrap();
    assert_eq!(p.y(c), 3.0, "Stop restores the authored position");
    // No late physics step on the restored scene (virtual time pauses a frame late).
    p.frames(20);
    assert_eq!(p.y(c), 3.0, "restored bodies stay put in Edit mode");
    assert!(
        p.app.world().get::<RigidBody>(c).is_some(),
        "the restored body is live again"
    );
}

#[test]
fn colliders_fit_meshes() {
    let mut p = project();
    let w = p.w();
    let cube = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(cube).insert(MeshShape::Cuboid {
        size: Vec3::new(2.0, 1.0, 3.0),
    });
    assert_eq!(
        fitted_collider(w, cube, None).shape,
        ColliderShape::Box {
            size: Vec3::new(2.0, 1.0, 3.0)
        }
    );
    let ball = spawn_preset_raw(w, Preset::Sphere, None);
    w.entity_mut(ball).insert(MeshShape::Sphere { radius: 0.7 });
    assert_eq!(
        fitted_collider(w, ball, None).shape,
        ColliderShape::Sphere { radius: 0.7 }
    );
    let cap = spawn_preset_raw(w, Preset::Capsule, None);
    w.entity_mut(cap).insert(MeshShape::Capsule {
        radius: 0.4,
        length: 1.0,
    });
    assert_eq!(
        fitted_collider(w, cap, None).shape,
        ColliderShape::Capsule {
            radius: 0.4,
            length: 1.0
        }
    );

    // Another kind than the mesh: fitted to the bounds.
    let as_sphere = PhysicsCollider::new(ColliderShape::Sphere { radius: 9.0 });
    assert_eq!(
        fitted_collider(w, cube, Some(&as_sphere)).shape,
        ColliderShape::Sphere { radius: 1.5 }
    );
    let (shape, offset) = fit_to_bounds(
        Some(&ColliderShape::Capsule {
            radius: 0.0,
            length: 0.0,
        }),
        Vec3::new(-0.5, 0.0, -0.5),
        Vec3::new(0.5, 2.0, 0.5),
    );
    assert_eq!(
        shape,
        ColliderShape::Capsule {
            radius: 0.5,
            length: 1.0
        }
    );
    assert_eq!(offset, Vec3::new(0.0, 1.0, 0.0));

    // Mesh-based fitting (no MeshShape): bounds of the resolved Mesh3d.
    let custom = w
        .spawn((SceneObject, EditorId::default(), Transform::default()))
        .id();
    let mesh = w
        .resource_mut::<Assets<Mesh>>()
        .add(Cuboid::new(4.0, 2.0, 1.0).mesh().build());
    w.entity_mut(custom).insert(Mesh3d(mesh));
    p.frames(1);
    let fitted = fitted_collider(p.w(), custom, None);
    assert_eq!(
        fitted.shape,
        ColliderShape::Box {
            size: Vec3::new(4.0, 2.0, 1.0)
        }
    );
}

#[test]
fn adding_a_collider_fits_it_and_fit_is_undoable() {
    let mut p = project();
    let w = p.w();
    let ball = spawn_preset_raw(w, Preset::Sphere, None);
    w.entity_mut(ball).insert(MeshShape::Sphere { radius: 0.8 });
    let id = *w.get::<EditorId>(ball).unwrap();
    becy_editor::ui::components::add_to_objects(
        w,
        &[id],
        std::any::TypeId::of::<PhysicsCollider>(),
    );
    assert_eq!(
        w.get::<PhysicsCollider>(ball).unwrap().shape,
        ColliderShape::Sphere { radius: 0.8 },
        "added collider is fitted"
    );
    history::undo(w);
    assert!(w.get::<PhysicsCollider>(ball).is_none());
    history::redo(w);

    // Grow the mesh, refit (undoable).
    w.entity_mut(ball).insert(MeshShape::Sphere { radius: 2.0 });
    physics::fit_collider(w, ball);
    assert_eq!(
        w.get::<PhysicsCollider>(ball).unwrap().shape,
        ColliderShape::Sphere { radius: 2.0 }
    );
    history::undo(w);
    assert_eq!(
        w.get::<PhysicsCollider>(ball).unwrap().shape,
        ColliderShape::Sphere { radius: 0.8 }
    );
}

#[test]
fn mesh_and_convex_colliders_are_built_from_the_mesh() {
    let mut p = project();
    let w = p.w();
    let rock = spawn_preset_raw(w, Preset::Torus, None);
    w.entity_mut(rock)
        .insert(PhysicsCollider::new(ColliderShape::ConvexHull));
    let level = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(level)
        .insert(PhysicsCollider::new(ColliderShape::Mesh));
    p.frames(3);
    assert!(
        p.app.world().get::<Collider>(rock).is_some(),
        "convex hull from the torus mesh"
    );
    assert!(
        p.app.world().get::<Collider>(level).is_some(),
        "trimesh from the cube mesh"
    );
    // Without any mesh the collider waits (no panic, no bogus shape).
    let empty = becy_editor::create::empty_object(p.w(), "Nothing", None);
    p.w()
        .entity_mut(empty)
        .insert(PhysicsCollider::new(ColliderShape::Mesh));
    p.frames(2);
    assert!(p.app.world().get::<Collider>(empty).is_none());
    assert!(
        p.w()
            .get::<becy_runtime::physics::PendingCollider>(empty)
            .is_some()
    );
}

#[test]
fn character_walks_on_the_floor_and_stays_grounded() {
    let mut p = project();
    floor(p.w());
    let ch = spawn_preset_raw(p.w(), Preset::Capsule, None);
    p.w().entity_mut(ch).insert((
        MeshShape::Capsule {
            radius: 0.4,
            length: 1.0,
        },
        PhysicsCollider::new(ColliderShape::Capsule {
            radius: 0.4,
            length: 1.0,
        }),
        CharacterBody::default(),
        Transform::from_xyz(0.0, 2.0, 0.0),
    ));
    let cid = p.id(ch);
    ops::play(p.w());
    p.frames(90);
    let ch = find_by_id(p.w(), cid).unwrap();
    assert_eq!(
        p.app.world().get::<RigidBody>(ch),
        Some(&RigidBody::Kinematic)
    );
    let cb = p.w().get::<CharacterBody>(ch).unwrap().clone();
    assert!(cb.grounded, "landed on the floor");
    let rest = p.y(ch);
    assert!(
        (rest - 0.9).abs() < 0.1,
        "capsule bottom on the floor: y = {rest}"
    );

    p.w().get_mut::<CharacterBody>(ch).unwrap().input = Vec3::X;
    p.frames(60);
    let t = p.w().get::<Transform>(ch).unwrap().translation;
    assert!(t.x > 3.0, "walked ~5 m/s for 1 s: x = {}", t.x);
    assert!((t.y - rest).abs() < 0.1, "kept on the ground");

    // Jump.
    {
        let mut cb = p.w().get_mut::<CharacterBody>(ch).unwrap();
        cb.input = Vec3::ZERO;
        cb.jump = true;
    }
    p.frames(10);
    assert!(p.y(ch) > rest + 0.3, "jumped");
}

#[test]
fn joints_hold_bodies_and_report_bad_connections() {
    let mut p = project();
    // A pendulum: a ball joint pinned to the world 1 m above the body.
    let bob = crate_at(p.w(), 3.0);
    p.w().entity_mut(bob).insert(PhysicsJoint {
        joint: JointType::Ball {
            swing_limit_degrees: None,
        },
        anchor: Vec3::new(0.0, 1.0, 0.0),
        ..default()
    });
    // A hinge to an object without a body: reported, not created.
    let lone = becy_editor::create::empty_object(p.w(), "No body", None);
    let lone_id = p.id(lone);
    let door = crate_at(p.w(), 8.0);
    p.w().entity_mut(door).insert(PhysicsJoint {
        connected: ObjectRef::to(lone_id),
        ..default()
    });
    p.frames(2);
    assert!(
        p.w().get::<JointParts>(bob).is_none(),
        "joints are created when the game starts"
    );

    let (bob_id, door_id) = (p.id(bob), p.id(door));
    ops::play(p.w());
    p.frames(120);
    let bob = find_by_id(p.w(), bob_id).unwrap();
    let door = find_by_id(p.w(), door_id).unwrap();
    assert!(
        p.w()
            .get::<JointParts>(bob)
            .is_some_and(|j| j.entities().len() == 2),
        "joint + world anchor"
    );
    let y = p.y(bob);
    assert!(
        (y - 3.0).abs() < 0.1,
        "held under its pin instead of falling: y = {y}"
    );
    assert!(p.w().get::<JointError>(door).is_some());
    assert!(p.y(door) < 7.0, "the unjointed body falls");
    ops::stop(p.w());
    p.frames(1);
    assert_eq!(
        p.w()
            .query::<&becy_runtime::physics::JointPartOf>()
            .iter(p.w())
            .count(),
        0,
        "joint entities removed on Stop"
    );
}

#[test]
fn sensors_report_overlaps_without_blocking() {
    let mut p = project();
    floor(p.w());
    let s = becy_editor::create::empty_object(p.w(), "Sensor", None);
    p.w().entity_mut(s).insert((
        PhysicsCollider::new(ColliderShape::Box {
            size: Vec3::new(4.0, 1.0, 4.0),
        })
        .sensor(),
        Transform::from_xyz(0.0, 2.0, 0.0),
    ));
    let c = crate_at(p.w(), 4.0);
    let (sid, cid) = (p.id(s), p.id(c));
    ops::play(p.w());
    p.frames(120);
    let s = find_by_id(p.w(), sid).unwrap();
    let c = find_by_id(p.w(), cid).unwrap();
    assert!(p.app.world().get::<Sensor>(s).is_some());
    assert!(
        (p.y(c) - 0.5).abs() < 0.05,
        "fell through the sensor onto the floor"
    );
    let hits = &p.w().resource::<SeenCollisions>().0;
    assert!(
        hits.iter()
            .any(|h| (h.collider1 == s && h.collider2 == c)
                || (h.collider1 == c && h.collider2 == s)),
        "CollisionStart for the sensor: {hits:?}"
    );
}

#[test]
fn physics_settings_are_undoable_saved_and_drive_gravity() {
    let mut p = project();
    let w = p.w();
    let low = PhysicsSettings {
        gravity: Vec3::new(0.0, -1.62, 0.0),
        substeps: 4,
    };
    let _ = history::execute(w, SetResource::new(w, low.clone(), "Moon gravity"));
    p.frames(1);
    assert_eq!(
        p.w()
            .resource::<becy_runtime::avian3d::prelude::Gravity>()
            .0,
        low.gravity
    );

    // Saved with the scene, ObjectRefs included, and loaded back.
    let a = crate_at(p.w(), 2.0);
    let b = crate_at(p.w(), 4.0);
    let b_id = p.id(b);
    p.w().entity_mut(a).insert(PhysicsJoint {
        connected: ObjectRef::to(b_id),
        ..default()
    });
    multiscene::save_all(p.w()).unwrap();
    let path = p.w().resource::<EditorDocument>().scene_path.clone();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("PhysicsSettings") && text.contains("PhysicsJoint"));
    ops::new_scene(p.w());
    assert_eq!(
        *p.w().resource::<PhysicsSettings>(),
        PhysicsSettings::default()
    );
    ops::open_scene(p.w(), &path);
    p.frames(1);
    assert_eq!(*p.w().resource::<PhysicsSettings>(), low);
    let joint = p
        .w()
        .query::<&PhysicsJoint>()
        .single(p.w())
        .unwrap()
        .clone();
    let index = p.w().resource::<EntityIndex>();
    assert!(
        joint.connected.resolve(index).is_some(),
        "the reference survives save/load"
    );
}

#[test]
fn physics_components_draw_in_the_inspector() {
    use becy_editor::ui::reflect_ui::{ReflectCx, edit_default};
    use bevy::reflect::PartialReflect;
    use bevy_egui::egui;
    let mut p = project();
    let registry = p.w().resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let mut values: Vec<Box<dyn PartialReflect>> = vec![
        Box::new(PhysicsBody::default()),
        Box::new(PhysicsMaterial::default()),
        Box::new(CharacterBody::default()),
        Box::new(PhysicsRay::default()),
        Box::new(PhysicsSettings::default()),
    ];
    for shape in [
        ColliderShape::Box { size: Vec3::ONE },
        ColliderShape::Sphere { radius: 1.0 },
        ColliderShape::Capsule {
            radius: 0.5,
            length: 1.0,
        },
        ColliderShape::Cylinder {
            radius: 0.5,
            height: 1.0,
        },
        ColliderShape::ConvexHull,
        ColliderShape::Mesh,
        ColliderShape::Heightfield {
            heightmap: None,
            size: Vec2::splat(10.0),
            height: 2.0,
        },
    ] {
        values.push(Box::new(PhysicsCollider::new(shape)));
    }
    for joint in [
        JointType::Fixed,
        JointType::Hinge {
            axis: Vec3::X,
            limit_degrees: Some(Vec2::new(-45.0, 45.0)),
        },
        JointType::Ball {
            swing_limit_degrees: Some(30.0),
        },
        JointType::Slider {
            axis: Vec3::Y,
            limits: None,
        },
        JointType::Distance { min: 0.0, max: 2.0 },
    ] {
        values.push(Box::new(PhysicsJoint { joint, ..default() }));
    }
    let ctx = egui::Context::default();
    // Two passes: the second draws with the layout state of the first.
    for _ in 0..2 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let cx = ReflectCx::new(&registry, &[], &[]);
            for (i, v) in values.iter_mut().enumerate() {
                let changed = edit_default(ui, v.as_mut(), &cx, egui::Id::new(("physics", i)));
                assert!(!changed, "drawing must not edit the value");
            }
        });
        out.textures_delta.clear();
    }
}

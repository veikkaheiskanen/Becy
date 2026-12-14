//! Milestone R: fixing the known limitations of earlier milestones (audio
//! variation / Doppler / snapshots, physics layers / materials / motors /
//! terrain, collider handles, Bézier keys, 2D blends, controller assets,
//! UI binding / navigation / rich text, particles, nav areas / links /
//! obstacles, test results, module-qualified Go to Definition, bookmarks,
//! shortcut profiles, packaging, plugin installs, model import settings).

use becy_editor::EditorCorePlugin;
use becy_editor::assets::db::AssetDatabase;
use becy_editor::assets::pipeline::AssetPipeline;
use becy_editor::multiscene;
use becy_editor::ops::{self, Preset};
use becy_editor::state::*;
use becy_runtime::AssetUuid;
use becy_runtime::animation::*;
use becy_runtime::audio::*;
use becy_runtime::navigation::{BakeInput, NavArea, NavMeshSurface, bake};
use becy_runtime::physics::*;
use becy_runtime::prelude::*;
use becy_runtime::project::ProjectSettings;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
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
    /// Update until `done` holds (assets load on other threads).
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut World) -> bool) {
        for _ in 0..1500 {
            self.app.update();
            if done(self.w()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("timed out waiting for {what}");
    }
}

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!("becy_r_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    root
}

fn project() -> Project {
    let root = temp_root();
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
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(RuntimePlugin)
    .add_plugins(EditorCorePlugin {
        project_root: root.clone(),
    });
    app.insert_resource(AssetPipeline::new(&root))
        .insert_resource(AssetDatabase::new(root.join("assets")));
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

/// The runtime alone (no editor), as a packaged game runs it.
fn runtime_app() -> App {
    let root = temp_root();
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
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(RuntimePlugin);
    app.finish();
    app.update();
    app
}

// ================================================================ audio

#[test]
fn audio_variations_pick_from_the_pool_within_ranges() {
    let (a, b, c) = (
        AssetUuid::new_v4(),
        AssetUuid::new_v4(),
        AssetUuid::new_v4(),
    );
    let e = AudioEmitter {
        clip: Some(a),
        variations: vec![b, c],
        pitch_variation: 0.2,
        volume_variation: 0.5,
        ..default()
    };
    let mut rng = 0x1234_5678u64;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        let (clip, pitch, volume) = pick_variation(&e, &mut rng);
        seen.insert(clip.unwrap());
        assert!((0.8..=1.2).contains(&pitch), "pitch {pitch}");
        assert!((0.5..=1.0).contains(&volume), "volume {volume}");
    }
    assert_eq!(seen.len(), 3, "every clip of the pool gets played");
    // No variation: always the clip, factors 1.
    let plain = AudioEmitter::new(a);
    assert_eq!(pick_variation(&plain, &mut rng), (Some(a), 1.0, 1.0));
}

#[test]
fn doppler_raises_pitch_when_approaching() {
    let dir = Vec3::X; // listener → source
    let still = doppler_factor(Vec3::ZERO, Vec3::ZERO, dir, 1.0);
    assert!((still - 1.0).abs() < 1e-6);
    let approaching = doppler_factor(Vec3::ZERO, Vec3::new(-30.0, 0.0, 0.0), dir, 1.0);
    let leaving = doppler_factor(Vec3::ZERO, Vec3::new(30.0, 0.0, 0.0), dir, 1.0);
    assert!(
        approaching > 1.05 && leaving < 0.95,
        "{approaching} {leaving}"
    );
    assert_eq!(
        doppler_factor(Vec3::ZERO, Vec3::new(-30.0, 0.0, 0.0), dir, 0.0),
        1.0,
        "strength 0 = off"
    );
}

#[test]
fn mixer_snapshots_fade_bus_volumes_and_messages_are_logged() {
    let mut app = runtime_app();
    let w = app.world_mut();
    w.resource_mut::<AudioMixer>()
        .snapshots
        .push(MixerSnapshot {
            name: "Underwater".into(),
            levels: vec![BusLevel {
                bus: "Music".into(),
                volume: 0.25,
            }],
        });
    w.write_message(AudioCommand::Snapshot {
        name: "Underwater".into(),
        fade: 0.0,
    });
    for _ in 0..3 {
        app.update();
    }
    let w = app.world();
    assert!((w.resource::<AudioMixer>().bus("Music").unwrap().volume - 0.25).abs() < 1e-5);
    // The Debugger's message log recorded the command's contents.
    let log = w.resource::<becy_runtime::message_log::MessageLog>();
    assert!(
        log.entries
            .iter()
            .any(|m| m.kind == "AudioCommand" && m.text.contains("Underwater")),
        "{:?}",
        log.entries
    );
}

#[test]
fn project_mixer_replaces_the_scene_mixer() {
    let mut app = runtime_app();
    let mut mixer = AudioMixer::default();
    mixer.buses[1].volume = 0.4;
    {
        let w = app.world_mut();
        let mut s = w
            .get_resource::<ProjectSettings>()
            .cloned()
            .unwrap_or_default();
        s.audio.project_mixer = true;
        s.audio.mixer = Some(mixer.clone());
        w.insert_resource(s);
    }
    app.update();
    app.update();
    assert_eq!(app.world().resource::<AudioMixer>().buses[1].volume, 0.4);
}

// ================================================================ input

#[test]
fn game_input_off_releases_actions() {
    let mut app = runtime_app();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Space);
    app.update();
    assert!(app.world().resource::<ActionState>().pressed("Jump"));
    app.world_mut()
        .insert_resource(becy_runtime::input::GameInput(false));
    app.update();
    assert!(
        !app.world().resource::<ActionState>().pressed("Jump"),
        "the editor has the keyboard"
    );
}

// ================================================================ physics

#[test]
fn layer_matrix_limits_collision_filters() {
    let mut s = ProjectSettings::default();
    assert_eq!(s.physics.layer_names[1], "Player");
    assert!(s.physics.collides(1, 3));
    s.physics.set_collides(1, 3, false); // Player ✕ Projectile
    assert!(!s.physics.collides(1, 3) && !s.physics.collides(3, 1));
    assert!(s.physics.collides(1, 2));
    let player = PhysicsCollider {
        layers: 1 << 1,
        ..default()
    };
    let layers = collision_layers(&player, Some(&s));
    assert_eq!(layers.memberships.0, 1 << 1);
    assert_eq!(
        layers.filters.0 & (1 << 3),
        0,
        "the matrix removes Projectile"
    );
    assert_ne!(layers.filters.0 & (1 << 2), 0);
    assert_eq!(collision_layers(&player, None).filters.0, u32::MAX);
}

#[test]
fn joint_motors_convert_units() {
    assert!(motor_params(JointMotor::Off, true).is_none());
    let (vel, _, max, _) = motor_params(
        JointMotor::Velocity {
            speed: 180.0,
            max_force: 0.0,
        },
        true,
    )
    .unwrap();
    assert!(
        (vel - std::f32::consts::PI).abs() < 1e-5,
        "degrees/s → radians/s"
    );
    assert_eq!(max, f32::MAX, "0 = unlimited");
    let (_, target, max, _) = motor_params(
        JointMotor::Position {
            target: 2.0,
            max_force: 50.0,
            stiffness_hz: 4.0,
        },
        false,
    )
    .unwrap();
    assert_eq!((target, max), (2.0, 50.0), "linear targets stay in metres");
}

#[test]
fn convex_decomposition_builds_a_compound() {
    // An L shape (two boxes' worth of geometry) as one mesh.
    let cube = |o: Vec3, s: Vec3| -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let m = Cuboid::from_size(s).mesh().build();
        let pos: Vec<Vec3> = m
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
            .as_float3()
            .unwrap()
            .iter()
            .map(|p| Vec3::from(*p) + o)
            .collect();
        let idx: Vec<u32> = m.indices().unwrap().iter().map(|i| i as u32).collect();
        (pos, idx.chunks(3).map(|c| [c[0], c[1], c[2]]).collect())
    };
    let (mut v, mut t) = cube(Vec3::ZERO, Vec3::new(3.0, 1.0, 1.0));
    let (v2, t2) = cube(Vec3::new(1.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let n = v.len() as u32;
    v.extend(v2);
    t.extend(t2.into_iter().map(|[a, b, c]| [a + n, b + n, c + n]));
    let c = build_collider(
        &ColliderShape::ConvexDecomposition,
        Vec3::ZERO,
        || Some((v, t)),
        None,
    )
    .unwrap()
    .expect("built");
    assert!(
        c.shape().as_compound().is_some(),
        "decomposed into convex parts"
    );
    assert!(
        build_collider(
            &ColliderShape::ConvexDecomposition,
            Vec3::ZERO,
            || None,
            None
        )
        .unwrap()
        .is_none(),
        "waits for the mesh"
    );
}

#[test]
fn terrain_mesh_matches_the_heightfield() {
    let mut img = Image::new_fill(
        bevy::render::render_resource::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        bevy::render::render_resource::TextureDimension::D2,
        &[0, 0, 0, 255],
        bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
        bevy::asset::RenderAssetUsages::default(),
    );
    img.set_color_at(3, 3, Color::WHITE).unwrap();
    let h = heightfield_heights(&img, 128);
    assert_eq!((h.len(), h[0].len()), (4, 4));
    assert!((h[3][3] - 1.0).abs() < 0.02 && h[0][0] == 0.0, "{h:?}");
    assert_eq!(
        heightfield_heights(&img, 2).len(),
        2,
        "resolution caps the grid"
    );
    let mesh = terrain_mesh(&h, Vec2::new(10.0, 20.0), 5.0);
    let pos = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap();
    assert_eq!(pos.len(), 16);
    assert_eq!(
        pos[0],
        [-5.0, 0.0, -10.0],
        "centred like Avian's heightfield"
    );
    assert_eq!((pos[15][0], pos[15][2]), (5.0, 10.0));
    assert!((pos[15][1] - 5.0).abs() < 0.1, "white = full height");
    assert_eq!(mesh.indices().unwrap().len(), 3 * 3 * 6);
}

#[test]
fn terrain_component_makes_a_mesh_and_syncs_its_collider() {
    let mut p = project();
    let e = becy_editor::create::empty_object(p.w(), "Terrain", None);
    p.w().entity_mut(e).insert((
        Terrain {
            size: Vec2::splat(8.0),
            ..default()
        },
        PhysicsCollider::new(ColliderShape::Heightfield {
            heightmap: None,
            size: Vec2::splat(8.0),
            height: 5.0,
        }),
    ));
    p.frames(2);
    assert!(
        p.w().get::<Mesh3d>(e).is_some(),
        "flat terrain while there's no heightmap"
    );
    p.w().get_mut::<Terrain>(e).unwrap().size = Vec2::splat(30.0);
    p.frames(2);
    assert_eq!(
        p.w().get::<PhysicsCollider>(e).unwrap().shape,
        ColliderShape::Heightfield {
            heightmap: None,
            size: Vec2::splat(30.0),
            height: 5.0
        }
    );
}

#[test]
fn reparenting_under_a_body_drops_the_implicit_static_body() {
    let mut p = project();
    let cube = ops::spawn_preset(p.w(), Preset::Cube, None);
    p.w()
        .entity_mut(cube)
        .insert(PhysicsCollider::new(ColliderShape::Box { size: Vec3::ONE }));
    p.frames(2);
    assert!(p.w().get::<ImplicitStaticBody>(cube).is_some());
    let parent = becy_editor::create::empty_object(p.w(), "Body", None);
    p.w().entity_mut(parent).insert(PhysicsBody::default());
    p.frames(1);
    p.w().entity_mut(cube).insert(ChildOf(parent));
    p.frames(2);
    assert!(
        p.w().get::<ImplicitStaticBody>(cube).is_none(),
        "the parent's body owns the collider now"
    );
    p.w().entity_mut(cube).remove::<ChildOf>();
    p.frames(2);
    assert!(
        p.w().get::<ImplicitStaticBody>(cube).is_some(),
        "unparented: static again"
    );
}

#[test]
fn physics_material_assets_apply_to_colliders() {
    let mut p = project();
    let asset = PhysicsMaterialAsset {
        friction: 1.7,
        restitution: 0.6,
        density: 3.0,
    };
    assert_eq!(
        PhysicsMaterialAsset::from_ron(&asset.to_ron().unwrap()).unwrap(),
        asset
    );
    let (_, id) =
        becy_editor::assets::create_physics_material_asset(p.w(), "physics", "Rubber", &asset)
            .expect("created");
    let cube = ops::spawn_preset(p.w(), Preset::Cube, None);
    p.w().entity_mut(cube).insert((
        PhysicsCollider::new(ColliderShape::Box { size: Vec3::ONE }),
        PhysicsMaterial {
            asset: Some(id),
            ..default()
        },
    ));
    p.until("the material asset", |w| {
        w.get::<becy_runtime::avian3d::prelude::Friction>(cube)
            .is_some_and(|f| (f.dynamic_coefficient - 1.7).abs() < 1e-5)
    });
    let r = p
        .w()
        .get::<becy_runtime::avian3d::prelude::Restitution>(cube)
        .unwrap();
    assert!((r.coefficient - 0.6).abs() < 1e-5);
}

#[test]
fn collider_handles_resize_one_side() {
    use becy_editor::tools::collider_tool::{HandleKind, apply_drag, handles};
    let pc = PhysicsCollider::new(ColliderShape::Box {
        size: Vec3::new(2.0, 2.0, 2.0),
    });
    assert_eq!(handles(&pc).len(), 6);
    let grown = apply_drag(&pc, HandleKind::BoxFace { axis: 0, side: 1.0 }, 1.0);
    assert_eq!(
        grown.shape,
        ColliderShape::Box {
            size: Vec3::new(3.0, 2.0, 2.0)
        }
    );
    assert_eq!(
        grown.offset,
        Vec3::new(0.5, 0.0, 0.0),
        "the opposite face stays put"
    );
    let shrunk = apply_drag(
        &pc,
        HandleKind::BoxFace {
            axis: 1,
            side: -1.0,
        },
        -5.0,
    );
    assert!(
        matches!(shrunk.shape, ColliderShape::Box { size } if size.y > 0.0),
        "never inverted"
    );
    let cap = PhysicsCollider::new(ColliderShape::Capsule {
        radius: 0.5,
        length: 1.0,
    });
    assert_eq!(handles(&cap).len(), 3);
    let longer = apply_drag(&cap, HandleKind::End { side: 1.0 }, 2.0);
    assert_eq!(
        longer.shape,
        ColliderShape::Capsule {
            radius: 0.5,
            length: 3.0
        }
    );
    assert_eq!(longer.offset.y, 1.0);
    assert!(handles(&PhysicsCollider::new(ColliderShape::Mesh)).is_empty());
}

// ================================================================ animation

#[test]
fn bezier_easing_curves() {
    // Linear control points = identity.
    for x in [0.0, 0.25, 0.5, 0.9, 1.0] {
        assert!((cubic_bezier(0.25, 0.25, 0.75, 0.75, x) - x).abs() < 1e-3);
    }
    // CSS "ease-in-out" is symmetric and slow at the ends.
    let y = |x| cubic_bezier(0.42, 0.0, 0.58, 1.0, x);
    assert!((y(0.5) - 0.5).abs() < 1e-3);
    assert!(y(0.1) < 0.05 && y(0.9) > 0.95);
    // Overshoot (y beyond 1) is allowed.
    assert!(cubic_bezier(0.3, 1.6, 0.7, 1.4, 0.6) > 1.0);
}

#[test]
fn blend2d_weights_are_normalized_and_exact_at_points() {
    let pts = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::NEG_X];
    assert_eq!(blend2d_weights(Vec2::X, &pts), vec![0.0, 1.0, 0.0, 0.0]);
    let w = blend2d_weights(Vec2::new(0.6, 0.1), &pts);
    assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-5);
    assert!(w[1] > w[0] && w[0] > w[3], "{w:?}");
    assert!(blend2d_weights(Vec2::ZERO, &[]).is_empty());
}

fn machine() -> Animator {
    Animator {
        states: vec![
            AnimState {
                name: "Idle".into(),
                ..default()
            },
            AnimState {
                name: "Run".into(),
                motion: Motion::Blend2D {
                    x_parameter: "x".into(),
                    y_parameter: "y".into(),
                    points: vec![BlendPoint2D::default()],
                },
                ..default()
            },
        ],
        parameters: vec![
            AnimParam {
                name: "x".into(),
                default: ParamValue::Float(0.0),
            },
            AnimParam {
                name: "y".into(),
                default: ParamValue::Float(0.0),
            },
        ],
        default_state: "Idle".into(),
        ..default()
    }
}

#[test]
fn controller_assets_round_trip_and_drive_animators() {
    let mut p = project();
    let registry = p.w().resource::<AppTypeRegistry>().clone();
    let text = controller_to_ron(&machine(), &registry.read()).unwrap();
    let back = controller_from_ron(&text, &registry.read()).unwrap();
    assert!(back.same_machine(&machine()));
    assert!(controller_from_ron("(states: 5)", &registry.read()).is_err());

    // Two objects share one controller asset.
    let id =
        becy_editor::animation::create_controller_asset(p.w(), "anim", "Hero", &machine()).unwrap();
    let a = becy_editor::create::empty_object(p.w(), "A", None);
    let b = becy_editor::create::empty_object(p.w(), "B", None);
    for e in [a, b] {
        p.w().entity_mut(e).insert(Animator {
            controller: Some(id),
            ..default()
        });
    }
    p.until("the controller", |w| {
        [a, b]
            .iter()
            .all(|e| w.get::<Animator>(*e).is_some_and(|an| an.states.len() == 2))
    });
    let an = p.w().get::<Animator>(a).unwrap();
    assert_eq!(an.controller, Some(id), "the reference is kept");
    assert_eq!(an.default_state, "Idle");
}

// ================================================================ UI

#[test]
fn rich_text_parses_nested_tags() {
    use becy_runtime::ui_extras::parse_rich;
    let s = parse_rich("Hi [color=#ff0000]red [size=30]big[/size][/color] end [bogus]");
    let texts: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(texts, ["Hi ", "red ", "big", " end [bogus]"]);
    assert_eq!(s[0].color, None);
    assert_eq!(s[1].color, Some(Color::srgb(1.0, 0.0, 0.0)));
    assert_eq!(
        (s[2].color, s[2].size),
        (Some(Color::srgb(1.0, 0.0, 0.0)), Some(30.0))
    );
    assert_eq!(
        parse_rich("a [/color] b").len(),
        1,
        "stray closing tags stay text"
    );
}

#[test]
fn keyboard_navigation_picks_the_nearest_widget_in_a_direction() {
    use becy_runtime::ui_extras::nav_pick;
    let mut w = World::new();
    let (up, right, far_right, diag) = (
        w.spawn_empty().id(),
        w.spawn_empty().id(),
        w.spawn_empty().id(),
        w.spawn_empty().id(),
    );
    let c = [
        (up, Vec2::new(0.0, -50.0)),
        (right, Vec2::new(100.0, 0.0)),
        (far_right, Vec2::new(300.0, 0.0)),
        (diag, Vec2::new(80.0, 90.0)),
    ];
    assert_eq!(nav_pick(Vec2::ZERO, Vec2::X, &c), Some(right));
    assert_eq!(nav_pick(Vec2::ZERO, Vec2::NEG_Y, &c), Some(up));
    assert_eq!(nav_pick(Vec2::ZERO, Vec2::NEG_X, &c), None);
}

#[test]
fn ui_bindings_read_and_write_fields() {
    use becy_runtime::ui::{UiProgressBar, UiSlider, UiText};
    use becy_runtime::ui_extras::{UiBinding, UiBindingState, apply_bindings};
    let mut app = runtime_app();
    let w = app.world_mut();
    let source = w
        .spawn(PhysicsMaterial {
            friction: 0.75,
            ..default()
        })
        .id();
    let id = EditorId::default();
    w.entity_mut(source).insert(id);
    app.update();
    let w = app.world_mut();
    assert_eq!(
        w.resource::<becy_runtime::EntityIndex>().get(id),
        Some(source)
    );
    let bind = |field: &str, two_way: bool| UiBinding {
        source: becy_runtime::ObjectRef(Some(id)),
        component: "PhysicsMaterial".into(),
        field: field.into(),
        format: "F {}".into(),
        decimals: 2,
        two_way,
        ..default()
    };
    let text = w.spawn((UiText::default(), bind("friction", false))).id();
    let bar = w
        .spawn((
            UiProgressBar::default(),
            UiBinding {
                max_field: "density".into(),
                ..bind("friction", false)
            },
        ))
        .id();
    let slider = w
        .spawn((
            UiSlider {
                max: 2.0,
                ..default()
            },
            bind("friction", true),
        ))
        .id();
    let broken = w.spawn((UiText::default(), bind("nope", false))).id();
    apply_bindings(w);
    assert_eq!(w.get::<UiText>(text).unwrap().text, "F 0.75");
    assert!((w.get::<UiProgressBar>(bar).unwrap().value - 0.75).abs() < 1e-6);
    assert_eq!(w.get::<UiSlider>(slider).unwrap().value, 0.75);
    assert!(
        w.get::<UiBindingState>(broken).unwrap().error.is_some(),
        "errors are shown, not hidden"
    );
    // The player drags the slider: the value goes back to the source.
    w.get_mut::<UiSlider>(slider).unwrap().value = 1.5;
    apply_bindings(w);
    assert_eq!(w.get::<PhysicsMaterial>(source).unwrap().friction, 1.5);
    apply_bindings(w);
    assert_eq!(w.get::<UiText>(text).unwrap().text, "F 1.50");
    // A source change moves the slider (not written back as a user edit).
    w.get_mut::<PhysicsMaterial>(source).unwrap().friction = 0.25;
    apply_bindings(w);
    assert_eq!(w.get::<UiSlider>(slider).unwrap().value, 0.25);
    assert_eq!(w.get::<PhysicsMaterial>(source).unwrap().friction, 0.25);
}

// ================================================================ particles

#[test]
fn particle_noise_and_flipbooks() {
    use becy_runtime::vfx::{Flipbook, flipbook_uv, noise_force};
    let a = noise_force(Vec3::ZERO, 0.0, 1.0);
    let b = noise_force(Vec3::new(3.0, 1.0, 2.0), 0.0, 1.0);
    assert_ne!(a, b, "varies in space");
    assert_ne!(a, noise_force(Vec3::ZERO, 1.0, 1.0), "and in time");
    assert!(a.length() < 3.0 && b.length() < 3.0, "bounded");
    let f = Flipbook {
        columns: 4,
        rows: 2,
        cycles: 1.0,
    };
    assert_eq!(flipbook_uv(&f, 0.0), (Vec2::ZERO, Vec2::new(0.25, 0.5)));
    assert_eq!(
        flipbook_uv(&f, 0.5),
        (Vec2::new(0.0, 0.5), Vec2::new(0.25, 1.0)),
        "frame 4 starts row 2"
    );
    assert_eq!(
        flipbook_uv(&f, 1.0).0,
        Vec2::new(0.75, 0.5),
        "last frame at the end of life"
    );
}

// ================================================================ navigation

fn floor(x0: f32, x1: f32, z0: f32, z1: f32) -> [[Vec3; 3]; 2] {
    let (a, b, c, d) = (
        Vec3::new(x0, 0.0, z0),
        Vec3::new(x1, 0.0, z0),
        Vec3::new(x1, 0.0, z1),
        Vec3::new(x0, 0.0, z1),
    );
    [[a, c, b], [a, d, c]]
}

fn path_len(p: &[Vec3]) -> f32 {
    p.windows(2).map(|w| w[0].distance(w[1])).sum()
}

#[test]
fn nav_areas_steer_paths_and_block_cells() {
    let s = NavMeshSurface {
        size: Vec3::new(12.0, 4.0, 12.0),
        cell_size: 0.25,
        agent_radius: 0.0,
        ..default()
    };
    let tris = floor(-6.0, 6.0, -6.0, 6.0).to_vec();
    let plain = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: tris.clone(),
            areas: Vec::new(),
            links: Vec::new(),
        },
    );
    let (from, to) = (Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0));
    let straight = path_len(&plain.find_path(from, to).unwrap());
    assert!(straight < 8.5);
    // A costly swamp across the middle: the path goes around it.
    let swamp = NavArea {
        size: Vec3::new(3.0, 2.0, 6.0),
        cost: 50.0,
        blocked: false,
    };
    let m = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: tris.clone(),
            areas: vec![(GlobalTransform::IDENTITY, swamp)],
            links: Vec::new(),
        },
    );
    assert_eq!(m.cost(m.cell_of(Vec3::ZERO).unwrap()), 50.0);
    let around = m.find_path(from, to).unwrap();
    assert!(path_len(&around) > straight + 1.0, "detour: {around:?}");
    // A no-go zone isn't walkable at all.
    let wall = NavArea {
        size: Vec3::new(1.0, 2.0, 1.0),
        cost: 1.0,
        blocked: true,
    };
    let m = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: tris,
            areas: vec![(GlobalTransform::IDENTITY, wall)],
            links: Vec::new(),
        },
    );
    assert!(!m.walkable(m.cell_of(Vec3::ZERO).unwrap()));
}

#[test]
fn nav_links_connect_separate_floors() {
    let s = NavMeshSurface {
        size: Vec3::new(20.0, 4.0, 6.0),
        cell_size: 0.25,
        agent_radius: 0.0,
        ..default()
    };
    let mut tris = floor(-10.0, -2.0, -3.0, 3.0).to_vec();
    tris.extend(floor(2.0, 10.0, -3.0, 3.0));
    let (from, to) = (Vec3::new(-6.0, 0.0, 0.0), Vec3::new(6.0, 0.0, 0.0));
    let gap = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: tris.clone(),
            areas: Vec::new(),
            links: Vec::new(),
        },
    );
    assert!(gap.find_path(from, to).is_none(), "a gap without a link");
    let link = (
        Vec3::new(-2.5, 0.0, 0.0),
        Vec3::new(2.5, 0.0, 0.0),
        false,
        1.0,
    );
    let linked = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: tris.clone(),
            areas: Vec::new(),
            links: vec![link],
        },
    );
    let path = linked.find_path(from, to).expect("jumps the gap");
    assert!(path.iter().any(|p| p.x < -2.0) && path.iter().any(|p| p.x > 2.0));
    assert!(linked.find_path(to, from).is_none(), "one-way link");
}

#[test]
fn nav_obstacles_block_cells_dynamically() {
    let s = NavMeshSurface {
        size: Vec3::new(12.0, 4.0, 12.0),
        cell_size: 0.25,
        agent_radius: 0.0,
        ..default()
    };
    let mut m = bake(
        &s,
        Vec3::ZERO,
        &BakeInput {
            triangles: floor(-6.0, 6.0, -6.0, 6.0).to_vec(),
            areas: Vec::new(),
            links: Vec::new(),
        },
    );
    let (from, to) = (Vec3::new(-4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0));
    let straight = path_len(&m.find_path(from, to).unwrap());
    let crate_box = (
        GlobalTransform::from_translation(Vec3::new(0.0, 0.5, 0.0)),
        Vec3::new(1.0, 0.5, 3.0),
    );
    assert!(m.apply_obstacles(&[crate_box]));
    assert!(!m.apply_obstacles(&[crate_box]), "unchanged");
    assert!(m.blocked.iter().filter(|b| **b).count() > 20);
    assert!(
        path_len(&m.find_path(from, to).unwrap()) > straight + 0.5,
        "goes around the obstacle"
    );
    assert!(m.apply_obstacles(&[]), "moved away: cleared");
    assert!((path_len(&m.find_path(from, to).unwrap()) - straight).abs() < 1e-3);
}

// ================================================================ editor tooling

#[test]
fn test_results_are_parsed_per_test() {
    use becy_editor::rust::cargo::{TestStatus, parse_test_output};
    let lines: Vec<String> = [
        "running 3 tests",
        "test physics::falls ... ok",
        "test physics::bounces ... FAILED",
        "test slow ... ignored, takes minutes",
        "",
        "failures:",
        "",
        "---- physics::bounces stdout ----",
        "",
        "thread 'physics::bounces' panicked at src/physics.rs:42:9:",
        "assertion failed: y > 0.0",
        "",
        "failures:",
        "    physics::bounces",
        "",
        "test result: FAILED. 1 passed; 1 failed; 1 ignored",
    ]
    .map(String::from)
    .to_vec();
    let ws = std::path::Path::new("/ws");
    let t = parse_test_output(&lines, ws);
    assert_eq!(t.len(), 3);
    assert_eq!(
        (t[0].status, t[1].status, t[2].status),
        (TestStatus::Passed, TestStatus::Failed, TestStatus::Ignored)
    );
    assert_eq!(t[1].location, Some((ws.join("src/physics.rs"), 42)));
    assert!(t[1].output.contains("assertion failed"));
    assert!(t[0].output.is_empty());
}

#[test]
fn module_paths_of_source_files() {
    use becy_editor::rust::module_of;
    let src = std::path::Path::new("/c/src");
    assert_eq!(module_of(src, &src.join("lib.rs")), "");
    assert_eq!(module_of(src, &src.join("a/mod.rs")), "a");
    assert_eq!(module_of(src, &src.join("a/b.rs")), "a::b");
}

#[test]
fn bookmarks_are_per_scene() {
    use becy_editor::assets::EditorPrefs;
    use becy_editor::viewport::ViewBookmark;
    let mut prefs = EditorPrefs::default();
    let b = ViewBookmark {
        focus: [1.0, 2.0, 3.0],
        distance: 5.0,
        yaw: 0.3,
        pitch: -0.2,
        ortho: false,
    };
    prefs.set_bookmark("scenes/a.scn.ron", 2, b);
    assert_eq!(prefs.bookmark("scenes/a.scn.ron", 2), Some(b));
    assert_eq!(
        prefs.bookmark("scenes/b.scn.ron", 2),
        None,
        "another scene has its own"
    );
    assert_eq!(prefs.bookmark("scenes/a.scn.ron", 3), None);
}

#[test]
fn camera_preview_and_letterbox_follow_the_game_aspect() {
    use becy_editor::camera_preview::preview_size;
    use becy_editor::viewport::letterbox;
    assert_eq!(preview_size(UVec2::new(1920, 1080)), UVec2::new(480, 270));
    assert_eq!(preview_size(UVec2::new(1080, 1920)).y, 853);
    let vp = bevy::camera::Viewport {
        physical_position: UVec2::new(10, 20),
        physical_size: UVec2::new(1000, 400),
        ..default()
    };
    let lb = letterbox(&vp, 16.0 / 9.0);
    assert_eq!(lb.physical_size, UVec2::new(711, 400), "pillarboxed");
    assert_eq!(lb.physical_position, UVec2::new(10 + 144, 20));
    let tall = letterbox(
        &bevy::camera::Viewport {
            physical_size: UVec2::new(400, 1000),
            ..default()
        },
        1.0,
    );
    assert_eq!(
        (tall.physical_size, tall.physical_position),
        (UVec2::new(400, 400), UVec2::new(0, 300))
    );
}

#[test]
fn shortcut_profiles_live_in_the_user_config_folder() {
    use becy_editor::keymap::Keymap;
    use becy_editor::ux::*;
    let dir = temp_root();
    // SAFETY: only this test reads BECY_CONFIG_DIR.
    unsafe { std::env::set_var("BECY_CONFIG_DIR", &dir) };
    assert_eq!(user_config_dir(), Some(dir.clone()));
    assert!(keymap_profiles().is_empty());
    save_keymap_profile("Laptop / Mine", &Keymap::default()).unwrap();
    assert_eq!(
        keymap_profiles(),
        vec!["Laptop  Mine".to_string()],
        "unsafe characters dropped"
    );
    let tools = [
        "Select",
        "Move",
        "Rotate",
        "Scale",
        "Universal",
        "Pan",
        "Orbit",
        "Measure",
        "Collider",
    ];
    let (km, problems) = load_keymap_profile("Laptop  Mine", &tools).unwrap();
    assert_eq!(km.to_saved(), Keymap::default().to_saved());
    assert!(problems.is_empty(), "{problems:?}");
    set_machine_default_profile(Some("Laptop  Mine")).unwrap();
    assert_eq!(machine_default_profile().as_deref(), Some("Laptop  Mine"));
    set_machine_default_profile(None).unwrap();
    assert_eq!(machine_default_profile(), None);
    delete_keymap_profile("Laptop  Mine");
    assert!(keymap_profiles().is_empty());
    assert!(save_keymap_profile("  ", &Keymap::default()).is_err());
    unsafe { std::env::remove_var("BECY_CONFIG_DIR") };
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn plugin_installs_generate_registration() {
    use becy_editor::plugin_installer::*;
    let installed = InstalledPlugins {
        plugins: vec![
            PluginSource::Registry {
                name: "becy-terrain-tools".into(),
                version: "0.3".into(),
            },
            PluginSource::Git {
                name: "my_tool".into(),
                url: "https://example.com/t.git".into(),
            },
        ],
    };
    let src = registration_source(&installed);
    assert!(src.contains("app.add_editor_plugin(becy_terrain_tools::becy_plugin());"));
    assert!(src.contains("app.add_editor_plugin(my_tool::becy_plugin());"));
    assert_eq!(
        installed.plugins[0].cargo_add_args("game_editor"),
        ["add", "-p", "game_editor", "becy-terrain-tools@0.3"]
    );
    assert_eq!(
        installed.plugins[1].cargo_add_args("game_editor")[3..],
        ["my_tool", "--git", "https://example.com/t.git"]
    );
    // The generated file in this repo is the empty registration.
    let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    // The public editor-only source has no project editor crate. When one is
    // present, keep its generated registration file in sync.
    let current_path = ws.join("game_editor/src/installed_plugins.rs");
    if !current_path.exists() {
        return;
    }
    let current = std::fs::read_to_string(current_path).unwrap();
    assert_eq!(
        current,
        registration_source(&load(ws.parent().unwrap(), "game_editor"))
    );
}

#[test]
fn model_import_settings_write_a_bevy_meta() {
    use becy_editor::assets::model_settings::*;
    let s = ModelSettings {
        cameras: false,
        lights: true,
        animations: false,
        nearest_filtering: true,
    };
    let mut map = Default::default();
    s.write_map(&mut map);
    assert_eq!(ModelSettings::from_map(&map), s);
    let meta = String::from_utf8(bevy_meta_bytes(&s)).unwrap();
    assert!(
        meta.contains("load_cameras: false") && meta.contains("load_lights: true"),
        "{meta}"
    );
    assert!(meta.contains("GltfLoader"));
}

#[test]
fn material_transmission_and_parallax_map_to_standard_material() {
    let d = becy_runtime::MaterialDesc {
        specular_transmission: 0.9,
        thickness: 0.5,
        ior: 1.33,
        anisotropy_strength: 0.7,
        ..default()
    };
    let m = d.build(|_, _| None);
    assert_eq!(
        (
            m.specular_transmission,
            m.thickness,
            m.ior,
            m.anisotropy_strength
        ),
        (0.9, 0.5, 1.33, 0.7)
    );
    let text = d.to_ron().unwrap();
    assert_eq!(becy_runtime::MaterialDesc::from_ron(&text).unwrap(), d);
    assert!(
        becy_runtime::MaterialDesc::from_ron(
            "(base_color: Srgba((red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0)))"
        )
        .is_ok(),
        "older files still load"
    );
}

// ================================================================ packaging

#[test]
fn macos_packages_are_app_bundles() {
    use becy_editor::packaging::*;
    use becy_runtime::project::BuildTarget;
    let mut s = ProjectSettings::default();
    s.project.name = "Space: Game".into();
    s.project.company = "Acme Co".into();
    s.project.version = "1.2.0".into();
    let dir = std::path::Path::new("/out/pkg");
    let (exe, res) = package_layout(dir, &s, BuildTarget::MacOsArm64);
    assert_eq!(exe, dir.join("Space Game.app/Contents/MacOS"));
    assert_eq!(res, dir.join("Space Game.app/Contents/Resources"));
    assert_eq!(
        package_layout(dir, &s, BuildTarget::WindowsX64),
        (dir.to_path_buf(), dir.to_path_buf())
    );
    s.build.macos_app_bundle = false;
    assert_eq!(package_layout(dir, &s, BuildTarget::MacOsArm64).0, dir);
    let plist = info_plist(&s, "player");
    assert!(plist.contains("<key>CFBundleExecutable</key><string>player</string>"));
    assert!(
        plist.contains("<string>com.acme-co.space--game</string>"),
        "{plist}"
    );
    assert!(plist.contains("<string>1.2.0</string>"));
}

#[cfg(target_os = "macos")]
#[test]
fn ad_hoc_signing_and_archiving() {
    use becy_editor::packaging::*;
    use becy_runtime::project::BuildTarget;
    let root = temp_root();
    let mut s = ProjectSettings::default();
    s.project.name = "Signed".into();
    let pkg = root.join("pkg");
    let (exe_dir, _) = package_layout(&pkg, &s, BuildTarget::MacOsArm64);
    std::fs::create_dir_all(&exe_dir).unwrap();
    std::fs::write(
        exe_dir.parent().unwrap().join("Info.plist"),
        info_plist(&s, BuildTarget::MacOsArm64.executable(false)),
    )
    .unwrap();
    std::fs::copy(
        "/bin/echo",
        exe_dir.join(BuildTarget::MacOsArm64.executable(false)),
    )
    .unwrap();
    let r = sign_package(&pkg, &s, BuildTarget::MacOsArm64).unwrap();
    assert!(r.contains("ad-hoc"), "{r}");
    let check = std::process::Command::new("codesign")
        .args(["--verify", "--deep"])
        .arg(pkg.join("Signed.app"))
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let zip = archive_package(&pkg).unwrap();
    assert!(zip.exists() && std::fs::metadata(&zip).unwrap().len() > 100);
    let _ = std::fs::remove_dir_all(root);
}

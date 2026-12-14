//! Milestone K: particle systems (emission, simulation, rendering, preview).

use becy_editor::EditorCorePlugin;
use becy_editor::create::{self, CreateItem, CreateRegistry};
use becy_editor::multiscene;
use becy_editor::ops;
use becy_editor::state::*;
use becy_editor::vfx_edit;
use becy_runtime::AssetUuid;
use becy_runtime::prelude::*;
use becy_runtime::vfx::{
    ParticleMeshes, ParticleState, Range, build_mesh, color_at, size_at, step,
};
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
    fn alive(&mut self, e: Entity) -> usize {
        self.w()
            .get::<ParticleState>(e)
            .map(|s| s.alive())
            .unwrap_or(0)
    }
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_k_{}", AssetUuid::new_v4().short()));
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
    )));
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

fn simple(rate: f32) -> ParticleEmitter {
    ParticleEmitter {
        rate,
        seed: 42,
        lifetime: Range::fixed(10.0),
        speed: Range::fixed(1.0),
        shape: EmitShape::Point,
        ..default()
    }
}

/// Run `secs` of simulation in fixed steps.
fn run(e: &ParticleEmitter, st: &mut ParticleState, secs: f32) {
    let gt = GlobalTransform::default();
    let n = (secs * 60.0).round() as usize;
    for _ in 0..n {
        step(e, st, &gt, 1.0 / 60.0);
    }
}

#[test]
fn emission_rate_bursts_lifetime_and_cap() {
    let e = simple(10.0);
    let mut st = ParticleState::new(e.seed);
    run(&e, &mut st, 1.0);
    assert!(
        (9..=11).contains(&st.alive()),
        "10/s for 1 s: {}",
        st.alive()
    );

    let short = ParticleEmitter {
        lifetime: Range::fixed(0.5),
        ..simple(10.0)
    };
    let mut st = ParticleState::new(1);
    run(&short, &mut st, 3.0);
    assert!(
        (4..=6).contains(&st.alive()),
        "steady state = rate × lifetime: {}",
        st.alive()
    );

    let capped = ParticleEmitter {
        max_particles: 7,
        ..simple(100.0)
    };
    let mut st = ParticleState::new(1);
    run(&capped, &mut st, 1.0);
    assert_eq!(st.alive(), 7, "max particles");

    // Bursts fire once per cycle; a non-looping system stops emitting.
    let burst = ParticleEmitter {
        rate: 0.0,
        duration: 1.0,
        bursts: vec![Burst {
            time: 0.5,
            count: 20,
        }],
        ..simple(0.0)
    };
    let mut st = ParticleState::new(1);
    run(&burst, &mut st, 0.4);
    assert_eq!(st.alive(), 0);
    run(&burst, &mut st, 0.2);
    assert_eq!(st.alive(), 20, "burst at 0.5 s");
    run(&burst, &mut st, 1.0);
    assert_eq!(st.alive(), 40, "again in the next cycle (looping)");
    let once = ParticleEmitter {
        looping: false,
        ..burst
    };
    let mut st = ParticleState::new(1);
    run(&once, &mut st, 3.0);
    assert_eq!(st.alive(), 20);
    assert!(!st.emitting, "non-looping: done after one cycle");
}

#[test]
fn forces_are_deterministic() {
    let falling = ParticleEmitter {
        gravity: 1.0,
        ..simple(0.0)
    };
    let mut st = ParticleState::new(3);
    let burst = ParticleEmitter {
        bursts: vec![Burst {
            time: 0.0,
            count: 1,
        }],
        speed: Range::fixed(0.0),
        ..falling.clone()
    };
    run(&burst, &mut st, 1.0);
    let p = &st.particles[0];
    assert!(
        (p.velocity.y + 9.81).abs() < 0.2,
        "gravity: {:?}",
        p.velocity
    );
    assert!(
        (p.position.y + 4.9).abs() < 0.3,
        "fell ~½gt²: {:?}",
        p.position
    );

    let a = ParticleEmitter {
        shape: EmitShape::Cone {
            angle_degrees: 30.0,
            radius: 0.5,
        },
        ..simple(50.0)
    };
    let (mut s1, mut s2) = (ParticleState::new(9), ParticleState::new(9));
    run(&a, &mut s1, 1.0);
    run(&a, &mut s2, 1.0);
    let pos = |s: &ParticleState| s.particles.iter().map(|p| p.position).collect::<Vec<_>>();
    assert_eq!(pos(&s1), pos(&s2), "same seed → same particles");
    assert!(
        s1.particles.iter().all(|p| p.velocity.y > 0.0),
        "cone emits upwards"
    );
}

#[test]
fn gradients() {
    let keys = vec![
        ColorKey {
            t: 0.0,
            color: Color::BLACK,
        },
        ColorKey {
            t: 1.0,
            color: Color::WHITE,
        },
    ];
    let mid = color_at(&keys, 0.5);
    assert!((mid.red - 0.5).abs() < 1e-4);
    assert_eq!(color_at(&[], 0.3), LinearRgba::WHITE);
    let sizes = vec![SizeKey { t: 1.0, size: 3.0 }, SizeKey { t: 0.0, size: 1.0 }];
    assert_eq!(size_at(&sizes, 0.5), 2.0, "unsorted keys are fine");
    assert_eq!(size_at(&sizes, 2.0), 3.0);
}

#[test]
fn billboards_and_trails_build_meshes() {
    let e = ParticleEmitter {
        bursts: vec![Burst {
            time: 0.0,
            count: 5,
        }],
        ..simple(0.0)
    };
    let mut st = ParticleState::new(1);
    run(&e, &mut st, 0.1);
    let mut mesh = Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        Default::default(),
    );
    let cam =
        GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y));
    build_mesh(&e, &st, &GlobalTransform::default(), Some(&cam), &mut mesh);
    assert_eq!(mesh.count_vertices(), 20, "4 vertices per billboard");
    assert_eq!(mesh.indices().unwrap().len(), 30);
    assert!(
        mesh.attribute(Mesh::ATTRIBUTE_COLOR).is_some(),
        "vertex colours carry colour over life"
    );

    let trail = ParticleEmitter {
        render: ParticleRender::Trail {
            length_seconds: 0.5,
        },
        ..e
    };
    let mut st = ParticleState::new(1);
    run(&trail, &mut st, 0.3);
    build_mesh(
        &trail,
        &st,
        &GlobalTransform::default(),
        Some(&cam),
        &mut mesh,
    );
    let pts = st.particles[0].trail.len();
    assert!(pts > 5, "trail history: {pts}");
    assert_eq!(
        mesh.count_vertices(),
        5 * pts * 2,
        "a two-vertex ribbon segment per trail point"
    );
}

#[test]
fn systems_run_in_play_preview_when_selected_and_are_never_saved() {
    let mut p = project();
    let e = becy_editor::create::empty_object(p.w(), "Fire", None);
    p.w().entity_mut(e).insert(ParticleEmitter {
        seed: 5,
        ..vfx_edit::fire()
    });
    p.frames(10);
    assert_eq!(p.alive(e), 0, "nothing simulates while editing");
    assert!(
        p.w()
            .get::<ParticleMeshes>(e)
            .and_then(|m| m.entity())
            .is_some(),
        "render entity created"
    );

    // Selecting previews it on real time (Edit mode).
    let id = *p.w().get::<EditorId>(e).unwrap();
    p.w().resource_mut::<Selection>().set(id);
    p.frames(2);
    std::thread::sleep(Duration::from_millis(120));
    p.frames(2);
    assert!(p.alive(e) > 0, "selected system previews");
    p.w().resource_mut::<Selection>().clear();
    p.frames(2);
    assert_eq!(p.alive(e), 0, "deselecting clears the preview");

    // Not saved.
    let snap = becy_runtime::snapshot_scene(p.w());
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let text = snap.serialize(&reg.read()).unwrap();
    assert!(text.contains("ParticleEmitter"));
    assert_eq!(
        p.w()
            .query_filtered::<(), (With<becy_runtime::vfx::ParticleMesh>, With<SceneObject>)>()
            .iter(p.w())
            .count(),
        0,
        "render entity isn't a scene object"
    );

    ops::play(p.w());
    p.frames(60);
    let e = find_by_id(p.w(), id).unwrap();
    let n = p.alive(e);
    assert!(
        (40..=70).contains(&n),
        "fire at 60/s with ~0.85 s lifetime: {n}"
    );
    ops::stop(p.w());
    p.frames(2);
    let e = find_by_id(p.w(), id).unwrap();
    assert_eq!(p.alive(e), 0, "Stop restores a fresh system");
    assert_eq!(
        p.w()
            .query::<&becy_runtime::vfx::ParticleMesh>()
            .iter(p.w())
            .count(),
        1,
        "one render entity (old one despawned with its emitter)"
    );
}

#[test]
fn presets_and_restart() {
    let mut p = project();
    let entries = p.w().resource::<CreateRegistry>().entries.clone();
    for (name, _, _) in vfx_edit::PRESETS {
        let i = entries
            .iter()
            .position(|e| e.path == format!("Effects/{name}"))
            .unwrap();
        create::perform(p.w(), CreateItem::Entry(i), None).unwrap();
    }
    p.frames(1);
    assert_eq!(
        p.w().query::<&ParticleEmitter>().iter(p.w()).count(),
        vfx_edit::PRESETS.len()
    );
    // Every preset produces particles within a second of simulation.
    for (name, _, make) in vfx_edit::PRESETS {
        let em = make();
        let mut st = ParticleState::new(1);
        run(&em, &mut st, 0.5);
        assert!(st.alive() > 0, "{name} emits");
    }
    let e = p
        .w()
        .query_filtered::<Entity, With<ParticleEmitter>>()
        .iter(p.w())
        .next()
        .unwrap();
    p.w().get_mut::<ParticleState>(e).map(|mut s| s.time = 3.0);
    vfx_edit::restart(p.w(), e);
    assert_eq!(p.w().get::<ParticleState>(e).unwrap().time, 0.0);
}

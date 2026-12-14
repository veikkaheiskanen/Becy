//! Milestone H: animation clips, the animator state machine, events and the
//! editor's clip workflow.

use becy_editor::EditorCorePlugin;
use becy_editor::multiscene;
use becy_editor::ops::{self, Preset, spawn_preset_raw};
use becy_editor::state::*;
use becy_runtime::animation::{
    AnimParam, AnimState, AnimationEventFired, Animator, AnimatorState, BlendPoint, ClipDesc,
    ClipEvent, ClipRef, Condition, Interpolation, KeyValue, Keyframe, Motion, ParamValue, Test,
    Track, Transition,
};
use becy_runtime::prelude::*;
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use std::path::PathBuf;
use std::time::Duration;

pub struct Project {
    pub app: App,
    pub root: PathBuf,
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
    fn tf(&mut self, id: EditorId) -> Transform {
        let e = find_by_id(self.w(), id).unwrap();
        *self.w().get::<Transform>(e).unwrap()
    }
    /// Write a clip file and register it in the manifest.
    fn clip(&mut self, name: &str, desc: &ClipDesc) -> AssetUuid {
        let rel = format!("animations/{name}.anim.ron");
        let abs = self.root.join("assets").join(&rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(&abs, desc.to_ron().unwrap()).unwrap();
        let id = AssetUuid::new_v4();
        self.w()
            .resource_mut::<AssetManifest>()
            .paths
            .insert(id, rel);
        id
    }
    /// Run until `f` holds (assets load asynchronously).
    fn until(&mut self, what: &str, mut f: impl FnMut(&mut World) -> bool) {
        for _ in 0..300 {
            if f(self.w()) {
                return;
            }
            self.app.update();
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("timed out waiting for: {what}");
    }
}

#[derive(Resource, Default)]
struct Fired(Vec<String>);

fn record(mut r: MessageReader<AnimationEventFired>, mut out: ResMut<Fired>) {
    out.0.extend(r.read().map(|e| e.name.clone()));
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_h_{}", AssetUuid::new_v4().short()));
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
    .init_resource::<Fired>()
    .add_systems(Update, record);
    app.insert_resource(becy_editor::assets::pipeline::AssetPipeline::new(&root))
        .insert_resource(becy_editor::assets::db::AssetDatabase::new(
            root.join("assets"),
        ));
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

const TRANSFORM: &str = "bevy_transform::components::transform::Transform";

fn key(time: f32, value: KeyValue) -> Keyframe {
    Keyframe {
        time,
        value,
        interpolation: Interpolation::Linear,
    }
}

/// Moves the root along X 0→4 over 2 s, its child "Lamp" scales, colour fades, an event at 1 s.
fn slide_clip() -> ClipDesc {
    ClipDesc {
        duration: 2.0,
        tracks: vec![
            Track {
                target: String::new(),
                component: TRANSFORM.into(),
                field: "translation".into(),
                keys: vec![
                    key(0.0, KeyValue::Vec3(Vec3::ZERO)),
                    key(2.0, KeyValue::Vec3(Vec3::new(4.0, 0.0, 0.0))),
                ],
            },
            Track {
                target: "Lamp".into(),
                component: TRANSFORM.into(),
                field: "scale".into(),
                keys: vec![
                    key(0.0, KeyValue::Vec3(Vec3::ONE)),
                    key(2.0, KeyValue::Vec3(Vec3::splat(3.0))),
                ],
            },
            Track {
                target: String::new(),
                component: "becy_runtime::SimpleMaterial".into(),
                field: "base_color".into(),
                keys: vec![
                    key(0.0, KeyValue::Color(Color::BLACK)),
                    key(2.0, KeyValue::Color(Color::WHITE)),
                ],
            },
        ],
        events: vec![ClipEvent {
            time: 1.0,
            name: "footstep".into(),
        }],
    }
}

#[test]
fn keyframe_sampling_and_interpolation() {
    let mut t = Track {
        keys: vec![
            key(0.0, KeyValue::F32(0.0)),
            key(1.0, KeyValue::F32(10.0)),
            key(2.0, KeyValue::F32(20.0)),
        ],
        ..default()
    };
    assert_eq!(
        t.sample(-1.0),
        Some(KeyValue::F32(0.0)),
        "clamped before the first key"
    );
    assert_eq!(t.sample(0.5), Some(KeyValue::F32(5.0)));
    assert_eq!(
        t.sample(9.0),
        Some(KeyValue::F32(20.0)),
        "clamped after the last key"
    );
    t.keys[0].interpolation = Interpolation::Step;
    assert_eq!(t.sample(0.9), Some(KeyValue::F32(0.0)), "step holds");
    t.keys[0].interpolation = Interpolation::Smooth;
    let KeyValue::F32(v) = t.sample(0.25).unwrap() else {
        panic!()
    };
    assert!(v < 2.5 && v > 0.0, "smooth eases in: {v}");

    let mut clip = ClipDesc::default();
    clip.set_key("", TRANSFORM, "translation", 0.5, KeyValue::Vec3(Vec3::X))
        .unwrap();
    clip.set_key(
        "",
        TRANSFORM,
        "translation",
        0.0,
        KeyValue::Vec3(Vec3::ZERO),
    )
    .unwrap();
    clip.set_key("", TRANSFORM, "translation", 0.5, KeyValue::Vec3(Vec3::Y))
        .unwrap();
    assert_eq!(clip.tracks.len(), 1);
    assert_eq!(
        clip.tracks[0]
            .keys
            .iter()
            .map(|k| k.time)
            .collect::<Vec<_>>(),
        vec![0.0, 0.5],
        "sorted, replaced in place"
    );
    assert!(
        clip.set_key("", TRANSFORM, "translation", 1.0, KeyValue::F32(1.0))
            .is_err(),
        "value type must match the track"
    );
    let text = clip.to_ron().unwrap();
    assert_eq!(ClipDesc::from_ron(&text).unwrap(), clip, "RON round trip");
}

#[test]
fn animator_plays_authored_clips_on_any_reflected_field() {
    let mut p = project();
    let clip = p.clip("slide", &slide_clip());
    let w = p.w();
    let cube = spawn_preset_raw(w, Preset::Cube, None);
    let lamp = spawn_preset_raw(w, Preset::Sphere, Some(cube));
    w.entity_mut(lamp).insert(Name::new("Lamp"));
    w.entity_mut(cube)
        .insert((Animator::single(clip), Transform::from_xyz(0.0, 1.0, 0.0)));
    let (cube_id, lamp_id) = (
        *w.get::<EditorId>(cube).unwrap(),
        *w.get::<EditorId>(lamp).unwrap(),
    );
    p.until("animator bound", |w| {
        w.query::<&AnimatorState>()
            .iter(w)
            .any(|s| s.player().is_some())
    });
    p.frames(30);
    assert_eq!(
        p.tf(cube_id).translation,
        Vec3::new(0.0, 1.0, 0.0),
        "nothing plays in Edit mode"
    );

    ops::play(p.w());
    p.frames(61); // ~1 s
    let t = p.tf(cube_id);
    assert!(
        (t.translation.x - 2.0).abs() < 0.15,
        "halfway along X: {}",
        t.translation
    );
    assert!(
        (p.tf(lamp_id).scale.x - 2.0).abs() < 0.15,
        "child track animates the child: {}",
        p.tf(lamp_id).scale
    );
    let e = find_by_id(p.w(), cube_id).unwrap();
    let c = p
        .w()
        .get::<SimpleMaterial>(e)
        .unwrap()
        .base_color
        .to_linear();
    assert!(
        c.red > 0.3 && c.red < 0.7,
        "colour track through reflection: {c:?}"
    );
    p.frames(10);
    assert_eq!(
        p.w().resource::<Fired>().0,
        vec!["footstep".to_string()],
        "clip event fired once"
    );

    // Engine playback state is never saved.
    let snap = becy_runtime::snapshot_scene(p.w());
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let text = snap.serialize(&reg.read()).unwrap();
    assert!(
        text.contains("Animator") && !text.contains("bevy_animation::"),
        "playback components leaked:\n{text}"
    );

    ops::stop(p.w());
    p.frames(2);
    assert_eq!(
        p.tf(cube_id).translation,
        Vec3::new(0.0, 1.0, 0.0),
        "Stop restores"
    );
}

fn idle_walk_jump(p: &mut Project) -> (AssetUuid, AssetUuid, AssetUuid) {
    let mk = |x: f32| ClipDesc {
        duration: 1.0,
        tracks: vec![Track {
            target: String::new(),
            component: TRANSFORM.into(),
            field: "translation".into(),
            keys: vec![
                key(0.0, KeyValue::Vec3(Vec3::new(x, 0.0, 0.0))),
                key(1.0, KeyValue::Vec3(Vec3::new(x, 0.0, 0.0))),
            ],
        }],
        events: vec![],
    };
    (
        p.clip("idle", &mk(0.0)),
        p.clip("walk", &mk(10.0)),
        p.clip("jump", &mk(-10.0)),
    )
}

#[test]
fn state_machine_transitions_fade_and_blend() {
    let mut p = project();
    let (idle, walk, jump) = idle_walk_jump(&mut p);
    let animator = Animator {
        controller: None,
        states: vec![
            AnimState {
                name: "Locomotion".into(),
                motion: Motion::Blend1D {
                    parameter: "speed".into(),
                    points: vec![
                        BlendPoint {
                            at: 0.0,
                            motion: ClipRef::to(idle),
                        },
                        BlendPoint {
                            at: 1.0,
                            motion: ClipRef::to(walk),
                        },
                    ],
                },
                ..default()
            },
            AnimState {
                name: "Jump".into(),
                motion: Motion::Clip(ClipRef::to(jump)),
                looping: false,
                ..default()
            },
        ],
        transitions: vec![
            Transition {
                from: "*".into(),
                to: "Jump".into(),
                duration: 0.5,
                conditions: vec![Condition {
                    parameter: "jump".into(),
                    test: Test::Triggered,
                }],
                ..default()
            },
            Transition {
                from: "Jump".into(),
                to: "Locomotion".into(),
                duration: 0.0,
                exit_time: Some(1.0),
                ..default()
            },
        ],
        parameters: vec![
            AnimParam {
                name: "speed".into(),
                default: ParamValue::Float(0.0),
            },
            AnimParam {
                name: "jump".into(),
                default: ParamValue::Trigger,
            },
        ],
        default_state: "Locomotion".into(),
        ..default()
    };
    let e = spawn_preset_raw(p.w(), Preset::Cube, None);
    p.w().entity_mut(e).insert(animator);
    let id = *p.w().get::<EditorId>(e).unwrap();
    p.until("bound", |w| {
        w.query::<&AnimatorState>()
            .iter(w)
            .any(|s| s.player().is_some())
    });
    ops::play(p.w());
    p.frames(5);
    assert!(p.tf(id).translation.x.abs() < 0.01, "speed 0 → idle");

    let set = |p: &mut Project, f: &dyn Fn(&mut AnimatorState)| {
        let e = find_by_id(p.w(), id).unwrap();
        f(&mut p.w().get_mut::<AnimatorState>(e).unwrap());
    };
    set(&mut p, &|s| s.set_float("speed", 0.5));
    p.frames(3);
    assert!(
        (p.tf(id).translation.x - 5.0).abs() < 0.1,
        "1D blend halfway idle→walk: {}",
        p.tf(id).translation.x
    );

    set(&mut p, &|s| s.trigger("jump"));
    p.frames(16); // ~0.25 s into a 0.5 s fade
    let x = p.tf(id).translation.x;
    assert!(x < 4.0 && x > -6.0, "cross-fading towards jump: {x}");
    let e = find_by_id(p.w(), id).unwrap();
    let (anim, st) = (
        p.w().get::<Animator>(e).unwrap().clone(),
        p.w().get::<AnimatorState>(e).unwrap(),
    );
    assert_eq!(st.current_name(&anim), Some("Jump"));
    assert!(!st.is_triggered("jump"), "the trigger was consumed");
    p.frames(20);
    assert!(
        (p.tf(id).translation.x + 10.0).abs() < 0.1,
        "fully in jump: {}",
        p.tf(id).translation.x
    );
    p.frames(50); // exit time 1.0 → back to locomotion (no fade)
    let e = find_by_id(p.w(), id).unwrap();
    let st = p.w().get::<AnimatorState>(e).unwrap();
    assert_eq!(
        st.current_name(&anim),
        Some("Locomotion"),
        "left Jump at its exit time"
    );
    p.frames(2);
    assert!(
        (p.tf(id).translation.x - 5.0).abs() < 0.1,
        "back to the blend: {}",
        p.tf(id).translation.x
    );
}

#[test]
fn animator_reports_missing_clips() {
    let mut p = project();
    let e = spawn_preset_raw(p.w(), Preset::Cube, None);
    p.w().entity_mut(e).insert(Animator {
        states: vec![AnimState {
            name: "Broken".into(),
            ..default()
        }],
        ..default()
    });
    p.frames(3);
    let st = p.w().get::<AnimatorState>(e).unwrap();
    assert!(
        st.problems
            .iter()
            .any(|m| m.contains("Broken") && m.contains("no clip")),
        "{:?}",
        st.problems
    );
}

// ---------------------------------------------------------------- editor workflow

use becy_editor::animation as anim;
use becy_editor::assets::animation as clips;
use becy_editor::history;

fn animated_pair(p: &mut Project) -> (Entity, Entity) {
    let w = p.w();
    let root = spawn_preset_raw(w, Preset::Cube, None);
    w.entity_mut(root)
        .insert((Name::new("Robot"), Transform::from_xyz(1.0, 2.0, 3.0)));
    let arm = spawn_preset_raw(w, Preset::Sphere, Some(root));
    w.entity_mut(arm).insert(Name::new("Arm"));
    p.frames(1);
    (root, arm)
}

#[test]
fn keying_creates_tracks_and_is_undoable() {
    let mut p = project();
    let (root, arm) = animated_pair(&mut p);
    let (_, clip) =
        clips::create_clip_asset(p.w(), "animations", "Wave", &ClipDesc::default()).unwrap();
    let w = p.w();
    assert_eq!(anim::path_of(w, root, arm).as_deref(), Some("Arm"));
    assert_eq!(anim::resolve_path(w, root, "Arm"), Some(arm));
    assert_eq!(
        anim::animated_root(w, arm),
        arm,
        "no Animator: the object itself"
    );
    w.entity_mut(root).insert(Animator::default());
    assert_eq!(
        anim::animated_root(w, arm),
        root,
        "nearest Animator ancestor"
    );

    let props = anim::animatable_properties(w, arm);
    assert!(
        props
            .iter()
            .any(|(c, f, _)| c == TRANSFORM && f == "translation")
    );
    assert!(props.iter().any(|(c, f, v)| c.ends_with("SimpleMaterial")
        && f == "base_color"
        && matches!(v, KeyValue::Color(_))));
    assert!(
        !props.iter().any(|(c, _, _)| c.contains("GlobalTransform")),
        "derived components aren't animatable"
    );

    anim::key_transform(w, clip, root, arm, 0.0).unwrap();
    w.entity_mut(arm)
        .get_mut::<Transform>()
        .unwrap()
        .translation = Vec3::new(0.0, 5.0, 0.0);
    anim::key_transform(w, clip, root, arm, 1.5).unwrap();
    anim::key_property(
        w,
        clip,
        root,
        arm,
        "becy_runtime::SimpleMaterial",
        "base_color",
        1.0,
    )
    .unwrap();
    let c = clips::clip(w, clip).unwrap();
    assert_eq!(c.tracks.len(), 4, "translation, rotation, scale + colour");
    assert_eq!(c.tracks[0].target, "Arm");
    assert_eq!(c.duration, 1.5, "clip grows to the last key");
    let on_disk = clips::read_clip(w, clip).unwrap();
    assert_eq!(on_disk, c, "written to the .anim.ron file");

    history::undo(w);
    assert_eq!(clips::clip(w, clip).unwrap().tracks.len(), 3);
    history::undo(w);
    assert_eq!(
        clips::clip(w, clip).unwrap().tracks[0].keys.len(),
        1,
        "one undo step per key action"
    );
    history::redo(w);
    assert_eq!(clips::read_clip(w, clip).unwrap().tracks[0].keys.len(), 2);

    // Continuous edits (gestures) merge into one step.
    let n = w.resource::<history::EditorHistory>().undo.len();
    let before = clips::clip(w, clip).unwrap();
    for i in 1..=5 {
        let mut after = before.clone();
        after.tracks[0].keys[1].time = 1.5 + i as f32 * 0.1;
        clips::edit_clip(w, clip, before.clone(), after, "Move key", true).unwrap();
    }
    history::commit_gesture(w);
    assert_eq!(
        w.resource::<history::EditorHistory>().undo.len(),
        n + 1,
        "a key drag is one undo step"
    );
    assert!((clips::clip(w, clip).unwrap().tracks[0].keys[1].time - 2.0).abs() < 1e-5);
}

#[test]
fn preview_poses_and_restores_exactly_and_never_saves_a_pose() {
    let mut p = project();
    let (root, arm) = animated_pair(&mut p);
    let mut desc = ClipDesc {
        duration: 2.0,
        ..default()
    };
    desc.set_key(
        "Arm",
        TRANSFORM,
        "translation",
        0.0,
        KeyValue::Vec3(Vec3::ZERO),
    )
    .unwrap();
    desc.set_key(
        "Arm",
        TRANSFORM,
        "translation",
        2.0,
        KeyValue::Vec3(Vec3::new(0.0, 10.0, 0.0)),
    )
    .unwrap();
    let (_, clip) = clips::create_clip_asset(p.w(), "animations", "Lift", &desc).unwrap();
    let w = p.w();
    let original = *w.get::<Transform>(arm).unwrap();
    let c = clips::clip(w, clip).unwrap();
    anim::apply_preview(w, root, &c, 1.0);
    assert_eq!(
        w.get::<Transform>(arm).unwrap().translation,
        Vec3::new(0.0, 5.0, 0.0),
        "posed at the playhead"
    );
    anim::apply_preview(w, root, &c, 2.0);
    assert!(w.resource::<anim::AnimationPreview>().is_active());

    // Saving ends the preview first: the file holds the authored value.
    multiscene::save_all(w).unwrap();
    assert_eq!(
        *w.get::<Transform>(arm).unwrap(),
        original,
        "restored exactly"
    );
    assert!(!w.resource::<anim::AnimationPreview>().is_active());
    let text = std::fs::read_to_string(w.resource::<EditorDocument>().scene_path.clone()).unwrap();
    assert!(
        !text.contains("10.0"),
        "no previewed pose in the saved scene"
    );

    // Play ends it too.
    anim::apply_preview(w, root, &c, 2.0);
    ops::play(w);
    assert_eq!(*w.get::<Transform>(arm).unwrap(), original);
    ops::stop(w);
}

#[test]
fn state_machine_editing_helpers() {
    let mut a = Animator {
        states: vec![
            AnimState {
                name: "Idle".into(),
                ..default()
            },
            AnimState {
                name: "Run".into(),
                ..default()
            },
        ],
        transitions: vec![
            Transition {
                from: "Idle".into(),
                to: "Run".into(),
                ..default()
            },
            Transition {
                from: "Run".into(),
                to: "Idle".into(),
                ..default()
            },
        ],
        default_state: "Idle".into(),
        ..default()
    };
    anim::rename_state(&mut a, 0, "Rest");
    assert_eq!(a.default_state, "Rest");
    assert_eq!(
        (a.transitions[0].from.as_str(), a.transitions[1].to.as_str()),
        ("Rest", "Rest"),
        "references follow the rename"
    );
    anim::delete_state(&mut a, 1);
    assert!(
        a.transitions.is_empty(),
        "transitions of a deleted state go with it"
    );
}

#[test]
fn clip_importer_and_panel_drawing() {
    let mut p = project();
    let (root, _arm) = animated_pair(&mut p);
    let (rel, clip) = clips::create_clip_asset(p.w(), "animations", "Spin", &slide_clip()).unwrap();
    let w = p.w();
    {
        let reg = becy_editor::assets::importers::ImporterRegistry::default();
        let mut db = w.resource_mut::<becy_editor::assets::db::AssetDatabase>();
        let s = becy_editor::assets::db::scan(&db.root.clone(), &db.hash_cache());
        db.apply_scan(s, &reg);
        let types = AppTypeRegistry::default();
        becy_editor::assets::pipeline::import_all_blocking(&mut db, &reg, &types.0, None);
        let rec = db
            .get(clip)
            .expect("clip registered with its sidecar id")
            .clone();
        assert_eq!(rec.kind, becy_editor::assets::AssetKind::Animation);
        assert_eq!(rec.path, rel);
        assert_eq!(rec.metadata.get("tracks").map(String::as_str), Some("3"));
        assert_eq!(rec.metadata.get("events").map(String::as_str), Some("1"));
    }
    w.entity_mut(root).insert(Animator {
        states: vec![
            AnimState {
                name: "Spin".into(),
                motion: Motion::Clip(ClipRef::to(clip)),
                ..default()
            },
            AnimState {
                name: "Other".into(),
                editor_position: Vec2::new(200.0, 0.0),
                ..default()
            },
        ],
        transitions: vec![Transition {
            from: "Spin".into(),
            to: "Other".into(),
            ..default()
        }],
        ..default()
    });
    let id = *w.get::<EditorId>(root).unwrap();
    w.resource_mut::<Selection>().set(id);
    anim::open_clip(w, clip);
    let ctx = bevy_egui::egui::Context::default();
    for mode in [anim::PanelMode::Timeline, anim::PanelMode::StateMachine] {
        w.resource_mut::<anim::AnimationEditor>().mode = mode;
        for _ in 0..2 {
            let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
                anim::panel_ui(w, ui)
            });
            out.textures_delta.clear();
        }
    }
}

#[test]
fn unrelated_spawns_dont_restart_animators() {
    let mut p = project();
    let clip = p.clip("slide", &slide_clip());
    let e = spawn_preset_raw(p.w(), Preset::Cube, None);
    p.w().entity_mut(e).insert(Animator::single(clip));
    let id = *p.w().get::<EditorId>(e).unwrap();
    p.until("bound", |w| {
        w.query::<&AnimatorState>()
            .iter(w)
            .any(|s| s.player().is_some())
    });
    ops::play(p.w());
    for i in 0..30 {
        // Like a game spawning named projectiles every frame.
        p.w()
            .spawn((Name::new(format!("Bullet {i}")), Transform::default()));
        p.frames(1);
    }
    let e = find_by_id(p.w(), id).unwrap();
    let t = p.w().get::<AnimatorState>(e).unwrap().state_time;
    assert!(t > 0.4, "the state kept running: {t}");
    assert!(
        p.tf(id).translation.x > 0.8,
        "and the clip advanced: {}",
        p.tf(id).translation
    );
}

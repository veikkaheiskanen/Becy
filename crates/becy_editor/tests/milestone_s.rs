//! Milestone S: the remaining limitations (rust-analyzer diagnostics, Web /
//! hot-patch toolchains, audio effects, plugin attribution, play in a game
//! window, animation record / bones / layers / root motion, prefab list and
//! reparent overrides, 2D physics, UI 2D view / reorder / rotate-scale /
//! canvas scale, GPU and soft particles, multi-level nav meshes, shader graph).

use becy_runtime::AssetUuid;
use bevy::prelude::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("becy_s_{tag}_{}", AssetUuid::new_v4().short()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

// ================================================================ rust-analyzer

#[test]
fn lsp_framing_and_publish_parsing() {
    use becy_editor::rust::analyzer_lsp::*;
    use becy_editor::rust::cargo::Severity;
    let msg = serde_json::json!({"jsonrpc": "2.0", "method": "x"});
    let bytes = frame(&msg);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.starts_with(&format!(
        "Content-Length: {}\r\n\r\n",
        msg.to_string().len()
    )));
    let mut r = std::io::BufReader::new(&bytes[..]);
    assert_eq!(read_message(&mut r), Some(msg));
    assert_eq!(read_message(&mut r), None);
    let p = std::path::Path::new("/tmp/My Game/src/lib.rs");
    assert_eq!(path_to_uri(p), "file:///tmp/My%20Game/src/lib.rs");
    assert_eq!(uri_to_path(&path_to_uri(p)).unwrap(), p);
    let params = serde_json::json!({"uri": path_to_uri(p), "diagnostics": [
        {"range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 9}}, "severity": 1, "code": "unresolved-module", "source": "rust-analyzer", "message": "unresolved module"},
        {"range": {"start": {"line": 5, "character": 0}, "end": {"line": 5, "character": 1}}, "severity": 4, "message": "hint"}
    ]});
    let (file, d) = parse_publish(&params).unwrap();
    assert_eq!(file, p);
    assert_eq!(
        (d[0].line, d[0].column, d[0].severity),
        (3, 5, Severity::Error)
    );
    assert_eq!(d[0].code.as_deref(), Some("unresolved-module"));
    assert_eq!(d[1].severity, Severity::Note);
}

/// A real rust-analyzer session on a tiny crate (skipped when it isn't installed).
#[test]
fn rust_analyzer_reports_native_diagnostics() {
    use becy_editor::rust::analyzer::{AnalyzerStatus, detect};
    use becy_editor::rust::analyzer_lsp::LspDiagnostics;
    if !matches!(detect(), AnalyzerStatus::Installed(_)) {
        eprintln!("rust-analyzer not installed: skipped");
        return;
    }
    let root = temp_root("ra");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"ra_probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "mod does_not_exist;\n\npub fn ok() -> u32 { 1 }\n",
    )
    .unwrap();
    let mut lsp = LspDiagnostics::default();
    lsp.start(&root, &[root.join("src")]).unwrap();
    let t0 = Instant::now();
    // (Older rust-analyzers say `unresolved-module`, newer ones the rustc code E0583.)
    let unresolved = |d: &becy_editor::rust::cargo::Diagnostic| {
        matches!(d.code.as_deref(), Some("unresolved-module" | "E0583"))
    };
    while t0.elapsed() < Duration::from_secs(180) {
        lsp.poll_changes();
        if lsp.diagnostics().iter().any(unresolved) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let d = lsp.diagnostics();
    assert!(
        d.iter().any(|d| unresolved(d) && d.line == 1),
        "{:?} state {:?}",
        d,
        lsp.state()
    );
    // Fix the file on disk: the diagnostic goes away.
    std::fs::write(root.join("src/lib.rs"), "pub fn ok() -> u32 { 1 }\n").unwrap();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(60) && !lsp.diagnostics().is_empty() {
        lsp.poll_changes();
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(lsp.diagnostics().is_empty(), "{:?}", lsp.diagnostics());
    lsp.stop();
    let _ = std::fs::remove_dir_all(root);
}

// ================================================================ audio effects

fn sine(freq: f32, rate: f32, secs: f32) -> Vec<f32> {
    (0..(rate * secs) as usize)
        .map(|i| (i as f32 / rate * freq * std::f32::consts::TAU).sin())
        .collect()
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

#[test]
fn bus_filters_shape_the_spectrum() {
    use becy_runtime::audio_fx::{BusEffects, apply_effects};
    let rate = 44100.0;
    let low = sine(100.0, rate, 0.5);
    let high = sine(8000.0, rate, 0.5);
    let run = |mut s: Vec<f32>, fx: BusEffects| {
        apply_effects(&mut s, 1, rate, &fx);
        rms(&s[s.len() / 2..])
    };
    let base = rms(&low[low.len() / 2..]);
    // High cut at 1 kHz: 8 kHz is strongly reduced, 100 Hz passes.
    let hc = BusEffects {
        high_cut_hz: 1000.0,
        ..Default::default()
    };
    assert!(run(high.clone(), hc) < base * 0.1);
    assert!(run(low.clone(), hc) > base * 0.9);
    // Low cut at 1 kHz: the opposite.
    let lc = BusEffects {
        low_cut_hz: 1000.0,
        ..Default::default()
    };
    assert!(run(low.clone(), lc) < base * 0.1);
    assert!(run(high.clone(), lc) > base * 0.9);
    // +12 dB bass ≈ ×4 at 100 Hz; treble untouched.
    let bass = BusEffects {
        bass_db: 12.0,
        ..Default::default()
    };
    let g = run(low.clone(), bass) / base;
    assert!((3.0..5.0).contains(&g), "bass gain {g}");
    assert!((run(high.clone(), bass) / base - 1.0).abs() < 0.1);
    assert!(!BusEffects::default().is_active());
}

#[test]
fn reverb_adds_a_decaying_tail() {
    use becy_runtime::audio_fx::{BusEffects, apply_effects};
    let rate = 22050.0;
    let mut s = vec![0.0f32; 2 * 2205];
    s[0] = 1.0; // stereo impulse
    s[1] = 1.0;
    let dry_len = s.len();
    apply_effects(
        &mut s,
        2,
        rate,
        &BusEffects {
            reverb: 0.8,
            reverb_decay: 1.0,
            ..Default::default()
        },
    );
    assert!(s.len() > dry_len, "tail appended");
    assert_eq!(s.len() % 2, 0, "whole frames");
    let early = rms(&s[2 * 2205..2 * 4410]);
    let late = rms(&s[s.len().saturating_sub(2 * 2205)..]);
    assert!(early > 1e-3, "reverb energy {early}");
    assert!(late < early, "decays: {late} < {early}");
}

#[test]
fn effect_chains_follow_bus_parents() {
    use becy_runtime::audio::AudioMixer;
    use becy_runtime::audio_fx::{BusEffects, effect_chain};
    let mut m = AudioMixer::default();
    let i = m.buses.iter().position(|b| b.name == "SFX").unwrap();
    m.buses[i].effects = BusEffects {
        reverb: 0.5,
        ..Default::default()
    };
    let master = m.buses.iter().position(|b| b.name == "Master").unwrap();
    m.buses[master].effects = BusEffects {
        high_cut_hz: 5000.0,
        ..Default::default()
    };
    let chain = effect_chain(&m, "SFX");
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].reverb, 0.5, "child first");
    assert_eq!(chain[1].high_cut_hz, 5000.0);
    assert_eq!(effect_chain(&m, "Music").len(), 1, "only Master's");
}

/// A 16-bit mono WAV file in memory.
fn wav_bytes(samples: &[f32], rate: u32) -> Vec<u8> {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect();
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(&data);
    v
}

fn runtime_app() -> App {
    let root = temp_root("rt");
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        bevy::state::app::StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(becy_runtime::RuntimePlugin);
    app.finish();
    app.update();
    app
}

#[test]
fn sounds_on_effect_buses_play_rendered_audio() {
    use becy_runtime::audio::{AudioEmitter, AudioMixer};
    use becy_runtime::audio_fx::{BusEffects, FxAudio, PendingFx, render};
    let src = bevy::audio::AudioSource {
        bytes: wav_bytes(&sine(440.0, 22050.0, 0.25), 22050).into(),
    };
    let fx = render(
        &src,
        &[BusEffects {
            reverb: 0.5,
            reverb_decay: 0.5,
            ..Default::default()
        }],
    );
    assert_eq!((fx.channels, fx.sample_rate), (1, 22050));
    assert!(fx.samples.len() > 5512, "tail: {}", fx.samples.len());
    let mut app = runtime_app();
    let w = app.world_mut();
    let sfx = w
        .resource::<AudioMixer>()
        .buses
        .iter()
        .position(|b| b.name == "SFX")
        .unwrap();
    w.resource_mut::<AudioMixer>().buses[sfx].effects = BusEffects {
        high_cut_hz: 2000.0,
        ..Default::default()
    };
    let clip = w
        .resource_mut::<Assets<bevy::audio::AudioSource>>()
        .add(src);
    let plain = w
        .spawn((
            AudioEmitter {
                bus: "Music".into(),
                play_on_start: false,
                ..default()
            },
            AudioPlayer(clip.clone()),
        ))
        .id();
    let routed = w
        .spawn((
            AudioEmitter {
                bus: "SFX".into(),
                play_on_start: false,
                ..default()
            },
            AudioPlayer(clip),
        ))
        .id();
    app.update();
    app.update();
    let w = app.world();
    assert!(
        w.get::<AudioPlayer>(plain).is_some(),
        "no effects on Music: played as is"
    );
    assert!(w.get::<PendingFx>(routed).is_none() && w.get::<AudioPlayer>(routed).is_none());
    let h = &w
        .get::<AudioPlayer<FxAudio>>(routed)
        .expect("rendered through the SFX effects")
        .0;
    assert!(w.resource::<Assets<FxAudio>>().get(h).is_some());
}

// ================================================================ plugin escape-hatch attribution

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Lever;

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Gear;

#[derive(Resource, Default)]
struct LeverCount(u32);

fn count_levers(mut c: ResMut<LeverCount>) {
    c.0 += 1;
}

struct HatchPlugin;

impl becy_editor::api::EditorPlugin for HatchPlugin {
    fn info(&self) -> becy_editor::api::PluginInfo {
        becy_editor::api::PluginInfo::new("test.hatch", "Hatch")
    }
    fn build(&self, editor: &mut becy_editor::plugins::EditorApp) {
        editor.register_component::<Gear>();
        let app = editor.app();
        app.register_type::<Lever>()
            .init_resource::<LeverCount>()
            .add_systems(Update, count_levers);
        app.world_mut().register_component::<Lever>();
    }
}

#[test]
fn escape_hatch_contributions_are_attributed() {
    use becy_editor::api::EditorPluginAppExt;
    use becy_editor::plugins::{ContributionKind, PluginRegistry};
    let root = temp_root("hatch");
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        bevy::state::app::StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .add_plugins(becy_runtime::RuntimePlugin)
    .add_plugins(becy_editor::EditorCorePlugin {
        project_root: root.clone(),
    });
    app.add_editor_plugin(HatchPlugin);
    let reg = app.world().resource::<PluginRegistry>();
    let c = &reg.get("test.hatch").unwrap().contributions;
    let has = |k: ContributionKind, s: &str| c.iter().any(|(kind, w)| *kind == k && w.contains(s));
    assert!(
        has(ContributionKind::Component, "Lever (via app())"),
        "{c:?}"
    );
    assert!(
        has(ContributionKind::Resource, "LeverCount (via app())"),
        "{c:?}"
    );
    assert!(
        has(ContributionKind::System, "count_levers (via app())"),
        "{c:?}"
    );
    assert_eq!(
        c.iter().filter(|(_, w)| w.contains("Gear")).count(),
        1,
        "API registrations aren't listed twice: {c:?}"
    );
    let _ = std::fs::remove_dir_all(root);
}

// ================================================================ editor project harness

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
}

fn project() -> Project {
    project_with(|_| {})
}

fn project_with(extra: impl FnOnce(&mut App)) -> Project {
    let root = temp_root("p");
    std::fs::create_dir_all(root.join("assets/scenes")).unwrap();
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: root.join("assets").display().to_string(),
            ..default()
        },
        TransformPlugin,
        bevy::state::app::StatesPlugin,
        bevy::world_serialization::WorldSerializationPlugin,
    ))
    .init_asset::<Mesh>()
    .init_asset::<StandardMaterial>()
    .init_asset::<Image>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_plugins(becy_runtime::RuntimePlugin)
    .add_plugins(becy_editor::EditorCorePlugin {
        project_root: root.clone(),
    });
    app.insert_resource(becy_editor::assets::pipeline::AssetPipeline::new(&root))
        .insert_resource(becy_editor::assets::db::AssetDatabase::new(
            root.join("assets"),
        ));
    extra(&mut app);
    app.finish();
    app.update();
    let w = app.world_mut();
    becy_editor::ops::populate_default_scene_raw(w);
    let main = root.join("assets/scenes/main.scn.ron");
    becy_editor::multiscene::reset_to_single(w, &main);
    w.resource_mut::<becy_editor::state::EditorDocument>()
        .scene_path = main;
    app.update();
    Project { app, root }
}

// ================================================================ play in a game window

#[test]
fn play_in_window_uses_the_render_settings_live() {
    use becy_editor::game_window::{GameWindow, GameWindowMarker};
    use becy_runtime::project::ProjectSettings;
    use bevy::camera::RenderTarget;
    use bevy::window::WindowRef;
    let mut p = project_with(|app| {
        app.add_plugins(becy_editor::game_window::GameWindowPlugin);
    });
    let mut s = p
        .w()
        .get_resource::<ProjectSettings>()
        .cloned()
        .unwrap_or_default();
    s.rendering.resolution = UVec2::new(800, 450);
    s.rendering.vsync = false;
    p.w().insert_resource(s.clone());
    p.w().resource_mut::<GameWindow>().enabled = true;
    becy_editor::ops::play(p.w());
    p.frames(1);
    // (The viewport picks the active game camera; headless, do it here.)
    for mut c in p
        .w()
        .query_filtered::<&mut Camera, With<becy_runtime::GameCamera>>()
        .iter_mut(p.w())
    {
        c.is_active = true;
    }
    p.frames(2);
    let w = p.w();
    let win = w
        .resource::<GameWindow>()
        .window
        .expect("game window opened");
    let window = w.get::<Window>(win).unwrap();
    assert_eq!(
        (window.resolution.width(), window.resolution.height()),
        (800.0, 450.0)
    );
    assert_eq!(window.present_mode, bevy::window::PresentMode::AutoNoVsync);
    assert!(w.get::<GameWindowMarker>(win).is_some());
    let cam = w
        .query::<(&becy_runtime::GameCamera, &Camera, Option<&RenderTarget>)>()
        .iter(w)
        .find(|(_, c, _)| c.is_active)
        .map(|(_, _, t)| t.cloned());
    assert!(
        matches!(cam, Some(Some(RenderTarget::Window(WindowRef::Entity(e)))) if e == win),
        "the game camera renders into the game window"
    );
    // Live: vsync on.
    s.rendering.vsync = true;
    p.w().insert_resource(s);
    p.frames(2);
    assert_eq!(
        p.w().get::<Window>(win).unwrap().present_mode,
        bevy::window::PresentMode::AutoVsync
    );
    // Stop closes it.
    becy_editor::ops::stop(p.w());
    p.frames(2);
    assert!(p.w().resource::<GameWindow>().window.is_none());
    assert!(p.w().get_entity(win).is_err());
}

// ================================================================ animation

mod anim {
    use super::*;
    use becy_runtime::AssetManifest;
    use becy_runtime::animation::*;

    pub const TRANSFORM: &str = "bevy_transform::components::transform::Transform";

    pub fn key(time: f32, value: KeyValue) -> Keyframe {
        Keyframe {
            time,
            value,
            interpolation: Interpolation::Linear,
        }
    }

    pub fn track(target: &str, field: &str, keys: Vec<Keyframe>) -> Track {
        Track {
            target: target.into(),
            component: TRANSFORM.into(),
            field: field.into(),
            keys,
        }
    }

    /// Write a clip file and register it.
    pub fn clip(p: &mut Project, name: &str, desc: &ClipDesc) -> AssetUuid {
        let rel = format!("animations/{name}.anim.ron");
        let abs = p.root.join("assets").join(&rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(&abs, desc.to_ron().unwrap()).unwrap();
        let id = AssetUuid::new_v4();
        p.w().resource_mut::<AssetManifest>().paths.insert(id, rel);
        id
    }

    pub fn animated_project() -> Project {
        project_with(|app| {
            app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                Duration::from_secs_f64(1.0 / 60.0),
            ));
        })
    }

    pub fn until(p: &mut Project, what: &str, mut f: impl FnMut(&mut World) -> bool) {
        for _ in 0..400 {
            if f(p.w()) {
                return;
            }
            p.app.update();
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("timed out waiting for: {what}");
    }

    pub fn child(p: &mut Project, parent: Entity, name: &str) -> Entity {
        p.w()
            .spawn((
                Name::new(name.to_string()),
                Transform::default(),
                ChildOf(parent),
                becy_runtime::SceneObject,
                becy_runtime::EditorId::default(),
            ))
            .id()
    }

    pub fn by_name(p: &mut Project, name: &str) -> Entity {
        p.w()
            .query::<(Entity, &Name)>()
            .iter(p.w())
            .find(|(_, n)| n.as_str() == name)
            .map(|(e, _)| e)
            .unwrap()
    }
}

#[test]
fn layer_masks_and_weights() {
    use becy_runtime::animation::*;
    let layer = |mask: &[&str]| AnimLayer {
        mask: mask.iter().map(|s| s.to_string()).collect(),
        ..default()
    };
    assert!(layer(&["Body/Arm"]).includes("Body/Arm/Hand"));
    assert!(
        !layer(&["Body/Arm"]).includes("Body/Armor"),
        "whole names only"
    );
    assert!(layer(&[]).includes("anything"));
    let ids: Vec<(String, bevy::animation::AnimationTargetId)> =
        ["", "Body", "Body/Arm", "Body/Arm/Hand", "Body/Leg"]
            .iter()
            .map(|p| (p.to_string(), target_id(p)))
            .collect();
    // Two overlapping layers: arm (0) and body (1).
    let (groups, masks) = layer_masks(&[layer(&["Body/Arm"]), layer(&["Body"])], &ids).unwrap();
    let group_of = |p: &str| groups.iter().find(|(id, _)| *id == target_id(p)).unwrap().1;
    let affects = |layer: usize, p: &str| masks[layer] & (1u64 << group_of(p)) == 0;
    assert!(affects(0, "Body/Arm/Hand") && !affects(0, "Body/Leg") && !affects(0, "Body"));
    assert!(affects(1, "Body/Arm") && affects(1, "Body/Leg") && !affects(1, ""));
    assert_eq!(group_of(""), 63, "outside every mask");
    // No masks at all: no groups, nothing masked.
    let (g, m) = layer_masks(&[layer(&[])], &ids).unwrap();
    assert!(g.is_empty() && m == vec![0]);
    // Override weight w against a base of weight 1 gives a w share.
    for w in [0.25f32, 0.5, 0.8] {
        let s = layer_scale(LayerBlend::Override, w);
        assert!((s / (1.0 + s) - w).abs() < 1e-4, "{w}");
    }
    assert_eq!(layer_scale(LayerBlend::Override, 0.0), 0.0);
    assert!(layer_scale(LayerBlend::Override, 1.0) >= 999.0);
    assert_eq!(layer_scale(LayerBlend::Additive, 0.4), 0.4);
}

#[test]
fn clips_retarget_to_gltf_bone_ids() {
    use becy_runtime::animation::*;
    use bevy::animation::AnimationTargetId;
    let mut clip = bevy::animation::AnimationClip::default();
    let ours = target_id("Scene/Armature/Hips");
    clip.add_curve_to_target(
        ours,
        bevy::animation::animation_curves::AnimatableCurve::new(
            bevy::animation::animated_field!(Transform::translation),
            bevy::curve::FunctionCurve::new(bevy::curve::Interval::UNIT, |t| {
                Vec3::new(t, 0.0, 0.0)
            }),
        ),
    );
    let gltf = AnimationTargetId::from_names([Name::new("Armature"), Name::new("Hips")].iter());
    let mut map = bevy::platform::collections::HashMap::default();
    map.insert(ours, gltf);
    let out = retarget_clip(&clip, &map).expect("renamed");
    assert!(out.curves().contains_key(&gltf) && !out.curves().contains_key(&ours));
    assert_eq!(out.duration(), clip.duration());
    map.clear();
    assert!(retarget_clip(&clip, &map).is_none(), "nothing to rename");
}

#[test]
fn root_motion_steps_and_loop_wraps() {
    use becy_runtime::animation::root_motion_step;
    let (d, wrapped) = root_motion_step(
        Vec2::new(0.0, 1.0),
        Vec2::new(0.0, 1.05),
        Vec2::new(0.0, 0.05),
    );
    assert!(!wrapped && (d - Vec2::new(0.0, 0.05)).length() < 1e-6);
    // The clip looped: the bone jumped back 2 m; keep going forward.
    let (d, wrapped) = root_motion_step(
        Vec2::new(0.0, 2.0),
        Vec2::new(0.0, 0.02),
        Vec2::new(0.0, 0.05),
    );
    assert!(wrapped && (d - Vec2::new(0.0, 0.05)).length() < 1e-6);
}

#[test]
fn override_layer_animates_only_its_mask() {
    use anim::*;
    use becy_runtime::animation::*;
    let mut p = animated_project();
    // Base: Arm and Leg move to x = 1. Layer "Wave": Arm to x = 5 (masked to Arm).
    let base = clip(
        &mut p,
        "walk",
        &ClipDesc {
            duration: 1.0,
            tracks: vec![
                track(
                    "Arm",
                    "translation",
                    vec![
                        key(0.0, KeyValue::Vec3(Vec3::X)),
                        key(1.0, KeyValue::Vec3(Vec3::X)),
                    ],
                ),
                track(
                    "Leg",
                    "translation",
                    vec![
                        key(0.0, KeyValue::Vec3(Vec3::X)),
                        key(1.0, KeyValue::Vec3(Vec3::X)),
                    ],
                ),
            ],
            ..default()
        },
    );
    let wave = clip(
        &mut p,
        "wave",
        &ClipDesc {
            duration: 1.0,
            tracks: vec![
                track(
                    "Arm",
                    "translation",
                    vec![
                        key(0.0, KeyValue::Vec3(Vec3::X * 5.0)),
                        key(1.0, KeyValue::Vec3(Vec3::X * 5.0)),
                    ],
                ),
                track(
                    "Leg",
                    "translation",
                    vec![
                        key(0.0, KeyValue::Vec3(Vec3::X * 5.0)),
                        key(1.0, KeyValue::Vec3(Vec3::X * 5.0)),
                    ],
                ),
            ],
            ..default()
        },
    );
    let root = p
        .w()
        .spawn((
            Name::new("Hero"),
            Transform::default(),
            becy_runtime::SceneObject,
            becy_runtime::EditorId::default(),
        ))
        .id();
    child(&mut p, root, "Arm");
    child(&mut p, root, "Leg");
    let mut animator = Animator::single(base);
    animator.layers.push(AnimLayer {
        name: "Wave".into(),
        weight: 1.0,
        mask: vec!["Arm".into()],
        states: vec![AnimState {
            name: "Wave".into(),
            motion: Motion::Clip(ClipRef::to(wave)),
            ..default()
        }],
        ..default()
    });
    p.w().entity_mut(root).insert(animator.clone());
    becy_editor::ops::play(p.w());
    let (root, arm, leg) = (
        by_name(&mut p, "Hero"),
        by_name(&mut p, "Arm"),
        by_name(&mut p, "Leg"),
    );
    until(&mut p, "playing", |w| {
        w.get::<AnimatorState>(root)
            .is_some_and(|s| s.problems.is_empty() && s.current.is_some())
    });
    p.frames(5);
    let x = |p: &mut Project, e| p.w().get::<Transform>(e).unwrap().translation.x;
    assert!(
        (x(&mut p, arm) - 5.0).abs() < 0.05,
        "arm follows the layer: {}",
        x(&mut p, arm)
    );
    assert!(
        (x(&mut p, leg) - 1.0).abs() < 0.05,
        "leg keeps the base: {}",
        x(&mut p, leg)
    );
    assert_eq!(
        p.w()
            .get::<AnimatorState>(root)
            .unwrap()
            .layer_state(&animator, 0),
        Some("Wave")
    );
    // Half weight: halfway between.
    animator.layers[0].weight = 0.5;
    p.w().entity_mut(root).insert(animator.clone());
    until(&mut p, "rebound", |w| {
        w.get::<AnimatorState>(root)
            .is_some_and(|s| s.problems.is_empty())
    });
    p.frames(5);
    assert!(
        (x(&mut p, arm) - 3.0).abs() < 0.1,
        "half weight: {}",
        x(&mut p, arm)
    );
    // Additive: base 1 + layer 5 on the arm.
    animator.layers[0].weight = 1.0;
    animator.layers[0].blend = LayerBlend::Additive;
    p.w().entity_mut(root).insert(animator);
    until(&mut p, "rebound", |w| {
        w.get::<AnimatorState>(root)
            .is_some_and(|s| s.problems.is_empty())
    });
    p.frames(5);
    assert!(
        (x(&mut p, arm) - 6.0).abs() < 0.1,
        "additive: {}",
        x(&mut p, arm)
    );
    assert!((x(&mut p, leg) - 1.0).abs() < 0.05);
}

#[test]
fn root_motion_moves_the_object() {
    use anim::*;
    use becy_runtime::animation::*;
    let mut p = animated_project();
    // The hips walk 2 m forward (z) per 1 s loop, and bob in y.
    let walk = clip(
        &mut p,
        "walk",
        &ClipDesc {
            duration: 1.0,
            tracks: vec![track(
                "Hips",
                "translation",
                vec![
                    key(0.0, KeyValue::Vec3(Vec3::new(0.0, 1.0, 0.0))),
                    key(1.0, KeyValue::Vec3(Vec3::new(0.0, 1.2, 2.0))),
                ],
            )],
            ..default()
        },
    );
    let root = p
        .w()
        .spawn((
            Name::new("Walker"),
            Transform::default(),
            becy_runtime::SceneObject,
            becy_runtime::EditorId::default(),
        ))
        .id();
    let hips = child(&mut p, root, "Hips");
    let mut a = Animator::single(walk);
    a.root_motion = "Hips".into();
    p.w().entity_mut(root).insert(a);
    p.frames(2);
    becy_editor::ops::play(p.w());
    let root = p
        .w()
        .query_filtered::<Entity, With<Animator>>()
        .iter(p.w())
        .next()
        .unwrap();
    until(&mut p, "playing again", |w| {
        w.get::<AnimatorState>(root)
            .is_some_and(|s| s.problems.is_empty() && s.current.is_some())
    });
    let hips = p
        .w()
        .query::<(Entity, &Name)>()
        .iter(p.w())
        .find(|(_, n)| n.as_str() == "Hips")
        .map(|(e, _)| e)
        .unwrap_or(hips);
    p.frames(150); // 2.5 s: two loop wraps
    let z = p.w().get::<Transform>(root).unwrap().translation.z;
    assert!((4.0..6.0).contains(&z), "moved about 5 m: {z}");
    let bone = p.w().get::<Transform>(hips).unwrap().translation;
    assert!(
        bone.z.abs() < 0.05,
        "the bone stays in place horizontally: {bone}"
    );
    assert!(bone.y > 0.9, "but keeps its vertical bob: {bone}");
    becy_editor::ops::stop(p.w());
}

#[test]
fn record_mode_keys_edits_while_previewing() {
    use anim::*;
    use becy_editor::animation::{AnimationEditor, apply_preview, record_changes};
    use becy_runtime::animation::*;
    let mut p = animated_project();
    let desc = ClipDesc {
        duration: 2.0,
        tracks: vec![track(
            "",
            "translation",
            vec![
                key(0.0, KeyValue::Vec3(Vec3::ZERO)),
                key(2.0, KeyValue::Vec3(Vec3::X * 2.0)),
            ],
        )],
        ..default()
    };
    let (rel, id) =
        becy_editor::assets::animation::create_clip_asset(p.w(), "animations", "Slide", &desc)
            .expect("clip asset");
    let root = becy_editor::ops::spawn_preset(p.w(), becy_editor::ops::Preset::Cube, None);
    let lamp = p
        .w()
        .spawn((Name::new("Lamp"), Transform::default(), ChildOf(root)))
        .id();
    {
        let mut ed = p.w().resource_mut::<AnimationEditor>();
        ed.clip = Some(id);
        ed.time = 1.0;
        ed.record = true;
    }
    apply_preview(p.w(), root, &desc, 1.0);
    assert!((p.w().get::<Transform>(root).unwrap().translation.x - 1.0).abs() < 1e-4);
    assert_eq!(record_changes(p.w()), 0, "nothing edited yet");
    // The user moves the lamp (never keyed before) and the root.
    p.w().get_mut::<Transform>(lamp).unwrap().translation.y = 3.0;
    p.w().get_mut::<Transform>(root).unwrap().translation.x = 1.5;
    assert_eq!(record_changes(p.w()), 2);
    let saved =
        ClipDesc::from_ron(&std::fs::read_to_string(p.root.join("assets").join(&rel)).unwrap())
            .unwrap();
    let lamp_track = saved
        .tracks
        .iter()
        .find(|t| t.target == "Lamp" && t.field == "translation")
        .expect("new lamp track");
    assert_eq!(
        lamp_track.sample(1.0),
        Some(KeyValue::Vec3(Vec3::new(0.0, 3.0, 0.0)))
    );
    let root_track = saved
        .tracks
        .iter()
        .find(|t| t.target.is_empty() && t.field == "translation")
        .unwrap();
    assert_eq!(root_track.keys.len(), 3, "a key at the playhead");
    assert_eq!(
        root_track.sample(1.0),
        Some(KeyValue::Vec3(Vec3::new(1.5, 0.0, 0.0)))
    );
    // One undo step removes both keys.
    becy_editor::ops::undo(p.w());
    let back =
        ClipDesc::from_ron(&std::fs::read_to_string(p.root.join("assets").join(&rel)).unwrap())
            .unwrap();
    assert_eq!(back.tracks.len(), 1);
}

// ================================================================ prefabs

fn scan(p: &mut Project) {
    let w = p.w();
    let reg = w
        .get_resource::<becy_editor::assets::importers::ImporterRegistry>()
        .cloned()
        .unwrap_or_default();
    let mut db = w.resource_mut::<becy_editor::assets::db::AssetDatabase>();
    let s = becy_editor::assets::db::scan(&db.root.clone(), &db.hash_cache());
    db.apply_scan(s, &reg);
    let m = db.manifest();
    w.insert_resource(m);
}

fn named(p: &mut Project, name: &str, parent: Option<Entity>) -> Entity {
    let e = becy_editor::ops::spawn_preset(p.w(), becy_editor::ops::Preset::Cube, parent);
    p.w().entity_mut(e).insert(Name::new(name.to_string()));
    e
}

fn instance_overrides(p: &mut Project, e: Entity) -> becy_runtime::prefab::PrefabDiff {
    becy_editor::prefabs::instance_status(p.w(), e)
        .expect("instance status")
        .0
        .clone()
}

#[test]
fn list_elements_are_overridden_one_by_one() {
    use becy_runtime::interaction::{Inventory, ItemStack};
    let mut p = project();
    let chest = named(&mut p, "Chest", None);
    p.w().entity_mut(chest).insert(Inventory {
        items: vec![
            ItemStack {
                item: "coin".into(),
                count: 5,
            },
            ItemStack {
                item: "key".into(),
                count: 1,
            },
        ],
        slots: 4,
    });
    p.frames(1);
    let path = p.root.join("assets/prefabs/Chest.scn.ron");
    let id = becy_editor::prefabs::create_prefab(p.w(), chest, &path).unwrap();
    scan(&mut p);
    let b = becy_editor::prefabs::instantiate(p.w(), id).unwrap();
    p.frames(1);
    // This instance has 3 keys.
    p.w().get_mut::<Inventory>(b).unwrap().items[1].count = 3;
    let d = instance_overrides(&mut p, b);
    let paths: Vec<String> = d.overrides.iter().map(|o| o.path.clone()).collect();
    assert_eq!(
        paths,
        vec![".items[1].count".to_string()],
        "only that element's field"
    );
    // The prefab's first item changes on disk: the instance follows it and keeps its override.
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("count: 5"), "{text}");
    std::fs::write(&path, text.replace("count: 5", "count: 50")).unwrap();
    becy_editor::prefabs::propagate_file_changes(p.w(), &[id]);
    let inv = p.w().get::<Inventory>(b).unwrap().clone();
    assert_eq!((inv.items[0].count, inv.items[1].count), (50, 3));
    // A different length is a whole-list override.
    p.w()
        .get_mut::<Inventory>(b)
        .unwrap()
        .items
        .push(ItemStack {
            item: "gem".into(),
            count: 1,
        });
    let d = instance_overrides(&mut p, b);
    assert_eq!(
        d.overrides
            .iter()
            .map(|o| o.path.as_str())
            .collect::<Vec<_>>(),
        vec![".items"]
    );
}

#[test]
fn reparenting_inside_an_instance_is_an_override() {
    let mut p = project();
    let enemy = named(&mut p, "Enemy", None);
    named(&mut p, "Body", Some(enemy));
    named(&mut p, "Hat", Some(enemy));
    p.frames(1);
    let path = p.root.join("assets/prefabs/Enemy.scn.ron");
    let id = becy_editor::prefabs::create_prefab(p.w(), enemy, &path).unwrap();
    scan(&mut p);
    let b = becy_editor::prefabs::instantiate(p.w(), id).unwrap();
    p.frames(1);
    let find = |p: &mut Project, root: Entity, name: &str| -> Entity {
        let w = p.w();
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if w.get::<Name>(e).is_some_and(|n| n.as_str() == name) {
                return e;
            }
            stack.extend(
                w.get::<Children>(e)
                    .map(|c| c.iter().collect::<Vec<_>>())
                    .unwrap_or_default(),
            );
        }
        panic!("{name} not found");
    };
    let (body, hat) = (find(&mut p, b, "Body"), find(&mut p, b, "Hat"));
    // Put the hat on the body (undoable reparent).
    let (hat_id, body_id) = (
        *p.w().get::<becy_runtime::EditorId>(hat).unwrap(),
        *p.w().get::<becy_runtime::EditorId>(body).unwrap(),
    );
    becy_editor::history::execute(
        p.w(),
        becy_editor::history::Reparent::new(hat_id, Some(body_id)),
    )
    .unwrap();
    p.frames(1);
    let d = instance_overrides(&mut p, b);
    assert_eq!(d.reparented.len(), 1, "{d:?}");
    // (Keeping its world position changes its local Transform: that's a normal override.)
    assert!(
        d.overrides
            .iter()
            .all(|o| o.component.ends_with("Transform")),
        "{:?}",
        d.overrides
    );
    // The prefab changes on disk: the hat stays on the body after the sync.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replacen("\"Body\"", "\"Torso\"", 1)).unwrap();
    becy_editor::prefabs::propagate_file_changes(p.w(), &[id]);
    p.frames(1);
    let hat = find(&mut p, b, "Hat");
    let parent = p.w().get::<ChildOf>(hat).unwrap().parent();
    assert_eq!(
        p.w().get::<Name>(parent).unwrap().as_str(),
        "Torso",
        "kept under the (renamed) body"
    );
    assert_eq!(
        p.w()
            .get::<becy_runtime::prefab::PrefabInstance>(b)
            .unwrap()
            .reparented
            .len(),
        1,
        "stored on the instance"
    );
}

#[test]
fn apply_on_a_nested_object_overrides_it_in_the_outer_prefab() {
    use becy_runtime::interaction::Inventory;
    let mut p = project();
    // Gun prefab.
    let gun = named(&mut p, "Gun", None);
    p.w().entity_mut(gun).insert(Inventory {
        items: vec![],
        slots: 6,
    });
    p.frames(1);
    let gun_path = p.root.join("assets/prefabs/Gun.scn.ron");
    let gun_id = becy_editor::prefabs::create_prefab(p.w(), gun, &gun_path).unwrap();
    scan(&mut p);
    // Soldier prefab holding a Gun instance.
    let soldier = named(&mut p, "Soldier", None);
    let held = becy_editor::prefabs::instantiate(p.w(), gun_id).unwrap();
    let sid = *p.w().get::<becy_runtime::EditorId>(soldier).unwrap();
    let hid = *p.w().get::<becy_runtime::EditorId>(held).unwrap();
    becy_editor::history::execute(p.w(), becy_editor::history::Reparent::new(hid, Some(sid)))
        .unwrap();
    p.frames(1);
    let soldier_path = p.root.join("assets/prefabs/Soldier.scn.ron");
    let soldier_id = becy_editor::prefabs::create_prefab(p.w(), soldier, &soldier_path).unwrap();
    scan(&mut p);
    let a = becy_editor::prefabs::instantiate(p.w(), soldier_id).unwrap();
    let b = becy_editor::prefabs::instantiate(p.w(), soldier_id).unwrap();
    p.frames(1);
    let gun_of = |p: &mut Project, root: Entity| {
        let w = p.app.world();
        w.get::<Children>(root)
            .unwrap()
            .iter()
            .find(|c| w.get::<Inventory>(*c).is_some())
            .unwrap()
    };
    let ga = gun_of(&mut p, a);
    p.w().get_mut::<Inventory>(ga).unwrap().slots = 2;
    becy_editor::prefabs::apply_property(p.w(), ga, std::any::type_name::<Inventory>(), ".slots")
        .expect("apply to the outer prefab");
    p.frames(2);
    let gb = gun_of(&mut p, b);
    assert_eq!(
        p.w().get::<Inventory>(gb).unwrap().slots,
        2,
        "every Soldier's gun"
    );
    assert_eq!(
        p.w().get::<Inventory>(gun).unwrap().slots,
        6,
        "the Gun prefab itself is unchanged"
    );
    assert!(
        std::fs::read_to_string(&soldier_path)
            .unwrap()
            .contains(".slots"),
        "stored as an override in Soldier"
    );
}

// ================================================================ 2D physics

#[test]
fn two_d_bodies_stay_in_their_plane() {
    use becy_runtime::physics::*;
    let mut p = anim::animated_project(); // 60 fps fixed steps
    // A thrown, spinning box in 2D mode, and a ball landing on 2D ground.
    let mut s = p
        .w()
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .cloned()
        .unwrap_or_default();
    s.physics.mode_2d = true;
    p.w().insert_resource(s);
    let thrown = p
        .w()
        .spawn((
            Name::new("Thrown"),
            Transform::from_xyz(0.0, 5.0, 0.0),
            PhysicsBody {
                initial_velocity: Vec3::new(2.0, 0.0, 3.0),
                initial_angular_velocity: Vec3::new(1.0, 2.0, 3.0),
                gravity_scale: 0.0,
                ..default()
            },
            PhysicsCollider::new(ColliderShape::Rectangle { size: Vec2::ONE }),
            becy_runtime::SceneObject,
            becy_runtime::EditorId::default(),
        ))
        .id();
    let _ = thrown;
    p.w().spawn((
        Name::new("Ground"),
        Transform::from_xyz(0.0, -0.25, 0.0),
        PhysicsCollider::new(ColliderShape::Rectangle {
            size: Vec2::new(20.0, 0.5),
        }),
        becy_runtime::SceneObject,
        becy_runtime::EditorId::default(),
    ));
    p.w().spawn((
        Name::new("Ball"),
        Transform::from_xyz(5.0, 3.0, 0.0),
        PhysicsBody::default(),
        PhysicsCollider::new(ColliderShape::Circle { radius: 0.5 }),
        becy_runtime::SceneObject,
        becy_runtime::EditorId::default(),
    ));
    p.frames(2);
    becy_editor::ops::play(p.w());
    p.frames(120);
    let get = |p: &mut Project, n: &str| {
        let w = p.w();
        let e = w
            .query::<(Entity, &Name)>()
            .iter(w)
            .find(|(_, x)| x.as_str() == n)
            .unwrap()
            .0;
        *w.get::<Transform>(e).unwrap()
    };
    let t = get(&mut p, "Thrown");
    assert!(t.translation.x > 2.0, "moved along X: {}", t.translation);
    assert!(
        t.translation.z.abs() < 1e-3,
        "not along Z: {}",
        t.translation
    );
    let (axis, angle) = t.rotation.to_axis_angle();
    assert!(
        angle.abs() < 1e-3 || axis.z.abs() > 0.999,
        "turns only around Z: {axis} {angle}"
    );
    let ball = get(&mut p, "Ball");
    assert!(
        (ball.translation.y - 0.5).abs() < 0.1,
        "rests on the ground: {}",
        ball.translation
    );
    assert!(ball.translation.z.abs() < 1e-3);
    becy_editor::ops::stop(p.w());
}

// ================================================================ UI authoring

#[test]
fn reorder_and_rotate_helpers() {
    use becy_editor::ui_edit::{drop_index, handle_rotation};
    assert_eq!(drop_index(&[10.0, 30.0, 50.0], 5.0), 0);
    assert_eq!(drop_index(&[10.0, 30.0, 50.0], 35.0), 2);
    assert_eq!(drop_index(&[10.0, 30.0, 50.0], 99.0), 3);
    let c = Vec2::new(100.0, 100.0);
    assert!(
        handle_rotation(c, Vec2::new(100.0, 50.0), false).abs() < 1e-5,
        "straight up = 0"
    );
    assert!(
        (handle_rotation(c, Vec2::new(150.0, 100.0), false) - std::f32::consts::FRAC_PI_2).abs()
            < 1e-5,
        "right = 90° clockwise"
    );
    assert!(
        (handle_rotation(c, Vec2::new(50.0, 100.0), false) + std::f32::consts::FRAC_PI_2).abs()
            < 1e-5,
        "left = -90°"
    );
    let snapped = handle_rotation(c, Vec2::new(100.0 + 10.0, 50.0), true).to_degrees();
    assert!(
        (snapped - 15.0).abs() < 1e-3 || snapped.abs() < 1e-3,
        "{snapped}"
    );
}

#[test]
fn sibling_order_is_an_undoable_edit() {
    use becy_editor::history::{SetSiblingIndex, execute, sibling_index};
    let mut p = project();
    let row = named(&mut p, "Row", None);
    let (a, b, c) = (
        named(&mut p, "A", Some(row)),
        named(&mut p, "B", Some(row)),
        named(&mut p, "C", Some(row)),
    );
    p.frames(1);
    let order = |p: &mut Project| {
        let w = p.app.world();
        w.get::<Children>(row)
            .unwrap()
            .iter()
            .map(|e| w.get::<Name>(e).unwrap().as_str().to_string())
            .collect::<Vec<_>>()
            .join("")
    };
    assert_eq!(order(&mut p), "ABC");
    let aid = *p.w().get::<becy_runtime::EditorId>(a).unwrap();
    execute(p.w(), SetSiblingIndex::new(aid, 2)).unwrap();
    assert_eq!(order(&mut p), "BCA");
    assert_eq!(sibling_index(p.w(), a), Some(2));
    let cid = *p.w().get::<becy_runtime::EditorId>(c).unwrap();
    execute(p.w(), SetSiblingIndex::new(cid, 0)).unwrap();
    assert_eq!(order(&mut p), "CBA");
    becy_editor::ops::undo(p.w());
    becy_editor::ops::undo(p.w());
    assert_eq!(order(&mut p), "ABC");
    let _ = b;
}

#[test]
fn every_canvas_scales_by_its_own_settings() {
    use becy_runtime::ui::{UiCanvas, UiScaleMode, UiViewSize, relative_canvas_scale};
    let hd = UiCanvas {
        reference_resolution: Vec2::new(1280.0, 720.0),
        ..default()
    };
    let fixed = UiCanvas {
        scale_mode: UiScaleMode::ConstantPixelSize,
        scale: 1.0,
        ..default()
    };
    let view = Vec2::new(2560.0, 1440.0);
    assert!((hd.scale_for(view) - 2.0).abs() < 1e-4);
    assert!(
        (relative_canvas_scale(&fixed, view, 2.0) - 0.5).abs() < 1e-4,
        "a pixel-sized canvas next to a 2× HUD"
    );
    let mut app = runtime_app();
    let w = app.world_mut();
    let a = w.spawn(hd).id();
    app.update();
    let w = app.world_mut();
    let b = w.spawn(fixed).id();
    w.insert_resource(UiViewSize(view));
    w.insert_resource(bevy::ui::UiScale(2.0));
    // (No camera headless: the scale stays as set; the canvases follow it.)
    app.update();
    let w = app.world();
    let s = w.resource::<bevy::ui::UiScale>().0;
    let rel = |e: Entity| relative_canvas_scale(w.get::<UiCanvas>(e).unwrap(), view, s);
    for e in [a, b] {
        let r = rel(e);
        let node = w.get::<Node>(e).unwrap();
        let tf = w.get::<bevy::ui::UiTransform>(e).unwrap();
        assert_eq!(
            node.width,
            Val::Percent(100.0 / if (r - 1.0).abs() < 1e-3 { 1.0 } else { r }),
            "canvas {e}: r {r}"
        );
        assert!((tf.scale.x - if (r - 1.0).abs() < 1e-3 { 1.0 } else { r }).abs() < 1e-4);
    }
    // Headless there's no camera, so the global UiScale is 1: the HD canvas
    // (2× at 2560×1440) is laid out at half the view and shown at twice the size.
    assert_eq!(s, 1.0);
    assert_eq!(w.get::<Node>(a).unwrap().width, Val::Percent(50.0));
    assert_eq!(
        w.get::<bevy::ui::UiTransform>(a).unwrap().scale,
        Vec2::splat(2.0)
    );
    assert_eq!(
        w.get::<bevy::ui::UiTransform>(b).unwrap().scale,
        Vec2::ONE,
        "the pixel-sized canvas stays 1:1"
    );
}

// ================================================================ particles

#[test]
fn gpu_particle_parameters_and_slots() {
    use becy_runtime::vfx::*;
    let e = ParticleEmitter {
        gpu: true,
        max_particles: 5000,
        rate: 1000.0,
        gravity: 1.0,
        soft_distance: 0.5,
        shape: EmitShape::Cone {
            angle_degrees: 30.0,
            radius: 0.2,
        },
        looping: true,
        ..default()
    };
    // An emitter rotated 180° about X: world gravity points up in its space.
    let gt = GlobalTransform::from(Transform::from_rotation(Quat::from_rotation_x(
        std::f32::consts::PI,
    )));
    let p = particle_params(&e, &gt, Some(12.0));
    assert_eq!(p.mode_soft, Vec4::new(1.0, 0.5, 12.0, 5000.0));
    assert!(
        (p.gravity_rate.y - 9.81).abs() < 1e-3,
        "gravity in emitter space: {:?}",
        p.gravity_rate
    );
    assert_eq!(p.gravity_rate.w, 1000.0);
    assert_eq!(p.shape.x, 2.0);
    assert!((p.shape.z - 30f32.to_radians()).abs() < 1e-6);
    assert_eq!(p.wind.w, 0.0, "looping");
    assert_eq!(
        particle_params(&e, &gt, None).mode_soft.z,
        1.0e9,
        "not running: nothing alive"
    );
    let cpu = particle_params(
        &ParticleEmitter::default(),
        &GlobalTransform::IDENTITY,
        Some(0.0),
    );
    assert_eq!(cpu.mode_soft.x, 0.0);
    let mesh = gpu_particle_mesh(3);
    assert_eq!(mesh.count_vertices(), 12);
    assert_eq!(mesh.indices().unwrap().len(), 18);
    let Some(bevy::mesh::VertexAttributeValues::Float32x4(col)) =
        mesh.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        panic!("colours")
    };
    assert_eq!(
        (col[0][0], col[4][0], col[11][0]),
        (0.0, 1.0, 2.0),
        "slot index per quad"
    );
}

#[test]
fn gpu_emitters_run_no_cpu_simulation() {
    use becy_runtime::vfx::*;
    let mut p = anim::animated_project();
    let cpu = p
        .w()
        .spawn((
            Name::new("CPU"),
            ParticleEmitter {
                rate: 200.0,
                ..default()
            },
            becy_runtime::SceneObject,
            becy_runtime::EditorId::default(),
        ))
        .id();
    let gpu = p
        .w()
        .spawn((
            Name::new("GPU"),
            ParticleEmitter {
                rate: 200.0,
                gpu: true,
                ..default()
            },
            becy_runtime::SceneObject,
            becy_runtime::EditorId::default(),
        ))
        .id();
    let _ = (cpu, gpu);
    p.frames(2);
    becy_editor::ops::play(p.w());
    p.frames(30);
    let by = |p: &mut Project, n: &str| {
        let w = p.w();
        let e = w
            .query::<(Entity, &Name)>()
            .iter(w)
            .find(|(_, x)| x.as_str() == n)
            .unwrap()
            .0;
        let st = w.get::<ParticleState>(e).unwrap();
        (st.alive(), st.time)
    };
    let (c_alive, _) = by(&mut p, "CPU");
    let (g_alive, g_time) = by(&mut p, "GPU");
    assert!(c_alive > 20, "CPU particles simulated: {c_alive}");
    assert_eq!(g_alive, 0, "GPU particles live in the shader");
    assert!((g_time - 0.5).abs() < 0.05, "but the clock runs: {g_time}");
    becy_editor::ops::stop(p.w());
}

// ================================================================ multi-level navigation

fn box_tris(center: Vec3, size: Vec3) -> Vec<[Vec3; 3]> {
    let m = Cuboid::from_size(size).mesh().build();
    let pos: Vec<Vec3> = m
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .unwrap()
        .as_float3()
        .unwrap()
        .iter()
        .map(|p| Vec3::from(*p) + center)
        .collect();
    let idx: Vec<usize> = m.indices().unwrap().iter().collect();
    idx.chunks(3)
        .map(|c| [pos[c[0]], pos[c[1]], pos[c[2]]])
        .collect()
}

#[test]
fn nav_meshes_have_levels_under_bridges() {
    use becy_runtime::navigation::{BakeInput, NavMeshSurface, bake};
    // Ground 30×10; a bridge deck (y 3..3.5) across z = -1..1, x = -5..5;
    // a ramp from the deck's east end down to the ground at x = 13.
    let mut tris = box_tris(Vec3::new(0.0, -0.5, 0.0), Vec3::new(30.0, 1.0, 10.0));
    tris.extend(box_tris(
        Vec3::new(0.0, 3.25, 0.0),
        Vec3::new(10.0, 0.5, 2.0),
    ));
    let no_ramp = tris.clone();
    let (a, b, c, d) = (
        Vec3::new(5.0, 3.5, -1.0),
        Vec3::new(13.0, 0.0, -1.0),
        Vec3::new(13.0, 0.0, 1.0),
        Vec3::new(5.0, 3.5, 1.0),
    );
    tris.push([a, c, b]);
    tris.push([a, d, c]);
    let s = NavMeshSurface {
        size: Vec3::new(30.0, 10.0, 10.0),
        cell_size: 0.25,
        agent_radius: 0.0,
        agent_height: 2.0,
        ..default()
    };
    let m = bake(
        &s,
        Vec3::new(0.0, 3.0, 0.0),
        &BakeInput {
            triangles: tris,
            areas: Vec::new(),
            links: Vec::new(),
        },
    );
    assert_eq!(m.layers, 2, "ground and deck stack");
    let ground = m.cell_of(Vec3::new(0.0, 0.0, 0.0)).unwrap();
    let deck = m.cell_of(Vec3::new(0.0, 3.6, 0.0)).unwrap();
    assert_ne!(ground, deck, "two levels at the same place");
    assert_eq!(m.height(ground), Some(0.0));
    assert_eq!(m.height(deck), Some(3.5));
    // Under the bridge, along the road.
    let road = m
        .find_path(Vec3::new(0.0, 0.0, -4.0), Vec3::new(0.0, 0.0, 4.0))
        .expect("road under the bridge");
    assert!(
        road.iter().all(|p| p.y.abs() < 0.01),
        "stays on the ground: {road:?}"
    );
    // Across the deck, up there.
    let deck_path = m
        .find_path(Vec3::new(-4.0, 3.5, 0.0), Vec3::new(4.0, 3.5, 0.0))
        .expect("over the bridge");
    assert!(
        deck_path.iter().all(|p| (p.y - 3.5).abs() < 0.01),
        "stays on the deck: {deck_path:?}"
    );
    // From the road up the ramp onto the deck.
    let up = m
        .find_path(Vec3::new(14.0, 0.0, 0.0), Vec3::new(-3.0, 3.5, 0.0))
        .expect("up the ramp");
    assert!((up.last().unwrap().y - 3.5).abs() < 0.01);
    let island = bake(
        &s,
        Vec3::new(0.0, 3.0, 0.0),
        &BakeInput {
            triangles: no_ramp,
            areas: Vec::new(),
            links: Vec::new(),
        },
    );
    assert!(
        island
            .find_path(Vec3::new(14.0, 0.0, 0.0), Vec3::new(-3.0, 3.5, 0.0))
            .is_none(),
        "without the ramp the deck is out of reach"
    );
    assert_eq!(m.sample_height(Vec3::new(0.0, 4.0, 0.0)), Some(3.5));
    assert_eq!(m.sample_height(Vec3::new(0.0, 0.5, 0.0)), Some(0.0));
}

// ================================================================ shader graph

#[test]
fn shader_graphs_compile_to_wesl() {
    use becy_runtime::shader_graph::*;
    let g = ShaderGraph::default();
    let c = compile(&g).expect("starter graph compiles");
    assert!(c.source.contains("@fragment") && c.source.contains("fn fragment(in: VertexOutput)"));
    assert!(
        c.source.contains("pow(1.0 - abs(dot(in_normal"),
        "fresnel: {}",
        c.source
    );
    assert!(!c.transparent);
    // Round trip.
    assert_eq!(ShaderGraph::from_ron(&g.to_ron().unwrap()).unwrap(), g);
    // UV → noise → one minus → alpha; texture × colour → base colour.
    let mut g = ShaderGraph {
        nodes: vec![GraphNode {
            id: 0,
            kind: NodeKind::Output,
            pos: [0.0, 0.0],
        }],
        links: vec![],
    };
    let add = |g: &mut ShaderGraph, kind| {
        let id = g.next_id();
        g.nodes.push(GraphNode {
            id,
            kind,
            pos: [0.0, 0.0],
        });
        id
    };
    let uv = add(&mut g, NodeKind::Uv);
    let noise = add(&mut g, NodeKind::Noise(4.0));
    let inv = add(&mut g, NodeKind::OneMinus);
    let tex = add(&mut g, NodeKind::Texture(None));
    let col = add(&mut g, NodeKind::Color([1.0, 0.5, 0.0, 1.0]));
    let mul = add(&mut g, NodeKind::Multiply);
    let f = add(&mut g, NodeKind::Float(2.0));
    g.connect(uv, noise, 0).unwrap();
    g.connect(noise, inv, 0).unwrap();
    g.connect(inv, 0, 1).unwrap();
    g.connect(tex, mul, 0).unwrap();
    g.connect(col, mul, 1).unwrap();
    g.connect(mul, 0, 0).unwrap();
    g.connect(f, 0, 2).unwrap(); // a float into the vec3 emissive: broadcast
    let c = compile(&g).unwrap();
    assert!(c.transparent, "alpha is driven");
    assert_eq!(c.textures, vec![None]);
    assert!(c.source.contains("value_noise(n1 * 4.0)"), "{}", c.source);
    assert!(c.source.contains("textureSample(tex0, samp0, in_uv)"));
    assert!(
        c.source
            .contains("let emissive: vec3<f32> = vec3<f32>(n7);"),
        "{}",
        c.source
    );
    // Loops and missing outputs are refused.
    assert!(g.connect(mul, tex, 0).is_err(), "would loop");
    let mut no_out = g.clone();
    no_out.nodes.retain(|n| n.kind != NodeKind::Output);
    assert!(compile(&no_out).is_err());
    // Removing a node drops its links; the Output can't be removed.
    g.remove_node(mul);
    assert!(g.links.iter().all(|l| l.from != mul && l.to != mul));
    g.remove_node(0);
    assert!(g.node(0).is_some());
    // Too many textures.
    let mut many = ShaderGraph::default();
    let mut prev = None;
    for _ in 0..5 {
        let t = add(&mut many, NodeKind::Texture(None));
        if let Some(p) = prev {
            let m = add(&mut many, NodeKind::Add);
            many.connect(p, m, 0).unwrap();
            many.connect(t, m, 1).unwrap();
            prev = Some(m);
        } else {
            prev = Some(t);
        }
    }
    many.connect(prev.unwrap(), 0, 0).unwrap();
    assert!(compile(&many).unwrap_err().contains("texture"));
}

#[test]
fn shader_graph_editor_saves_undoes_and_assigns() {
    use becy_editor::shader_graph_edit::*;
    use becy_runtime::shader_graph::*;
    let mut p = project();
    let (rel, id) = create_shader_graph_asset(p.w(), "materials", "Glow").expect("created");
    assert!(rel.ends_with(".shadergraph.ron"));
    scan(&mut p);
    open_graph(p.w(), id).unwrap();
    let mut g = p.w().resource::<ShaderGraphEditor>().graph.clone();
    let t = g.next_id();
    g.nodes.push(GraphNode {
        id: t,
        kind: NodeKind::Time,
        pos: [0.0, 300.0],
    });
    edit_graph(p.w(), g).unwrap();
    let file = p.root.join("assets").join(&rel);
    let on_disk = || ShaderGraph::from_ron(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(
        on_disk().nodes.iter().any(|n| n.kind == NodeKind::Time),
        "saved"
    );
    assert!(p.w().resource::<ShaderGraphEditor>().status.is_ok());
    undo(p.w());
    assert!(
        !on_disk().nodes.iter().any(|n| n.kind == NodeKind::Time),
        "undone on disk"
    );
    redo(p.w());
    assert!(on_disk().nodes.iter().any(|n| n.kind == NodeKind::Time));
    // Use it on the selected cube (one undo step).
    let cube = becy_editor::ops::spawn_preset(p.w(), becy_editor::ops::Preset::Cube, None);
    let cid = *p.w().get::<becy_runtime::EditorId>(cube).unwrap();
    p.w()
        .resource_mut::<becy_editor::state::Selection>()
        .set(cid);
    assign_to_selection(p.w());
    assert_eq!(
        p.w().get::<ShaderGraphRef>(cube).and_then(|r| r.graph),
        Some(id)
    );
    becy_editor::ops::undo(p.w());
    assert!(p.w().get::<ShaderGraphRef>(cube).is_none());
    assert_eq!(shader_id(id), shader_id(id), "stable id");
}

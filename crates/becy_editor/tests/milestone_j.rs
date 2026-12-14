//! Milestone J: audio sources, listener, mixer buses, attenuation, previews.

use becy_editor::EditorCorePlugin;
use becy_editor::audio_edit;
use becy_editor::create::{self, CreateItem, CreateRegistry};
use becy_editor::history::{self, SetResource};
use becy_editor::multiscene;
use becy_editor::ops;
use becy_editor::state::*;
use becy_runtime::audio::{
    AudioBus, AudioCommand, AudioEmitter, AudioListener, AudioMixer, EmitterState, Rolloff,
    attenuation,
};
use becy_runtime::prelude::*;
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::audio::PlaybackMode;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use std::path::PathBuf;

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
    /// A WAV asset registered in the manifest.
    fn clip(&mut self, name: &str, bytes: Vec<u8>) -> AssetUuid {
        let rel = format!("audio/{name}.wav");
        let abs = self.root.join("assets").join(&rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(&abs, bytes).unwrap();
        let id = AssetUuid::new_v4();
        self.w()
            .resource_mut::<AssetManifest>()
            .paths
            .insert(id, rel);
        id
    }
    /// Playback mode, as text (PlaybackMode has no PartialEq).
    fn mode(&mut self, e: Entity) -> Option<String> {
        self.w()
            .get::<PlaybackSettings>(e)
            .map(|s| format!("{:?}", s.mode))
    }
}

fn project() -> Project {
    let root = std::env::temp_dir().join(format!("becy_j_{}", AssetUuid::new_v4().short()));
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
    });
    app.finish();
    app.update();
    let w = app.world_mut();
    let main = root.join("assets/scenes/main.scn.ron");
    multiscene::reset_to_single(w, &main);
    w.resource_mut::<EditorDocument>().scene_path = main;
    app.update();
    Project { app, root }
}

/// A 0.25 s sine wave at amplitude `amp`.
fn sine_wav(amp: f32) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::new(&mut buf, spec).unwrap();
    for i in 0..2000 {
        let s = (i as f32 * 0.2).sin() * amp;
        w.write_sample((s * i16::MAX as f32) as i16).unwrap();
    }
    w.finalize().unwrap();
    buf.into_inner()
}

fn emitter(p: &mut Project, name: &str, em: AudioEmitter, at: Vec3) -> Entity {
    let e = becy_editor::create::empty_object(p.w(), name, None);
    p.w()
        .entity_mut(e)
        .insert((em, Transform::from_translation(at)));
    e
}

#[test]
fn rolloff_curves() {
    assert_eq!(
        attenuation(Rolloff::Logarithmic, 0.5, 1.0, 30.0),
        1.0,
        "full inside min distance"
    );
    assert!(
        (attenuation(Rolloff::Logarithmic, 10.0, 1.0, 30.0) - 0.1).abs() < 1e-5,
        "min / distance"
    );
    assert_eq!(
        attenuation(Rolloff::Logarithmic, 30.0, 1.0, 30.0),
        0.0,
        "silent at max"
    );
    assert!(
        attenuation(Rolloff::Logarithmic, 28.5, 1.0, 30.0) < 1.0 / 28.5,
        "faded towards max"
    );
    assert!((attenuation(Rolloff::Linear, 15.5, 1.0, 30.0) - 0.5).abs() < 1e-5);
    assert_eq!(attenuation(Rolloff::None, 999.0, 1.0, 30.0), 1.0);
}

#[test]
fn mixer_bus_chain() {
    let mut m = AudioMixer::default();
    m.set_volume("Master", 0.5);
    m.set_volume("Music", 0.4);
    assert!(
        (m.effective_volume("Music") - 0.2).abs() < 1e-6,
        "child × parent"
    );
    assert!(
        (m.effective_volume("Nope") - 0.5).abs() < 1e-6,
        "unknown buses play through Master"
    );
    m.buses.push(AudioBus {
        name: "Voices".into(),
        volume: 0.5,
        muted: false,
        parent: "SFX".into(),
        ..Default::default()
    });
    assert!(
        (m.effective_volume("Voices") - 0.25).abs() < 1e-6,
        "nested chain"
    );
    m.set_muted("SFX", true);
    assert_eq!(
        m.effective_volume("Voices"),
        0.0,
        "a muted parent silences children"
    );
    // A cycle doesn't hang.
    m.buses.push(AudioBus {
        name: "A".into(),
        volume: 1.0,
        muted: false,
        parent: "B".into(),
        ..Default::default()
    });
    m.buses.push(AudioBus {
        name: "B".into(),
        volume: 1.0,
        muted: false,
        parent: "A".into(),
        ..Default::default()
    });
    let _ = m.effective_volume("A");
}

#[test]
fn sources_play_only_in_game_with_their_settings() {
    let mut p = project();
    let clip = p.clip("beep", sine_wav(0.5));
    let a = emitter(
        &mut p,
        "Loop",
        AudioEmitter {
            looping: true,
            pitch: 1.5,
            ..AudioEmitter::new(clip)
        },
        Vec3::ZERO,
    );
    let b = emitter(&mut p, "Once", AudioEmitter::new(clip), Vec3::ZERO);
    let c = emitter(
        &mut p,
        "Manual",
        AudioEmitter {
            play_on_start: false,
            ..AudioEmitter::new(clip)
        },
        Vec3::ZERO,
    );
    p.frames(3);
    for e in [a, b, c] {
        assert!(
            p.w().get::<AudioPlayer>(e).is_none(),
            "nothing plays in Edit mode"
        );
    }
    let (a_id, b_id, c_id) = (
        *p.w().get::<EditorId>(a).unwrap(),
        *p.w().get::<EditorId>(b).unwrap(),
        *p.w().get::<EditorId>(c).unwrap(),
    );
    ops::play(p.w());
    p.frames(3);
    let (a, b, c) = (
        find_by_id(p.w(), a_id).unwrap(),
        find_by_id(p.w(), b_id).unwrap(),
        find_by_id(p.w(), c_id).unwrap(),
    );
    assert_eq!(p.mode(a).as_deref(), Some("Loop"));
    assert_eq!(
        p.w().get::<PlaybackSettings>(a).unwrap().speed,
        1.5,
        "pitch → playback speed"
    );
    assert_eq!(
        p.mode(b).as_deref(),
        Some("Remove"),
        "one-off sounds remove their player, never the object"
    );
    assert!(p.w().get::<PlaybackSettings>(b).unwrap().spatial);
    assert!(p.w().get::<AudioPlayer>(c).is_none(), "play_on_start off");

    // Commands from game code.
    p.w().write_message(AudioCommand::Play(c));
    p.w().write_message(AudioCommand::Stop(a));
    p.w().write_message(AudioCommand::OneShot {
        clip,
        position: Some(Vec3::X),
        volume: 0.5,
        bus: "UI".into(),
    });
    p.frames(2);
    assert!(p.w().get::<AudioPlayer>(c).is_some() && p.w().get::<EmitterState>(c).unwrap().playing);
    assert!(
        p.w().get::<AudioPlayer>(a).is_none() && !p.w().get::<EmitterState>(a).unwrap().playing
    );
    let shots = p
        .w()
        .query::<(&Name, &PlaybackSettings)>()
        .iter(p.w())
        .filter(|(n, s)| n.as_str() == "One-shot sound" && matches!(s.mode, PlaybackMode::Despawn))
        .count();
    assert_eq!(
        shots, 1,
        "one-shot: a temporary entity that despawns itself"
    );

    // Never saved; Stop removes it all.
    let snap = becy_runtime::snapshot_scene(p.w());
    let reg = p.w().resource::<AppTypeRegistry>().clone();
    let text = snap.serialize(&reg.read()).unwrap();
    assert!(
        text.contains("AudioEmitter") && !text.contains("bevy_audio::"),
        "playback state leaked:\n{text}"
    );
    ops::stop(p.w());
    p.frames(2);
    assert_eq!(
        p.w()
            .query_filtered::<(), With<AudioPlayer>>()
            .iter(p.w())
            .count(),
        0,
        "Stop silences everything"
    );
}

#[test]
fn gain_is_volume_bus_and_distance() {
    let mut p = project();
    let clip = p.clip("beep", sine_wav(0.5));
    let l = becy_editor::create::empty_object(p.w(), "Ears", None);
    p.w().entity_mut(l).insert(AudioListener::default());
    let far = emitter(
        &mut p,
        "Far",
        AudioEmitter {
            volume: 0.8,
            ..AudioEmitter::new(clip)
        },
        Vec3::new(10.0, 0.0, 0.0),
    );
    let flat = emitter(
        &mut p,
        "Flat",
        AudioEmitter {
            spatial: false,
            bus: "Music".into(),
            ..AudioEmitter::new(clip)
        },
        Vec3::new(100.0, 0.0, 0.0),
    );
    p.w().resource_mut::<AudioMixer>().set_volume("SFX", 0.5);
    p.w().resource_mut::<AudioMixer>().set_volume("Music", 0.3);
    p.frames(3);
    let gain = |p: &mut Project, e: Entity| p.w().get::<EmitterState>(e).unwrap().gain;
    assert!(
        (gain(&mut p, far) - 0.8 * 0.5 * 0.1).abs() < 1e-4,
        "volume × SFX bus × 1/10 rolloff: {}",
        gain(&mut p, far)
    );
    assert!(
        (gain(&mut p, flat) - 0.3).abs() < 1e-4,
        "2D sounds ignore distance"
    );
    p.w().resource_mut::<AudioMixer>().set_muted("Master", true);
    p.frames(1);
    assert_eq!(gain(&mut p, far), 0.0);
}

#[test]
fn mixer_is_saved_undoable_and_reverts_after_play() {
    let mut p = project();
    let w = p.w();
    let mut m = AudioMixer::default();
    m.set_volume("Music", 0.25);
    let _ = history::execute(w, SetResource::new(w, m.clone(), "Edit audio mixer"));
    multiscene::save_all(w).unwrap();
    let path = w.resource::<EditorDocument>().scene_path.clone();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("AudioMixer") && text.contains("0.25"));
    ops::new_scene(w);
    assert_eq!(*w.resource::<AudioMixer>(), AudioMixer::default());
    ops::open_scene(w, &path);
    assert_eq!(*w.resource::<AudioMixer>(), m, "loaded with the scene");
    // A settings menu in the game changes the mixer: restored on Stop.
    ops::play(w);
    w.resource_mut::<AudioMixer>().set_volume("Master", 0.0);
    ops::stop(w);
    assert_eq!(*w.resource::<AudioMixer>(), m);
}

#[test]
fn editor_audio_tools() {
    let mut p = project();
    let clip = p.clip("tone", sine_wav(0.8));
    // Create menu entries.
    let entries = p.w().resource::<CreateRegistry>().entries.clone();
    for path in [
        "Audio/Audio Source",
        "Audio/Music (2D, looping)",
        "Audio/Audio Listener",
    ] {
        let i = entries
            .iter()
            .position(|e| e.path == path)
            .unwrap_or_else(|| panic!("{path}"));
        create::perform(p.w(), CreateItem::Entry(i), None).unwrap();
    }
    assert_eq!(
        p.w()
            .query::<&AudioEmitter>()
            .iter(p.w())
            .filter(|e| !e.spatial && e.looping && e.bus == "Music")
            .count(),
        1
    );
    // Drop an audio asset → a source with that clip (undoable).
    let e = audio_edit::place_audio(p.w(), clip, Some(Vec3::new(1.0, 2.0, 3.0)));
    assert_eq!(p.w().get::<AudioEmitter>(e).unwrap().clip, Some(clip));
    history::undo(p.w());
    assert!(p.w().get_entity(e).is_err());

    // Waveform of the file: peaks near ±0.8.
    let wave = audio_edit::compute_waveform(&p.root.join("assets/audio/tone.wav"), 32).unwrap();
    assert_eq!(wave.len(), 32);
    let peak = wave
        .iter()
        .map(|(lo, hi)| hi.max(-lo))
        .fold(0.0f32, f32::max);
    assert!((peak - 0.8).abs() < 0.05, "peak {peak}");

    // Previews play through an editor-owned emitter, in Edit mode, without touching the scene.
    let src = emitter(
        &mut p,
        "Bell",
        AudioEmitter {
            volume: 0.4,
            ..AudioEmitter::new(clip)
        },
        Vec3::ZERO,
    );
    let objects = p
        .w()
        .query_filtered::<(), With<SceneObject>>()
        .iter(p.w())
        .count();
    audio_edit::preview_object(p.w(), src);
    p.frames(1);
    let id = *p.w().get::<EditorId>(src).unwrap();
    assert_eq!(
        audio_edit::previewing(p.w()),
        Some(audio_edit::PreviewSource::Object(id))
    );
    let previews: Vec<(AudioEmitter, bool)> = p.w().query_filtered::<(&AudioEmitter, Has<AudioPlayer>), With<becy_editor::runtime_session::EditorOwned>>().iter(p.w()).map(|(e, h)| (e.clone(), h)).collect();
    assert_eq!(previews.len(), 1);
    assert!(
        previews[0].1 && !previews[0].0.spatial && previews[0].0.volume == 0.4,
        "same settings, 2D"
    );
    assert_eq!(
        p.w()
            .query_filtered::<(), With<SceneObject>>()
            .iter(p.w())
            .count(),
        objects,
        "no scene object added"
    );
    assert!(
        p.w().get::<AudioPlayer>(src).is_none(),
        "the scene's source itself stays silent in Edit mode"
    );
    audio_edit::preview_asset(p.w(), clip);
    assert_eq!(
        audio_edit::previewing(p.w()),
        Some(audio_edit::PreviewSource::Asset(clip)),
        "one preview at a time"
    );
    audio_edit::stop_preview(p.w());
    assert_eq!(audio_edit::previewing(p.w()), None);

    // Mixer panel draws.
    let ctx = bevy_egui::egui::Context::default();
    for _ in 0..2 {
        let mut out = ctx.run_ui(bevy_egui::egui::RawInput::default(), |ui| {
            audio_edit::mixer_ui(p.w(), ui)
        });
        out.textures_delta.clear();
    }
}

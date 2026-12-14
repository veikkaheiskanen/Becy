//! Audio: sources, a listener, mixer buses and distance attenuation, on top
//! of `bevy_audio`.
//!
//! * [`AudioEmitter`] ("Audio Source"): a clip (audio asset by id) with
//!   volume, pitch, loop, play-on-start, mixer bus, and optional 3D
//!   (spatial) playback with min/max distance and a rolloff curve.
//! * [`AudioListener`]: where the "ears" are. Without one, the active game
//!   camera listens (the editor camera while previewing).
//! * [`AudioMixer`]: named buses (Master → Music / SFX / UI…) with volume and
//!   mute, saved with the scene; scripts change it for settings menus.
//! * [`AudioCommand`]: play / stop / pause / resume an emitter, or a
//!   fire-and-forget one-shot.
//!
//! Playback uses Bevy's `AudioPlayer`, `PlaybackSettings` and sinks, which
//! are runtime state and never saved. Every frame the final gain
//! (`volume × bus × attenuation`) and pitch are pushed to the sink.
//!
//! **Spatial audio**: rodio's spatial sink has a built-in `1/d²` falloff.
//! To get Becy's min/max distance curves while keeping stereo panning, the
//! sink is fed listener-relative positions at unit distance (direction
//! only), and the attenuation is applied through the sink volume.

use crate::inspect::{ComponentCategory, DisplayName, InspectorRange, Slider};
use crate::{AssetFilter, AssetManifest, AssetUuid};
use bevy::audio::{AudioSink, AudioSinkPlayback, PlaybackMode, SpatialAudioSink, Volume};
use bevy::prelude::*;

// ============================================================ data

#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Default, Clone)]
pub enum Rolloff {
    /// Natural falloff: full volume up to `min_distance`, then
    /// `min / distance`, silent beyond `max_distance`.
    #[default]
    Logarithmic,
    /// Straight fade from `min_distance` (full) to `max_distance` (silent).
    Linear,
    /// Same volume at any distance (panning only).
    None,
}

/// Gain (0..1) at `distance` for a rolloff curve.
pub fn attenuation(rolloff: Rolloff, distance: f32, min: f32, max: f32) -> f32 {
    let min = min.max(0.001);
    let max = max.max(min);
    match rolloff {
        Rolloff::None => 1.0,
        _ if distance <= min => 1.0,
        _ if distance >= max => 0.0,
        Rolloff::Linear => 1.0 - (distance - min) / (max - min),
        Rolloff::Logarithmic => {
            // Inverse distance, faded to exactly 0 over the last 10% before max.
            let inv = min / distance;
            let fade = ((max - distance) / (0.1 * max)).clamp(0.0, 1.0);
            inv * fade
        }
    }
}

/// Plays an audio clip from this object.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Audio"), @DisplayName("Audio Source"))]
pub struct AudioEmitter {
    #[reflect(@AssetFilter("Audio"))]
    pub clip: Option<AssetUuid>,
    #[reflect(@InspectorRange::new(0.0, 2.0), @Slider)]
    pub volume: f32,
    /// Playback speed (also changes the pitch). 1 = normal.
    #[reflect(@InspectorRange::new(0.1, 4.0), @Slider)]
    pub pitch: f32,
    pub looping: bool,
    /// Start playing when the game starts (or when spawned during play).
    pub play_on_start: bool,
    /// Mixer bus (see the scene's Audio Mixer).
    pub bus: String,
    /// 3D sound: panned and attenuated by distance to the listener.
    pub spatial: bool,
    /// Full volume up to this distance (metres).
    #[reflect(@InspectorRange::new(0.0, 1000.0))]
    pub min_distance: f32,
    /// Silent beyond this distance.
    #[reflect(@InspectorRange::new(0.0, 10000.0))]
    pub max_distance: f32,
    pub rolloff: Rolloff,
    /// Alternative clips: each play picks one of `clip` + these at random
    /// (footsteps, impacts).
    #[reflect(default, @AssetFilter("Audio"), @crate::inspect::Category("Variation"))]
    pub variations: Vec<AssetUuid>,
    /// Random pitch change per play (0.1 = ±10 %).
    #[reflect(default, @crate::inspect::Category("Variation"), @InspectorRange::new(0.0, 0.5), @Slider)]
    pub pitch_variation: f32,
    /// Random volume change per play (0.2 = −20 % … +0).
    #[reflect(default, @crate::inspect::Category("Variation"), @InspectorRange::new(0.0, 1.0), @Slider)]
    pub volume_variation: f32,
    /// Doppler effect strength (0 = off, 1 = physical): pitch rises as the
    /// sound and listener approach each other.
    #[reflect(default, @crate::inspect::Category("3D"), @InspectorRange::new(0.0, 2.0), @Slider)]
    pub doppler: f32,
    /// Muffle the sound when geometry (colliders) blocks the line to the listener.
    #[reflect(default, @crate::inspect::Category("3D"))]
    pub occlusion: bool,
}

impl Default for AudioEmitter {
    fn default() -> Self {
        Self {
            clip: None,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            play_on_start: true,
            bus: "SFX".into(),
            spatial: true,
            min_distance: 1.0,
            max_distance: 30.0,
            rolloff: Rolloff::Logarithmic,
            variations: Vec::new(),
            pitch_variation: 0.0,
            volume_variation: 0.0,
            doppler: 0.0,
            occlusion: false,
        }
    }
}

/// Small deterministic random numbers (xorshift) for per-play variation.
fn next_random(state: &mut u64) -> f32 {
    let mut x = *state | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

/// The clip and pitch/volume factors for one play of `e`.
pub fn pick_variation(e: &AudioEmitter, rng: &mut u64) -> (Option<AssetUuid>, f32, f32) {
    let pool: Vec<AssetUuid> = e
        .clip
        .into_iter()
        .chain(e.variations.iter().copied())
        .collect();
    let clip = if pool.is_empty() {
        None
    } else {
        Some(pool[(next_random(rng) * pool.len() as f32) as usize % pool.len()])
    };
    let pitch = 1.0 + (next_random(rng) * 2.0 - 1.0) * e.pitch_variation.clamp(0.0, 0.9);
    let volume = 1.0 - next_random(rng) * e.volume_variation.clamp(0.0, 1.0);
    (clip, pitch, volume)
}

impl AudioEmitter {
    pub fn new(clip: AssetUuid) -> Self {
        Self {
            clip: Some(clip),
            ..default()
        }
    }
}

/// Where sound is heard from. One per scene (the camera, usually).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Clone, @ComponentCategory("Audio"))]
pub struct AudioListener {
    /// Distance between the ears (metres), for stereo panning.
    #[reflect(@InspectorRange::new(0.01, 2.0))]
    pub ear_gap: f32,
}

impl Default for AudioListener {
    fn default() -> Self {
        Self { ear_gap: 0.2 }
    }
}

#[derive(Reflect, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct AudioBus {
    pub name: String,
    #[reflect(@InspectorRange::new(0.0, 2.0), @Slider)]
    pub volume: f32,
    pub muted: bool,
    /// Parent bus (empty = top level). Volumes multiply down the chain.
    pub parent: String,
    /// Ducking: lower this bus while anything plays on that bus (e.g. Music
    /// ducks under "Dialogue"). Empty = off.
    #[reflect(default)]
    pub duck_when: String,
    /// Volume multiplier while ducked.
    #[reflect(default, @InspectorRange::new(0.0, 1.0), @Slider)]
    pub duck_volume: f32,
    /// Seconds to fade in and out of ducking.
    #[reflect(default, @InspectorRange::new(0.0, 5.0))]
    pub duck_fade: f32,
    /// Low/high cut, bass/treble EQ and reverb (applied to sounds started on
    /// this bus or its children; see `audio_fx`).
    #[reflect(default)]
    pub effects: crate::audio_fx::BusEffects,
}

impl Default for AudioBus {
    fn default() -> Self {
        Self {
            name: "Bus".into(),
            volume: 1.0,
            muted: false,
            parent: "Master".into(),
            duck_when: String::new(),
            duck_volume: 0.3,
            duck_fade: 0.3,
            effects: Default::default(),
        }
    }
}

/// A bus level inside a [`MixerSnapshot`].
#[derive(Reflect, Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct BusLevel {
    pub bus: String,
    #[reflect(@InspectorRange::new(0.0, 2.0), @Slider)]
    pub volume: f32,
}

/// Named bus volumes to fade to (`AudioCommand::Snapshot`): "Paused",
/// "Underwater", "Combat"…
#[derive(Reflect, Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct MixerSnapshot {
    pub name: String,
    pub levels: Vec<BusLevel>,
}

/// Mixer buses (saved with the primary scene, or project-wide when
/// Project Settings › Audio › Project mixer is on).
#[derive(Resource, Reflect, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[reflect(Resource, Default, Clone)]
#[serde(default)]
pub struct AudioMixer {
    pub buses: Vec<AudioBus>,
    #[reflect(default)]
    pub snapshots: Vec<MixerSnapshot>,
}

impl Default for AudioMixer {
    fn default() -> Self {
        let bus = |name: &str, parent: &str| AudioBus {
            name: name.into(),
            parent: parent.into(),
            ..default()
        };
        Self {
            buses: vec![
                bus("Master", ""),
                bus("Music", "Master"),
                bus("SFX", "Master"),
                bus("UI", "Master"),
            ],
            snapshots: Vec::new(),
        }
    }
}

impl AudioMixer {
    pub fn bus(&self, name: &str) -> Option<&AudioBus> {
        self.buses.iter().find(|b| b.name == name)
    }
    /// Volume of a bus including its parents (0 if any is muted). Unknown
    /// buses play through Master.
    pub fn effective_volume(&self, name: &str) -> f32 {
        let mut v = 1.0;
        let mut cur = if self.bus(name).is_some() {
            name.to_string()
        } else {
            "Master".to_string()
        };
        for _ in 0..16 {
            let Some(b) = self.bus(&cur) else { break };
            if b.muted {
                return 0.0;
            }
            v *= b.volume.max(0.0);
            if b.parent.is_empty() || b.parent == b.name {
                break;
            }
            cur = b.parent.clone();
        }
        v
    }
    pub fn set_volume(&mut self, name: &str, volume: f32) {
        if let Some(b) = self.buses.iter_mut().find(|b| b.name == name) {
            b.volume = volume.max(0.0);
        }
    }
    pub fn set_muted(&mut self, name: &str, muted: bool) {
        if let Some(b) = self.buses.iter_mut().find(|b| b.name == name) {
            b.muted = muted;
        }
    }
}

/// Control playback from game code: `MessageWriter<AudioCommand>`.
#[derive(Message, Clone, Debug, PartialEq)]
pub enum AudioCommand {
    Play(Entity),
    Stop(Entity),
    Pause(Entity),
    Resume(Entity),
    /// Play a clip once, optionally at a position (3D), then clean up.
    OneShot {
        clip: AssetUuid,
        position: Option<Vec3>,
        volume: f32,
        bus: String,
    },
    /// Fade the mixer to a named snapshot over `fade` seconds.
    Snapshot {
        name: String,
        fade: f32,
    },
}

/// Live playback state of an emitter (not saved).
#[derive(Component, Debug, Clone)]
pub struct EmitterState {
    /// Playback was requested (the sink may still be loading).
    pub playing: bool,
    pub paused: bool,
    /// Last gain sent to the sink (volume × bus × attenuation), for meters/debug.
    pub gain: f32,
    started: bool,
    /// Per-play variation factors.
    pub pitch_factor: f32,
    pub volume_factor: f32,
    /// Current Doppler pitch factor and occlusion volume factor (smoothed).
    pub doppler_factor: f32,
    pub occlusion_factor: f32,
    last_pos: Option<Vec3>,
    rng: u64,
}

impl Default for EmitterState {
    fn default() -> Self {
        Self {
            playing: false,
            paused: false,
            gain: 0.0,
            started: false,
            pitch_factor: 1.0,
            volume_factor: 1.0,
            doppler_factor: 1.0,
            occlusion_factor: 1.0,
            last_pos: None,
            rng: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl EmitterState {
    fn seeded(e: Entity) -> Self {
        Self {
            rng: (e.to_bits() ^ 0x9E37_79B9_7F4A_7C15).max(1),
            ..default()
        }
    }
}

/// Runtime-spawned one-shot sounds (not scene objects).
#[derive(Component)]
pub struct OneShotSound {
    pub(crate) emitter: AudioEmitter,
}

// ============================================================ playback

fn playback_bundle(
    e: &AudioEmitter,
    handle: Handle<bevy::audio::AudioSource>,
    one_shot: bool,
) -> impl Bundle {
    let mode = if e.looping {
        PlaybackMode::Loop
    } else if one_shot {
        PlaybackMode::Despawn
    } else {
        // Remove the player when done; never despawn a scene object.
        PlaybackMode::Remove
    };
    (
        AudioPlayer(handle),
        PlaybackSettings {
            mode,
            volume: Volume::Linear(0.0),
            speed: e.pitch.max(0.01),
            spatial: e.spatial,
            ..default()
        },
    )
}

/// Start an emitter now (used by commands, play-on-start and the editor).
pub fn start_emitter(
    commands: &mut Commands,
    entity: Entity,
    e: &AudioEmitter,
    manifest: &AssetManifest,
    server: &AssetServer,
) -> bool {
    start_clip(commands, entity, e, e.clip, manifest, server)
}

fn start_clip(
    commands: &mut Commands,
    entity: Entity,
    e: &AudioEmitter,
    clip: Option<AssetUuid>,
    manifest: &AssetManifest,
    server: &AssetServer,
) -> bool {
    let Some(path) = clip.and_then(|id| manifest.path(id)) else {
        warn!("Audio Source on {entity}: no clip (or unknown clip asset)");
        return false;
    };
    let handle = server.load(path.to_string());
    commands
        .entity(entity)
        .remove::<(
            AudioPlayer,
            AudioPlayer<crate::audio_fx::FxAudio>,
            crate::audio_fx::PendingFx,
            PlaybackSettings,
            AudioSink,
            SpatialAudioSink,
        )>()
        .insert(playback_bundle(e, handle, false));
    true
}

/// Start with a random variation (clip, pitch, volume) recorded in `st`.
fn start_varied(
    commands: &mut Commands,
    entity: Entity,
    e: &AudioEmitter,
    st: &mut EmitterState,
    manifest: &AssetManifest,
    server: &AssetServer,
) -> bool {
    let (clip, pitch, volume) = pick_variation(e, &mut st.rng);
    st.pitch_factor = pitch;
    st.volume_factor = volume;
    start_clip(commands, entity, e, clip, manifest, server)
}

fn stop_emitter(commands: &mut Commands, entity: Entity) {
    if let Ok(mut ec) = commands.get_entity(entity) {
        ec.try_remove::<(
            AudioPlayer,
            AudioPlayer<crate::audio_fx::FxAudio>,
            crate::audio_fx::PendingFx,
            PlaybackSettings,
            AudioSink,
            SpatialAudioSink,
        )>();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_commands(
    mut commands: Commands,
    mut reader: MessageReader<AudioCommand>,
    mut emitters: Query<(&AudioEmitter, &mut EmitterState)>,
    sinks: Query<(Option<&AudioSink>, Option<&SpatialAudioSink>)>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    mut snapshot_requests: MessageWriter<SnapshotRequest>,
) {
    for cmd in reader.read() {
        match cmd {
            AudioCommand::Play(e) => {
                if let Ok((em, mut st)) = emitters.get_mut(*e) {
                    st.playing = start_varied(&mut commands, *e, em, &mut st, &manifest, &server);
                    st.paused = false;
                }
            }
            AudioCommand::Stop(e) => {
                stop_emitter(&mut commands, *e);
                if let Ok((_, mut st)) = emitters.get_mut(*e) {
                    st.playing = false;
                    st.paused = false;
                }
            }
            AudioCommand::Pause(e) | AudioCommand::Resume(e) => {
                let pause = matches!(cmd, AudioCommand::Pause(_));
                if let Ok((_, mut st)) = emitters.get_mut(*e) {
                    st.paused = pause;
                }
                if let Ok((a, s)) = sinks.get(*e) {
                    if let Some(a) = a {
                        if pause { a.pause() } else { a.play() }
                    }
                    if let Some(s) = s {
                        if pause { s.pause() } else { s.play() }
                    }
                }
            }
            AudioCommand::Snapshot { name, fade } => {
                snapshot_requests.write(SnapshotRequest {
                    name: name.clone(),
                    fade: *fade,
                });
            }
            AudioCommand::OneShot {
                clip,
                position,
                volume,
                bus,
            } => {
                let Some(path) = manifest.path(*clip) else {
                    warn!("One-shot sound: unknown clip asset {}", clip.short());
                    continue;
                };
                let em = AudioEmitter {
                    clip: Some(*clip),
                    volume: *volume,
                    bus: bus.clone(),
                    spatial: position.is_some(),
                    looping: false,
                    ..default()
                };
                commands.spawn((
                    Name::new("One-shot sound"),
                    Transform::from_translation(position.unwrap_or_default()),
                    playback_bundle(&em, server.load(path.to_string()), true),
                    OneShotSound { emitter: em },
                ));
            }
        }
    }
}

/// Emitters get their runtime state; play-on-start sources start when the
/// game runs (and when spawned during play).
fn play_on_start(
    mut commands: Commands,
    mut emitters: Query<(Entity, &AudioEmitter, Option<&mut EmitterState>)>,
    manifest: Res<AssetManifest>,
    server: Res<AssetServer>,
    running: Res<GameRunning>,
) {
    for (e, em, st) in &mut emitters {
        let Some(mut st) = st else {
            commands.entity(e).insert(EmitterState::seeded(e));
            continue;
        };
        if running.0 && !st.started {
            st.started = true;
            if em.play_on_start {
                st.playing = start_varied(&mut commands, e, em, &mut st, &manifest, &server);
            }
        }
    }
}

/// Whether gameplay is running (play-on-start and pausing follow it).
#[derive(Resource, Default)]
pub struct GameRunning(pub bool);

fn track_game_running(
    state: Res<State<crate::PlayState>>,
    next: Res<NextState<crate::PlayState>>,
    step: Res<crate::StepRequest>,
    mut running: ResMut<GameRunning>,
) {
    let r = crate::gameplay_should_run(state, next, step);
    if running.0 != r {
        running.0 = r;
    }
}

/// Speed of sound (m/s), for the Doppler effect.
const SPEED_OF_SOUND: f32 = 343.0;

/// Doppler pitch factor: listener and source velocities (m/s), `dir` = unit
/// vector from the listener to the source, `strength` 0..2.
pub fn doppler_factor(listener_vel: Vec3, source_vel: Vec3, dir: Vec3, strength: f32) -> f32 {
    let approach_l = listener_vel.dot(dir); // listener moving toward the source
    let away_s = source_vel.dot(dir); // source moving away from the listener
    let f = (SPEED_OF_SOUND + approach_l) / (SPEED_OF_SOUND + away_s).max(1.0);
    (1.0 + (f - 1.0) * strength).clamp(0.5, 2.0)
}

/// Bus ducking factors, smoothed over time (bus name → multiplier).
#[derive(Resource, Default, Debug)]
pub struct DuckState(pub std::collections::HashMap<String, f32>);

/// Duck factor of a bus including its parents.
fn duck_chain(mixer: &AudioMixer, duck: &DuckState, bus: &str) -> f32 {
    let mut f = 1.0;
    let mut cur = if mixer.bus(bus).is_some() {
        bus.to_string()
    } else {
        "Master".to_string()
    };
    for _ in 0..16 {
        f *= duck.0.get(&cur).copied().unwrap_or(1.0);
        let Some(b) = mixer.bus(&cur) else { break };
        if b.parent.is_empty() || b.parent == b.name {
            break;
        }
        cur = b.parent.clone();
    }
    f
}

/// Final gain and pitch for every playing sound; spatial sinks get
/// listener-relative unit-distance positions (see the module docs).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn apply_gain(
    mixer: Res<AudioMixer>,
    mut duck: ResMut<DuckState>,
    time: Res<Time<Real>>,
    mut emitters: Query<
        (
            Entity,
            &AudioEmitter,
            &GlobalTransform,
            Option<&mut EmitterState>,
            Option<&mut AudioSink>,
            Option<&mut SpatialAudioSink>,
        ),
        Without<OneShotSound>,
    >,
    mut one_shots: Query<(
        &OneShotSound,
        &GlobalTransform,
        Option<&mut AudioSink>,
        Option<&mut SpatialAudioSink>,
    )>,
    listeners: Query<(Entity, &GlobalTransform, &AudioListener)>,
    cameras: Query<(&GlobalTransform, &Camera, Has<crate::GameCamera>)>,
    spatial_query: Option<avian3d::prelude::SpatialQuery>,
    mut last_listener: Local<Option<Vec3>>,
) {
    let dt = time.delta_secs().max(1e-4);
    let listener_entity = listeners.iter().next().map(|(e, ..)| e);
    let listener = listeners
        .iter()
        .next()
        .map(|(_, gt, l)| (*gt, l.ear_gap))
        .or_else(|| {
            cameras
                .iter()
                .filter(|(_, c, _)| c.is_active)
                .max_by_key(|(_, c, game)| (*game, c.order))
                .map(|(gt, _, _)| (*gt, 0.2))
        });
    let listener_vel = match (listener, *last_listener) {
        (Some((l, _)), Some(prev)) => (l.translation() - prev) / dt,
        _ => Vec3::ZERO,
    };
    *last_listener = listener.map(|(l, _)| l.translation());

    // Ducking: which buses are sounding, then smooth each bus's factor.
    let mut active: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (_, em, _, st, a, s) in &emitters {
        if st.is_some_and(|st| st.playing && !st.paused) && (a.is_some() || s.is_some()) {
            active.insert(em.bus.clone());
        }
    }
    for (shot, ..) in &one_shots {
        active.insert(shot.emitter.bus.clone());
    }
    for b in &mixer.buses {
        let target = if !b.duck_when.is_empty() && active.contains(&b.duck_when) {
            b.duck_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let cur = duck.0.get(&b.name).copied().unwrap_or(1.0);
        let rate = if b.duck_fade > 0.0 {
            dt / b.duck_fade
        } else {
            1.0
        };
        let next = cur + (target - cur) * rate.min(1.0);
        if (next - cur).abs() > 1e-5 || !duck.0.contains_key(&b.name) {
            duck.0.insert(b.name.clone(), next);
        }
    }

    let gain_of = |em: &AudioEmitter, pos: Vec3| -> (f32, Option<(Vec3, Vec3, Vec3)>) {
        let bus = mixer.effective_volume(&em.bus) * duck_chain(&mixer, &duck, &em.bus);
        let mut gain = em.volume.max(0.0) * bus;
        let mut spatial = None;
        if em.spatial {
            if let Some((l, gap)) = listener {
                let rel = pos - l.translation();
                let d = rel.length();
                gain *= attenuation(em.rolloff, d, em.min_distance, em.max_distance);
                // Unit-distance direction, in a listener-centred frame.
                let dir = if d > 1e-4 { rel / d } else { *l.forward() };
                let right = *l.right() * (gap * 0.5).min(0.45);
                spatial = Some((dir, -right, right));
            }
        }
        (gain, spatial)
    };
    for (e, em, gt, st, sink, spatial_sink) in &mut emitters {
        let pos = gt.translation();
        let (mut gain, spatial) = gain_of(em, pos);
        let mut speed = em.pitch.max(0.01);
        if let Some(mut st) = st {
            // Doppler: relative radial speed of source and listener.
            let source_vel = st.last_pos.map(|p| (pos - p) / dt).unwrap_or(Vec3::ZERO);
            st.last_pos = Some(pos);
            if em.spatial && em.doppler > 0.0 {
                if let Some((l, _)) = listener {
                    let dir = (pos - l.translation())
                        .try_normalize()
                        .unwrap_or(Vec3::NEG_Z);
                    let target = doppler_factor(listener_vel, source_vel, dir, em.doppler);
                    st.doppler_factor += (target - st.doppler_factor) * (dt * 10.0).min(1.0);
                }
            } else {
                st.doppler_factor = 1.0;
            }
            // Occlusion: a collider between the listener and the source muffles it.
            if em.spatial && em.occlusion {
                let blocked = match (listener, spatial_query.as_ref()) {
                    (Some((l, _)), Some(q)) => {
                        let from = l.translation();
                        let to = pos - from;
                        let d = to.length();
                        match Dir3::new(to) {
                            Ok(dir) if d > 0.05 => {
                                let filter =
                                    avian3d::prelude::SpatialQueryFilter::from_excluded_entities(
                                        listener_entity.into_iter().chain([e]),
                                    );
                                q.cast_ray(from, dir, d - 0.05, true, &filter).is_some()
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                };
                let target = if blocked { 0.35 } else { 1.0 };
                st.occlusion_factor += (target - st.occlusion_factor) * (dt * 8.0).min(1.0);
            } else {
                st.occlusion_factor = 1.0;
            }
            gain *= st.volume_factor * st.occlusion_factor;
            speed *= st.pitch_factor * st.doppler_factor;
            if st.gain != gain {
                st.gain = gain;
            }
        }
        if let Some(mut s) = sink {
            s.set_volume(Volume::Linear(gain));
            s.set_speed(speed);
        }
        if let Some(mut s) = spatial_sink {
            s.set_volume(Volume::Linear(gain));
            s.set_speed(speed);
            if let Some((dir, l, r)) = spatial {
                s.set_emitter_position(dir);
                s.set_ears_position(l, r);
            }
        }
    }
    for (shot, gt, sink, spatial_sink) in &mut one_shots {
        let (gain, spatial) = gain_of(&shot.emitter, gt.translation());
        if let Some(mut s) = sink {
            s.set_volume(Volume::Linear(gain));
        }
        if let Some(mut s) = spatial_sink {
            s.set_volume(Volume::Linear(gain));
            if let Some((dir, l, r)) = spatial {
                s.set_emitter_position(dir);
                s.set_ears_position(l, r);
            }
        }
    }
}

/// Fade request for a mixer snapshot (from `AudioCommand::Snapshot`).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct SnapshotRequest {
    pub name: String,
    pub fade: f32,
}

/// A running snapshot fade: (bus, from, to), elapsed, duration.
#[derive(Resource, Default, Debug)]
pub struct SnapshotFade(Option<(Vec<(String, f32, f32)>, f32, f32)>);

fn run_snapshots(
    mut requests: MessageReader<SnapshotRequest>,
    mut mixer: ResMut<AudioMixer>,
    mut fade: ResMut<SnapshotFade>,
    time: Res<Time<Real>>,
) {
    for r in requests.read() {
        let Some(snap) = mixer.snapshots.iter().find(|s| s.name == r.name).cloned() else {
            warn!("Audio snapshot '{}' doesn't exist in the mixer", r.name);
            continue;
        };
        let targets: Vec<(String, f32, f32)> = snap
            .levels
            .iter()
            .filter_map(|l| {
                mixer
                    .bus(&l.bus)
                    .map(|b| (l.bus.clone(), b.volume, l.volume.max(0.0)))
            })
            .collect();
        fade.0 = Some((targets, 0.0, r.fade.max(0.0)));
    }
    let Some((targets, elapsed, duration)) = fade.0.as_mut() else {
        return;
    };
    *elapsed += time.delta_secs();
    let s = if *duration <= 0.0 {
        1.0
    } else {
        (*elapsed / *duration).min(1.0)
    };
    for (bus, from, to) in targets.iter() {
        let v = from + (to - from) * s;
        if mixer.bus(bus).is_some_and(|b| (b.volume - v).abs() > 1e-6) {
            mixer.set_volume(bus, v);
        }
    }
    if s >= 1.0 {
        fade.0 = None;
    }
}

/// Project-wide mixer (Project Settings › Audio): while editing, the live
/// mixer always equals it; when the game starts it's copied in once (so
/// snapshots and scripts can change volumes during play).
fn apply_project_mixer(
    settings: Option<Res<crate::project::ProjectSettings>>,
    running: Res<GameRunning>,
    mut mixer: ResMut<AudioMixer>,
    mut was_running: Local<bool>,
) {
    let Some(settings) = settings else { return };
    let Some(project) = settings
        .audio
        .mixer
        .as_ref()
        .filter(|_| settings.audio.project_mixer)
    else {
        *was_running = running.0;
        return;
    };
    let starting = running.0 && !*was_running;
    *was_running = running.0;
    if (!running.0 || starting) && *mixer != *project {
        *mixer = project.clone();
    }
}

/// Pause every game sound while the game is paused, resume after.
fn follow_pause(
    running: Res<GameRunning>,
    sinks: Query<(&EmitterState, Option<&AudioSink>, Option<&SpatialAudioSink>)>,
    shots: Query<(Option<&AudioSink>, Option<&SpatialAudioSink>), With<OneShotSound>>,
) {
    if !running.is_changed() {
        return;
    }
    let pause = !running.0;
    let apply = |a: Option<&AudioSink>, s: Option<&SpatialAudioSink>, keep_paused: bool| {
        let p = pause || keep_paused;
        if let Some(a) = a {
            if p { a.pause() } else { a.play() }
        }
        if let Some(s) = s {
            if p { s.pause() } else { s.play() }
        }
    };
    for (st, a, s) in &sinks {
        apply(a, s, st.paused);
    }
    for (a, s) in &shots {
        apply(a, s, false);
    }
}

/// Sinks appear when a clip has finished loading, possibly while the game
/// is paused (or the emitter was paused): start those paused too.
fn pause_new_sinks(
    running: Res<GameRunning>,
    sinks: Query<
        (
            Option<&EmitterState>,
            Option<&AudioSink>,
            Option<&SpatialAudioSink>,
        ),
        Or<(Added<AudioSink>, Added<SpatialAudioSink>)>,
    >,
) {
    for (st, a, s) in &sinks {
        if running.0 && !st.is_some_and(|st| st.paused) {
            continue;
        }
        if let Some(a) = a {
            a.pause();
        }
        if let Some(s) = s {
            s.pause();
        }
    }
}

/// Emitters whose player was removed after the clip ended are not playing.
fn mark_finished(
    mut removed: RemovedComponents<AudioPlayer>,
    mut removed_fx: RemovedComponents<AudioPlayer<crate::audio_fx::FxAudio>>,
    mut states: Query<&mut EmitterState>,
    still: Query<
        (),
        Or<(
            With<AudioPlayer>,
            With<AudioPlayer<crate::audio_fx::FxAudio>>,
            With<crate::audio_fx::PendingFx>,
        )>,
    >,
) {
    for e in removed.read().chain(removed_fx.read()) {
        // (Routed through effects: it's still playing.)
        if still.contains(e) {
            continue;
        }
        if let Ok(mut st) = states.get_mut(e) {
            st.playing = false;
        }
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<Rolloff>()
        .register_type::<AudioEmitter>()
        .register_type::<AudioListener>()
        .register_type::<AudioBus>()
        .register_type::<AudioMixer>()
        .init_resource::<AudioMixer>()
        .init_resource::<GameRunning>()
        .init_resource::<DuckState>()
        .init_resource::<SnapshotFade>()
        .add_message::<SnapshotRequest>()
        .register_type::<BusLevel>()
        .register_type::<MixerSnapshot>()
        .add_message::<AudioCommand>()
        .add_systems(First, track_game_running.after(crate::PlayClockSystems))
        .add_systems(
            Update,
            (play_on_start, handle_commands, run_snapshots, follow_pause)
                .chain()
                .after(crate::GameplaySet),
        )
        .add_systems(First, apply_project_mixer.after(track_game_running))
        .add_systems(Last, (mark_finished, apply_gain, pause_new_sinks))
        // Sounds start in this chain; route them before Bevy's PostUpdate playback.
        .add_systems(
            Update,
            (
                crate::audio_fx::route_through_effects,
                crate::audio_fx::resolve_pending_fx,
            )
                .chain()
                .after(follow_pause),
        );
    crate::audio_fx::plugin(app);
    if !app
        .world()
        .contains_resource::<Assets<bevy::audio::AudioSource>>()
    {
        app.init_asset::<bevy::audio::AudioSource>();
    }
}

//! Mixer bus effects: low cut, high cut, bass / treble EQ and reverb.
//!
//! `bevy_audio` has no effect graph, so effects are rendered when a sound
//! starts on a bus with effects: the clip is decoded once, run through the
//! effects of its bus and every parent bus (child first), and played as an
//! [`FxAudio`] asset (a Bevy [`Decodable`]). Results are cached per clip and
//! effect settings. Changing a bus's effects applies to sounds started
//! afterwards; volume, ducking and snapshots stay live as before.

use bevy::audio::{AudioPlayer, AudioSource, ChannelCount, Decodable, SampleRate, Source};
use bevy::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Effects of one bus. All off by default.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[reflect(Default, Clone)]
#[serde(default)]
pub struct BusEffects {
    /// Remove rumble below this frequency (Hz, 0 = off).
    #[reflect(@crate::inspect::InspectorRange::new(0.0, 2000.0))]
    pub low_cut_hz: f32,
    /// Muffle above this frequency (Hz, 0 = off): "underwater", "behind a wall".
    #[reflect(@crate::inspect::InspectorRange::new(0.0, 20000.0))]
    pub high_cut_hz: f32,
    /// Low shelf gain (dB) below ~200 Hz.
    #[reflect(@crate::inspect::InspectorRange::new(-24.0, 24.0))]
    pub bass_db: f32,
    /// High shelf gain (dB) above ~4 kHz.
    #[reflect(@crate::inspect::InspectorRange::new(-24.0, 24.0))]
    pub treble_db: f32,
    /// Reverb wet level (0 = off, 1 = as loud as the dry sound).
    #[reflect(@crate::inspect::InspectorRange::new(0.0, 1.0), @crate::inspect::Slider)]
    pub reverb: f32,
    /// Reverb decay time (seconds to fall by 60 dB): small room 0.4, hall 2.5.
    #[reflect(@crate::inspect::InspectorRange::new(0.1, 8.0))]
    pub reverb_decay: f32,
}

impl Default for BusEffects {
    fn default() -> Self {
        Self {
            low_cut_hz: 0.0,
            high_cut_hz: 0.0,
            bass_db: 0.0,
            treble_db: 0.0,
            reverb: 0.0,
            reverb_decay: 1.2,
        }
    }
}

impl BusEffects {
    pub fn is_active(&self) -> bool {
        self.low_cut_hz > 0.0
            || self.high_cut_hz > 0.0
            || self.bass_db.abs() > 0.01
            || self.treble_db.abs() > 0.01
            || self.reverb > 0.0
    }
    fn key(&self) -> [u32; 6] {
        [
            self.low_cut_hz,
            self.high_cut_hz,
            self.bass_db,
            self.treble_db,
            self.reverb,
            self.reverb_decay,
        ]
        .map(f32::to_bits)
    }
}

// ------------------------------------------------------------ DSP

/// A biquad filter (RBJ audio EQ cookbook), direct form I, one channel.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    fn new(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }
    fn w(freq: f32, rate: f32) -> (f32, f32) {
        let w0 = 2.0 * std::f32::consts::PI * (freq / rate).clamp(1e-5, 0.49);
        (w0.cos(), w0.sin())
    }
    pub fn low_pass(freq: f32, rate: f32) -> Self {
        let (c, s) = Self::w(freq, rate);
        let alpha = s / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        Self::new(
            (1.0 - c) / 2.0,
            1.0 - c,
            (1.0 - c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }
    pub fn high_pass(freq: f32, rate: f32) -> Self {
        let (c, s) = Self::w(freq, rate);
        let alpha = s / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        Self::new(
            (1.0 + c) / 2.0,
            -(1.0 + c),
            (1.0 + c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }
    /// Shelving filter: `high` = high shelf, else low shelf.
    pub fn shelf(freq: f32, rate: f32, db: f32, high: bool) -> Self {
        let a = 10f32.powf(db / 40.0);
        let (c, s) = Self::w(freq, rate);
        let alpha = s / 2.0 * std::f32::consts::SQRT_2;
        let sq = 2.0 * a.sqrt() * alpha;
        if high {
            Self::new(
                a * ((a + 1.0) + (a - 1.0) * c + sq),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - sq),
                (a + 1.0) - (a - 1.0) * c + sq,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - sq,
            )
        } else {
            Self::new(
                a * ((a + 1.0) - (a - 1.0) * c + sq),
                2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                a * ((a + 1.0) - (a - 1.0) * c - sq),
                (a + 1.0) + (a - 1.0) * c + sq,
                -2.0 * ((a - 1.0) + (a + 1.0) * c),
                (a + 1.0) + (a - 1.0) * c - sq,
            )
        }
    }
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Schroeder–Moorer reverb (4 parallel combs + 2 series all-passes), one channel.
struct Reverb {
    combs: Vec<(Vec<f32>, usize, f32, f32)>, // buffer, index, feedback, damping state
    allpasses: Vec<(Vec<f32>, usize)>,
}

impl Reverb {
    fn new(rate: f32, decay: f32, channel: usize) -> Self {
        // Freeverb tunings (at 44.1 kHz), spread a little per channel.
        let spread = channel * 23;
        let scale = rate / 44100.0;
        let combs = [1116usize, 1188, 1277, 1356]
            .iter()
            .map(|n| {
                let len = (((n + spread) as f32) * scale).max(1.0) as usize;
                let delay_s = len as f32 / rate;
                let feedback = 10f32.powf(-3.0 * delay_s / decay.max(0.05));
                (vec![0.0; len], 0, feedback.min(0.98), 0.0)
            })
            .collect();
        let allpasses = [556usize, 441]
            .iter()
            .map(|n| {
                (
                    vec![0.0; (((n + spread) as f32) * scale).max(1.0) as usize],
                    0,
                )
            })
            .collect();
        Self { combs, allpasses }
    }
    fn process(&mut self, x: f32) -> f32 {
        let mut out = 0.0;
        for (buf, i, fb, damp) in &mut self.combs {
            let y = buf[*i];
            *damp = y * 0.8 + *damp * 0.2; // gentle high damping
            buf[*i] = x + *damp * *fb;
            *i = (*i + 1) % buf.len();
            out += y;
        }
        out *= 0.25;
        for (buf, i) in &mut self.allpasses {
            let b = buf[*i];
            let y = -out + b;
            buf[*i] = out + b * 0.5;
            *i = (*i + 1) % buf.len();
            out = y;
        }
        out
    }
}

/// Apply one bus's effects to interleaved samples. Reverb appends its tail.
pub fn apply_effects(samples: &mut Vec<f32>, channels: usize, rate: f32, fx: &BusEffects) {
    let ch = channels.max(1);
    let mut chain: Vec<Vec<Biquad>> = (0..ch)
        .map(|_| {
            let mut v = Vec::new();
            if fx.low_cut_hz > 0.0 {
                v.push(Biquad::high_pass(fx.low_cut_hz, rate));
            }
            if fx.high_cut_hz > 0.0 {
                v.push(Biquad::low_pass(fx.high_cut_hz, rate));
            }
            if fx.bass_db.abs() > 0.01 {
                v.push(Biquad::shelf(200.0, rate, fx.bass_db, false));
            }
            if fx.treble_db.abs() > 0.01 {
                v.push(Biquad::shelf(4000.0, rate, fx.treble_db, true));
            }
            v
        })
        .collect();
    if chain.iter().any(|c| !c.is_empty()) {
        for (i, s) in samples.iter_mut().enumerate() {
            for f in &mut chain[i % ch] {
                *s = f.process(*s);
            }
        }
    }
    if fx.reverb > 0.0 {
        let tail = ((fx.reverb_decay.clamp(0.1, 8.0) * rate) as usize).min(rate as usize * 10) * ch;
        samples.extend(std::iter::repeat_n(0.0, tail));
        let mut verbs: Vec<Reverb> = (0..ch)
            .map(|c| Reverb::new(rate, fx.reverb_decay, c))
            .collect();
        for (i, s) in samples.iter_mut().enumerate() {
            let wet = verbs[i % ch].process(*s);
            *s += wet * fx.reverb;
        }
        // Trim the silent end of the tail.
        let keep = samples
            .iter()
            .rposition(|s| s.abs() > 1e-4)
            .map(|p| (p / ch + 1) * ch)
            .unwrap_or(0);
        samples.truncate(keep.max(ch));
    }
}

// ------------------------------------------------------------ playback

/// A clip with its effects rendered.
#[derive(Asset, TypePath, Clone)]
pub struct FxAudio {
    pub samples: Arc<[f32]>,
    pub channels: u16,
    pub sample_rate: u32,
}

pub struct FxDecoder {
    audio: FxAudio,
    pos: usize,
}

impl Iterator for FxDecoder {
    type Item = bevy::audio::Sample;
    fn next(&mut self) -> Option<Self::Item> {
        let s = self.audio.samples.get(self.pos).copied()?;
        self.pos += 1;
        Some(s as bevy::audio::Sample)
    }
}

impl Source for FxDecoder {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.audio.samples.len() - self.pos)
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(self.audio.channels.max(1)).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(self.audio.sample_rate.max(1)).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64(
            self.audio.samples.len() as f64
                / self.audio.channels.max(1) as f64
                / self.audio.sample_rate.max(1) as f64,
        ))
    }
}

impl Decodable for FxAudio {
    type Decoder = FxDecoder;
    fn decoder(&self) -> Self::Decoder {
        FxDecoder {
            audio: self.clone(),
            pos: 0,
        }
    }
}

/// Decode a clip and render the effects (child bus first).
pub fn render(source: &AudioSource, chain: &[BusEffects]) -> FxAudio {
    let dec = source.decoder();
    let channels = dec.channels().get();
    let rate = dec.sample_rate().get();
    let mut samples: Vec<f32> = dec.map(|s| s as f32).collect();
    for fx in chain {
        apply_effects(&mut samples, channels as usize, rate as f32, fx);
    }
    FxAudio {
        samples: samples.into(),
        channels,
        sample_rate: rate,
    }
}

/// A sound waiting for its clip to load before the effects are rendered.
#[derive(Component, Clone)]
pub struct PendingFx {
    pub clip: Handle<AudioSource>,
    pub chain: Vec<BusEffects>,
}

/// Rendered clips: (clip, effect chain) → asset.
#[derive(Resource, Default)]
pub struct FxCache(HashMap<(AssetId<AudioSource>, Vec<[u32; 6]>), Handle<FxAudio>>);

/// Active effects of a bus and its parents (child first).
pub fn effect_chain(mixer: &super::audio::AudioMixer, bus: &str) -> Vec<BusEffects> {
    let mut out = Vec::new();
    let mut cur = if mixer.bus(bus).is_some() {
        bus.to_string()
    } else {
        "Master".to_string()
    };
    for _ in 0..16 {
        let Some(b) = mixer.bus(&cur) else { break };
        if b.effects.is_active() {
            out.push(b.effects);
        }
        if b.parent.is_empty() || b.parent == b.name {
            break;
        }
        cur = b.parent.clone();
    }
    out
}

/// New players on buses with effects: swap the plain clip for a pending
/// rendered one (before Bevy starts the sink).
pub(crate) fn route_through_effects(
    mut commands: Commands,
    mixer: Res<super::audio::AudioMixer>,
    players: Query<
        (
            Entity,
            &AudioPlayer,
            Option<&super::audio::AudioEmitter>,
            Option<&super::audio::OneShotSound>,
        ),
        Added<AudioPlayer>,
    >,
) {
    for (e, player, em, shot) in &players {
        let bus = em
            .map(|m| m.bus.as_str())
            .or(shot.map(|s| s.emitter.bus.as_str()))
            .unwrap_or("SFX");
        let chain = effect_chain(&mixer, bus);
        if chain.is_empty() {
            continue;
        }
        commands
            .entity(e)
            .remove::<AudioPlayer>()
            .insert(PendingFx {
                clip: player.0.clone(),
                chain,
            });
    }
}

/// Render pending sounds once their clip is loaded.
pub(crate) fn resolve_pending_fx(
    mut commands: Commands,
    pending: Query<(Entity, &PendingFx)>,
    sources: Res<Assets<AudioSource>>,
    mut fx_assets: ResMut<Assets<FxAudio>>,
    mut cache: ResMut<FxCache>,
    mixer: Res<super::audio::AudioMixer>,
) {
    if mixer.is_changed() {
        cache.0.clear();
    }
    for (e, p) in &pending {
        let Some(src) = sources.get(&p.clip) else {
            continue;
        };
        let key = (
            p.clip.id(),
            p.chain.iter().map(|f| f.key()).collect::<Vec<_>>(),
        );
        let handle = cache
            .0
            .entry(key)
            .or_insert_with(|| fx_assets.add(render(src, &p.chain)))
            .clone();
        commands
            .entity(e)
            .remove::<PendingFx>()
            .insert(AudioPlayer::<FxAudio>(handle));
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.register_type::<BusEffects>().init_resource::<FxCache>();
    if app.is_plugin_added::<bevy::audio::AudioPlugin>() {
        use bevy::audio::AddAudioSource;
        app.add_audio_source::<FxAudio>();
    } else {
        app.init_asset::<FxAudio>();
    }
}

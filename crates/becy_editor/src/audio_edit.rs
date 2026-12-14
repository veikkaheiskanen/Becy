//! Audio tools: previews, the mixer panel, emitter gizmos and presets.
//!
//! * **Preview**: audio assets (Asset Inspector) and Audio Source components
//!   (▶ in the component header) play through an editor-owned emitter, so
//!   volume, pitch, loop and the mixer bus apply exactly as in the game,
//!   without touching the scene. A waveform (WAV) with a playhead is shown
//!   for assets.
//! * **Mixer**: the Scene panel's *Audio Mixer* section edits the scene's
//!   buses (undoable); during Play it's live and reverts on Stop.
//! * **Gizmos**: selected 3D sources show their min (full volume) and max
//!   (silent) distance spheres; listeners show an ear marker.
//! * **Create ▸ Audio** and dropping an audio asset in the viewport create
//!   sources.

use crate::history::{self, SetResource};
use crate::runtime_session::EditorOwned;
use crate::state::*;
use crate::ui::reflect_ui::{ReflectCx, edit_default};
use becy_runtime::audio::{AudioEmitter, AudioListener, AudioMixer, EmitterState};
use becy_runtime::prelude::*;
use becy_runtime::{AssetManifest, AssetUuid};
use bevy::audio::{AudioSink, AudioSinkPlayback};
use bevy::prelude::*;
use bevy_egui::egui::{self, RichText, Ui};
use std::sync::Arc;

/// What the editor is previewing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewSource {
    Asset(AssetUuid),
    Object(EditorId),
}

#[derive(Resource, Default)]
pub struct AudioPreview {
    pub source: Option<PreviewSource>,
    entity: Option<Entity>,
    /// Settings used when previewing an asset.
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    waveforms: std::collections::HashMap<AssetUuid, (u64, Option<Vec<(f32, f32)>>)>,
}

impl AudioPreview {
    fn settings(&self) -> (f32, f32, bool) {
        (self.volume, self.pitch.max(0.01), self.looping)
    }
}

pub struct AudioEditPlugin;

impl Plugin for AudioEditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (end_finished_preview, draw_audio_gizmos));
    }
}

pub(crate) fn register_core(app: &mut App) {
    app.insert_resource(AudioPreview {
        volume: 1.0,
        pitch: 1.0,
        ..default()
    });
    app.init_resource::<crate::create::CreateRegistry>();
    let mut reg = app
        .world_mut()
        .resource_mut::<crate::create::CreateRegistry>();
    reg.add(
        "Audio/Audio Source",
        "A 3D sound: pick a clip; it plays when the game starts",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Audio Source", p);
            w.entity_mut(e)
                .insert((AudioEmitter::default(), Transform::from_xyz(0.0, 1.0, 0.0)));
            e
        }),
    );
    reg.add(
        "Audio/Music (2D, looping)",
        "Background music on the Music bus, same volume everywhere",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Music", p);
            w.entity_mut(e).insert(AudioEmitter {
                looping: true,
                spatial: false,
                bus: "Music".into(),
                volume: 0.6,
                ..default()
            });
            e
        }),
    );
    reg.add(
        "Audio/Audio Listener",
        "Where sound is heard from (without one, the active camera listens)",
        Arc::new(|w, p| {
            let e = crate::create::empty_object(w, "Audio Listener", p);
            w.entity_mut(e).insert(AudioListener::default());
            e
        }),
    );
}

// ================================================================ preview

/// Stop any preview.
pub fn stop_preview(world: &mut World) {
    let Some(mut p) = world.get_resource_mut::<AudioPreview>() else {
        return;
    };
    let e = p.entity.take();
    p.source = None;
    if let Some(e) = e {
        if let Ok(ec) = world.get_entity_mut(e) {
            ec.despawn();
        }
    }
}

/// Play `emitter` (as 2D) through an editor-owned entity.
fn play_emitter(world: &mut World, source: PreviewSource, emitter: AudioEmitter) {
    stop_preview(world);
    let preview = AudioEmitter {
        spatial: false,
        play_on_start: false,
        ..emitter
    };
    let e = world
        .spawn((
            Name::new("Audio Preview"),
            EditorOwned,
            preview.clone(),
            EmitterState::default(),
            Transform::default(),
        ))
        .id();
    let manifest = world.resource::<AssetManifest>().clone();
    let server = world.resource::<AssetServer>().clone();
    let ok = {
        let mut commands = world.commands();
        becy_runtime::audio::start_emitter(&mut commands, e, &preview, &manifest, &server)
    };
    world.flush();
    if !ok {
        world
            .resource::<ConsoleLog>()
            .error("Nothing to preview: the Audio Source has no clip");
        world.entity_mut(e).despawn();
        return;
    }
    let mut p = world.resource_mut::<AudioPreview>();
    p.entity = Some(e);
    p.source = Some(source);
}

/// Preview an audio asset with the panel's volume/pitch/loop.
pub fn preview_asset(world: &mut World, clip: AssetUuid) {
    let (volume, pitch, looping) = world.resource::<AudioPreview>().settings();
    play_emitter(
        world,
        PreviewSource::Asset(clip),
        AudioEmitter {
            clip: Some(clip),
            volume,
            pitch,
            looping,
            bus: "Master".into(),
            ..default()
        },
    );
}

/// Preview an object's Audio Source with its own settings and bus.
pub fn preview_object(world: &mut World, e: Entity) {
    let (Some(em), Some(id)) = (
        world.get::<AudioEmitter>(e).cloned(),
        world.get::<EditorId>(e).copied(),
    ) else {
        return;
    };
    play_emitter(world, PreviewSource::Object(id), em);
}

pub fn previewing(world: &World) -> Option<PreviewSource> {
    let p = world.get_resource::<AudioPreview>()?;
    p.entity.filter(|e| world.get_entity(*e).is_ok())?;
    p.source
}

/// Playback position of the preview (seconds).
fn preview_position(world: &World) -> Option<f32> {
    let e = world.get_resource::<AudioPreview>()?.entity?;
    world
        .get::<AudioSink>(e)
        .map(|s| s.position().as_secs_f32())
}

/// A finished (non-looping) preview cleans up after itself.
fn end_finished_preview(world: &mut World) {
    let Some(e) = world.get_resource::<AudioPreview>().and_then(|p| p.entity) else {
        return;
    };
    let finished = world.get_entity(e).is_err()
        || (world.get::<EmitterState>(e).is_some_and(|s| !s.playing)
            && world.get::<AudioPlayer>(e).is_none());
    if finished {
        stop_preview(world);
    }
}

/// Peak envelope of a WAV file (min/max per column), cached per file hash.
fn waveform(world: &mut World, id: AssetUuid) -> Option<Vec<(f32, f32)>> {
    let rec = world
        .get_resource::<crate::assets::AssetDatabase>()?
        .get(id)?
        .clone();
    if let Some((h, w)) = world.resource::<AudioPreview>().waveforms.get(&id) {
        if *h == rec.hash {
            return w.clone();
        }
    }
    let abs = world
        .resource::<crate::assets::AssetDatabase>()
        .abs_path(&rec.path);
    let wave = if rec.path.to_lowercase().ends_with(".wav") {
        compute_waveform(&abs, 240)
    } else {
        compute_waveform_any(&abs, 240)
    };
    world
        .resource_mut::<AudioPreview>()
        .waveforms
        .insert(id, (rec.hash, wave.clone()));
    wave
}

/// Min/max sample per column (−1..1) of a WAV file.
pub fn compute_waveform(path: &std::path::Path, columns: usize) -> Option<Vec<(f32, f32)>> {
    waveform_of(hound::WavReader::open(path).ok()?, columns)
}

/// Min/max sample per column of any format Bevy plays (MP3, FLAC, OGG…),
/// decoded with Bevy's own decoder (at most ~10 minutes of audio).
pub fn compute_waveform_any(path: &std::path::Path, columns: usize) -> Option<Vec<(f32, f32)>> {
    use bevy::audio::{Decodable, Source};
    let bytes: std::sync::Arc<[u8]> = std::fs::read(path).ok()?.into();
    let source = bevy::audio::AudioSource { bytes };
    // Bevy's decoder panics on undecodable data: treat that as "no waveform".
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let d = source.decoder();
        let channels = u16::from(d.channels()) as usize;
        let rate = u32::from(d.sample_rate()) as usize;
        let cap = rate.max(1) * channels.max(1) * 600;
        let samples: Vec<f32> = d.take(cap).collect();
        (channels.max(1), samples)
    }))
    .ok()?;
    let (ch, samples) = decoded;
    waveform_from_samples(&samples, ch, columns)
}

/// Min/max per column of interleaved samples.
pub fn waveform_from_samples(
    samples: &[f32],
    channels: usize,
    columns: usize,
) -> Option<Vec<(f32, f32)>> {
    let ch = channels.max(1);
    let frames = samples.len() / ch;
    if frames == 0 {
        return Some(vec![(0.0, 0.0); columns]);
    }
    Some(
        (0..columns)
            .map(|c| {
                let (a, b) = (
                    c * frames / columns,
                    ((c + 1) * frames / columns)
                        .max(c * frames / columns + 1)
                        .min(frames),
                );
                let mut lo: f32 = 0.0;
                let mut hi: f32 = 0.0;
                for f in a..b {
                    for k in 0..ch {
                        let v = samples[f * ch + k];
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                (lo.clamp(-1.0, 1.0), hi.clamp(-1.0, 1.0))
            })
            .collect(),
    )
}

/// Min/max sample per column (−1..1) of WAV data.
pub fn waveform_of<R: std::io::Read>(
    mut r: hound::WavReader<R>,
    columns: usize,
) -> Option<Vec<(f32, f32)>> {
    let spec = r.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            r.samples::<i32>()
                .filter_map(Result::ok)
                .map(|s| s as f32 / max)
                .collect()
        }
    };
    let ch = spec.channels.max(1) as usize;
    let frames = samples.len() / ch;
    if frames == 0 {
        return Some(vec![(0.0, 0.0); columns]);
    }
    Some(
        (0..columns)
            .map(|c| {
                let (a, b) = (
                    c * frames / columns,
                    ((c + 1) * frames / columns)
                        .max(c * frames / columns + 1)
                        .min(frames),
                );
                let mut lo: f32 = 0.0;
                let mut hi: f32 = 0.0;
                for f in a..b {
                    for k in 0..ch {
                        let s = samples[f * ch + k];
                        lo = lo.min(s);
                        hi = hi.max(s);
                    }
                }
                (lo, hi)
            })
            .collect(),
    )
}

/// Asset Inspector: waveform, playhead, ▶/⏹, volume/pitch/loop.
pub fn asset_preview_ui(world: &mut World, ui: &mut Ui, id: AssetUuid) {
    let duration = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| db.get(id))
        .and_then(|r| r.metadata.get("duration").cloned())
        .and_then(|d| d.trim_end_matches(" s").parse::<f32>().ok());
    let wave = waveform(world, id);
    let playing = previewing(world) == Some(PreviewSource::Asset(id));
    let pos = if playing {
        preview_position(world)
    } else {
        None
    };
    let width = ui.available_width().min(360.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 70.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        crate::design::radius::CORNER as f32,
        crate::design::surfaces_of(ui).sunken,
    );
    let mid = rect.center().y;
    match &wave {
        Some(cols) => {
            let n = cols.len().max(1) as f32;
            for (i, (lo, hi)) in cols.iter().enumerate() {
                let x = rect.left() + (i as f32 + 0.5) / n * rect.width();
                let h = rect.height() * 0.46;
                painter.line_segment(
                    [egui::pos2(x, mid - hi * h), egui::pos2(x, mid - lo * h)],
                    egui::Stroke::new(1.0, crate::theme::success()),
                );
            }
        }
        None => {
            painter.line_segment(
                [egui::pos2(rect.left(), mid), egui::pos2(rect.right(), mid)],
                egui::Stroke::new(1.0, crate::design::surfaces_of(ui).border_strong),
            );
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "(waveform: WAV only)",
                egui::FontId::proportional(11.0),
                crate::design::surfaces_of(ui).text_weak,
            );
        }
    }
    if let (Some(p), Some(d)) = (pos, duration.filter(|d| *d > 0.0)) {
        let x = rect.left() + (p / d).fract().clamp(0.0, 1.0) * rect.width();
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            egui::Stroke::new(1.5, crate::theme::error()),
        );
    }
    let (mut volume, mut pitch, mut looping) = world.resource::<AudioPreview>().settings();
    ui.horizontal(|ui| {
        if !playing
            && ui
                .button(format!("{i_play}  Play", i_play = crate::icons::PLAY))
                .clicked()
        {
            preview_asset(world, id);
        }
        if playing
            && ui
                .button(format!("{i_stop}  Stop", i_stop = crate::icons::STOP))
                .clicked()
        {
            stop_preview(world);
        }
        ui.checkbox(&mut looping, "Loop");
        if let Some(d) = duration {
            ui.weak(format!("{d:.2} s"));
        }
    });
    ui.horizontal(|ui| {
        ui.label("Volume");
        ui.add(egui::Slider::new(&mut volume, 0.0..=2.0));
    });
    ui.horizontal(|ui| {
        ui.label("Pitch");
        ui.add(egui::Slider::new(&mut pitch, 0.25..=3.0));
    });
    let mut p = world.resource_mut::<AudioPreview>();
    p.volume = volume;
    p.pitch = pitch;
    p.looping = looping;
    // Live: the running preview follows the sliders.
    if let Some(e) = p.entity.filter(|_| playing) {
        if let Some(mut em) = world.get_mut::<AudioEmitter>(e) {
            em.volume = volume;
            em.pitch = pitch;
        }
    }
}

// ================================================================ mixer panel

/// Audio Mixer section of the Scene panel (buses: volume, mute, parent).
pub fn mixer_ui(world: &mut World, ui: &mut Ui) {
    let settings = world
        .get_resource::<becy_runtime::project::ProjectSettings>()
        .cloned()
        .unwrap_or_default();
    let project_mode = settings.audio.project_mixer;
    let scene_mixer = world
        .get_resource::<AudioMixer>()
        .cloned()
        .unwrap_or_default();
    let before = if project_mode {
        settings
            .audio
            .mixer
            .clone()
            .unwrap_or_else(|| scene_mixer.clone())
    } else {
        scene_mixer.clone()
    };
    let mut edited = before.clone();
    let registry_arc = world.resource::<AppTypeRegistry>().clone();
    let mut reset = false;
    let mut toggle_project: Option<bool> = None;
    let live = !crate::ops::is_editing(world);
    let changed = egui::CollapsingHeader::new(RichText::new("Audio Mixer").strong())
        .default_open(false)
        .show(ui, |ui| {
            let mut pm = project_mode;
            if ui
                .checkbox(&mut pm, "Project-wide mixer")
                .on_hover_text(
                    "One mixer for every scene (saved in Project Settings) instead of this scene's",
                )
                .changed()
            {
                toggle_project = Some(pm);
            }
            if live {
                ui.colored_label(crate::theme::success(), "Live: changes revert on Stop");
            }
            let mut changed = false;
            // Compact rows: name · volume · mute.
            for b in edited.buses.iter_mut() {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [70.0, 18.0],
                        egui::Label::new(RichText::new(&b.name).strong()),
                    );
                    changed |= ui
                        .add(egui::Slider::new(&mut b.volume, 0.0..=2.0).show_value(true))
                        .changed();
                    changed |= ui
                        .toggle_value(&mut b.muted, "M")
                        .on_hover_text("Mute")
                        .changed();
                    if !b.duck_when.is_empty() {
                        ui.label(
                            RichText::new(format!("ducks under {}", b.duck_when))
                                .small()
                                .weak(),
                        );
                    }
                    if b.effects.is_active() {
                        ui.label(RichText::new("FX").small().color(crate::theme::info()))
                            .on_hover_text(format!("{:?}", b.effects));
                    }
                });
            }
            let mut reg_changed = false;
            ui.collapsing("Buses (add, rename, parent, ducking, effects)", |ui| {
                let registry = registry_arc.read();
                let cx = ReflectCx::new(&registry, &[], &[]);
                reg_changed |=
                    edit_default(ui, &mut edited.buses, &cx, egui::Id::new("mixer_buses"));
            });
            ui.collapsing("Snapshots (AudioCommand::Snapshot)", |ui| {
                let registry = registry_arc.read();
                let cx = ReflectCx::new(&registry, &[], &[]);
                reg_changed |= edit_default(
                    ui,
                    &mut edited.snapshots,
                    &cx,
                    egui::Id::new("mixer_snapshots"),
                );
            });
            if ui.small_button("Reset").clicked() {
                reset = true;
            }
            changed || reg_changed
        })
        .body_returned
        .unwrap_or(false);
    if let Some(on) = toggle_project {
        let mut s = settings.clone();
        s.audio.project_mixer = on;
        if on && s.audio.mixer.is_none() {
            s.audio.mixer = Some(scene_mixer.clone()); // start from this scene's mixer
        }
        crate::project_settings::apply_edit(
            world,
            s,
            if on {
                "Use project mixer"
            } else {
                "Use scene mixer"
            },
            false,
        );
        return;
    }
    let after = if reset { AudioMixer::default() } else { edited };
    if !(reset || changed) || after == before {
        return;
    }
    if live {
        // Play mode: change the running game only (restored on Stop).
        world.insert_resource(after);
    } else if project_mode {
        let mut s = settings;
        s.audio.mixer = Some(after);
        crate::project_settings::apply_edit(world, s, "Edit project mixer", !reset);
    } else if reset {
        let _ = history::execute(
            world,
            SetResource {
                before,
                after,
                label: "Reset audio mixer".into(),
            },
        );
    } else {
        let _ = history::execute_gesture(
            world,
            SetResource {
                before,
                after,
                label: "Edit audio mixer".into(),
            },
        );
    }
}

// ================================================================ gizmos

fn draw_audio_gizmos(
    mut gizmos: Gizmos,
    selection: Res<Selection>,
    emitters: Query<(&EditorId, &GlobalTransform, &AudioEmitter)>,
    listeners: Query<(&EditorId, &GlobalTransform), With<AudioListener>>,
    cams: Query<&Camera, With<crate::viewport::EditorCamera>>,
) {
    if !cams.iter().next().is_some_and(|c| c.is_active) {
        return;
    }
    for (id, gt, em) in &emitters {
        let selected = selection.contains(*id);
        let color = Color::srgb(1.0, 0.75, 0.3);
        // A small speaker marker for every source; ranges for selected 3D sources.
        gizmos.circle(
            Isometry3d::new(
                gt.translation(),
                Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ),
            0.18,
            color.with_alpha(if selected { 1.0 } else { 0.5 }),
        );
        if selected && em.spatial {
            gizmos.sphere(
                Isometry3d::from_translation(gt.translation()),
                em.min_distance.max(0.01),
                color,
            );
            gizmos.sphere(
                Isometry3d::from_translation(gt.translation()),
                em.max_distance.max(em.min_distance),
                color.with_alpha(0.25),
            );
        }
    }
    for (id, gt) in &listeners {
        let c = if selection.contains(*id) {
            Color::srgb(0.4, 0.9, 1.0)
        } else {
            Color::srgba(0.4, 0.9, 1.0, 0.5)
        };
        let right = *gt.right() * 0.15;
        gizmos.sphere(
            Isometry3d::from_translation(gt.translation() - right),
            0.06,
            c,
        );
        gizmos.sphere(
            Isometry3d::from_translation(gt.translation() + right),
            0.06,
            c,
        );
    }
}

/// Place an Audio Source for a dropped audio asset (one undo step).
pub fn place_audio(world: &mut World, clip: AssetUuid, at: Option<Vec3>) -> Entity {
    let name = world
        .get_resource::<crate::assets::AssetDatabase>()
        .and_then(|db| db.get(clip))
        .map(|r| crate::assets::db::split_name(r.file_name()).0.to_string())
        .unwrap_or_else(|| "Audio Source".into());
    let e = world
        .spawn((
            SceneObject,
            EditorId::default(),
            Name::new(name.clone()),
            Visibility::default(),
            Transform::from_translation(at.unwrap_or(Vec3::new(0.0, 1.0, 0.0))),
            AudioEmitter::new(clip),
        ))
        .id();
    let id = *world.get::<EditorId>(e).unwrap();
    world.resource_mut::<Selection>().set(id);
    let cmd = crate::history::SpawnObjects::capture(world, format!("Place {name}"), &[e]);
    history::record(world, cmd);
    e
}

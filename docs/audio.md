# Audio

Becy plays audio through Bevy's audio system (rodio). A scene uses **Audio Source** components, a listener, and an **Audio Mixer** with buses. Everything is scene data, so a level carries its own sound design.

Applies to Becy 1.0.0.

## Audio sources

Use **Create ▸ Audio**:

| Entry | Result |
|---|---|
| Audio Source | A 3D sound. Pick a clip; it plays when the game starts |
| Music (2D, looping) | Looping background music on the Music bus, same volume everywhere |
| Audio Listener | The listening position. Without one, the active game camera listens |

You can also drag an audio asset from the Asset Browser into the Scene view. Becy creates an Audio Source with that clip.

### Audio Source fields

| Field | Meaning |
|---|---|
| Clip | The audio asset |
| Volume, Pitch | Playback level and speed; pitch also changes pitch |
| Looping | Restart when the clip ends |
| Play On Start | Start when gameplay starts, or when spawned during play |
| Bus | Mixer bus name; unknown buses use Master |
| Spatial | 3D panning and distance attenuation |
| Min Distance, Max Distance | Full volume inside the minimum; silent beyond the maximum |
| Rolloff | Logarithmic, Linear or None |
| Variations | Extra clips; each play picks one at random |
| Pitch Variation, Volume Variation | Random change per play |
| Doppler | Pitch shift when source and listener move relative to each other |

Audio sources play only in Play or Simulate. Edit mode is silent except for editor previews.

### Spatial audio

For a spatial source, Becy reads the listener's position and orientation and attenuates the sound with the selected curve. Stereo panning uses the direction to the source and the listener's ear gap. The listener's **Ear Gap** field sets the distance between the ears; 0.2 m is a normal default.

Doppler strength is per source. Set it to 0 for UI, music and ambience.

## Previewing audio

- Select an audio asset. The **Asset Inspector** shows its waveform with a playhead, **▶ / ⏹**, loop, volume and pitch.
- Select an object with an Audio Source and press **▶** in the component header. It plays with that source's volume, pitch, loop and bus.
- Previews use one editor-owned emitter. They do not change the scene, and only one preview plays at a time.

Waveforms are computed for WAV, Ogg, MP3 and FLAC. The waveform is cached per file.

## Mixer

With nothing selected, the Inspector shows the scene settings. Open **Audio Mixer**.

- Master, Music, SFX and UI buses exist by default.
- Each bus has volume, mute, parent and a name.
- Volume multiplies down the parent chain. A muted parent silences its children.
- Add, rename and re-parent buses. Edits are undoable.
- During Play the mixer changes the running game; Stop restores the scene's mixer.

**Project Settings ▸ Audio** has **Project Mixer**. Turn it on to use one mixer for the whole project instead of one per scene. Master volume is also a project setting.

### Ducking and snapshots

A bus can duck another bus:

- **Duck When**: lower this bus while something plays on that bus, for example Music ducking under Dialogue.
- **Duck Volume**: multiplier while ducked.
- **Duck Fade**: fade-in and fade-out time.

A **Snapshot** stores bus levels. Apply one with the `AudioCommand::Snapshot` message and a fade time. This is how a pause menu can lower music and keep UI sounds.

### Bus effects

Each bus can carry offline effects:

- Low cut and high cut (Hz)
- Bass and treble shelves (dB)
- Reverb level and decay time

Effects are applied when a sound starts on that bus or one of its children. The processed clip is cached per clip and settings. Changing a bus effect does not retroactively change sounds that are already playing.

## Scripting audio

```rust
use becy_runtime::audio::AudioCommand;
use becy_runtime::AssetUuid;
use bevy::prelude::*;

fn footsteps(mut commands: MessageWriter<AudioCommand>, clip: AssetUuid, at: Vec3) {
    commands.write(AudioCommand::OneShot {
        clip,
        position: Some(at),
        volume: 0.8,
        bus: "SFX".into(),
    });
}
```

Other commands:

- `Play(entity)`, `Stop(entity)`, `Pause(entity)`, `Resume(entity)` control a specific Audio Source.
- `OneShot { clip, position, volume, bus }` plays a temporary sound and cleans it up.
- `Snapshot { name, fade }` fades the mixer to a saved snapshot.

One-shot sounds are runtime spawns. Stop removes them with the rest of the runtime state.

## Formats and import

Bevy's audio features for WAV, MP3, FLAC and Ogg Vorbis are enabled. Drop a supported file into the Asset Browser and it imports as an audio asset with duration metadata and a waveform thumbnail.

The audio importer has no per-asset import settings because Bevy's audio loader does not expose any. Convert sample rate, channels or loop points in an external editor before importing.

## Limitations

- HRTF binaural rendering is not supported. Panning is two-ear stereo.
- Import settings for audio assets are not available.
- Bus effects are offline: they apply when a sound starts, not to already-playing sinks.
- Reverb is a simple algorithm on each bus, not a convolution reverb.
- Occlusion is computed by ray casts against colliders; it is not acoustic simulation.
- The mixer has no visual meter or spectrum display.

## Related

- [Assets and importing](assets-and-importing.md)
- [Scene editor](scene-editor.md)
- [Rust scripting](rust-scripting.md)
- [Physics](physics.md)
- [Troubleshooting](troubleshooting.md)

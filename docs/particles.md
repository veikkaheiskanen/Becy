# Particles

Becy has a built-in particle system. A **Particle System** is a reflected component on a scene object, so its settings are saved with the scene, overridden in prefabs and edited in the Inspector. The default simulator runs on the CPU; an optional GPU mode handles very large counts.

Applies to Becy 1.0.0.

## Create an effect

Use **Create ▸ Effects**:

| Preset | Look |
|---|---|
| Fire | Rising flames with a warm colour gradient |
| Smoke | Slow, growing puffs that drift and fade |
| Sparks | Fast streaks that fall with gravity |
| Explosion | One outward burst, not looping |
| Magic Trail | Glowing particles with ribbons |
| Rain | Streaks falling inside a box |

Each preset is a normal Particle System. Tune any field to make it your own. The presets are also a reference for how the settings combine.

## The Particle System component

Fields are grouped in the Inspector:

### System

| Field | Meaning |
|---|---|
| Play On Start | Start when gameplay starts, or when spawned during play |
| Looping | Repeat the emission cycle |
| Duration | Length of one cycle in seconds |
| Max Particles | Hard cap |
| Space | World or Local (particles follow the object) |
| Seed | 0 uses a new random pattern each run; any other value is deterministic |
| GPU | Simulate on the GPU (see limits below) |

### Emission

| Field | Meaning |
|---|---|
| Rate | Particles per second |
| Bursts | One-off amounts at a time in the cycle |
| Shape | Point, Sphere, Cone, Box or Circle, with size, radius or spread |

### Particles

Lifetime, speed, size, birth rotation and spin are ranges with a minimum and maximum. Colour is the particle's start colour.

### Forces

- **Gravity**: multiplier of Earth gravity; negative values rise.
- **Velocity**: constant wind.
- **Drag**: slows particles over time.

### Over lifetime

- **Colour over life**: a gradient with keys from 0 to 1.
- **Size over life**: a curve with keys from 0 to 1.

The Inspector draws a gradient strip and a curve preview, with a key editor.

### Rendering

| Field | Meaning |
|---|---|
| Render | Billboard, Stretched (along velocity) or Trail (ribbon) |
| Texture | Particle texture; empty uses a soft dot |
| Blend | Alpha or Additive |
| Lit | Use the scene's PBR lighting instead of unlit colour |
| Soft Distance | Fade where particles meet geometry (unlit only) |
| Flipbook | Sprite-sheet animation with columns, rows and cycles |

### Turbulence, collision and sub-emitters

- **Turbulence**: a swirling, changing force with strength and frequency.
- **Collision**: Off, Ground or World. Set bounce and **Die on Collision**.
- **On Death**: spawn a sub-emitter when a particle dies.

## Preview in the editor

Select a Particle System in Edit mode. It simulates on real time while selected, and nothing else in the scene moves. Every edit restarts it so tuning is immediate. Deselect it to clear the preview.

Press **↺** in the component header to restart it manually.

The Scene view draws the emit shape (cone with spread, sphere, box, circle or point) and a live particle count next to the selected system.

## When particles run

- In Play or Simulate, the system runs from its start settings. Stop restores the scene and removes the runtime particle mesh.
- In Edit mode, only the selected system previews.
- The particle render mesh is a generated runtime entity. It is not a scene object and is not saved.

## GPU particles

Turn on **GPU** for large counts: up to 100,000 particles in one draw call. The GPU path supports:

- Shapes, lifetime, speed, size
- Gravity and constant wind
- The first and last colour keys
- The first and last size keys
- Flipbooks

It does **not** support bursts, drag, turbulence, collisions, sub-emitters or trails, and it runs in local space only. Use CPU particles for gameplay effects that need those features.

## Rendering details

- Billboards face the camera that draws them.
- Stretched quads align with velocity.
- Trails keep up to 32 recent positions and fade along their length.
- Alpha particles are sorted back to front.
- The default material is unlit, double-sided, alpha or additive, casts no shadows and is not frustum culled because its bounds change every frame.

## Scripting

Particle settings are ordinary reflected fields. A script can read or write them like any component:

```rust
use becy_runtime::vfx::ParticleState;
use bevy::prelude::*;

fn stop_effects(mut states: Query<&mut ParticleState>) {
    for mut state in &mut states {
        state.emitting = false;
    }
}
```

The runtime `ParticleState` component holds the live particles and the `emitting` / `running` flags. Use it for effects that need to react to particle counts or collisions.

## Limitations

- GPU particles run in local space and omit bursts, drag, turbulence, collisions, sub-emitters and trails.
- Particle collision uses simple ground or world queries; it is not a full rigid-body interaction.
- The particle renderer uses generated meshes, so very high CPU counts cost CPU and bandwidth. Use the GPU mode for large ambient effects.
- Particle lights and force fields are not built in.
- The texture is a single sheet; flipbook playback steps through frames, with no blending between frames.

## Related

- [Materials and rendering](materials-and-rendering.md)
- [Scene editor](scene-editor.md)
- [Prefabs](prefabs.md)
- [Rust scripting](rust-scripting.md)
- [Debugging and profiling](debugging-and-profiling.md)

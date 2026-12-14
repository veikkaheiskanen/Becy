# Rust scripting

Becy does not have a separate scripting language. Gameplay is Rust in the
project's `game` crate. The editor discovers reflected components from that
crate, exposes them in the Inspector, saves them in scenes, and runs their
systems during Play.

Applies to Becy 1.0.0.

## How the workspace fits together

| Crate | Role | Ships with the game |
|---|---|---|
| `becy_runtime` | Scene model, prefabs, input, physics, animation, UI, VFX and navigation data | Yes |
| `game` | Your gameplay components, resources and systems | Yes |
| `becy_editor` | The generic editor library | No |
| `game_editor` | This project's editor extensions | No |
| `becy` | The editor app: `becy_editor` + `game` + `game_editor` | No |
| `player` | The standalone game binary | Yes |

`game` is ordinary Bevy code. `player` adds the same plugins without the
editor. The editor embeds the game for Play and Simulate.

## Add a component

A component is a Rust struct with `Reflect`:

```rust
use bevy::prelude::*;

/// A collectible the player can pick up.
#[derive(Component, Reflect, Clone, Default)]
#[reflect(Component, Default, Clone)]
pub struct Collectible {
    /// Points awarded when collected.
    pub value: u32,
    /// Optional glow colour.
    pub glow: Option<Color>,
}
```

Register it in the game plugin:

```rust
app.register_type::<Collectible>();
```

That is all the editor needs. The type appears under **Add Component**, in the
**Components** tab, and in scene files as a reflected component. The doc
comment becomes the tooltip and the library description.

### Inspector metadata

Add reflection attributes from `becy_runtime::inspect` to shape the editor
without coupling the runtime to the editor:

```rust
use becy_runtime::inspect::{Category, DisplayName, InspectorRange, Slider};

#[derive(Component, Reflect, Clone)]
#[reflect(Component, Default, Clone)]
#[reflect(@Category("Gameplay"))]
pub struct Health {
    /// Hit points right now.
    #[reflect(@DisplayName("HP"), @InspectorRange::new(0.0, 1000.0).step(1.0))]
    pub current: f32,
    /// HP restored per second.
    #[reflect(@InspectorRange::new(0.0, 50.0), @Slider)]
    pub regen_per_second: f32,
    #[reflect(@Hidden)]
    pub internal_timer: f32,
}
```

`@Hidden` keeps a field out of the Inspector but still saves it. `@ReadOnly`
shows it read-only. `@ComponentCategory("…")` groups the whole component.
The type is saved by reflection, so new fields load with defaults.

## Write a system

Put gameplay systems in `GameplaySet`, so they only run while the game runs:

```rust
use bevy::prelude::*;

fn collect(
    mut commands: Commands,
    mut score: ResMut<Score>,
    mut pickups: Query<(Entity, &Collectible, &Transform)>,
    player: Query<&Transform, With<Player>>,
) {
    let Ok(player) = player.single() else { return };
    for (entity, pickup, transform) in &mut pickups {
        if transform.translation.distance(player.translation) < 1.0 {
            score.0 += pickup.value;
            commands.entity(entity).despawn();
        }
    }
}

app.add_systems(Update, collect.in_set(becy_runtime::GameplaySet));
```

Game resources are reset by `GameStart` and restored by the editor on Stop.
Static (`static`) Rust state is not reset between sessions.

## Create a script in the editor

Use **Rust ▸ New Rust Script…**, or the button in an empty Problems panel.

| Template | Creates |
|---|---|
| Component | A reflected component and a system that uses it |
| System | A system in `GameplaySet` |
| Plugin | A group of systems and setup |
| Resource | A game-wide resource |
| Message | An event type and sender/receiver |
| Game State | A Bevy state with enter/exit systems |
| Gameplay Controller | Keyboard movement and jumping |
| AI Controller | Idle/chase behaviour |
| Shader Material | A Rust material plus a WESL shader asset |

The script is written to
`<game crate>/src/scripts/<snake_name>.rs` with
`pub(super) fn plugin(app: &mut App)`. The editor regenerates `scripts/mod.rs`
to include every file that defines `plugin`, and the game crate adds
`scripts::plugin` once. Names must be UpperCamelCase and must not clash with
Bevy or Rust types.

The generated files compile against the real game crate in the template test
suite. A new script is opened in your code editor and a `cargo check` runs.

## Custom inspectors

A custom inspector is an editor extension. Register it in `game_editor`:

```rust
use becy_editor::api::EditorPluginAppExt;

app.register_inspector::<Collectible>(|ui, value, cx, id| {
    let mut changed = false;
    // Draw with cx and edit `value`; return true only on a user change.
    changed
});
```

The inspector receives the concrete type even when the stored value is
dynamic. Changes flow through the same command path as the default Inspector,
so prefab override highlighting and undo keep working. Return `true` only when
the user changed a value; never clamp or normalize while drawing.

See the editor source for working examples and the `Inspect` API.

## Cargo tasks and diagnostics

The **Problems** panel and the **Rust** menu run:

| Task | Command |
|---|---|
| Check | `cargo check --workspace --all-targets` |
| Build editor | `cargo build -p becy` |
| Test | `cargo test --workspace` |
| Clippy | `cargo clippy --workspace --all-targets` |
| Fmt | `cargo fmt --all` |

Tasks run one at a time in the background and use `--message-format=json`, so
diagnostics include file, line, column, severity and rendered text. Click a
diagnostic to open it in VS Code, Zed, Sublime, RustRover or the OS default
(configure the command in Settings). Check-on-save runs `cargo check` 600 ms
after a `.rs` file changes.

Rust-analyzer diagnostics require `rust-analyzer` on `PATH`. The editor never
runs a private language server; it starts the one your code editor uses.

## Navigate between code and objects

The source index maps types to their declaration across the workspace.

- In the Inspector, a component's **☰** menu has **Open source**.
- The **Components** library has the same action.
- The status bar and Problems link to source locations.
- **Rust ▸ Open workspace in code editor** opens the crate in your editor.

The source index is declaration-based. It is fast and works without
rust-analyzer, but it does not resolve every macro-generated item.

## Reload with new code

**Rust ▸ Reload Editor with New Code**:

1. Builds `becy` in the background while the editor stays usable.
2. Saves every open scene, including unsaved changes, to `Library/autosave/`.
3. Writes selection, camera, additive scenes and prefab mode to
   `Library/session.ron`.
4. Starts the new binary with `--restore-session` and exits the old one.
5. Restores the session. Unsaved changes stay unsaved.

This is a rebuild and restart, not in-place type reload. It is safe for new
components and changed fields. Optional hot patching under `dx serve
--hot-patch` replaces function bodies only.

## Shaders

Choose **Shader Material** in New Rust Script. Becy creates:

- `crates/game/src/scripts/<name>.rs`: a Bevy `Material` component.
- `assets/shaders/<name>.wesl`: the shader.

Add the component to an object and edit the `.wesl` file; Becy reloads it
live. For unlit node materials, use the shader graph editor. See
[materials-and-rendering.md](materials-and-rendering.md).

## Limits and conventions

- Rust is compiled with the project's toolchain. Becy checks that `cargo` is
  available; it does not install Rust.
- Gameplay runs in the editor's World for in-process Play. A panic can take
  the editor down. Use Play in a separate window for isolation.
- Systems that query all cameras or all entities can see editor entities in
  in-process Play. Restrict them with markers or use a separate window.
- Save is blocked during a session. Runtime changes are never written to the
  scene.
- `GameplaySet` is the convention for "only while playing". The editor and
  the player add it for you.
- There are no visual scripts, no C# and no Lua in 1.0.

## Related

- [Entities and components](entities-and-components.md)
- [Project workflow](project-workflow.md)
- [Editor overview](editor-overview.md)
- [Materials and rendering](materials-and-rendering.md)
- [Debugging and profiling](debugging-and-profiling.md)
- [Documentation index](README.md)

# Getting started

This page takes you from a fresh download to a saved scene playing in Becy.

Applies to Becy 1.0.0.

![The Becy editor with the Starter project open](../assets/branding/screenshots/editor-starter.png)

## 1. Open the editor

The release archive contains the editor, the Starter project and these docs.
Unpack it and keep the folder together.

| Platform | Open |
|---|---|
| macOS | `Becy.app`; on first launch it copies the Starter project to `~/Documents/Becy Projects/Starter` and opens it |
| Windows | `Becy.cmd` or `becy.exe`; it opens `Samples\Starter` |
| Linux | `./becy-starter.sh`; it opens `Samples/Starter` |

If you build from source, run `cargo run -p becy-app -- .`:

```sh
cargo run -p becy-app -- .
```

Becy opens the folder passed on the command line, the folder you are in when
it contains `assets/project.ron`, or the bundled Starter project. The first launch also
shows the Welcome window. **Help ▸ Welcome to Becy** opens it again.

## 2. Find your way around

The window has five parts:

| Part | What it is for |
|---|---|
| Top bar | Project and scene, Save/Undo/Redo, Play controls, Search and menus |
| Tool rail (left) | Select, Move, Rotate, Scale, Universal, Pan, Orbit, Measure and the Create button |
| Hierarchy (left dock) | The objects in the open scenes |
| Viewport (center) | The 3D scene |
| Inspector (right dock) | The selected object's components and values |
| Bottom dock | Assets, Console, Problems, Debugger, Animation, Profiler and more |

The status bar at the bottom shows the play state, the scene, the selection,
the object count, warning/error counts and the frame rate.

## 3. Move around the scene

| Input | Action |
|---|---|
| Right mouse drag, or Alt + left drag | Orbit |
| Middle mouse drag, or Shift + right drag | Pan |
| Mouse wheel | Zoom |
| Right mouse held + W/A/S/D/Q/E | Fly |
| F | Focus the selected object |
| 1 / 3 / 7 | Front / right / top view |
| 5 | Toggle orthographic |

The viewport's top-right menu also has camera presets, bookmarks, the 2D UI
view and the camera preview.

## 4. Select and transform

1. Click an object in the Hierarchy or the viewport.
2. Press `W` to move, `E` to rotate, `R` to scale, or `T` for the universal
   gizmo.
3. Drag an axis, a plane handle or the center handle.
4. Press `Esc` while dragging to cancel. A drag is one undo step.
5. Press `Cmd+Z` / `Ctrl+Z` to undo.

The viewport toolbar sets World/Local space (`X`), Pivot/Center (`Z`) and
snapping (`G`). See [scene-editor.md](scene-editor.md) for the full tool set.

## 5. Add and edit components

The Inspector shows every reflected component on the selected object.

1. Click **Add Component**.
2. Search for a component. Categories put the project's own types first.
3. Click it to add it; the change is undoable.
4. Edit fields in the Inspector. Hover a field for its doc-comment tooltip.

The **Components** tab is the full library: it documents every component,
can add one to the selection, create an object with it, or open its source.

To make a component appear in this list:

```rust
use bevy::prelude::*;

/// A pickup the player can collect.
#[derive(Component, Reflect, Clone, Default)]
#[reflect(Component, Default, Clone)]
pub struct Collectible {
    pub value: u32,
}
```

Then register it:

```rust
app.register_type::<Collectible>();
```

See [entities-and-components.md](entities-and-components.md) and
[rust-scripting.md](rust-scripting.md).

## 6. Create objects

Use the **+** at the bottom of the tool rail, **Create** in the menu bar, or
**Shift+A** for Quick Create.

- **3D Object:** Cube, Sphere, Capsule, Cylinder, Plane and others.
- **Light:** Point, Directional, Spot and Area.
- **Camera.**
- **Gameplay:** Spawn Point, Trigger Volume and the project's own entries.
- **Physics**, **UI**, **Effects**, **Navigation** presets.
- **Prefab** and **Model** from the asset browser.
- **From Component:** any component in the registry.

Every creation is one undo step.

## 7. Add assets

1. Open the **Assets** tab.
2. Drag files from Finder/Explorer into the browser, or right-click a folder
   and choose **Import**.
3. Becy imports the file and writes a `.becy` sidecar with its stable UUID.
4. Drag the asset into the scene, or onto an object's material field.

Supported formats: glTF/GLB, PNG/JPEG/HDR/TGA/BMP/WebP, WAV/MP3/FLAC/Ogg and
RON. Renaming or moving a file outside the editor keeps the asset identity.
See [assets-and-importing.md](assets-and-importing.md).

## 8. Save

- `Cmd+S` / `Ctrl+S` saves all open scenes to their own `.scn.ron` files.
- **Save As** is in the scene breadcrumb menu at the top of the window.
- A dot in the scene tab and the status bar means unsaved changes.
- Closing the window, opening another scene or quitting asks before unsaved
  changes are lost.
- Recovery copies are written under `Library/recovery` while you work.

Project settings live in `assets/project.ron` and save automatically shortly
after a change. **File ▸ Project Settings** edits them; **Build Settings** is
under the same menu.

## 9. Play

| Action | Shortcut |
|---|---|
| Play / Stop | `Cmd+P` / `Ctrl+P` |
| Simulate / Stop | `Cmd+Alt+P` / `Ctrl+Alt+P` |
| Pause / Resume | `Cmd+Shift+P` / `Ctrl+Shift+P` |
| Step one tick | `Cmd+.` / `Ctrl+.` |
| Play / Pause | `Space` |

Play runs the game camera in the viewport. Simulate runs gameplay while
keeping the scene camera and tools. Stop restores the pre-play scene exactly.
Save is blocked while a session runs. Use the Play **▾** menu for a separate
game window, input pass-through and time scale.

## 10. Build

Build needs a Rust game crate and a player package. Set both in **Project
Settings** first. The Starter project is scene-only and has neither, so use
Play for it; add your game crate when you are ready to ship a player.

1. Open **File ▸ Build Settings**.
2. Choose a profile: Debug, Development, Release or Shipping.
3. Choose a target. **This machine** is the host.
4. Choose **Build** or **Build & Run**.
5. Find the package under `dist/<target>-<profile>/`.

The package contains the player, the assets, `project.ron` and the startup
scene. On macOS it can be a `.app` bundle. Signing and notarization are
optional. See [project-workflow.md](project-workflow.md) for settings and
[building-from-source.md](building-from-source.md) for toolchain details.

## 11. Learn more

- [Editor overview](editor-overview.md): every panel, menu and shortcut.
- [Scene editor](scene-editor.md): selection, gizmos, multi-scene and Play.
- [Rust scripting](rust-scripting.md): the gameplay workflow.
- [Prefabs](prefabs.md), [physics](physics.md), [animation](animation.md),
  [UI](ui-editor.md), [audio](audio.md), [particles](particles.md) and
  [navigation](navigation-and-ai.md).
- [Troubleshooting](troubleshooting.md) when something does not start.
- [FAQ](faq.md) for short answers.

## Related

- [Installation](installation.md)
- [Project workflow](project-workflow.md)
- [Editor overview](editor-overview.md)
- [Building from source](building-from-source.md)
- [README](../README.md)

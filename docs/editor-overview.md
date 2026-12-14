# Editor Overview

Becy is a desktop editor for Bevy projects. It opens a project folder, shows its scenes, and gives you a hierarchy, an Inspector, a 3D viewport, an asset browser, play controls and debugging tools in one window.

Applies to Becy 1.0.0.

![The Becy editor in the Light theme, with the Welcome window open](screens/light.png)

## The window

The editor has five main parts:

| Part | What it does |
|---|---|
| **Top bar** | Shows the project and scene, the Save / Undo / Redo buttons, the Play controls, the run state, Search and the Build, Debug, Layout and Settings menus. |
| **Tool rail** | The active viewport tool, the other tools, and the Create button. |
| **Docks** | Panels in three areas: left, right and bottom. Each dock shows one tab at a time. |
| **Viewport** | The 3D scene view. It fills the space between the docks. |
| **Status bar** | The run state, the scene and its unsaved badge, the selection, the object count, the active tool hint, warning and error counts, and the frame rate. |

By default on macOS the top bar shares the window title bar, and the menus live in the system menu bar. On Windows and Linux the menus appear in a row under the top bar. The menu set is the same: Becy, File, Edit, Create, Run, Tools, View, Rust, Window and Help.

## Docks and panels

The default layout puts these panels in the docks:

| Panel | Default dock | What it shows |
|---|---|---|
| **Hierarchy** | Left | Every scene object and its parent/child tree. It also lists entities the game spawned during the current session. |
| **Inspector** | Right | The selected object's components and their fields. With nothing selected, it shows the scene's metadata, environment, physics settings and audio mixer. |
| **Assets** | Bottom | The project's asset database: folders, files, search, previews and import actions. |
| **Console** | Bottom | Editor, engine, asset, runtime and build messages. It filters by level and source and links some lines to source code. |
| **Resources** | Bottom | Reflected ECS resources with editable values. |
| **Debugger** | Bottom | Entities, systems, messages and runtime sessions. |
| **Components** | Bottom | The component library. You can read documentation and add components to objects. |
| **Problems** | Bottom | cargo check, clippy, test and rust-analyzer results, with links to source lines. |
| **Animation** | Bottom | The animation timeline and the Animator state machine editor for the selected object. |
| **Profiler** | Bottom | Frame timing, per-system time, memory estimates and a one-frame timeline. |

Tabs move between docks:

1. Drag a tab onto another dock's tab strip.
2. Or right-click a tab and choose **Move to Left/Right/Bottom dock**.
3. Right-click a tab and choose **Pop out to a window** to move it to its own OS window. Close that window to dock the panel back.

An empty dock hides itself. **Reset docks** in the top bar's Layout menu restores the default arrangement. The arrangement is saved with the current layout.

## Tools

The tool rail holds the viewport tools. Shortcuts are defaults; **Keyboard Shortcuts…** (Becy menu or top bar gear) changes them.

| Tool | Shortcut | Use |
|---|---|---|
| Select | Q | Click or drag a box to select. Shift adds, Ctrl/⌘ toggles. |
| Move | W | Move the selection along an axis or on a plane. |
| Rotate | E | Rotate the selection around an axis. |
| Scale | R | Scale the selection along its local axes. |
| Universal | T | Move, rotate and scale handles together. |
| Pan | H | Drag the view. |
| Orbit | O | Drag to orbit the view. |
| Measure | M | Measure distances in the scene. |
| Collider | C | Edit collider shapes with handles. |

The **➕** button at the bottom of the rail opens the Create menu.

The viewport toolbar holds the gizmo settings:

- **Global / Local** space (X).
- **Pivot / Center** (Z).
- **Snap** (G). Hold Ctrl/⌘ while dragging to invert the snap setting.
- Snapping steps and absolute grid snap.
- Gizmo handle size in pixels.

The view menu at the top right of the viewport holds camera presets, projection, alignment, view bookmarks, the 2D UI view, environment preview and camera preview. The physics and navigation debug views are also there.

## Moving the view

These controls work with every tool:

| Input | Action |
|---|---|
| Right mouse drag, or Alt + left drag | Orbit |
| Middle mouse drag, or Shift + right drag | Pan |
| Mouse wheel | Zoom |
| Right mouse held + W/A/S/D/Q/E | Fly forward, left, back, right, down and up |

Camera views use Blender-style keys: 1 Front, 3 Right, 7 Top, 5 toggles orthographic, and 0 aligns the view to the selected object. Ctrl/⌘ with 1, 3 or 7 gives the opposite view. Alt + 1…4 recalls a saved view; Ctrl/⌘ + Alt + 1…4 saves one. The same actions are in the viewport view menu and the command palette.

## Search, Command Palette and Quick Create

The Search field in the top bar opens one popup in three modes:

| Mode | Open with | Search |
|---|---|---|
| **Search Everything** | ⌘K / Ctrl+K, or the Search field | Objects, components, scenes, prefabs, assets, scripts, commands, project settings, view bookmarks and code text. |
| **Command Palette** | ⌘⇧K / Ctrl+Shift+K, or F1 | Commands only. |
| **Quick Create** | ⇧A / Shift+A | Create entries and prefabs. |

Inside the popup, these prefixes switch the mode: `>` commands, `+` create, `@` objects, `#` code text. Use ↑/↓ to move, Enter to run and Esc to close. With an empty query, the popup shows recent commands, recent scenes and assets, and favorites.

![The command palette over the editor](screens/palette.png)

## Menus

| Menu | Main contents |
|---|---|
| **Becy** | About, Settings…, Keyboard Shortcuts, Quit. The top bar gear opens Settings and Keyboard Shortcuts too. |
| **File** | New Scene, Open Recent, Open Scene, Save, Revert to Saved, Project Settings, Build Settings. |
| **Edit** | Undo, Redo, Duplicate, Delete, Select All, Cancel, Search Everything, Command Palette. |
| **Create** | Quick Create, the Create entries, prefabs, models and From Component. |
| **Run** | Play/Stop, Simulate, Pause/Resume, Step One Frame, Build, Build & Run. |
| **Tools** | The viewport tools and the space, pivot and snap toggles. |
| **View** | Focus, camera views, orthographic, align view/object, debug views, theme. |
| **Rust** | New Rust Script, cargo check/build/run/test/clippy/fmt, reload with new code, hot patching, rust-analyzer and toolchain settings. |
| **Window** | Dock visibility, panel tabs, layouts, Plugins, plugin windows. |
| **Help** | Welcome, guided workflows, Keyboard Shortcuts, Command Palette. |

Plugin menus and plugin windows appear in the same menus.

## Themes, scale and layouts

**Preferences** (top bar gear, or Becy ▸ Settings…) holds the interface settings:

- **Theme:** Dark, Light or Custom. Custom sets the accent, panel, window and text colours, the base (dark or light) and the corner radius.
- **UI scale:** 50–250 % on top of the display scale. ⌘+ / ⌘− (Ctrl on Windows and Linux) also changes it.
- **Tool names** in the viewport toolbar.
- **Reduce motion:** removes slides, blooms and wipes but keeps colour feedback.
- **macOS menu bar** and **Top bar in the title bar** (macOS).
- **Lower the frame rate when idle** and **Save power in the background**.

![Preferences and Keyboard Shortcuts as drawers over the editor](screens/drawers.png)

**Keyboard Shortcuts** lets you filter actions, press a new key combination to rebind, add a second binding, remove a binding, see conflicts and reset to the defaults. Shortcut profiles are saved per machine; the project can also keep its own keymap.

**Window ▸ Layout** has six presets:

| Layout | Bottom panel | Notes |
|---|---|---|
| Default | Assets | Hierarchy and Inspector shown. |
| 3D | Hidden | Perspective view. |
| 2D | Assets | Front view. |
| Scripting | Problems | Hierarchy hidden, taller bottom panel. |
| Animation | Animation | Taller bottom panel. |
| Debugging | Debugger | Wider Inspector and a taller bottom panel. |

**Save current** stores the visible panels, their sizes, the bottom tab, open windows, the dock arrangement and (for some presets) the camera view as a named custom layout. The current layout and custom layouts are restored at startup.

## First run and guidance

On first run, Becy opens a **Welcome** window with five action cards:

1. Create a scene.
2. Import assets.
3. Add entities.
4. Build gameplay.
5. Run your game.

The Welcome also lists the guided workflows and has **Don't show this again**. Reopen it from **Help ▸ Welcome to Becy**.

The guided workflows are:

- **Create a Scene:** entity, camera, light, save, play.
- **Create a Character:** model, collider, character controller, input, camera, animation.
- **Create UI:** canvas, panel, text or button, layout, input.

A workflow completes a step only when the work is actually present in the editor. Each step has a **do it for me** action. Callouts are never modal: you can minimise, skip or exit them.

Empty panels explain what they show and offer the next step. For example, an empty Hierarchy offers **Create Entity** and **Guided setup**; an empty Problems panel offers **Run cargo check** and **New Rust Script…**.

## Status and feedback

The top bar's transport shows the current state: **EDITING**, **PLAYING**, **PAUSED**, **SIMULATING** or **SIM PAUSED**. A session also tints the editor and adds a border and caption to the viewport.

The status bar shows:

- the run state;
- the scene name and an **UNSAVED** badge;
- the selected object, or the number of selected objects;
- the object count;
- the active tool's hint;
- warning and error counts (click them to open the Console);
- the frame rate, coloured below 55 and 30 FPS.

Routine results appear as a short line in the status bar ("Saved Main", "Undo Move", "Deleted 3 objects"). Toasts are used for problems, finished cargo tasks and actions you can take back. A toast's Undo action only applies to the history step it was offered for.

## Known limitations

- The menus are native only on macOS. Windows and Linux draw the menu row inside the window.
- Some windowed editors (Shader Graph, Material, Particle, Navigation, Audio and Project Settings) use short empty text instead of the full empty-state cards used by the main panels.
- The Hierarchy does not reorder siblings by dragging. It reparents a row when you drop it on another row; drop it on empty space to unparent. Use the MCP tools when you need an exact sibling index.
- Shortcut profiles are kept on the machine. A project's keymap is stored with the project in `Library/ux_prefs.ron`.
- The editor is immediate-mode egui. Custom editor UI is limited to what egui can draw.

## Related

- [Getting started](getting-started.md)
- [Project workflow](project-workflow.md)
- [Scene editor](scene-editor.md)
- [Entities and components](entities-and-components.md)
- [Assets and importing](assets-and-importing.md)
- [Debugging and profiling](debugging-and-profiling.md)
- [Troubleshooting](troubleshooting.md)
- [README](../README.md)

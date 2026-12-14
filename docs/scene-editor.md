# Scene Editor

The scene editor is where you build a level: select objects in the Hierarchy or the viewport, move them with tools and gizmos, and run the game in Play mode. This page covers the scene view, selection, transforms, cameras, multiple open scenes and the play controls.

Applies to Becy 1.0.0.

## The scene view

The viewport is the 3D view between the docks. It has its own toolbars:

- **Top left:** Global/Local space, Pivot/Center, Snap, snapping steps and gizmo size.
- **Top right:** the view menu (camera presets, projection, alignment, bookmarks, 2D UI view, environment and camera preview) and the projection toggle.

The viewport draws an outline on selected meshes: amber for the active object and a dimmer amber for the rest of the selection. Objects without a surface, such as lights and empties, use a marker or bounding box. Hovering an object shows the object a click will pick.

When a session runs, the viewport gets a border and a caption that says the state. By default, Play shows the game camera and Simulate keeps the scene camera.

## Hierarchy

The Hierarchy lists every authored scene object, grouped by open scene. It is built from Bevy's own `ChildOf` / `Children` relationship, so there is no separate editor tree to keep in sync.

| Action | Result |
|---|---|
| Click a row | Select the object. |
| Shift-click a row | Select the range between the anchor and the clicked row. |
| Ctrl/⌘-click a row | Add or remove one object from the selection. |
| Double-click a row | Frame the object in the viewport. |
| Drag a row onto another row | Make it a child of that object. |
| Drag a row onto empty space | Unparent it. |
| Right-click a row | Create Child, Duplicate, Delete, Unparent, Focus, Create Prefab and prefab actions. |
| Type in **Filter objects** | Show a flat list of matching names. |

Scene headers in the Hierarchy show the scene name and the number of root objects. The eye button hides the scene and the lock button locks it. Right-click a header to set the active scene, move the selection there, or unload an additive scene.

During Play or Simulate, the Hierarchy adds a **Runtime objects** group. It lists entities the game spawned in the current session, up to 500 rows; the Debugger has the full list. Click a runtime row to inspect it. Runtime objects are removed when you press Stop.

The Hierarchy does not reorder siblings by dragging in 1.0. Use the MCP entity tools when an exact sibling index is needed.

## Selection

Selection is shared by the Hierarchy, viewport, Inspector, gizmos and tools. It is a list of object ids; the last id is the active object.

| Input | Viewport | Hierarchy |
|---|---|---|
| Click | Select the object under the cursor. | Select the row. |
| Shift+click | Add to the selection. | Select a range. |
| Ctrl/⌘+click | Toggle one object. | Toggle one object. |
| Drag on empty space | Box select. Shift adds, Ctrl/⌘ toggles. | — |
| Esc | Cancel the active drag, then deselect. | Deselect. |
| Cmd+A / Ctrl+A | Select all scene objects. | Select all scene objects. |
| F | Focus the selected object. | Focus the selected object. |

The viewport picks meshes with Bevy's mesh ray cast. Mesh-less objects such as lights, cameras and empties use a small screen-space icon sphere so they stay clickable.

Box selection tests an object's origin, not its bounds. A large object whose origin is outside the box is not selected.

## Transform tools and gizmos

The tools are Select (Q), Move (W), Rotate (E), Scale (R), Universal (T), Pan (H), Orbit (O), Measure (M) and Collider (C).

Each transform tool draws a gizmo:

- **Move:** axis arrows, plane squares and a view-plane circle.
- **Rotate:** axis rings.
- **Scale:** axis handles with cubes and a center handle for uniform scale.
- **Universal:** move, rotate and uniform scale handles together.

The gizmo settings are in the viewport toolbar:

| Setting | Shortcut | Effect |
|---|---|---|
| World / Local | X | The axes follow the world or the object. |
| Pivot / Center | Z | Rotate and scale around the active object's origin or the selection center. |
| Snap | G | Snap moves, rotations and scales to the configured steps. Hold Ctrl/⌘ while dragging to invert it. |
| Grid snap | — | Snap absolute positions to world grid lines. |
| Handle size | — | Keep the handles a constant size on screen. |

A gizmo drag is one undo step. Press Esc during a drag to cancel and restore the start position. Hovering a handle tells you what the drag will do; while dragging, a readout shows the delta and a line marks the locked axis or plane.

Only top-level selected objects move. A child of a selected parent is not moved twice. The scale gizmo is always in local space, as in Unity and Godot. There is no vertex snapping, surface placement or trackball rotation in 1.0.

## Camera navigation

These controls work with every tool:

| Input | Action |
|---|---|
| Right mouse drag | Orbit. |
| Alt + left mouse drag | Orbit. |
| Middle mouse drag | Pan. |
| Shift + right mouse drag | Pan. |
| Mouse wheel | Zoom. |
| Right mouse held + W/A/S/D/Q/E | Fly forward, left, back, right, down and up. |

Letter shortcuts are off while the right mouse button is held, so the fly keys do not switch tools.

Camera presets and bookmarks:

| Key | Action |
|---|---|
| 1 | Front |
| 3 | Right |
| 7 | Top |
| Ctrl/⌘ + 1, 3 or 7 | Back, Left or Bottom |
| 5 | Toggle orthographic |
| 0 | Align the view to the selected object |
| Ctrl/⌘ + Alt + 0 | Align the selected object to the view |
| Alt + 1…4 | Recall a saved view |
| Ctrl/⌘ + Alt + 1…4 | Save the current view to a slot |

The same actions are in **View ▸ Camera**, the viewport view menu and the command palette.

The view menu also has **2D UI** (edit UI alone at the game's aspect ratio), **Camera preview** (the selected game camera in a small view) and **Preview environment** (fog, sky and post-processing in the scene view).

## Multiple open scenes

Becy can edit several scenes at once. The first scene is the primary document; the others are additive.

1. Open a scene additively from the scene breadcrumb menu, the Assets context menu, or a scene tab's **+** menu.
2. Scene tabs appear when more than one scene is open. Click a tab to make it active; new objects go into the active scene.
3. Right-click a tab or a Hierarchy scene header to hide, lock, set active, move the selection or unload.
4. **Save** writes each open scene to its own file.

A hidden scene is not drawn. A hidden or locked scene cannot be picked or edited. The primary scene cannot be unloaded. A child created under a parent joins the parent's scene, and reparenting an object across scenes moves its subtree into the parent's scene.

Play sessions include every open scene.

## Play, Pause, Step, Simulate and Stop

Play runs the project's game in a runtime. Becy creates the runtime, starts it, and cleans up after it when you stop.

| Mode | What runs | View | Editor tools |
|---|---|---|---|
| **Edit** | Nothing. Game time is paused. | Scene camera | Yes |
| **Play** | `GameStart`, then the game each frame. | Game camera by default | Selection and Inspector |
| **Simulate** | The same gameplay. | Scene camera | Yes; gizmos move live objects |
| **Pause** | No gameplay. Game time is paused. | Unchanged | Yes |
| **Step** | Exactly one gameplay tick. | Unchanged | Yes |
| **Stop** | `GameStop`, cleanup, then restore the pre-play scene. | Scene camera | Yes |

Default shortcuts:

| Action | Shortcut |
|---|---|
| Play / Stop | Cmd+P / Ctrl+P |
| Simulate / Stop | Cmd+Alt+P / Ctrl+Alt+P |
| Pause / Resume | Cmd+Shift+P / Ctrl+Shift+P |
| Step one frame | Cmd+. / Ctrl+. |
| Play / Pause | Space |

Step from Edit starts a paused session and advances one tick. The tick uses the runtime's fixed gameplay step, so gameplay code sees one step.

The **▾** button beside Play opens the play options:

- **Play through the game camera.** Turn it off to keep the scene camera while Play runs.
- **Play in a separate window.** The game runs in its own OS window with the project's rendering settings. The viewport keeps the scene view. Closing that window stops Play.
- **Camera.** With several game cameras, choose one or use the highest priority.
- **Pass input to the game.** In Simulate, send keyboard, mouse and gamepad input to the game. This is off by default.
- **Time scale.** 0.1×, 0.25×, 0.5×, 1×, 2× or 4×.

What Play does to the scene:

- For Play or Simulate in the editor viewport, the editor snapshots every scene object, game resource and the entity set before the session starts. Play in a separate window runs in its own process, so the editor scene is untouched.
- In the viewport, gameplay can change objects, spawn entities and change resources. Those changes are live and visible in the Inspector, marked **LIVE: changes revert on Stop**.
- **Save is blocked** during a session. Runtime changes are not scene data.
- **Stop** on an in-viewport session runs `GameStop`, removes runtime spawns and game resources, restores the pre-play scene exactly, and gives the viewport back to the scene camera. A session in a separate window stops when you press Stop or close that window.

Play and Simulate can switch live. Pause and resume work in both.

## Save and play workflow

1. Save the scene (Cmd+S / Ctrl+S) before a build or hand-off.
2. Press Play to test. Play uses the current scene state, including unsaved edits.
3. Change values or objects while playing to debug. Stop restores the pre-play state.
4. Fix the scene in Edit mode, then save.
5. Use **Play in a separate window** when you need the shipped window shape, or when game code must not touch editor entities.
6. Build the player from **Build Settings** when the scene is ready.

If a scene uses prefabs, Stop restores the pre-play scene exactly; it does not resync prefab instances. A scene opened after a prefab file change is synced on open; saving normalizes its overrides.

## Known limitations

- Play and Simulate run in the editor's World. Game systems that query every camera or every entity can see editor entities. They are restored on Stop, but use **Play in a separate window** for stronger isolation.
- Static (`static`) state in game code is not reset between sessions. Only ECS state, time and scenes are restored.
- In-process Play is not a separate process. A crash or a panic in game code can still take the editor down.
- Box selection tests object origins, not bounds.
- The scale gizmo is local-only. There is no vertex snapping or surface placement.
- The Hierarchy does not provide sibling reordering by drag in 1.0; the MCP entity tools can set a sibling index.
- Animation preview edits are reverted when the preview ends, unless you use the animation panel's record action.

## Related

- [Project workflow](project-workflow.md)
- [Entities and components](entities-and-components.md)
- [Prefabs](prefabs.md)
- [Physics](physics.md)
- [Animation](animation.md)
- [Debugging and profiling](debugging-and-profiling.md)
- [Editor overview](editor-overview.md)
- [README](../README.md)

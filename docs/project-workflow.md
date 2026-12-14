# Project Workflow

A Becy project is a folder. Becy opens that folder, reads its `assets/` directory, and edits the scenes inside it. This page covers opening a project, creating one, the project settings file, scene files, saving and crash recovery.

Applies to Becy 1.0.0.

## Open a project

Start Becy with the project folder as its argument. The folder becomes the working directory and the project root.

```bash
cargo run -p becy-app -- /path/to/MyGame
```

The editor loads `assets/project.ron` when the file exists. It then opens the startup scene named there, or `assets/scenes/main.scn.ron` when the startup scene is missing. If neither scene exists, Becy makes a starter scene in memory and logs:

```
New project: created a default scene. Save with ⌘S.
```

The starter scene has a ground plane, a directional light, a game camera and an orange cube. It is not on disk until you save it.

Becy edits one project at a time. To switch projects, start the editor with the other folder.

## Start a new project

Becy 1.0 does not have a multi-step project wizard. A project is a folder you prepare, then open. This keeps the folder layout plain and lets you put it in version control immediately.

1. Make a project folder with an `assets/` folder inside it.
2. Optional: add `assets/project.ron`. Without it, Becy uses defaults and writes the file after you change a setting.
3. Optional: add a Cargo workspace when you want Rust gameplay code, cargo checks and player builds. Set `game_crate`, `editor_package` and `player_package` in `project.ron` to the crate names you use.
4. Start Becy on the folder and save the starter scene with Cmd+S / Ctrl+S.
5. Open **Project Settings ▸ Project** and set **Startup scene** to the saved scene.

A project can be only a folder of assets. Rust tools, builds and component libraries work when the folder also has the Cargo workspace and the game crate described by the project settings.

## Project settings

Project settings live in `assets/project.ron`. The editor loads them when it starts and saves them half a second after the last change. Settings edits are undoable and do not mark the scene dirty.

**Project Settings** has eight categories:

| Category | What it controls |
|---|---|
| **Project** | Name, version, company, startup scene, game crate, editor package, player package. |
| **Rendering** | Resolution, window mode, vsync, resizing and MSAA. |
| **Input** | Input actions and their keyboard, mouse and gamepad bindings. |
| **Audio** | Master volume and an optional project-wide mixer. |
| **Physics** | Fixed timestep, named collision layers and the collision matrix. |
| **Gameplay** | Named gameplay values (floats, integers, booleans and text). |
| **Build** | Profile, target, output folder, macOS bundle, signing, notarization and archive options. |
| **Plugins** | Project editor extensions and disabled plugin ids. |

The **Save now** button writes the file at once. **Reload** reads it again and discards unsaved setting changes. An invalid file is reported and left untouched until you change a setting.

A partial file is valid: sections and fields that are missing use defaults. This is a small example:

```ron
(
    project: (
        name: "My Game",
        version: "1.0.0",
        company: "",
        startup_scene: "scenes/main.scn.ron",
        game_crate: "crates/game",
        editor_package: "becy",
        player_package: "player",
    ),
    rendering: (
        resolution: (1280, 720),
        window_mode: Windowed,
        vsync: true,
        resizable: true,
        msaa: X4,
    ),
    audio: (
        master_volume: 1.0,
        project_mixer: false,
        mixer: None,
    ),
    physics: (
        fixed_timestep_hz: 64.0,
        layer_names: ["Default", "Player", "Enemy", "Environment"],
        layer_matrix: [],
        mode_2d: false,
    ),
    build: (
        profile: Development,
        target: Host,
        output_dir: "dist",
        strip_editor_files: true,
        macos_app_bundle: true,
        sign: false,
        sign_identity: "-",
        notary_profile: "",
        archive: false,
    ),
)
```

`startup_scene` is relative to `assets/`. The version in this file is the game's version. It is not the version of Becy.

The **Build** category is for building the player. See [installation](installation.md) and the Build section below.

## Scenes

Scenes are files with the `.scn.ron` extension. Each one uses Bevy's serialized ECS world format. Scenes are meant to be edited in Becy; edit the RON by hand only for a targeted fix and keep a copy.

### New scene

**File ▸ New Scene** (or the scene menu in the top bar) creates an empty scene with the starter objects. Its path is `assets/scenes/Untitled.scn.ron`, or `Untitled 1.scn.ron` and so on when the name is taken. The file is written when you save.

### Open a scene

Use one of these:

- **File ▸ Open Scene** lists every scene asset in the project.
- **File ▸ Open Recent** shows the last scenes you opened.
- The scene breadcrumb in the top bar has a path field with **Open** and **Open Additive**.
- In the Assets panel, double-click a scene, or right-click it and choose **Open scene**.
- **Open Additively** in the Assets context menu loads a scene beside the current one.

### Save a scene

**Cmd+S / Ctrl+S** saves the open document. Save also writes every open additive scene to its own file. It is blocked in Play mode: stop the game first. Runtime objects are not saved.

The scene breadcrumb menu has a path field with **Save As**. This changes the primary scene's path and saves it there.

### Reload a scene

**File ▸ Revert to Saved** reloads the scene from disk after the unsaved-changes guard. The command palette calls the same action **Reload Scene from Disk**.

### Unsaved changes

A change marks the document dirty: the scene breadcrumb gets a dot and the status bar shows **UNSAVED**. Before an action replaces the open scene, Becy asks **Save / Don't Save / Cancel**. This applies to:

- New Scene, Open Scene, Open Recent and Revert to Saved;
- quitting or closing the main window;
- Edit Prefab and Back to scene;
- unloading an additive scene from the Hierarchy.

**Save** writes the changes first and then continues. **Don't Save** continues and discards them. **Cancel** stays where you are.

The scene tab's ✖ and **Unload** menu item use the same guard: if the document has unsaved changes, Becy asks before the additive scene closes.

### Scene metadata

With nothing selected, the Inspector shows the scene's **Title**, **Description** and the Becy version that saved it. It also shows the scene environment, physics settings and audio mixer. These values save with the primary scene.

## Multi-scene editing

Becy can keep several scene files open at once. The first scene is the primary document; the others are additive scenes.

- Scene tabs appear under the top bar when more than one scene is open. Click a tab to make it active. New objects go into the active scene.
- Right-click a tab or a Hierarchy scene header for **Set Active Scene**, **Move Selection Here**, hide, lock and **Unload Scene**.
- A hidden scene is not drawn. A locked scene cannot be selected or edited. Data is unchanged.
- **Open Additive** adds a scene. The primary scene cannot be unloaded; open another scene instead.
- A child created under a parent joins the parent's scene. Reparenting across scenes moves the subtree into the parent's scene.
- **Save** writes each open scene to its own path.

Play sessions cover all open scenes.

## Build settings

**File ▸ Build Settings** chooses the build profile and target, then builds the shipped player. The build uses the `player` crate named in `project.ron`.

The profile choices are Debug, Development, Release and Shipping. Shipping uses fat LTO, one codegen unit and stripped symbols. The target choices are the host machine, Windows x64, Linux x64, macOS Apple silicon, macOS Intel and Web.

The output goes to the folder in `build.output_dir` (default `dist`), with one folder per target and profile. The project settings can also:

- strip editor-only `.becy` files from the package;
- make a macOS `.app` bundle with `Info.plist`;
- sign the package (macOS `codesign`, Windows `signtool`);
- notarize and staple a macOS bundle with `notarytool`;
- write a `.zip` of the package.

See the build documentation for the toolchain requirements of each target.

## The Library folder

`Library/` holds derived and local editor data. It is not a source folder. Do not commit it. It is safe to delete it while the editor is closed, but you lose the data below with it.

| Path | Contents |
|---|---|
| `Library/asset_db.ron` | Cached asset records: hashes, import metadata and dependencies. |
| `Library/thumbnails/` | Baked preview images for the asset browser. |
| `Library/Trash/` | Assets you deleted in Becy, moved here by timestamp. |
| `Library/editor_prefs.ron` | Asset favorites, recent assets and scenes, view mode, sort and per-scene view bookmarks. |
| `Library/ux_prefs.ron` | Theme, UI scale, keymap, custom layouts, dock arrangement and welcome/hint state. |
| `Library/build_stats.ron` | Crate counts for build progress estimates. |
| `Library/recovery/` | Copies of unsaved scenes for crash recovery. |
| `Library/autosave/` and `Library/session.ron` | Session handover when the editor restarts with new code. |
| `Library/mcp/` | MCP endpoint, token, settings and optional audit log. |
| `Library/runtime/` | Scene copy for isolated runtimes. |

The source of truth is `assets/`. Commit `assets/`, the Cargo files and your source. Ignore `Library/`.

## Crash recovery

While there are unsaved changes, Becy copies the open scenes to `Library/recovery/` about once a minute. It waits for a quiet moment between edits and writes on a background thread. A lock file stops a second editor on the same project from touching the copy.

If Becy closes unexpectedly, the next start finds the copy and offers **Recover Unsaved Changes**:

- **Recover** opens the scenes with the saved selection, camera and unsaved state. The recovered work is still unsaved; the scene file changes only when you save.
- **Discard** deletes the copy.

If the scene file changed on disk after the copy, the dialog warns you. A normal save or quit removes the copy; an unanswered offer stays for the next start.

The copy is a recovery aid, not a backup. Keep the project in version control.

## Project health checklist

Before you build or hand off a project:

1. **Project Settings ▸ Project** names an existing startup scene.
2. **Problems** shows no cargo errors, and the latest `cargo check` succeeded.
3. **Console** has no failed asset imports or missing dependencies.
4. The scene opens without prefab or asset errors after a restart.
5. `assets/project.ron`, `assets/asset_manifest.ron` and all scenes are under version control.
6. `Library/` and `dist/` are ignored.

MCP clients can request the same checks through the editor's project validation tools.

## Known limitations

- There is no in-editor **New Project** dialog. Prepare the folder and open it as described above.
- A project's settings are not hot-switched from one project folder to another in the same editor process. Restart with the other folder.
- Opening an invalid `project.ron` leaves the file untouched and uses the last valid settings until you change a setting.
- The Build Settings target list shows Web and the other desktop targets even when the required Rust target or linker is not installed. The build reports the missing requirement when you start it.
- Crash recovery copies unsaved scenes, not arbitrary files in `assets/`.

## Related

- [Getting started](getting-started.md)
- [Installation](installation.md)
- [Editor overview](editor-overview.md)
- [Scene editor](scene-editor.md)
- [Assets and importing](assets-and-importing.md)
- [Prefabs](prefabs.md)
- [Troubleshooting](troubleshooting.md)
- [README](../README.md)

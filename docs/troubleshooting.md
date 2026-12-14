# Troubleshooting

Most problems show up in one of three places: the Console, the Problems tab, or the run-state pill in the top bar. Start there, copy the exact message, and check the project folder before changing settings.

Applies to Becy 1.0.0.

## First checks

1. Is the run-state pill showing **Editing**, **Playing**, **Paused**, **Simulating**, **Compiling** or **Building**? Some actions are disabled in some states.
2. Open **Console**. Filter to ERROR and WARNING.
3. Open **Problems**. Check the latest cargo result and **Problems > Runtime**.
4. Check that you opened the right folder: it must contain `assets/project.ron`.
5. Check that the editor binary and the project both belong to Becy 1.0.0.

## Install and launch

| Symptom | Cause | Fix |
|---|---|---|
| macOS says the app cannot be opened | Gatekeeper blocks an ad-hoc signed, non-notarized app | Control-click the app, choose **Open**, then **Open** again. Or allow it in **System Settings > Privacy & Security** |
| macOS says the app is damaged | The download is quarantined or incomplete | Check the SHA-256 first. If it matches, run `xattr -dr com.apple.quarantine /Applications/Becy.app` |
| Windows SmartScreen blocks the app | The build has no commercial code-signing certificate | Choose **More info > Run anyway** after checking the checksum |
| Linux says a shared library is missing | A runtime or development package is absent | Install the package from the error. Builds usually need ALSA and udev development packages |
| The app does not start from Finder but starts from a terminal | The GUI environment has a different `PATH` | Launch from a terminal, or make `cargo` and the app's tools available on the GUI `PATH` |
| The app opens an empty scene | The folder has no `assets/project.ron` or no startup scene | Open the project root, or copy the Starter project. See below |
| The Welcome window does not appear | It was dismissed, or `BECY_NO_WELCOME` is set | Use **Help > Welcome to Becy** |
| No window appears, but the process runs | A graphics device or display problem | Check the terminal output for a graphics or window error. The editor has no headless mode |

## Project and scenes

### Becy created a default scene

The Console says:

> New project: created a default scene. Save with ⌘S.

Becy did not find a project at the folder you passed. It used defaults and made a temporary scene.

Fix:

1. Check that the folder contains `assets/project.ron`.
2. Open **File > Project Settings > Project**.
3. Set **Startup scene** to a file that exists under `assets/`, for example `scenes/main.scn.ron`.
4. Save the scene.

If you want the full sample, open the `Samples/Starter` folder from the release.

### `project.ron` is invalid

The Console reports:

> Project settings: ... (using defaults; the file is left untouched until you change a setting)

Becy keeps the broken file and uses defaults. Fix the RON, or replace it with a known-good copy from the sample. Becy does not overwrite an invalid file until you change a setting.

### The startup scene is missing

Project Settings warns when the startup scene path does not exist. Set it to a scene under `assets/`. The path is relative to `assets/`, not to the project root.

If the game starts from a packaged build, check `startup_scene.txt` in the package. It records the path that was used at build time.

### A scene fails to open

Common causes:

- The file is not valid RON.
- The scene uses a component type that the editor does not know.
- The file was written by a newer, incompatible build.

If the scene uses a game component, make sure the crate that registers it is part of the editor build. A component must derive the needed traits and be registered, usually with `app.register_type::<T>()` in a plugin. Reload the editor after adding or changing the registration.

### Unsaved changes block an action

Becy asks before it discards unsaved work. **Save**, **Don't Save** or **Cancel**. If the editor ended abruptly, the next start offers to restore the recovery copy from `Library/recovery/`. Restored work is still unsaved: save it explicitly.

### Two editors on one project

Use one editor per project folder. Becy keeps preferences, recovery copies, build statistics and MCP state under `Library/`. A second editor on the same folder can conflict with those files. Two different project folders are fine.

### There is no Open Project command

In 1.0, the project is chosen when the editor starts. Pass the project folder as the first argument:

```sh
"/path/to/Becy.app/Contents/MacOS/becy" "/path/to/Project"
```

With no project argument, the app opens the sample shipped beside it. Use the terminal command above to open a specific project.

## Assets and rendering

| Symptom | Cause | Fix |
|---|---|---|
| A new file does not appear in Assets | The file watcher did not see it | Click the **Rescan** button (circular arrows) in the Assets toolbar |
| An asset shows **Import failed** | The importer rejected the file | Open the asset and read the error in the Console; replace or repair the file |
| An asset shows **Missing dependencies** | A sidecar or referenced file is gone | Restore the `.becy` sidecar and the referenced file, then reimport |
| Objects are pink or untextured | A texture or material did not load | Check the material asset and its texture paths; reimport; look for asset errors in the Console |
| A model has no cameras, lights or animations | The file has none, or the import settings turned them off | Open the model asset and check **Import settings** |
| A renamed asset lost its references | The `.becy` sidecar did not move with the file | Keep each `.becy` file with its asset. Reimport and reassign if the UUID changed |
| A shader fails to compile | Invalid WESL or an unsupported feature | Read the shader error in the Console; simplify the graph or shader; check the device's support |
| Textures look wrong after import | The wrong color space or filtering was chosen | Edit the texture asset's import settings and reimport |

Supported model format: glTF 2.0 (`.glb`, `.gltf`). Supported image formats include PNG, JPEG, HDR, TGA, BMP and WebP. Audio supports WAV, MP3, FLAC and Ogg Vorbis.

## Building the game

### `cargo` is not found

Becy found no Cargo on `PATH`. This is common when a macOS app is launched from Finder, because Finder apps do not inherit the shell's full `PATH`.

Fix one of these:

- Launch Becy from a terminal.
- Install Rust with `rustup` for the same user.
- Add `~/.cargo/bin` to the environment the app sees, or package the editor with a launcher that sets `PATH`.

### The Rust target isn't installed

Build Settings shows:

> The Rust target isn't installed. Run: rustup target add &lt;triple&gt;

Run the command, then choose **Re-check**. The Host target needs no extra target.

### Web builds need wasm-bindgen

Build Settings shows:

> Web builds need wasm-bindgen. Run: cargo install wasm-bindgen-cli

Choose **Install Web toolchain**. It installs the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` at the version in `Cargo.lock`. A version mismatch makes `wasm-bindgen` refuse the build.

Web builds are experimental. The game code must be WebAssembly-compatible.

### A build is already running

Only one build or player run can be active at a time. Wait for it in Build Settings. Do not start a second Cargo build from a terminal in the same target folder unless you intend to wait for Cargo's lock.

### Compilation failed

1. Open **Problems**.
2. Click the `file:line:column` link.
3. Fix the code.
4. Choose **Check** or **Build** again.

The full compiler output is also in the Console under the `cargo` source.

### Packaging failed

Build Settings reports the failing stage. Common causes:

- The player executable was not produced.
- A file under `assets/` could not be copied.
- The output folder is read-only or full.
- A plugin build step failed.
- Code signing or notarization failed.

Read the message in Build Settings and the Console. For signing, check the identity and notary profile in **Build Settings > Distribution**.

### The packaged game cannot find its assets

Check that:

- the files are inside `assets/`,
- the startup scene path is relative to `assets/` and uses the same letter case as the file (Linux is case-sensitive),
- the build log says how many asset files were packaged,
- `.becy` sidecars were either kept or not needed by the game.

Editor-only `.becy` files are stripped when **Leave out editor-only files** is on. The shipped build reads `assets/asset_manifest.ron` to map asset UUIDs to paths. Keep the `.becy` files in the source project; the game does not need them.

### The built app is blocked on macOS

A game built by Build Settings is not signed unless you enable **Code-sign**. macOS may block it. Enable signing and notarization in Build Settings, or use the same Gatekeeper steps as for the editor.

### Cross-OS build fails at link time

A cross-OS build needs the target platform's linker and SDK. Install the Rust target is necessary, but not enough. Build on each platform or use the platform runners in the release workflow.

## Play and runtime

### Nothing moves when I press Play

Check the run-state pill: it must show **Playing**, not **Editing**.

Then check:

- Is a `GameCamera` in the scene? If not, the editor camera still shows the scene, but the game may have no view.
- Is the game input toggle on? Simulate turns game input off by default.
- Are the systems in `GameplaySet`? Systems outside it can run in Edit mode, which is usually not what gameplay needs.
- Does the Console show a runtime error?

### Objects move in Play but reset on Stop

This is correct. Play snapshots the authored scene and Stop restores it exactly. Use Save for changes that must persist.

### Physics does not run in Edit mode

This is by design. Game time is paused in Edit. Use Play, Simulate or Step. **Step** advances one Update tick; **Step fixed** advances one fixed timestep, which is the right control for physics.

### Simulate has no input

Simulate disables game input by default. Turn on the game input toggle in the transport options if the simulation needs input.

### The editor crashed when gameplay panicked

Play in the viewport and Simulate run the game in the editor's process and World, so a panic there takes the editor down. For risky tests, use **Play in a window**, an **Isolated World** runtime, or a player process. Those contain the crash.

### A runtime will not start or stops with an error

Open **Debugger > Runtimes** and **Problems > Runtime**. The runtime list shows the state and the error. Common causes are a missing scene, an invalid scene, a missing asset, or a game plugin that is not registered.

### No audio

Check:

- the project and scene volume, and the Audio Mixer,
- an `AudioListener` in the scene (the active game camera can provide one),
- the audio source's clip and bus,
- the file format,
- the system output device.

The Console reports asset load failures.

## Rust workflow

| Symptom | Cause | Fix |
|---|---|---|
| A new script is not in the editor | The editor binary does not contain the new code yet | Run **Rust > Reload Editor with New Code**, or rebuild and restart |
| A new component is not under Add Component | The type is not registered or does not reflect | Derive the needed traits, call `register_type`, and add the plugin |
| `cargo check` runs on every save and is slow | Check on save is on | Turn it off in Problems |
| Source links open the wrong editor | No code editor command was detected | Use the **Rust** menu's **Code editor command** field to set one |
| Hot patching is unavailable | `dx` is not installed | Use **Rust > Hot patching > Install dx**, then restart with hot patching |
| Hot patching does not apply a change | Types or systems changed | Function bodies can be patched; layout or registration changes need a reload |
| rust-analyzer diagnostics are missing | The component is not installed or the server is still indexing | `rustup component add rust-analyzer`, then wait for indexing |
| Reload loses my work | It should not; the session is saved first | If it does, check `Library/recovery/` and report the case |

## MCP and AI clients

| Symptom | Fix |
|---|---|
| Client says Becy is not running | Open the project and choose **Settings > MCP / AI Integration > Start MCP Server** |
| Token rejected | Copy the client configuration again from the MCP window |
| Connection test fails | Check the server is started, then copy the configuration again |
| Approval prompt does not appear | Bring the Becy window to the front |
| Permission denied | Approve the request, or change the permission level deliberately |

See [MCP and AI integration](mcp-and-ai-integration.md) for the full setup.

## Performance

- A debug build is slow. Use **Development** or **Release** for performance checks.
- The Profiler is the first place to look. Compare **Frame** and **Systems** on the same scene and camera.
- **Preferences > Interface** has **Lower the frame rate when idle** and **Save power in the background**. These reduce CPU use, not game speed.
- Very large scenes cost more in the editor. Hide or lock scenes you are not editing.
- GPU timing and GPU memory are device-dependent and may be unavailable.

## Reporting a problem

Include:

- Becy version (`1.0.0`),
- operating system and CPU architecture,
- what you did, step by step,
- what you expected and what happened,
- the exact Console message, copied with **Copy**,
- the Problems result, if a build failed,
- whether the same thing happens in Play in a window or in the player process.

Do not include MCP tokens, private keys, or the contents of `.env` files. Remove personal paths if they matter.

## Related

- [Installation](installation.md)
- [Building from source](building-from-source.md)
- [Debugging and profiling](debugging-and-profiling.md)
- [FAQ](faq.md)

# Debugging and profiling

Becy has built-in tools for the editor, the game, the ECS World and every runtime it hosts. The Console shows logs, Problems shows compiler and runtime failures, the Debugger inspects entities and systems, and the Profiler measures frame and system time.

Applies to Becy 1.0.0.

## Where to look first

| Question | Surface |
|---|---|
| What just happened? | Status bar report, then Console |
| Is something wrong? | Problems tab, and the warning/error counts in the status bar |
| Why did the build fail? | Problems tab, Build Settings, Console |
| Why is the game not running? | Debugger > Runtimes, Problems > Runtime, Console |
| Why is the frame slow? | Profiler > Frame and Systems |
| Which system touches this entity? | Debugger > Entities |
| What is the game state now? | Debugger header, Debugger > Messages, Debugger > Runtimes |

The run-state pill in the top bar and status bar shows **Editing**, **Playing**, **Paused**, **Simulating**, **Sim Paused**, **Compiling**, **Building** or **Debugging**. State is never shown by colour alone.

## Console

Open **Window > Panels > Open Console**, the **Debug** menu, or the Console tab at the bottom.

The Console records:

- level: DEBUG, INFO, WARNING, ERROR,
- source: EDITOR, SYSTEM, ASSET, RUNTIME or BUILD,
- time since the editor started,
- the source file and line, when the event has one,
- repeated identical lines as one line with a count.

Controls:

| Control | Effect |
|---|---|
| Level and source toggles | Show or hide a level or a source; each shows its count |
| Search | Matches the message or the target |
| Click a `file:line` | Opens that location in your code editor |
| Right-click a line | Copy the line or its message |
| Copy | Copies everything visible |
| Time and Source columns | Show or hide them |

Error and warning counts in the status bar open the Console.

Console rows are virtualized, so a long session stays responsive. Crash recovery copies unsaved scenes to `Library/recovery/` about once a minute; if the editor ends abruptly, it offers to restore the copy at the next start.

## Problems

Open the **Problems** tab. It has three parts.

### Cargo results

| Button | Command |
|---|---|
| Check | `cargo check --workspace --all-targets --message-format=json` |
| Clippy | `cargo clippy --workspace --message-format=json` |
| Test | `cargo test --workspace --exclude <editor> --message-format=json` |
| Format | `cargo fmt --all` |

The latest result shows errors, warnings and duration. Each diagnostic has a `file:line:column` link. Click it to open the file in your code editor at that position. Expanding a diagnostic shows the full rendered compiler message.

**Check on save** runs `cargo check` 600 ms after a `.rs` file in the workspace changes. It is on by default and can be switched off.

### Tests

After `Test`, the panel lists each test as passed, failed or ignored. Failures show their captured output and a link to the panic location. A summary line gives the totals.

### rust-analyzer

When `rust-analyzer` is installed, Becy runs its language server and shows its own diagnostics: unresolved modules, missing match arms, naming hints and similar. The section reports indexing progress and error, warning and hint counts. Diagnostics are pulled after indexing, after a file changes, and every 10 seconds.

If Becy cannot find `rust-analyzer`, install it:

```sh
rustup component add rust-analyzer
```

### Runtime failures

**Problems > Runtime** lists:

- runtime crashes and failed starts,
- non-zero exits,
- runtime errors and asset load failures.

These stay listed after the runtime is destroyed.

## Debugger

Open the **Debugger** tab or **Debug > Debugger**. The header shows the current session, game time, frame count, delta time, time scale and the number of runtime-spawned entities.

| View | Shows |
|---|---|
| Entities | Every entity in the editor World, grouped as Scene, Runtime, Editor or Engine |
| Systems | Every system per schedule: live time, runs per second, and the systems and sets before and after it |
| Messages | The `Debug` text of registered message types, per frame |
| Runtimes (n) | Every hosted runtime and its controls |

### Entities

Filter by name, component name or entity id. Click a row to open its details:

- world transform, parent and children,
- components with their sizes,
- the systems that read or write it,
- asset handles and Becy asset ids found in its reflected components.

Double-click an entity to open it in the Inspector. During Play or Simulate, edits to a live entity are runtime edits and revert on Stop.

### Systems

The list is grouped by schedule. Expand a system for its access (reads, writes, exclusive or unbounded) and its ordering edges. Systems that access everything, such as exclusive systems, are marked separately.

The catalog collects schedules across a frame. A schedule that is running cannot be read at the same time, so `First` is collected at the end of the frame and the others at the start.

## Profiler

Open the **Profiler** tab or **Debug > Profiler**. The controls are:

- **Record**: collect data,
- **Freeze**: stop updating the panels while keeping the data,
- **Reset**: clear the history.

The tabs are:

| Tab | Contents |
|---|---|
| Frame | FPS, 1% low, worst frame, frame-time graph, process and system CPU, process memory, time per subsystem, GPU render-pass times |
| Systems | Per-system average and worst time, runs per second and subsystem, with a filter |
| Timeline | One captured frame as per-thread system lanes |
| Memory | Estimated asset memory, world counts and entities per component |

Per-system timing comes from Bevy's `trace` spans and a tracing layer in the editor. The editor enables Bevy's `trace` feature; shipped player builds do not, so the profiler adds no overhead to the game.

Notes:

- GPU pass times need timestamp-query support from the device and backend. A device that does not support it shows no GPU figures.
- Memory figures for assets are estimates from CPU-side data. wgpu does not expose GPU allocations.
- Process CPU and memory come from Bevy diagnostics. A platform that reports zero is shown as unavailable.

A debug build is not a useful performance measurement. Use **Development** or **Release**, and compare the same scene and camera.

## Play, Pause, Step and runtime inspection

| Action | What happens |
|---|---|
| Play | Creates the primary runtime and runs gameplay |
| Simulate | Runs the game without the game camera and, by default, without game input |
| Pause | Stops game time; the Inspector can still edit live state |
| Step | Runs exactly one Update tick |
| Step fixed (Debugger > Runtimes) | Runs exactly one fixed timestep, which runs `FixedUpdate` and physics once |
| Stop | Destroys the runtime and restores the pre-play scene exactly |

Play in the viewport and Simulate use the embedded runtime in the editor World. **Play in a window** uses a separate editor process. Debugger > Runtimes can also start:

- an **Isolated World (headless)** runtime: its own World and thread, the current scene including unsaved edits,
- a **Player process (window)**: the player binary, controlled from Becy,
- a **Player process (headless)**: the player without a window or renderer.

Each runtime row shows its state, frame, FPS, entity and resource counts. The controls are start/pause, step one frame, step one fixed update, reset and stop. The detail pane lists entities, reflected components and game resources. The crosshair button on an entity selects its authored object in the editor.

Runtime logs are tagged with `#n`. A runtime in its own process has its own World, renderer and window. A panic there does not take the editor down. A panic in embedded gameplay still does, because it shares the editor's process and World; use a windowed or isolated runtime when testing risky gameplay.

## Logs and environment variables

The editor and player use Bevy's logging. `RUST_LOG` selects levels and targets:

```sh
RUST_LOG=info cargo run -p becy-app -- .
RUST_LOG=becy_editor::power=debug cargo run -p becy-app -- .
```

The player's log level can also be set in **Project Settings > Plugins > Game log level**. The setting is saved in `assets/project.ron`.

| Variable | Effect |
|---|---|
| `BECY_SMOKE=1` | Run the editor end-to-end smoke test and exit non-zero on failure |
| `BECY_CAPTURE=<dir>` | Save pictures of every panel and window without opening a window |
| `BECY_CAPTURE=<dir>` | Draw every panel and dialog to PNGs without a window |
| `BECY_NO_WELCOME=1` | Do not open the Welcome window |
| `BECY_HEADLESS=1` | Run a project player without a window or renderer |
| `BECY_PLAYER_EXIT_AFTER=N` | Run the player for N frames, print `BECY_PLAYER_OK`, exit |
| `BECY_RUNTIME_CONTROL=stdio` | Let a host control the player over stdin/stdout |
| `BECY_ASSETS_DIR=<dir>` | Assets folder when the scene is outside the project |

Smoke and capture runs write scenes and images. Do not point `BECY_SMOKE` or the capture modes at a project you care about.

## Useful checks

```sh
cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace
```

The editor's Problems tab runs the same kinds of commands in the background.

For a runtime that behaves differently from the editor, repeat the check in:

1. Play in the viewport,
2. Play in a window,
3. an Isolated World runtime,
4. the player process.

If it fails only in the player process, the cause is usually a missing registration, an asset path, or editor-only code leaking into the shipped game.

## Limitations

- A gameplay panic in the embedded runtime stops the editor. Windowed and isolated runtimes contain it.
- Screenshots work for windowed runtimes; there is no screenshot orchestration for every runtime.
- GPU timing and GPU memory depend on device support.
- The profiler measures CPU system spans; it is not a sampling profiler for arbitrary game functions.
- The built-in tools do not replace an OS debugger or Rust's backtrace support. Use your IDE or `rust-gdb` / `lldb` for breakpoints.

## Related

- [Editor overview](editor-overview.md)
- [MCP and AI integration](mcp-and-ai-integration.md)
- [Troubleshooting](troubleshooting.md)

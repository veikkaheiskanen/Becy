# Building from source

Becy is a Rust workspace. The release editor is `becy-app`, and the generic editor library is `becy_editor`. You can build the whole workspace with Cargo and run the editor from the repository root.

Applies to Becy 1.0.0.

## Requirements

| Tool | Needed for |
|---|---|
| Rust stable, recent (this release used 1.99.1) | Everything |
| Cargo | Everything |
| A C/C++ linker | Linking the binaries |
| Git | Getting the source |
| Xcode Command Line Tools (macOS) | The macOS linker |
| Visual Studio Build Tools with the C++ workload (Windows) | The MSVC linker |
| ALSA and udev development packages (Linux) | Audio and input at build time |
| rustup targets (optional) | Windows/Linux/macOS cross-target builds and Web |
| `wasm-bindgen-cli` (optional) | Web player builds |
| `dx` (optional) | Hot patching |

This release was built with Rust 1.99.1. Newer stable Rust is expected to work. Very old toolchains will not: the workspace uses edition 2024 and Bevy 0.20.1.

### macOS

```sh
xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

The first build links against the system frameworks that Bevy needs. No extra Homebrew packages are required.

### Windows

1. Install Rust with `rustup` and the default **MSVC** toolchain.
2. Install **Visual Studio Build Tools** and select **Desktop development with C++**.
3. Open a new terminal and check:

```powershell
rustc --version
cargo --version
```

### Linux

Install a C toolchain, `pkg-config`, and the development packages for ALSA and udev. On Debian and Ubuntu:

```sh
sudo apt update
sudo apt install build-essential pkg-config libasound2-dev libudev-dev
```

Some distributions also need the X11 or Wayland development packages. If the linker reports a missing `-lX11`, `libxkbcommon`, or Wayland library, install the matching development package for your distribution.

Install Rust:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

## Get the source

```sh
git clone https://github.com/veikkaheiskanen/Becy.git Becy
cd Becy
```

The repository has no git metadata in a plain source archive. In that case, unpack the archive and open a terminal in its root.

## Workspace layout

| Crate | Role |
|---|---|
| `crates/becy-app` | The release editor: the generic editor with no game code |
| `crates/becy_editor` | The generic editor library: UI, tools, assets, scene operations, runtime host, MCP |
| `crates/becy_runtime` | Shared runtime: scene model, physics, animation, audio, UI, VFX, navigation, project settings |
| `samples/starter` | The neutral Starter project shipped with the editor |

The root `Cargo.toml` defines four build profiles:

| Profile | Use |
|---|---|
| `dev` | Debug. Fastest to compile, slowest to run. |
| `development` | Optimized with line tables. Good for profiling. |
| `release` | Optimized. Normal release build. |
| `shipping` | Fat LTO, one codegen unit, stripped symbols. The release build. |

The first build compiles Bevy and the renderer. It can take many minutes and several gigabytes of disk.

## Build and run the editor

From the repository root:

```sh
cargo run -p becy-app -- .
```

The final `.` is the project folder. Becy opens that folder. To open another project:

```sh
cargo run -p becy-app -- /path/to/MyGame
```

A debug build is large and slow. For normal use:

```sh
cargo run --profile development -p becy-app -- .
```

## Release builds

Build the editor with the shipping profile:

```sh
cargo build --profile shipping -p becy-app
```

Artifacts:

| Platform | Editor |
|---|---|
| macOS / Linux | `target/shipping/becy-app` |
| Windows | `target\shipping\becy-app.exe` |

A plain optimized build uses `--release` and writes to `target/release`.

The editor's **Build Settings** packages a *game* from the project. It does not package the editor itself. The editor release archives are made by the release workflow from the `shipping` binary.

## Tests and checks

Headless tests:

```sh
cargo test --workspace
```

Opt-in tests that build and run real binaries take longer:

```sh
cargo test --workspace -- --ignored
```

The MCP protocol suite:

```sh
cargo test -p becy_editor --test mcp
```

Lint:

```sh
cargo clippy --workspace
```

`cargo fmt --all` changes every file. Use it only when you intend to format the whole workspace.

## Screenshot capture

Pictures of every panel, in both themes, without opening a window:

```sh
BECY_CAPTURE=/tmp/becy-pictures cargo run -p becy-app -- samples/starter
```

The capture writes only to the folder you give it. It does not save the project.

## Web player builds

The player has a Web build target in **Build Settings**. It is experimental.

1. Install the Web toolchain. Build Settings has **Install Web toolchain**, which runs:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <version from Cargo.lock>
```

2. Select **Web** and a profile in Build Settings.
3. Choose **Build**.

The package runs `wasm-bindgen` and writes an `index.html`. Serve the folder over HTTP; opening `index.html` from the file system does not work with ES modules.

Not every crate compiles to WebAssembly. The game code must avoid native-only APIs, and the editor itself has no Web build.

## Cross-platform builds

Becy builds for the host by default. The Build Settings target list includes Windows x64, Linux x64, macOS arm64 and macOS x64.

A cross-OS native build needs the target platform's linker and SDK. Becy checks whether the Rust target is installed and reports:

> The Rust target isn't installed. Run: rustup target add &lt;triple&gt;

That check is necessary, not sufficient. If the linker is missing, Cargo reports the error in Build Settings and the Console.

For reliable release packages, build on each target platform, or use the release workflow's platform runners. Do not claim a platform was tested because it compiled.

## Packaging a game

1. Open the project.
2. Set **Project Settings > Project > Startup scene**.
3. Open **Project > Build Settings**.
4. Choose a target and a profile.
5. Choose **Build** or **Build & Run**.

The package goes to `dist/<target>-<profile>/` and contains:

- the player executable,
- `assets/` without editor-only `.becy` sidecars when stripping is on,
- `assets/project.ron` with the current settings,
- `startup_scene.txt`,
- a macOS `.app` bundle and `Info.plist` when that option is on.

Build Settings can also codesign, notarize on macOS, and create a ZIP archive. Installers such as DMG, MSI or deb are not generated.

## Common build problems

| Symptom | Fix |
|---|---|
| `linker 'cc' not found` on macOS | Install Xcode Command Line Tools |
| `cannot find -lasound` on Linux | Install `libasound2-dev` |
| `libudev` not found on Linux | Install `libudev-dev` |
| `error: linker 'link.exe' not found` on Windows | Install the MSVC build tools with the C++ workload |
| Build stops with no memory | Close other apps, use fewer parallel jobs: `CARGO_BUILD_JOBS=2` |
| Disk full while linking | Free several gigabytes; `shipping` duplicates artifacts |
| A target shows "setup needed" | Run the command shown in Build Settings, then **Re-check** |
| Web build says `wasm-bindgen` is missing | Use **Install Web toolchain** or install the matching version |
| `A build is already running` | Wait for the current build in Build Settings |

## Related

- [Installation](installation.md)
- [Getting started](getting-started.md)
- [Project workflow](project-workflow.md)
- [Troubleshooting](troubleshooting.md)

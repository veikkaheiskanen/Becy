# Installing Becy

Becy is a native desktop editor for the Bevy game engine. It ships as a ready-to-run application with the Starter project, documentation, and license files. There is no installer: you download an archive, unpack it, and run the app.

Applies to Becy 1.0.0.

## Before you download

Becy is a project editor. It always opens one project folder: the folder that contains `assets/project.ron`. The release archive includes the **Starter** project. You can also open any project folder with the same layout.

You do not need Rust to open a project, edit a scene, or press Play. You need Rust and Cargo for:

- `Build` and `Build & Run` in Build Settings,
- cargo tasks in the Problems panel,
- creating and compiling Rust scripts,
- reloading the editor with new game code.

## What the release contains

| Item | Purpose |
|---|---|
| `Becy.app` (macOS) or `becy` / `becy.exe` | The editor |
| `Samples/Starter` | A neutral scene project: ground, sun, camera and cube |
| `docs/` | The user documentation |
| `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_NOTICES.md` | License and third-party notices |
| `SHA256SUMS.txt` | Checksums for the release archives |

The archive names for v1.0.0 are:

| Platform | Archive |
|---|---|
| macOS, Apple Silicon | `Becy-1.0.0-macos-arm64.zip` |
| macOS, Intel | `Becy-1.0.0-macos-x64.zip` |
| Windows x64 | `Becy-1.0.0-windows-x64.zip` |
| Linux x64 | `Becy-1.0.0-linux-x64.tar.gz` |

## Platform status

| Platform | Editor | Status in v1.0.0 |
|---|---|---|
| macOS 11 or later, Apple Silicon | Native | Primary v1.0.0 package, produced on macOS arm64 |
| macOS 11 or later, Intel | Native | Configured and built by CI; not tested on the release machine |
| Windows 10/11 x64 | Native | Built by CI; not tested on the release machine |
| Linux x64 | Native | Built by CI; not tested on the release machine |
| Web | Player build target only | Experimental; no editor build and no web release |
| Mobile and consoles | None | Not supported |

"Built by CI" means the release workflow compiles the platform. It does not mean the package was launched on that platform. The release notes state which packages were actually smoke-tested.

## System requirements

| Platform | Requirements |
|---|---|
| macOS | macOS 11 or later, Metal-capable GPU, 8 GB RAM or more recommended |
| Windows | Windows 10 or 11, x64, DirectX 12 or Vulkan GPU, 8 GB RAM or more recommended |
| Linux | x64, Vulkan or OpenGL GPU, ALSA, 8 GB RAM or more recommended |

The editor and Starter project need several hundred megabytes. Build caches and packaged games need much more space. A first Rust build of the workspace can use several gigabytes.

## Verify the download

The release includes a checksums file. Compare the archive before you unpack it.

macOS:

```sh
shasum -a 256 Becy-1.0.0-macos-arm64.zip
```

Linux:

```sh
sha256sum Becy-1.0.0-linux-x64.tar.gz
```

The value must match the line for your archive in `SHA256SUMS.txt`. If it does not match, download the archive again. Do not run a file that failed the check.

## Install on macOS

1. Download `Becy-1.0.0-macos-arm64.zip` or `Becy-1.0.0-macos-x64.zip`.
2. Verify the checksum.
3. Double-click the ZIP. macOS unpacks a folder with `Becy.app`, `Samples`, `docs` and the license files.
4. Keep that folder together. Move the whole folder to `Applications` or another place you can find. Do not move only `Becy.app` if you want the Starter project.
5. Double-click `Becy.app`. On first launch it copies `Samples/Starter` to `~/Documents/Becy Projects/Starter` and opens that copy, so the app bundle stays untouched and the project is writable.

The v1 macOS package is ad-hoc signed, not notarized with an Apple Developer ID. Gatekeeper may block the first launch.

If macOS says the app cannot be opened:

1. Control-click `Becy.app` and choose **Open**.
2. Choose **Open** again in the dialog.
3. If the app is still blocked, open **System Settings > Privacy & Security**, find the Becy message, and choose **Open Anyway**.

If macOS says the app is damaged, remove the quarantine flag only if you trust the download and the checksum matched:

```sh
xattr -dr com.apple.quarantine /Applications/Becy.app
```

Do not use this command on files from an unknown source.

### Open the Starter project on macOS

The first launch opens the Starter project automatically. To open it again, or to open another project, pass the folder to the app. Run this from the folder you unpacked:

```sh
open -a "$PWD/Becy.app" --args "$PWD/Samples/Starter"
```

If you moved the folder, use the new path. The project folder must contain `assets/project.ron`. You can also set `BECY_PROJECT_DIR` to a project folder before launching.

To open this repository as a project from a source checkout:

```sh
cd /path/to/Becy
cargo run -p becy-app -- .
```

## Install on Windows

1. Download `Becy-1.0.0-windows-x64.zip`.
2. Verify the checksum.
3. Right-click the ZIP and choose **Extract All**.
4. Keep the `Samples` folder next to `becy.exe`.
5. Run `becy.exe` or `Becy.cmd`. It opens `Samples\Starter`.

Windows SmartScreen may show a warning because the build is not signed with a commercial certificate. Choose **More info > Run anyway** only if you trust the download and the checksum matched.

To open a project from PowerShell:

```powershell
.\becy.exe "C:\Games\MyGame"
```

The folder must contain `assets\project.ron`.

The release packages contain no MSI or EXE installer. Keep the `Samples` folder next to the executable if you want the Starter project, and keep `docs` for offline documentation.

## Install on Linux

1. Download `Becy-1.0.0-linux-x64.tar.gz`.
2. Verify the checksum.
3. Unpack it:

```sh
tar -xzf Becy-1.0.0-linux-x64.tar.gz
```

4. Run the editor from the unpacked folder:

```sh
cd Becy-1.0.0-linux-x64
./becy "Samples/Starter"
```

If the archive does not keep the executable bit, set it:

```sh
chmod +x becy
```

Run Becy from a terminal the first time. If a graphics library or audio device is missing, the terminal shows the error that a desktop launcher would hide.

The editor needs the development tools only when it calls Cargo. For Rust work, install a stable Rust toolchain with `rustup` and make sure `cargo` is on `PATH`.

## First launch

On first launch Becy shows the **Welcome** window. It offers five starting points:

- Create a scene
- Import assets
- Add entities
- Build gameplay
- Run your game

Choose a card, or close the window and use the editor normally. **Help > Welcome to Becy** opens it again later. To skip it in automated runs, set `BECY_NO_WELCOME=1`.

The welcome is off during smoke runs (`BECY_SMOKE`).

## Open a project

Becy does not have a project picker in 1.0. A project is a folder, and the folder is passed at launch:

```sh
# macOS, from a terminal (use your app's real path)
"/path/to/Becy.app/Contents/MacOS/becy" "/path/to/MyGame"

# Windows
.\becy.exe "C:\Games\MyGame"

# Linux
./becy "/home/me/Games/MyGame"
```

The folder must contain:

```
MyGame/
  assets/
    project.ron        project settings and the startup scene
    scenes/
      main.scn.ron     any scene name; project.ron points to it
  Cargo.toml           the workspace, when you build Rust code
  crates/
    game/              gameplay code
    ...
```

If `assets/project.ron` is missing, Becy uses defaults and creates a default scene. The console says:

> New project: created a default scene. Save with ⌘S.

That is useful for a quick test, but it is not a complete project. Copy the Starter project or this repository to start with a working project.

## Where Becy keeps files

| Path | Contents |
|---|---|
| `assets/project.ron` | Project name, version, startup scene, rendering, input, audio, physics, build settings |
| `assets/` | Scenes, prefabs, models, textures, materials, audio and shaders |
| `Library/` | Per-machine editor state: preferences, recovery copies, MCP settings, build statistics |
| `dist/` | Packaged games from Build Settings |
| `target/` | Rust build output |

`Library/` is local state. Keep it out of version control. `assets/project.ron` and the `.becy` asset sidecars are part of the project.

## Uninstall

Delete the Becy application and the project folders you created. Becy writes no system-wide files and has no installer or background service. `Library/` is inside each project.

## Unsupported platforms

- The Becy editor is desktop-only. It has no Web or mobile build.
- Project builds have a Web player target, but it is experimental. The game code must compile for `wasm32-unknown-unknown`, and Web builds need `wasm-bindgen`.
- There is no console build target.
- Cross-OS builds from macOS to Windows or Linux need the target platform's linker and SDK. Becy checks the Rust target but cannot supply that SDK.

## Related

- [Getting started](getting-started.md)
- [Building from source](building-from-source.md)
- [Troubleshooting](troubleshooting.md)
- [FAQ](faq.md)

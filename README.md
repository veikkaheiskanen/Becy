# Becy

![Becy — the visual game editor built on Bevy](assets/branding/banner/readme-banner.png)

**Becy is a visual game editor for [Bevy](https://bevy.org), written in Rust.**
It gives Bevy the workflow developers expect from Unity, Godot or Unreal:
a scene hierarchy, a reflection inspector, transform gizmos, prefabs, an asset
pipeline, play mode, debugging, packaging and an MCP server for AI clients.

Bevy has no first-party editor. Becy is that editor, built on Bevy's own ECS,
reflection and scene format rather than beside them. Projects stay plain Rust
and Bevy; Becy adds the authoring, play, debug and build loop around them.

**Version 1.0.0.** macOS, Windows and Linux. MIT OR Apache-2.0.

[Documentation](docs/README.md) · [Getting started](docs/getting-started.md) ·
[Build from source](docs/building-from-source.md) · [Contributing](CONTRIBUTING.md) ·
[Known limitations](#known-limitations)

---

## A look at the editor

![The Becy editor with the Starter project: hierarchy, 3D viewport, inspector and profiler](assets/branding/screenshots/editor-starter.png)

*The Starter project in Becy: a real scene, editable object by object.*

![The Becy editor in the Light theme](assets/branding/screenshots/editor-light.png)

## What Becy does

| Area | What you get |
|---|---|
| **Scene editing** | Hierarchy, multi-scene editing, box selection, Move/Rotate/Scale/Universal gizmos, snapping, camera bookmarks, 2D UI view |
| **Inspector** | Every reflected Bevy component is editable, with tooltips from doc comments, ranges, sliders, custom inspectors and undo |
| **Prefabs** | Prefab assets, instances, override detection, Apply/Revert and nested content |
| **Play mode** | Play, Simulate, Pause, Step and Stop in an isolated runtime; inspect live entities and resources; Play in a separate window |
| **Assets** | Asset database with stable UUIDs, `.becy` sidecars, drag and drop, importers for glTF/GLB, images, audio and RON, thumbnails and previews |
| **Rust workflow** | New Rust Script templates, cargo check/build/test/clippy/fmt, structured Problems, source navigation, rebuild-and-restart with session hand-over |
| **Rendering** | PBR materials, shared `.mat.ron` assets, WESL shader materials, unlit shader graphs, lights, environment, fog, bloom and tonemapping |
| **Physics** | Avian 3D bodies, colliders, joints, characters, collision layers, 2D mode and debug views |
| **Animation** | Clips, transform and property tracks, events, timeline preview and Animator state machines |
| **Audio** | Sources, mixers, spatial sound and authoring tools |
| **UI** | Bevy UI authoring on a canvas: nodes, text, buttons, sliders, inputs, layout and UI scale |
| **Particles** | CPU and optional GPU particle systems, presets, curves, collisions and sub-emitters |
| **Navigation** | Grid navigation, agents, obstacles and a patrol/chase/attack AI component |
| **Debugging** | Console, Problems, profiler, ECS and system inspection, runtime sessions and frame diagnostics |
| **Build** | Four profiles (Debug, Development, Release, Shipping), native targets, macOS bundles, signing, notarization and ZIP output |
| **AI integration** | An MCP server with 85 tools in 13 categories, undoable edits, approvals and an audit trail |

## Installation

Becy ships as a ready-to-run application. There is no installer and no account.

### macOS

1. Download `Becy-1.0.0-macos-arm64.zip` (Apple silicon) or
   `Becy-1.0.0-macos-x64.zip` (Intel).
2. Verify it against `SHA256SUMS` (see [installation](docs/installation.md)).
3. Unpack the ZIP and keep the folder together.
4. Open `Becy.app`. On first launch it copies the Starter project to
   `~/Documents/Becy Projects/Starter` and opens it.

The macOS build is ad-hoc signed, not notarized with an Apple Developer ID.
If macOS blocks the first launch, right-click `Becy.app` and choose **Open**.

### Windows

Download `Becy-1.0.0-windows-x64.zip`, verify the checksum, unpack it, and run
`Becy.cmd` (or `becy.exe`). It opens `Samples\Starter`.

Windows SmartScreen may warn because the build is not code-signed with a
commercial certificate.

### Linux

```sh
tar -xzf Becy-1.0.0-linux-x64.tar.gz
cd Becy-1.0.0-linux-x64
./becy-starter.sh
```

See [installation](docs/installation.md) for required system libraries.

All archives include the editor, the Starter project, the full documentation,
licenses and third-party notices. The
[installation guide](docs/installation.md) has checksum commands, platform
requirements and Gatekeeper/SmartScreen notes.

## Quick start

1. **Open a project.** The release opens the Starter project. A project is a
   folder with `assets/project.ron`.
2. **Edit the scene.** Select an object in the Hierarchy. Move it with `W`,
   rotate with `E`, scale with `R`; `T` is the universal gizmo.
3. **Inspect.** Use the Inspector on the right. **Add Component** lists every
   reflected component in the project, including your own Rust types.
4. **Save.** `Cmd+S` / `Ctrl+S`. Scenes are `.scn.ron` text files.
5. **Play.** `Cmd+P` / `Ctrl+P`, or the Play button. Pause, step and stop from
   the transport. Stop restores the scene exactly.
6. **Build (projects with a game crate).** Set the game crate and player
   package in **Project Settings**, then use **File > Build Settings**, choose
   a profile and target, and **Build** or **Build & Run**. The player is
   written to `dist/`. The Starter project has no game crate; use Play for it.

Continue with [getting-started.md](docs/getting-started.md).

## Supported platforms

| Platform | v1.0.0 status |
|---|---|
| macOS 11+, Apple silicon | Package built and smoke-tested on this release machine |
| macOS 11+, Intel | Build target configured; built by the release workflow; not tested on this release machine |
| Windows 10/11 x64 | Build target configured; built by the release workflow; not tested on this release machine |
| Linux x64 | Build target configured; built by the release workflow; not tested on this release machine |
| Web | Player build target only, experimental; no editor and no web release |
| Mobile, consoles | Not supported |

"Built by the release workflow" means the code compiles for that platform.
It does not mean the package was launched there. The release notes state
exactly what was tested.

## Build from source

Requirements: Rust stable (2024 edition; 1.85 or newer), Cargo, and the
platform libraries listed in
[building-from-source.md](docs/building-from-source.md). A GPU with Metal,
Vulkan or DirectX 12 support is required to run the editor.

```sh
git clone <repository-url> Becy
cd Becy
cargo run -p becy-app             # open the generic editor
cargo test --workspace            # headless tests
```

Build a shipping binary and package it:

```sh
cargo build --profile shipping -p becy-app
scripts/package-release.sh --version 1.0.0
scripts/generate-checksums.sh dist
```

The release workflow (`.github/workflows/release.yml`) is the routine path.
It builds every configured platform, packages the editor and Starter project,
writes checksums and publishes only after an approval environment is confirmed.

## Rust scripting

Gameplay is plain Rust in a project's game crate. Derive `Reflect`, register the
type, and the editor lists it under **Add Component**:

```rust
use bevy::prelude::*;

/// Rotates the object around an axis.
#[derive(Component, Reflect, Clone, Default)]
#[reflect(Component, Default, Clone)]
pub struct Spinner {
    pub axis: Vec3,
    pub speed: f32,
}

fn spin(time: Res<Time>, mut q: Query<(&Spinner, &mut Transform)>) {
    for (s, mut t) in &mut q {
        t.rotate(Quat::from_axis_angle(s.axis.normalize_or_zero(), s.speed * time.delta_secs()));
    }
}
```

Systems go in `GameplaySet` so they only run while the game runs. **Rust > New
Rust Script** creates components, systems, plugins, resources, messages,
states, controllers, AI controllers and shader materials, and wires them into
`scripts/mod.rs` automatically. The Problems panel runs cargo check, build,
test, clippy and fmt with clickable diagnostics.

Rust code reload is a rebuild and restart with the session handed over, not
in-place type reload. See [rust-scripting.md](docs/rust-scripting.md).

## MCP and AI integration

Becy's MCP server lets Claude Desktop, Codex, Claude Code, Cursor and other MCP
clients inspect, edit, run, screenshot and debug the project. AI edits go
through the same undoable `EditorCommand` layer as human edits, so every
change can be reverted and appears in the audit trail. The server binds to
loopback, uses a per-project token, and asks for approval on dangerous or bulk
actions.

Open **Settings > MCP / AI Integration** in the editor and follow
[mcp-and-ai-integration.md](docs/mcp-and-ai-integration.md).

## Documentation

- [Documentation index](docs/README.md)
- [Getting started](docs/getting-started.md)
- [Installation](docs/installation.md)
- [Building from source](docs/building-from-source.md)
- [Editor overview](docs/editor-overview.md)
- [Project workflow](docs/project-workflow.md)
- [Scene editor](docs/scene-editor.md)
- [Entities and components](docs/entities-and-components.md)
- [Assets and importing](docs/assets-and-importing.md)
- [Prefabs](docs/prefabs.md)
- [Rust scripting](docs/rust-scripting.md)
- [Materials and rendering](docs/materials-and-rendering.md)
- [Physics](docs/physics.md)
- [Animation](docs/animation.md)
- [UI editor](docs/ui-editor.md)
- [Audio](docs/audio.md)
- [Particles](docs/particles.md)
- [Navigation and AI](docs/navigation-and-ai.md)
- [Debugging and profiling](docs/debugging-and-profiling.md)
- [MCP and AI integration](docs/mcp-and-ai-integration.md)
- [Troubleshooting](docs/troubleshooting.md)
- [FAQ](docs/faq.md)

The milestone notes in `docs/milestone-*.md` record what each area implements
and what it leaves open. They are engineering notes, not user guides.

## Known limitations

Becy 1.0 is a complete editor, but it is not a finished Unity. These are the
limits worth knowing before you start:

- **Desktop only.** There is no web editor, mobile editor or console target.
  The player has an experimental WebAssembly target.
- **In-process Play shares the editor's World.** A panic in gameplay can take
  the editor down. Use Play in a separate window for stronger isolation.
- **Rust reload is rebuild-and-restart.** The session is handed over, but type
  changes never hot-swap. Optional hot patching covers function bodies only.
- **No asset import for every format.** glTF/GLB, PNG/JPEG/HDR/TGA/BMP/WebP,
  WAV/MP3/FLAC/Ogg and RON are supported. Other engine formats are not.
- **Cross-OS builds need the target SDK and linker.** Becy checks the Rust
  target but cannot supply a Windows SDK or a macOS SDK on Linux.
- **GPU timings depend on the device and backend.** They are not available
  everywhere.
- **Shader graphs are unlit**, navigation is a 2.5D grid, GPU particles are a
  reduced feature set, and 2D physics is a subset of 3D physics.
- **No installers.** Release packages are archives; DMG, MSI and deb packages
  are not produced.
- **The release editor is generic.** It does not include a game or a game
  player. Play runs the scene with the generic runtime; project-specific Rust
  gameplay needs a project editor built with your game crate.
- **Windows, Linux and Intel macOS packages were not launched on the machine
  that built the v1.0.0 macOS package.** Test them before you rely on them.

The "Known limitations" section of each guide has the details for that area.

## Roadmap

Planned after 1.0.0, in no committed order:

- Real-hardware testing and signing for Windows, Linux and Intel macOS.
- Installers: DMG for macOS, MSI for Windows, deb/AppImage for Linux.
- Project creation from the editor, and more sample templates.
- Dedicated curve and gradient widgets; component property grouping.
- Full empty states for every windowed editor.
- Faster Rust iteration: optional function-body hot patching as a first-class
  workflow.
- More GPU profiling coverage and memory reporting.
- Better sibling reordering and drag-and-drop in the Hierarchy.

The roadmap is a direction, not a promise. Open an issue to discuss a feature.

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for the
development setup, code style, test commands and pull request checklist. By
participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

The most useful reports right now are reproducible editor bugs, missing
platform coverage, and documentation errors. Please do not open a public issue
for a security problem; follow [SECURITY.md](SECURITY.md).

## License

Becy is dual-licensed under the [MIT License](LICENSE-MIT) or the
[Apache License 2.0](LICENSE-APACHE), at your option.
Copyright © 2026 Veikka Heiskanen and the Becy contributors.

Third-party crates and fonts keep their own licenses. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and the license files in
`crates/becy_editor/assets/fonts/`.

Bevy and Rust are trademarks of their respective foundations. Becy is not
affiliated with or endorsed by either.

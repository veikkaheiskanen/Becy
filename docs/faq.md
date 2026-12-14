# Frequently asked questions

Short answers about what Becy is, what it supports, and what it does not do in version 1.0.0.

Applies to Becy 1.0.0.

## What is Becy?

Becy is a native visual editor for the Bevy game engine. It gives Bevy the workflow game developers expect from Unity, Unreal or Godot: a scene hierarchy, an inspector, transform tools, prefabs, Play mode, an asset browser, build settings and an MCP server for AI clients.

## Does the release include a game?

No. The release contains the generic Becy editor and the neutral Starter project. It does not contain a game, a game player, or game assets.

## Is Becy a game engine?

No. Bevy is the engine. Becy is the editor and runtime host around it. Games are plain Bevy apps written in Rust. Becy adds authoring, play, debug and build tools; it does not replace Bevy's ECS, renderer, physics or asset system.

## Which Bevy version does Becy use?

Bevy 0.20.1, with `bevy_egui` 0.43.1 for the editor interface.

## Which platforms are supported?

| Platform | Status |
|---|---|
| macOS 11+, Apple Silicon | Supported; primary package for the v1.0.0 release |
| macOS 11+, Intel | Build target configured; built by CI, not tested on the release machine |
| Windows 10/11 x64 | Build target configured; built by CI, not tested on the release machine |
| Linux x64 | Build target configured; built by CI, not tested on the release machine |
| Web | Player build target only; experimental; no editor build |
| Mobile, consoles | Not supported |

The release notes state which packages were actually smoke-tested.

## Is there a web version of the editor?

No. The editor is a native desktop application. The player has a Web build target, but it is experimental and needs `wasm32-unknown-unknown` and `wasm-bindgen`. No web release is published for v1.0.0.

## Is Becy free?

The source is open under the MIT License or the Apache License 2.0, at your choice. This release defines no price, paid tier, subscription or account.

## What license does Becy use?

Dual-licensed under **MIT OR Apache-2.0**. Copyright 2026 Veikka Heiskanen. See `LICENSE-MIT`, `LICENSE-APACHE` and `THIRD_PARTY_NOTICES.md`.

## Can I sell a game made with Becy?

Yes. The MIT and Apache licenses permit commercial use of the editor code, and your game code and original assets remain yours.

Check the licenses of everything you ship with it:

- Bevy, Avian and other Rust dependencies have their own licenses. `THIRD_PARTY_NOTICES.md` lists the main ones.
- Fonts and icons used by the editor are under the SIL Open Font License and MIT; their license files are included.

## Do I need to know Rust?

To open a scene, arrange objects, edit materials, set up lights, build a UI, create prefabs and press Play, you do not need to write Rust. The editor exposes those systems through its interface.

To write new gameplay, you need Rust. Gameplay code is a Rust component and system in your game crate. Becy does not have a visual scripting language in 1.0.

## Do I need Rust installed to run the editor?

No, not for editing, saving, loading and Play. The editor contains the game runtime.

You need Rust and Cargo for:

- `Build` and `Build & Run`,
- cargo tasks and rust-analyzer,
- new Rust scripts,
- reloading the editor with new game code.

## How do I create a new project?

In 1.0, a project is a folder with `assets/project.ron`. There is no separate new-project wizard. The supported starting points are:

- the **Starter** project included in the release,
- a project folder you create with `assets/project.ron`.

Copy the Starter project, rename it, and edit **Project Settings > Project** (name, version, company, startup scene, game crate, editor package, player package).

Becy can open an empty folder and create a default scene, but that folder is not a complete workspace until it has `Cargo.toml`, `assets/project.ron` and the game crates.

## Can I use Becy with my existing Bevy game?

Not with a one-click importer. Becy 1.0 ships as a workspace with these crates:

- `becy-app` (release editor),
- `becy_editor` (generic editor library),
- `becy_runtime` (runtime model),
- `samples/starter` (the Starter project).

The editor library is generic and documented through its plugin API, but adapting an arbitrary Bevy project means fitting it into this layout. Use the Starter project as the starting point.

## How do I ship a game?

You need a Rust game crate and a player package in the project. The Starter
project is scene-only, so it cannot produce a player until you add them.

1. Set the startup scene in Project Settings.
2. Open **Project > Build Settings**.
3. Choose the target and a profile.
4. Choose **Build** or **Build & Run**.
5. Find the package in `dist/<target>-<profile>/`.

The package contains the player, the assets, the project settings and the startup scene. On macOS it can be a `.app` bundle. Signing and notarization are optional.

The package is a folder or a ZIP, not an installer. DMG, MSI and deb packages are not generated.

## Where are my project settings?

`assets/project.ron` holds project, rendering, input, audio, physics, gameplay, build and plugin settings. It ships with the game.

Per-machine editor state is under `Library/`:

| File | Contents |
|---|---|
| `Library/ux_prefs.ron` | Theme, UI scale, shortcuts, layouts, guidance |
| `Library/mcp/settings.ron` | MCP server settings |
| `Library/mcp/token` | Local MCP bearer token |
| `Library/recovery/` | Crash-recovery copies of unsaved scenes |

`Library/` should stay out of version control.

## Does Becy collect telemetry?

The editor code in this repository has no telemetry, analytics or account system. It does not send usage data. The MCP server is local to the machine and bound to `127.0.0.1`.

Cargo downloads crates from crates.io when it builds, and your MCP client follows its own network policy. Those are separate from Becy.

## Can an AI client edit my project?

Yes, through the local MCP server. It is off by default. When you enable it, an AI client can inspect, edit, run, screenshot and debug the project through the same undoable editor commands a person uses.

Edits are undoable, batched and audited. Dangerous actions and bulk changes need your approval. The server binds to loopback, uses a per-project bearer token and exposes no shell.

See [MCP and AI integration](mcp-and-ai-integration.md).

## Is AI required to use Becy?

No. The editor, Play mode, build pipeline and documentation work without any AI client or network connection. MCP is optional.

## How do I update Becy?

Replace the application with the new release archive. Becy has no auto-updater. Your projects and their `assets/` data stay where they are. Back up a project before you open it with a new major version.

## What file formats does Becy use?

| Kind | Format |
|---|---|
| Scenes | `.scn.ron` |
| Project settings | `project.ron` |
| Materials | `.mat.ron` |
| Shader graphs | `.shadergraph.ron` |
| Animation clips and controllers | `.anim.ron`, `.controller.ron` |
| Physics materials | `.physmat.ron` |
| Models | glTF 2.0: `.glb`, `.gltf` |
| Images | PNG, JPEG, HDR, TGA, BMP, WebP |
| Audio | WAV, MP3, FLAC, Ogg Vorbis |
| Gameplay | Rust |

The text formats are RON and Rust, so they diff and merge reasonably well.

## Can I use version control?

Yes. The intended setup is:

- commit `assets/`, including `assets/project.ron` and the `.becy` asset sidecars,
- commit the Rust workspace,
- ignore `Library/`, `target/` and `dist/`.

The `.becy` sidecars hold stable asset UUIDs. If you lose a sidecar, the asset gets a new UUID and references to it can break.

## Can two people edit one project at the same time?

Not in the same folder with two editors. Becy keeps recovery, preferences, MCP state and build statistics in `Library/`. Use one editor per project folder and merge through version control.

## Does Becy support consoles or mobile?

No. Bevy can be made to run on more platforms with custom work, but Becy 1.0 has no console or mobile build target, and no package for them.

## What are the biggest limitations?

- The editor is desktop-only; there is no web editor.
- A gameplay panic in the embedded runtime takes the editor down; isolated and windowed runtimes contain it.
- Rust code reload is a rebuild and restart, not an in-place type reload. Hot patching applies to function bodies only.
- Cross-OS builds need the other platform's SDK and linker.
- GPU timings and GPU memory depend on device support and are not always available.
- Rust-analyzer diagnostics need `rust-analyzer` installed.
- Installers are not generated; packages are archives.
- Windows, Linux and Intel macOS packages are built by CI but were not tested on the machine that produced the v1.0.0 macOS build.

The README lists the current known limitations and the roadmap.

## Is there a roadmap?

Yes. The repository README and `docs/ARCHITECTURE.md` describe the direction. Milestone documents in `docs/` record what each area actually implements, including what is still open.

## Where can I get help?

- Read [Getting started](getting-started.md) and [Troubleshooting](troubleshooting.md).
- Search the existing issues in the repository.
- Open a new issue with the version, platform, steps to reproduce, and the Console output.

Do not post MCP tokens, private keys or `.env` contents.

## Related

- [Getting started](getting-started.md)
- [Installation](installation.md)
- [Troubleshooting](troubleshooting.md)
- [MCP and AI integration](mcp-and-ai-integration.md)

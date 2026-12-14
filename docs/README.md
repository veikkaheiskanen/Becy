# Becy documentation

![Becy documentation](../assets/branding/banner/docs-banner.png)

These guides describe Becy 1.0.0: the editor, the project model, every major
system, the Rust workflow, packaging and the MCP integration. They document
what the code actually does, including its limits.

## Start here

| Guide | What it covers |
|---|---|
| [Getting started](getting-started.md) | Download, open the Starter project, edit, save and play |
| [Installation](installation.md) | Archives, platform requirements, checksums, Gatekeeper and SmartScreen |
| [Building from source](building-from-source.md) | Toolchain, platform libraries, cargo commands, tests and packaging |
| [Troubleshooting](troubleshooting.md) | Symptoms, causes and fixes |
| [FAQ](faq.md) | Short answers about scope, licenses, platforms and AI |

## Using Becy

| Guide | What it covers |
|---|---|
| [Editor overview](editor-overview.md) | Layout, docks, menus, themes, layouts, search, shortcuts and guidance |
| [Project workflow](project-workflow.md) | Projects, `project.ron`, opening, saving, recovery and settings |
| [Scene editor](scene-editor.md) | Hierarchy, selection, transform tools, cameras, multi-scene editing and Play |
| [Entities and components](entities-and-components.md) | The entity model, reflection, the Inspector, Add Component, custom inspectors |
| [Assets and importing](assets-and-importing.md) | Asset database, UUIDs, `.becy` sidecars, imports, previews and drag and drop |
| [Prefabs](prefabs.md) | Prefab assets, instances, overrides, variants and Apply/Revert |
| [Rust scripting](rust-scripting.md) | Components, systems, templates, custom inspectors, cargo tasks and reload |
| [Materials and rendering](materials-and-rendering.md) | PBR materials, lights, environment, WESL shaders and shader graphs |
| [Physics](physics.md) | Avian bodies, colliders, joints, characters, layers, 2D mode and debug views |
| [Animation](animation.md) | Clips, tracks, events, timeline, state machines and preview |
| [UI editor](ui-editor.md) | Bevy UI authoring, nodes, layout, widgets and canvas editing |
| [Audio](audio.md) | Sources, mixers, spatial sound and the authoring panel |
| [Particles](particles.md) | Particle systems, presets, curves, collisions, sub-emitters and GPU mode |
| [Navigation and AI](navigation-and-ai.md) | Navigation grid, agents, obstacles and the patrol/chase/attack brain |
| [Debugging and profiling](debugging-and-profiling.md) | Console, Problems, profiler, ECS/system inspection and runtime sessions |
| [MCP and AI integration](mcp-and-ai-integration.md) | MCP clients, the bridge, tools, permissions, audit and security |

## Releases

| Document | What it covers |
|---|---|
| [Releasing](releasing.md) | The release process, checks, packaging, approval and rollback |
| [Versioning](versioning.md) | Semantic versioning and compatibility promises |
| [Becy 1.0.0 release notes](releases/v1.0.0.md) | What is in the first stable release and what was tested |
| [Changelog](../CHANGELOG.md) | Changes by version |

## Brand and screenshots

- [Brand assets](../assets/branding/README.md): logos, icons, banners,
  social preview, release graphic and real editor screenshots.

## Contribute

- [Contributing](../CONTRIBUTING.md)
- [Code of Conduct](../CODE_OF_CONDUCT.md)
- [Security policy](../SECURITY.md)
- [Third-party notices](../THIRD_PARTY_NOTICES.md)
- [License](../LICENSE)

## Documentation checks

`scripts/check-docs.sh` validates every relative link in the repository and
that every guide above is listed here. CI runs it on every push and pull
request.

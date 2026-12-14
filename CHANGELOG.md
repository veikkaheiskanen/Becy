# Changelog

All notable changes to Becy are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Becy uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.0] — 2026-12-13

The first stable release: a complete, documented visual editor for Bevy 0.20,
with a neutral Starter project and a supported release process.

### Added

- Public documentation set covering installation, the editor, scenes,
  entities, assets, prefabs, Rust scripting, rendering, physics, animation,
  UI, audio, particles, navigation, debugging, MCP, troubleshooting and FAQ.
- First-run project resolution: the packaged editor opens the Starter project,
  copying it to a writable folder on macOS instead of starting in `/`.
- Release packager for macOS (`.app` + ZIP), Windows (ZIP) and Linux
  (`.tar.gz`), with docs, licenses and the Starter project.
- SHA-256 checksum generation and archive verification scripts.
- GitHub Actions for formatting, Clippy, tests, release builds, packaging and
  documentation link checks.
- Release workflow with a version gate, platform matrix, checksums and a
  publish job behind an approval environment.
- Brand sheet: wordmark and mark PNGs, app icon and `.icns`, README banner,
  documentation banner, GitHub social preview, release announcement, feature
  overview, workflow graphic and real editor screenshots.
- Community files: contributing guide, code of conduct, security policy,
  issue and pull request templates, editorconfig and repository attributes.
- Third-party notices for the editor's crates and fonts.

### Changed

- Workspace version is 1.0.0. New projects default to 1.0.0.
- The README is the public product page: features, real screenshots,
  installation, quick start, platforms, build, scripting, docs, limitations,
  roadmap, contribution and license.
- The editor is built with the `shipping` profile for releases (fat LTO, one
  codegen unit, stripped symbols).
- The macOS package uses the real signed editor binary, with the Starter
  project beside the app instead of inside it.

### Fixed

- Unloading an additive scene from a tab now asks before discarding unsaved
  changes instead of calling `multiscene::unload` directly.
- A new project without `assets/project.ron` no longer reports version 0.1.0.
- The package documentation no longer claims that an untested platform was
  tested.
- `Check on save` and build errors keep their real exit status in CI and in
  the release verification script.

### Security

- No telemetry, analytics or accounts in the editor.
- The MCP server binds to loopback, uses a per-project token and asks for
  approval on dangerous or bulk actions.
- Release verification refuses archives without a license, the editor, the
  Starter project or the docs, and rejects game content.

### Known limitations

See the README and [docs/versioning.md](docs/versioning.md). In short: desktop
only, no in-place type reload, cross-OS builds need the target SDK, no
installers, and Windows/Linux/Intel macOS packages were built by CI but not
launched on the release machine. The release editor is generic: it does not
include a game or a game player.

## [0.1.0] — 2025

Earlier development preview. The editor, runtime and MCP server existed but
the public docs, release process and packages did not. This version is
superseded by 1.0.0.

Release notes: [docs/releases/v1.0.0.md](docs/releases/v1.0.0.md).

# Versioning

Becy follows [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).
This page states what the version numbers mean for Becy projects and tools.

Applies to Becy 1.0.0.

## The version number

The only source of truth is `[workspace.package] version` in the root
`Cargo.toml`. All crates inherit it. A release is identified by the Cargo
version, a Git tag `vX.Y.Z`, and a file `docs/releases/vX.Y.Z.md`.

`assets/project.ron` records the **game project's** version, not Becy's. New
projects default to the current release version.

## Compatibility promise

Within 1.x:

- Scene, prefab, material, animation, shader-graph and project files written
  by 1.0 open in later 1.x releases. New fields load with defaults.
- The editor plugin API (`becy_editor::api`) keeps its documented traits and
  functions. Additions are allowed in minor releases.
- MCP tools keep their names and required arguments. A new optional argument
  or a new tool is a minor change. Removing or renaming a tool is major.
- Project settings keep their RON shape. New settings have defaults.
- The startup scene, asset UUID sidecars and the build output layout remain
  readable.

Not promised:

- The internal layout of editor-only state under `Library/` (preferences,
  layouts, recovery). It can change in a minor release and is rebuilt.
- The exact default key bindings. They can change with a note in the
  changelog; the keymap is rebindable.
- Rust type layouts in a hot-patched build. Hot patching is function-body
  only.
- The GPU/backend-specific profiler numbers.

## When to bump

| Change | Bump |
|---|---|
| Old projects cannot open, or a public API/tool is removed | MAJOR |
| New feature, new component, new target, new MCP tool, new doc | MINOR |
| Fix that keeps every file and API compatible | PATCH |

A pre-release is `1.0.0-rc.1`, `1.0.0-beta.2`, and so on. Pre-releases sort
before the final version and are never the "latest" release.

Build metadata (`+...`) is not used for releases.

## Bevy upgrades

Becy pins Bevy 0.20.1 in `Cargo.toml`. A Bevy minor upgrade changes engine
APIs and can change reflection and scene output; treat it as at least a minor
Becy release, and as major if existing project files need migration. The
upgrade PR must include a migration note and updated milestone documentation.

## Deprecation

A public API is deprecated for at least one minor release before removal. The
deprecation appears in the changelog and in Rust's `#[deprecated]` note.
Removal is a major change. For MCP, keep the old tool as an alias for one
minor release and mark it deprecated in its description.

## What a version claim means

A version number describes the software, not the test coverage. The release
notes list the platforms that were actually launched. A platform that was
only compiled is described as compiled, not tested.

## Related

- [Releasing](releasing.md)
- [Installation](installation.md)
- [CHANGELOG](../CHANGELOG.md)

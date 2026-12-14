# Releasing Becy

This is the routine release process for Becy 1.x. It is written for a
maintainer with write access to the repository and to the GitHub release.

Applies to Becy 1.0.0.

## Version policy

Becy uses [Semantic Versioning 2.0.0](https://semver.org/):

- **MAJOR** for a change that breaks existing projects, scene files, the
  editor plugin API or the MCP tool contract.
- **MINOR** for new features and backward-compatible changes.
- **PATCH** for backward-compatible fixes.

The version lives in exactly one place: `[workspace.package] version` in the
root `Cargo.toml`. Every crate inherits it. The release workflow checks that
the tag, the Cargo version and `docs/releases/vX.Y.Z.md` agree before it
builds anything.

A 1.0 release means the editor builds, the core workflows work, the packages
launch where claimed, and the known limitations are documented. If a release
would ship a feature that does not work, do not call it 1.x; fix it or mark it
experimental in the docs.

### What counts as breaking

| Change | Bump |
|---|---|
| A scene, prefab or project file that older Becy cannot read | MAJOR |
| Removing or renaming an MCP tool, or changing its arguments without compatibility | MAJOR |
| Removing a public editor plugin trait or function | MAJOR |
| New panel, component, target or tool | MINOR |
| Bug fix, documentation fix, performance fix | PATCH |
| New Bevy minor that requires a project migration | MAJOR (or MINOR with a migration note and an explicit decision) |

## Before you start

- [ ] All work for the release is on the main branch and reviewed.
- [ ] `CHANGELOG.md` has an entry for the version.
- [ ] `docs/releases/vX.Y.Z.md` exists and is accurate.
- [ ] Platform status in the README and `docs/installation.md` is current.
- [ ] `THIRD_PARTY_NOTICES.md` lists new assets and dependencies.
- [ ] No secrets, tokens, project `Library/`, `dist/` or `target/` files are
      tracked.
- [ ] The Starter project opens and saves.
- [ ] The previous release's known issues were reviewed.

## The automated path

The **Release** workflow (`.github/workflows/release.yml`) runs on
`workflow_dispatch`:

1. Enter the version and choose whether to publish.
2. The workflow validates the version against Cargo and the release notes.
3. It builds and packages the matrix (it does not repeat the formatting,
   Clippy or test jobs; run them before dispatch and check CI):
   - macOS arm64 and x64,
   - Windows x64,
   - Linux x64.
5. Each job uploads `dist/*`.
6. A checksum job writes `SHA256SUMS`.
7. A verification job checks the archives and smoke-tests the host editor.
8. A publish job runs only when **publish** is true and the `release`
   environment has been approved. It creates the GitHub release with the
   archives, checksums and the notes from `docs/releases/vX.Y.Z.md`.

The `release` environment must require a reviewer. A green build without that
approval does not publish.

## The local path

Use this for a release candidate or when CI is unavailable.

```sh
# 1. Update the version in Cargo.toml and the changelog.
# 2. Check the workspace.
cargo fmt --all --check
cargo clippy -p becy-app --no-deps --all-targets -- -D warnings
cargo test --workspace
cargo build --profile shipping -p becy-app

# 3. Package the host. Add --target for another installed triple.
#    Use --no-build to reuse the existing shipping binary (docs-only changes).
scripts/package-release.sh --version 1.0.0 --out dist

# 4. Generate checksums and verify.
scripts/generate-checksums.sh dist
scripts/verify-release.sh dist

# 5. Write the notes next to the archives.
scripts/generate-release-notes.sh 1.0.0
```

Then test the package by hand:

1. Unpack the archive in a clean folder.
2. Launch `Becy.app` / `Becy.cmd` / `becy-starter.sh`.
3. Confirm the Starter project opens.
4. Move an object, save, quit and reopen. The change is still there.
5. Press Play, pause, step and stop. The scene is restored.
6. Check the docs and license files are present.
7. Confirm the archive contains no game assets or game player.

Record exactly which platforms you launched. Never write "tested" for a
package that was only compiled.

## Version and tag

```sh
git tag -a v1.0.0 -m "Becy 1.0.0"
git push origin v1.0.0
```

Tags are `v` + the Cargo version. The release workflow accepts
`workflow_dispatch` with the same version; it does not require the tag, but a
tagged commit is the auditable source.

## Checksums

`scripts/generate-checksums.sh dist` writes both `SHA256SUMS` and
`SHA256SUMS.txt`. Release notes link to both. macOS users verify with
`shasum -a 256 -c SHA256SUMS`; Linux users with `sha256sum -c`.

Do not edit an archive after checksums are generated. If a file changes,
regenerate the checksums and the notes.

## Approval and publishing

Publishing needs explicit approval from the project owner. The release
workflow exposes the **publish** input and the `release` environment. If there
is any doubt about a package, publish a release candidate instead:

```sh
scripts/package-release.sh --version 1.0.0-rc.1
```

Do not overwrite an existing tag or release. If a release is wrong, publish a
new patch and mark the old one as withdrawn in the notes.

## Rollback

- If the build fails, fix the cause. Do not skip a check to make the workflow
  green.
- If a package is broken after publishing, mark the release as a pre-release,
  publish a fixed patch, and state the problem in both release notes.
- If a secret was published, revoke it first, then remove the file from the
  release and the history. Assume it is compromised.

## Platform support in 1.0.0

| Platform | Package | Tested on the release machine |
|---|---|---|
| macOS arm64 | `Becy-1.0.0-macos-arm64.zip` | Yes |
| macOS x64 | `Becy-1.0.0-macos-x64.zip` | No: built by CI |
| Windows x64 | `Becy-1.0.0-windows-x64.zip` | No: built by CI |
| Linux x64 | `Becy-1.0.0-linux-x64.tar.gz` | No: built by CI |

The release notes must repeat this table. Compiling is not testing.

## Related

- [Versioning policy](versioning.md)
- [Building from source](building-from-source.md)
- [Troubleshooting](troubleshooting.md)
- [Documentation index](README.md)

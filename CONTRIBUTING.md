# Contributing to Becy

Thank you for your interest in Becy. Becy is a visual game editor for
[Bevy](https://bevyengine.org) 0.20. It is a Rust workspace. The public editor
crates are generic; project-specific game code is not part of the editor.

This guide covers the development setup, the rules of the codebase, and the
pull request process. By participating, you agree to the
[Code of Conduct](CODE_OF_CONDUCT.md).

## Ways to contribute

- Report a bug with the **Bug report** issue form.
- Request a feature with the **Feature request** issue form.
- Improve the documentation or fix a broken command in it.
- Fix a bug or implement an accepted feature.
- Test a release package on a platform you own.

For questions and open-ended ideas, use GitHub Discussions when it is enabled
for the repository. Do not report security problems in public; follow
[SECURITY.md](SECURITY.md).

## Development setup

### Prerequisites

- Rust **stable** (the workspace uses the Rust 2024 edition).
- A GPU and graphics driver that support Vulkan, Metal, or Direct3D 12.
- Platform build tools:
  - **Windows**: the MSVC build tools and the Windows SDK.
  - **macOS**: Xcode Command Line Tools (`xcode-select --install`).
  - **Linux**: ALSA, udev, X11/Wayland, and pkg-config development packages.
    On Debian or Ubuntu:

    ```bash
    sudo apt install libasound2-dev libudev-dev pkg-config \
      libxkbcommon-dev libwayland-dev libx11-dev libxrandr-dev \
      libxi-dev libxcursor-dev
    ```

- Optional: `rustfmt` and `clippy` components (`rustup component add rustfmt clippy`).

### Build and run

From your checkout of this repository:

```bash
cargo run -p becy-app -- samples/starter
```

This opens the Starter project. The first build is large because Bevy is
compiled with its default features.

## Codebase map

| Crate | Responsibility |
| --- | --- |
| `becy_runtime` | Scene data model, project settings, play state, and runtime systems. |
| `becy_editor` | The generic editor library. It contains no game-specific code. |
| `becy-app` | The release editor binary: the generic editor with no game code. |
| `samples/starter` | The neutral Starter project: ground, sun, camera and cube. |

Architecture details are in the source repository. The user-facing
documentation starts at [docs/README.md](docs/README.md).

## Code rules

These rules preserve the design of the editor. A change that breaks them needs
a strong reason and a review.

1. **Every edit is an undoable command.** Scene changes go through
   `EditorCommand` (`crates/becy_editor/src/history.rs`). Do not mutate authored
   data outside the command layer. This includes MCP edits.
2. **The editor stays generic.** `becy_editor` must not depend on project game
   crates. Put project-specific UI in an editor extension through `EditorPlugin`.
3. **The keymap is the only shortcut reader.** Add actions to
   `becy_editor/src/keymap.rs`; do not read shortcuts in other modules.
4. **The game stays a game.** Editor code must not leak into the player.
   Runtime code goes in `becy_runtime` or the project's own game crates.
5. **Explain state in the interface.** A disabled control, an empty panel, and
   an error message say why they are in that state and what to do next. Do not
   show state by colour alone.
6. **Do not invent features in docs.** Document what the build does. Label
   experimental behaviour.

The pinned engine versions are `bevy = 0.20.1` and `bevy_egui = 0.43.1`.
Upgrade them in a dedicated pull request with test results.

## Style

- Run `cargo fmt --all` before you commit.
- Run `cargo clippy -p becy-app --no-deps --all-targets -- -D warnings` and fix warnings in the files you change.
- Prefer clear names and small functions. Comments explain *why*, not *what*.
- Keep user-facing text in English and in the present tense.
- Add a headless test for logic that can be tested without a window. Existing
  tests live in `crates/becy_editor/tests/`; follow their style.
- For a UI change, attach a screenshot of the real editor.

## Tests and checks

Before you open a pull request, run these checks:

```bash
cargo fmt --all --check
cargo clippy -p becy-app --no-deps --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p becy-app
bash scripts/check-docs.sh   # if your change touches docs
```

The packaged editor can be checked without a window:

```bash
cargo run -p becy-app -- --make-starter /tmp/becy-starter
```

Do not delete, skip, or weaken a test to get a green run. If a test is wrong,
explain why in the pull request and fix the test.

## Documentation

- User documentation is in `docs/`. The index is `docs/README.md`.
- The README is the front page. Keep its claims accurate.
- Add screenshots only from the real application. Do not mock up the editor.
- Update the changelog for user-visible changes.
- If you add a feature, document its limits.

## Pull request process

1. Open an issue first for a large change. Small fixes can go straight to a pull
   request.
2. Keep one pull request focused on one problem.
3. Fill in the pull request template. Include the commands you ran and their
   results.
4. Link the issue it closes.
5. Make sure CI passes. A maintainer reviews the change.
6. Do not commit generated build output (`target/`, `dist/`, `Library/`), local
   editor settings, secrets, or credentials.

A maintainer may ask for a change, or may close a pull request that does not fit
the scope of the project. The roadmap and the known limitations in the README
show what is planned.

## License

Becy is licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you state otherwise, any contribution you intentionally
submit for inclusion in the project is dual-licensed as above, without any
additional terms or conditions.

Third-party assets and dependencies keep their own licenses. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Questions

Open a Discussion, or ask in an issue that is related to your question. Please
be patient: Becy is maintained by a small team.

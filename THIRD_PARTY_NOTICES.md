# Third-party notices

Becy is distributed under the MIT or Apache-2.0 license (see `LICENSE`). This
file lists the main third-party material in the repository and its licenses.
It is a summary, not legal advice.

## Rust crates

The full dependency tree and versions are in `Cargo.lock`. The main direct
dependencies and their upstream licenses:

| Crate | License | Use |
|---|---|---|
| Bevy 0.20.1 | MIT OR Apache-2.0 | Engine, ECS, renderer, scenes |
| bevy_egui 0.43.1 / egui 0.36 | MIT OR Apache-2.0 | Editor UI |
| egui-phosphor 0.14 | MIT | Editor icons |
| avian3d 0.8 | Apache-2.0 OR MIT | 3D physics |
| uuid 1 | Apache-2.0 OR MIT | Stable asset UUIDs |
| ron 0.12 | MIT OR Apache-2.0 | Scene and settings format |
| serde 1 / serde_json 1 | MIT OR Apache-2.0 | Serialization |
| image 0.25 | MIT OR Apache-2.0 | Texture import and previews |
| gltf 1.4 | MIT OR Apache-2.0 | glTF/GLB import |
| hound 3.5 | Apache-2.0 OR MIT | WAV import/export |
| notify 8 | CC0-1.0 | Asset watcher |
| walkdir 2.5 | MIT OR Unlicense | Asset scanning |
| crossbeam-channel 0.5 | MIT OR Apache-2.0 | Background work |
| muda 0.21 (macOS) | MIT OR Apache-2.0 | Native menu bar |
| objc2 0.6 (macOS) | MIT | macOS integration |
| cpal 0.15 | Apache-2.0 | Audio output |
| rand 0.8 | MIT OR Apache-2.0 | Game randomness |
| ab_glyph 0.2 | Apache-2.0 OR MIT | Text |
| libc (Unix) | MIT OR Apache-2.0 | Platform calls |

Every crate remains under its own license. Cargo's `about` or `cargo deny`
can produce a complete machine-readable inventory.

## Fonts

- **Fira Sans** and **Fira Mono** — SIL Open Font License 1.1. The license
  texts are in `crates/becy_editor/assets/fonts/` (`FiraSans-License.txt`,
  `FiraMono-LICENSE`) and are included in release packages.

## Trademarks

Bevy is a trademark of the Bevy Foundation. Rust is a trademark of the Rust
Foundation. Becy is not affiliated with or endorsed by either.

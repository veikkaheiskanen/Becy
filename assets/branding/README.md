# Becy brand assets

This folder holds the v1.0.0 visual identity. The shapes and colours come from
the editor's own design system: graphite surfaces and the amber accent in
`crates/becy_editor/src/theme.rs`. The wordmark and mark are the existing
`docs/brand/*.svg` files, not a redraw.

Use real Becy captures for screenshots. Do not replace them with mockups of
features that do not exist.

## Logo and app icon

| File | Use |
|---|---|
| `logo/becy-logo-dark.png` | Blue Becy wordmark for dark backgrounds; 1200 × 412 |
| `logo/becy-logo-light.png` | Dark Becy wordmark for light backgrounds; 1200 × 412 |
| `logo/becy-mark-dark.png` | The B mark for dark backgrounds; 512 × 512 |
| `logo/becy-mark-light.png` | The B mark for light backgrounds; 512 × 512 |
| `icons/becy-icon-1024.png` | Master app icon; 1024 × 1024, transparent corners |
| `icons/becy-icon-{512,256,128,64,32}.png` | Small icon exports |
| `icons/Becy.icns` | macOS app bundle icon |
| `docs/brand/*.svg` | Vector masters: wordmark, mark, icon, mono |

The mono mark is `docs/brand/becy-mark-mono.svg`; recolour it with the
surrounding text colour.

## Banners and social images

| File | Size | Use |
|---|---|---|
| `banner/readme-banner.png` | 1600 × 420 | Top of `README.md` |
| `banner/docs-banner.png` | 1600 × 360 | Top of `docs/README.md` |
| `social/github-social-preview.png` | 1280 × 640 | GitHub repository social preview (Settings ▸ Social preview) |
| `release/becy-v1.0.0-announcement.png` | 1200 × 630 | Release post and GitHub release |
| `features/features-overview.png` | 1600 × 900 | “Everything around the game” feature sheet |
| `features/editor-workflow.png` | 1600 × 900 | “Edit, play, debug, ship” workflow sheet with a real screenshot |

GitHub recommends 1280 × 640 for the social preview. Upload
`social/github-social-preview.png` there manually; GitHub does not read it from
the repository.

## Screenshots

| File | Scene | Notes |
|---|---|---|
| `screenshots/editor-starter.png` | Starter project, Assets panel open | Real editor capture, 1600 × 960 |
| `screenshots/editor-light.png` | Light theme | Real editor capture, 1600 × 960 |
| `screenshots/welcome.png` | First-run Welcome | Real editor capture, 1600 × 960 |

Screenshots are captured by the editor itself:

```sh
# Every panel, both themes, without opening a window.
BECY_CAPTURE=/tmp/becy-pictures cargo run -p becy-app -- .

# Every panel, both themes, the Welcome window and the dialogs.
BECY_CAPTURE=/tmp/becy-pictures cargo run -p becy-app -- samples/starter
```

Copy the chosen captures here. Do not crop out the editor chrome unless the
image is a detail callout, and say when an image is cropped.

## Source and regeneration

| File | Purpose |
|---|---|
| `source/base.css` | Shared palette, fonts and layout primitives |
| `source/readme-banner.html` | README banner |
| `source/docs-banner.html` | Documentation banner |
| `source/github-social-preview.html` | GitHub social preview |
| `source/release-1.0.0.html` | Release announcement |
| `source/features-overview.html` | Feature overview |
| `source/editor-workflow.html` | Workflow graphic |

The layouts use the editor's Fira Sans and Fira Mono (OFL) and a real editor
screenshot. Render them with macOS Chrome and `sips`:

```sh
scripts/generate-branding.sh
```

The generated PNGs are committed, so contributors do not need Chrome to build
or test Becy. To change a screenshot, recapture it first, then rerun the
script. The script checks every output size.

## Rules

- Keep the wordmark proportions. Do not stretch, rotate, outline or recolour
  it outside the supplied light, dark and mono variants.
- Keep the mark clear at 32 px. Do not add text or a second symbol to the icon.
- Keep the amber as an accent, not a background flood.
- Do not use game key art as Becy chrome. The editor stays generic.
- Do not put performance numbers, testimonials or platform claims on a graphic
  unless the release notes support them.
- When a screenshot shows a menu or panel, it is a real build. Update the
  screenshot when the UI changes.

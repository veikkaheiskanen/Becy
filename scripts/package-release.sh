#!/usr/bin/env bash
# Build and package a Becy release for one platform.
#
# Usage:
#   scripts/package-release.sh [--version 1.0.0] [--target <rust-triple>] [--out dist] [--no-build]
#
# With no --target the host is used and cargo's `shipping` profile is built in
# target/shipping. With a target, target/<triple>/shipping is used.
#
# Produces exactly one archive at the top of --out:
#   Becy-<version>-macos-arm64.zip
#   Becy-<version>-macos-x64.zip
#   Becy-<version>-windows-x64.zip
#   Becy-<version>-linux-x64.tar.gz
#
# The release contains the generic Becy editor and the neutral Starter
# project. It does not contain a game, a game player, or game assets.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="1.0.0"
TARGET=""
OUT="dist"
NO_BUILD=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) VERSION="${2:?--version needs a value}"; shift 2 ;;
    --target) TARGET="${2:?--target needs a value}"; shift 2 ;;
    --out) OUT="${2:?--out needs a value}"; shift 2 ;;
    --no-build) NO_BUILD=1; shift ;;
    -h|--help) sed -n '2,20p' "$0"; exit 0 ;;
    *) echo "package-release: unknown option $1" >&2; exit 2 ;;
  esac
done

if [ -z "$TARGET" ]; then
  TARGET="$(rustc -vV | sed -n 's/^host: //p')"
fi

case "$TARGET" in
  aarch64-apple-darwin) PLATFORM="macos-arm64"; OS="macos" ;;
  x86_64-apple-darwin) PLATFORM="macos-x64"; OS="macos" ;;
  x86_64-pc-windows-msvc) PLATFORM="windows-x64"; OS="windows" ;;
  x86_64-unknown-linux-gnu) PLATFORM="linux-x64"; OS="linux" ;;
  *) echo "package-release: unsupported target $TARGET (v1.0.0 packages x64 Windows/Linux and both macOS architectures)" >&2; exit 2 ;;
esac

HOST="$(rustc -vV | sed -n 's/^host: //p')"
BIN_DIR="target/$TARGET/shipping"
if [ "$TARGET" = "$HOST" ]; then
  BIN_DIR="target/shipping"
fi
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
STAGE_NAME="Becy-$VERSION-$PLATFORM"
STAGE="$OUT/$STAGE_NAME"
ARCHIVE="$OUT/$STAGE_NAME"
case "$OS" in
  macos|windows) ARCHIVE="$ARCHIVE.zip" ;;
  linux) ARCHIVE="$ARCHIVE.tar.gz" ;;
esac
EXE=""
case "$OS" in
  windows) EXE=".exe" ;;
esac

echo "Becy $VERSION — $PLATFORM"
echo "  target: $TARGET"
echo "  cargo:  target/$( [ "$TARGET" = "$HOST" ] && echo shipping || echo "$TARGET/shipping" )"

# 1. Toolchain sanity.
if ! command -v cargo >/dev/null; then
  echo "package-release: cargo is not installed" >&2
  exit 1
fi
if [ "$OS" = "macos" ] && [ ! -f assets/branding/icons/Becy.icns ]; then
  echo "package-release: assets/branding/icons/Becy.icns is missing (run scripts/generate-branding.sh)" >&2
  exit 1
fi
if [ ! -f samples/starter/assets/project.ron ] || [ ! -f samples/starter/assets/scenes/starter.scn.ron ]; then
  echo "package-release: samples/starter is missing (run: cargo run -p becy-app -- --make-starter samples/starter)" >&2
  exit 1
fi

# 2. Build the generic editor with the shipping profile (or reuse it).
if [ "$NO_BUILD" -eq 1 ]; then
  echo "Using the existing editor binary…"
else
  echo "Building the editor…"
  if [ "$TARGET" = "$HOST" ]; then
    cargo build --profile shipping -p becy-app
  else
    cargo build --profile shipping -p becy-app --target "$TARGET"
  fi
fi
EDITOR="$BIN_DIR/becy-app$EXE"
test -x "$EDITOR" || { echo "package-release: missing $EDITOR" >&2; exit 1; }
if [ "$NO_BUILD" -eq 1 ]; then
  NEWER="$(find crates/becy-app crates/becy_editor crates/becy_runtime \
    -type f \( -name '*.rs' -o -name 'Cargo.toml' \) -newer "$EDITOR" -print -quit)"
  for f in Cargo.toml Cargo.lock; do
    if [ "$f" -nt "$EDITOR" ]; then NEWER="$f"; break; fi
  done
  if [ -n "$NEWER" ]; then
    echo "package-release: $NEWER is newer than $EDITOR; rebuild without --no-build" >&2
    exit 1
  fi
fi

# 3. Stage the shared files.
rm -rf "$STAGE"
mkdir -p "$STAGE/docs"
cp README.md CHANGELOG.md CONTRIBUTING.md CODE_OF_CONDUCT.md SECURITY.md LICENSE LICENSE-MIT LICENSE-APACHE "$STAGE/"
cp THIRD_PARTY_NOTICES.md "$STAGE/THIRD_PARTY_NOTICES.md"
cp -R docs/. "$STAGE/docs/"
# The README and getting-started guide show the real editor screenshots.
mkdir -p "$STAGE/assets"
cp -R assets/branding "$STAGE/assets/branding"
# Engineering notes are not part of the editor release.
rm -f "$STAGE/docs"/milestone-*.md "$STAGE/docs"/PRODUCT.md "$STAGE/docs"/ARCHITECTURE.md "$STAGE/docs"/foundation.md "$STAGE/docs"/runtime-host.md "$STAGE/docs"/mcp.md
awk '/^## Engineering notes$/{skip=1} /^## Contribute$/{skip=0} !skip' "$STAGE/docs/README.md" > "$STAGE/docs/README.md.tmp"
mv "$STAGE/docs/README.md.tmp" "$STAGE/docs/README.md"
find "$STAGE" -name '.DS_Store' -delete 2>/dev/null || true

cat > "$STAGE/BUILD-INFO.txt" <<EOF
Becy $VERSION
Platform: $PLATFORM ($TARGET)
Profile: shipping (fat LTO, one codegen unit, stripped symbols)
Built: $(date -u '+%Y-%m-%d %H:%M UTC')
Rust: $(rustc --version)
Commit: $(git rev-parse HEAD 2>/dev/null || echo 'not a git checkout')
EOF

case "$OS" in
  macos) OPEN_HOW="   macOS:   double-click Becy.app" ;;
  windows) OPEN_HOW="   Windows: double-click Becy.cmd" ;;
  linux) OPEN_HOW="   Linux:   ./becy-starter.sh" ;;
esac
COPY_HOW=" It is copied to a writable project under your Documents folder so the editor can save it."

cat > "$STAGE/START-HERE.txt" <<EOF
Becy $VERSION — $PLATFORM

1. Open the editor:
$OPEN_HOW

   The first launch opens the Starter project.$COPY_HOW

2. Read docs/getting-started.md, then docs/editor-overview.md.

Notes
- The release contains the generic Becy editor and the Starter project. It
  does not contain a game, a game player, or game assets.
- The macOS build is ad-hoc signed, not notarized. macOS may block the first
  launch: right-click Becy.app and choose Open.
- The editor needs a Cargo/Rust toolchain only for Rust scripting and builds.
  The Starter project and the editor work without it.
- Becy is MIT OR Apache-2.0. See LICENSE and THIRD_PARTY_NOTICES.md.
EOF

# 4. Package.
if [ "$OS" = "macos" ]; then
  mkdir -p "$STAGE/Becy.app/Contents/MacOS" "$STAGE/Becy.app/Contents/Resources"
  cp "$EDITOR" "$STAGE/Becy.app/Contents/MacOS/becy"
  chmod +x "$STAGE/Becy.app/Contents/MacOS/becy"
  cp assets/branding/icons/Becy.icns "$STAGE/Becy.app/Contents/Resources/Becy.icns"
  # The project stays beside the app: it is writable and the app stays signable.
  mkdir -p "$STAGE/Samples/Starter"
  cp -R samples/starter/assets "$STAGE/Samples/Starter/assets"
  cat > "$STAGE/Samples/Starter/README.md" <<'SAMPLE_EOF'
# Starter project

A neutral Becy project: a ground plane, a sun, a camera and a cube. It has no
game code and no third-party assets.

- Scene: `assets/scenes/starter.scn.ron`
- Settings: `assets/project.ron`

Open **Becy.app** and it opens this project. Edit the scene, press Play, and
save with Cmd+S. Use **File > New Scene** to start something else.
SAMPLE_EOF
  sed "s/__VERSION__/$VERSION/g" scripts/macos/editor-Info.plist > "$STAGE/Becy.app/Contents/Info.plist"

  if command -v plutil >/dev/null; then
    plutil -lint "$STAGE/Becy.app/Contents/Info.plist"
  fi
  # A local ad-hoc signature keeps Gatekeeper's integrity check intact. It is
  # not a Developer ID signature and it is not notarized.
  if command -v codesign >/dev/null; then
    codesign --force --deep --sign - "$STAGE/Becy.app"
    codesign --verify --deep --strict "$STAGE/Becy.app"
  fi
else
  cp "$EDITOR" "$STAGE/becy$EXE"
  chmod +x "$STAGE/becy$EXE"
  mkdir -p "$STAGE/Samples/Starter"
  cp -R samples/starter/assets "$STAGE/Samples/Starter/assets"
  cat > "$STAGE/Samples/Starter/README.md" <<'SAMPLE_EOF'
# Starter project

A neutral Becy project: a ground plane, a sun, a camera and a cube. It has no
game code and no third-party assets.

- Scene: `assets/scenes/starter.scn.ron`
- Settings: `assets/project.ron`

Open the editor and it opens this project. Edit the scene, press Play, and
save with Ctrl+S. Use **File > New Scene** to start something else.
SAMPLE_EOF
  if [ "$OS" = "windows" ]; then
    cat > "$STAGE/Becy.cmd" <<'EOF'
@echo off
setlocal
set "HERE=%~dp0"
if not "%~1"=="" (
  start "" "%HERE%becy.exe" "%~1"
) else (
  start "" "%HERE%becy.exe" "%HERE%Samples\Starter"
)
EOF
  else
    cat > "$STAGE/becy-starter.sh" <<'EOF'
#!/bin/sh
DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$DIR/becy" "$DIR/Samples/Starter"
EOF
    chmod +x "$STAGE/becy-starter.sh"
  fi
fi

# 5. Archive.
rm -f "$ARCHIVE"
mkdir -p "$OUT"
case "$OS" in
  macos)
    command -v ditto >/dev/null || { echo "package-release: ditto is required" >&2; exit 1; }
    ditto -c -k --sequesterRsrc --keepParent "$STAGE" "$ARCHIVE" ;;
  windows)
    if command -v zip >/dev/null; then
      ( cd "$OUT" && zip -q -r "$STAGE_NAME.zip" "$STAGE_NAME" )
    elif command -v powershell >/dev/null; then
      STAGE_WIN="$STAGE"
      ARCHIVE_WIN="$ARCHIVE"
      if command -v cygpath >/dev/null; then
        STAGE_WIN="$(cygpath -w "$STAGE")"
        ARCHIVE_WIN="$(cygpath -w "$ARCHIVE")"
      fi
      powershell -NoProfile -Command "Compress-Archive -Path '$STAGE_WIN' -DestinationPath '$ARCHIVE_WIN' -Force"
    else
      echo "package-release: zip or PowerShell is required" >&2; exit 1
    fi ;;
  linux)
    tar -C "$OUT" -czf "$ARCHIVE" "$STAGE_NAME" ;;
esac

test -s "$ARCHIVE" || { echo "package-release: the archive was not created" >&2; exit 1; }
# Keep only the archive and its metadata at the top of dist/.
rm -rf "$STAGE"
echo
echo "Created $ARCHIVE"
ls -lh "$ARCHIVE"

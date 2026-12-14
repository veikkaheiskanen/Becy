#!/usr/bin/env bash
# Verify release archives in a folder:
#   1. SHA256SUMS matches every archive it lists.
#   2. Each archive contains a license, the editor, the docs, the Starter
#      project and third-party notices.
#   3. The host macOS editor is smoke-tested headlessly when possible.
# Usage: scripts/verify-release.sh [dist]
set -euo pipefail

DIR="${1:-dist}"
test -d "$DIR" || { echo "verify-release: $DIR does not exist" >&2; exit 1; }
DIR="$(cd "$DIR" && pwd)"
cd "$DIR"

if [ ! -f SHA256SUMS ]; then
  echo "verify-release: SHA256SUMS is missing (run scripts/generate-checksums.sh)" >&2
  exit 1
fi
echo "Checking checksums"
for sums in SHA256SUMS SHA256SUMS.txt; do
  [ -f "$sums" ] || continue
  if command -v sha256sum >/dev/null; then
    sha256sum -c "$sums"
  else
    shasum -a 256 -c "$sums"
  fi
done

fail=0
for archive in *.zip *.tar.gz; do
  [ -e "$archive" ] || continue
  echo "Inspecting $archive"
  list="$(mktemp)"
  case "$archive" in
    *.zip) unzip -Z1 "$archive" > "$list" ;;
    *.tar.gz) tar -tzf "$archive" > "$list" ;;
  esac
  if ! grep -qE '(^|/)LICENSE$' "$list"; then
    echo "  missing LICENSE" >&2; fail=1
  fi
  if ! grep -qE '(^|/)(Becy\.app/Contents/MacOS/becy|becy|becy\.exe)$' "$list"; then
    echo "  missing the Becy executable" >&2; fail=1
  fi
  if ! grep -qE '(^|/)Samples/Starter/assets/project\.ron$' "$list"; then
    echo "  missing the Starter project" >&2; fail=1
  fi
  if ! grep -qE '(^|/)Samples/Starter/assets/scenes/starter\.scn\.ron$' "$list"; then
    echo "  missing the Starter scene" >&2; fail=1
  fi
  if ! grep -qE '(^|/)docs/getting-started\.md$' "$list"; then
    echo "  missing the documentation" >&2; fail=1
  fi
  if ! grep -qE '(^|/)THIRD_PARTY_NOTICES\.md$' "$list"; then
    echo "  missing third-party notices" >&2; fail=1
  fi
  rm -f "$list"
done

HOST_ARCH="$(uname -m)"
HOST_ZIP=""
if [ "$(uname -s)" = "Darwin" ] && [ "$HOST_ARCH" = "arm64" ]; then
  HOST_ZIP="$(ls -1 Becy-*-macos-arm64.zip 2>/dev/null | head -1 || true)"
fi
if [ -n "$HOST_ZIP" ]; then
  echo "Smoke-testing the packaged editor"
  TMP="$(mktemp -d "${TMPDIR:-/tmp}/becy-verify.XXXXXX")"
  trap 'rm -rf "$TMP"' EXIT
  unzip -q "$HOST_ZIP" -d "$TMP"
  PKG="${HOST_ZIP%.zip}"
  EDITOR="$TMP/$PKG/Becy.app/Contents/MacOS/becy"
  if [ -x "$EDITOR" ]; then
    set +e
    OUTPUT="$( "$EDITOR" --make-starter "$TMP/starter" 2>&1 )"
    CODE=$?
    set -e
    printf '%s\n' "$OUTPUT" | tail -3
    if [ "$CODE" -ne 0 ]; then
      echo "  packaged editor exited with $CODE" >&2; fail=1
    fi
    if [ ! -f "$TMP/starter/assets/scenes/starter.scn.ron" ]; then
      echo "  packaged editor did not write a Starter scene" >&2; fail=1
    fi
  else
    echo "  packaged editor not found at $EDITOR" >&2; fail=1
  fi
fi

if [ "$fail" -ne 0 ]; then
  echo "verify-release: FAILED" >&2
  exit 1
fi
echo "verify-release: OK"

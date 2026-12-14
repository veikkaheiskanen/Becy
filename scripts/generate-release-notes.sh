#!/usr/bin/env bash
# Write dist/RELEASE-NOTES.md from docs/releases/v<version>.md and prepend the
# checksums when they exist.
# Usage: scripts/generate-release-notes.sh 1.0.0 [dist]
set -euo pipefail

VERSION="${1:?usage: generate-release-notes.sh <version> [dist]}"
DIST="${2:-dist}"
cd "$(dirname "$0")/.."

NOTES="docs/releases/v$VERSION.md"
if [ ! -f "$NOTES" ]; then
  echo "generate-release-notes: $NOTES does not exist" >&2
  exit 1
fi
mkdir -p "$DIST"
{
  cat "$NOTES"
  echo
  echo "---"
  echo
  echo "## Files and checksums"
  echo
  if [ -f "$DIST/SHA256SUMS" ]; then
    echo '```'
    cat "$DIST/SHA256SUMS"
    echo '```'
  else
    echo "Generate checksums with \`scripts/generate-checksums.sh $DIST\`."
  fi
} > "$DIST/RELEASE-NOTES.md"
echo "Wrote $DIST/RELEASE-NOTES.md"

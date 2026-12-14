#!/usr/bin/env bash
# Write SHA256SUMS for every release archive in a folder.
# Usage: scripts/generate-checksums.sh [dist]
set -euo pipefail

DIR="${1:-dist}"
test -d "$DIR" || { echo "generate-checksums: $DIR does not exist" >&2; exit 1; }

cd "$DIR"
rm -f SHA256SUMS SHA256SUMS.txt
# Archives only; checksums never include themselves or notes.
FILES=()
while IFS= read -r f; do
  FILES+=("$f")
done < <(find . -maxdepth 1 -type f \( -name '*.zip' -o -name '*.tar.gz' -o -name '*.dmg' -o -name '*.msi' \) -printf '%f\n' 2>/dev/null | sort)
if [ "${#FILES[@]}" -eq 0 ]; then
  while IFS= read -r f; do
    FILES+=("$f")
  done < <(find . -maxdepth 1 -type f \( -name '*.zip' -o -name '*.tar.gz' -o -name '*.dmg' -o -name '*.msi' \) -exec basename {} \; | sort)
fi
if [ "${#FILES[@]}" -eq 0 ]; then
  echo "generate-checksums: no archives in $DIR" >&2
  exit 1
fi

if command -v sha256sum >/dev/null; then
  sha256sum "${FILES[@]}" > SHA256SUMS
else
  shasum -a 256 "${FILES[@]}" > SHA256SUMS
fi
cp SHA256SUMS SHA256SUMS.txt
echo "Wrote $(pwd)/SHA256SUMS"
cat SHA256SUMS

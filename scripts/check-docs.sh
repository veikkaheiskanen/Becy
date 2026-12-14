#!/usr/bin/env bash
# Validate the documentation:
#   1. Every relative Markdown link points at a file or folder that exists.
#   2. Every guide under docs/ is listed in docs/README.md.
#
# External links are not requested (CI must not depend on other sites). Fenced
# code blocks are skipped so examples do not produce false links.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

fail=0
checked=0

check_links() {
  local file="$1" dir link path target
  dir="$(dirname "$file")"
  while IFS= read -r link; do
    [ -n "$link" ] || continue
    case "$link" in
      http://*|https://*|mailto:*|tel:*|\#*) continue ;;
    esac
    path="${link%%#*}"
    path="${path%%\?*}"
    [ -n "$path" ] || continue
    case "$path" in
      /*) target=".${path}" ;;
      *) target="$dir/$path" ;;
    esac
    checked=$((checked + 1))
    if [ ! -e "$target" ]; then
      echo "BROKEN LINK: $file -> $link (expected $target)" >&2
      fail=1
    fi
  done < <(
    awk '/^[[:space:]]*```/{fenced=!fenced; next} !fenced' "$file" \
      | grep -oE '\]\([^)[:space:]]+' \
      | sed 's/^](//' || true
  )
}

for file in README.md CONTRIBUTING.md CODE_OF_CONDUCT.md SECURITY.md CHANGELOG.md THIRD_PARTY_NOTICES.md docs/*.md docs/releases/*.md assets/branding/README.md; do
  [ -f "$file" ] || continue
  check_links "$file"
done

echo "Checked $checked relative links."

if [ -f docs/README.md ]; then
  for file in docs/*.md docs/releases/*.md; do
    [ -f "$file" ] || continue
    [ "$file" = "docs/README.md" ] && continue
    rel="${file#docs/}"
    if ! grep -qF "]($rel)" docs/README.md; then
      echo "NOT INDEXED: $file is not linked from docs/README.md" >&2
      fail=1
    fi
  done
fi

if [ "$fail" -ne 0 ]; then
  echo "check-docs: FAILED" >&2
  exit 1
fi
echo "check-docs: OK"

#!/usr/bin/env bash
# Render every Becy brand image from the checked-in sources.
#
# Sources:
#   assets/branding/source/*.html   promotional layouts (headless Chrome)
#   docs/brand/*.svg                the wordmark, mark and app icon
#   assets/branding/screenshots/    real captures of the editor
#
# Requires macOS with Google Chrome (or Chromium) and the Xcode command line
# tools (sips, iconutil). The generated files are committed, so a normal build
# never needs this script.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

CHROME="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
if [ ! -x "$CHROME" ]; then
  CHROME="$(command -v chromium || command -v google-chrome || true)"
fi
if [ -z "$CHROME" ] || [ ! -x "$CHROME" ]; then
  echo "generate-branding: Chrome or Chromium is required." >&2
  exit 1
fi
for tool in sips iconutil; do
  command -v "$tool" >/dev/null || { echo "generate-branding: $tool is missing." >&2; exit 1; }
done

OUT="assets/branding"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/becy-branding.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# render_html <source.html> <width> <height> <output.png>
# Chrome renders at 2x, then sips downsamples for crisp text and lines.
render_html() {
  local src="$1" w="$2" h="$3" out="$4"
  local abs_src abs_out
  abs_src="$(cd "$(dirname "$src")" && pwd)/$(basename "$src")"
  mkdir -p "$(dirname "$out")"
  "$CHROME" --headless=new --disable-gpu --hide-scrollbars \
    --allow-file-access-from-files --default-background-color=00000000 \
    --force-device-scale-factor=2 --user-data-dir="$TMP/chrome" \
    --window-size="$w,$h" --screenshot="$TMP/shot.png" \
    "file://$abs_src" >/dev/null 2>&1
  sips -z "$h" "$w" "$TMP/shot.png" --out "$out" >/dev/null
  abs_out="$(cd "$(dirname "$out")" && pwd)/$(basename "$out")"
  test -s "$abs_out"
  echo "  $out  ${w}x${h}"
}

# render_svg <source.svg> <width> <height> <output.png>
render_svg() {
  local svg="$1" w="$2" h="$3" out="$4"
  local abs_svg page
  abs_svg="$(cd "$(dirname "$svg")" && pwd)/$(basename "$svg")"
  page="$TMP/svg-$(basename "$out").html"
  cat >"$page" <<EOF
<!doctype html><html><head><meta charset="utf-8">
<style>html,body{margin:0;background:transparent}img{display:block;width:${w}px;height:${h}px}</style>
</head><body><img src="file://$abs_svg" alt=""></body></html>
EOF
  render_html "$page" "$w" "$h" "$out"
}

echo "Logos"
render_svg docs/brand/becy-logo-dark.svg 1200 412 "$OUT/logo/becy-logo-dark.png"
render_svg docs/brand/becy-logo-light.svg 1200 412 "$OUT/logo/becy-logo-light.png"
render_svg docs/brand/becy-mark-dark.svg 512 512 "$OUT/logo/becy-mark-dark.png"
render_svg docs/brand/becy-mark-light.svg 512 512 "$OUT/logo/becy-mark-light.png"

echo "App icon"
render_svg docs/brand/becy-icon.svg 1024 1024 "$OUT/icons/becy-icon-1024.png"
for size in 512 256 128 64 32; do
  sips -z "$size" "$size" "$OUT/icons/becy-icon-1024.png" --out "$OUT/icons/becy-icon-$size.png" >/dev/null
done
ICONSET="$TMP/Becy.iconset"
mkdir -p "$ICONSET"
for size in 16 32 64 128 256 512; do
  sips -z "$size" "$size" "$OUT/icons/becy-icon-1024.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size * 2))" "$((size * 2))" "$OUT/icons/becy-icon-1024.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
cp "$OUT/icons/becy-icon-1024.png" "$ICONSET/icon_512x512@2x.png"
iconutil -c icns "$ICONSET" -o "$OUT/icons/Becy.icns"
echo "  $OUT/icons/Becy.icns"

echo "Promotional images"
render_html assets/branding/source/readme-banner.html 1600 420 "$OUT/banner/readme-banner.png"
render_html assets/branding/source/docs-banner.html 1600 360 "$OUT/banner/docs-banner.png"
render_html assets/branding/source/github-social-preview.html 1280 640 "$OUT/social/github-social-preview.png"
render_html assets/branding/source/release-1.0.0.html 1200 630 "$OUT/release/becy-v1.0.0-announcement.png"
render_html assets/branding/source/features-overview.html 1600 900 "$OUT/features/features-overview.png"
render_html assets/branding/source/editor-workflow.html 1600 900 "$OUT/features/editor-workflow.png"

echo "Done. Assets in $OUT/"

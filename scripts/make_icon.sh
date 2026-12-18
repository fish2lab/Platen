#!/usr/bin/env bash
# Generate assets/icon.svg (if absent) and assets/AppIcon.icns with macOS tools.
# Icon design: warm dark rounded square #121211, inset cream sheet #F8F6F1,
# one thin sand hairline #D8C5A3, no text.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ASSETS="$ROOT/assets"
SVG="$ASSETS/icon.svg"
ICNS="$ASSETS/AppIcon.icns"
MASTER_PNG="$ASSETS/AppIcon-1024.png"

find_magick() {
  if [[ -n "${MAGICK:-}" && -x "${MAGICK}" ]]; then
    printf '%s\n' "${MAGICK}"
    return 0
  fi
  for candidate in /opt/homebrew/bin/magick /usr/local/bin/magick; do
    if [[ -x "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  if command -v magick >/dev/null 2>&1; then
    command -v magick
    return 0
  fi
  return 1
}

if ! MAGICK_BIN="$(find_magick)"; then
  echo "error: ImageMagick 7 (magick) not found. Install with: brew install imagemagick" >&2
  exit 1
fi

for tool in sips iconutil; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: '$tool' not found. Icon generation requires macOS." >&2
    exit 1
  fi
done

mkdir -p "$ASSETS"

if [[ ! -f "$SVG" ]]; then
  cat > "$SVG" <<'SVGEOF'
<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
  <!-- Warm dark rounded square -->
  <rect x="64" y="64" width="896" height="896" rx="204" ry="204" fill="#121211"/>
  <!-- Inset cream sheet -->
  <rect x="212" y="176" width="600" height="672" rx="10" ry="10" fill="#F8F6F1"/>
  <!-- One thin sand hairline keyline, bottom-weighted like a mat -->
  <rect x="260" y="224" width="504" height="468" fill="none" stroke="#D8C5A3" stroke-width="4"/>
</svg>
SVGEOF
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/platen-icon.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# Render the SVG to a 1024x1024 RGBA master.
"$MAGICK_BIN" -background none -density 96 "$SVG" -resize '1024x1024!' "PNG32:$MASTER_PNG"

ICONSET="$WORK/AppIcon.iconset"
mkdir -p "$ICONSET"

make_icon() {
  local size="$1"
  local name="$2"
  sips -z "$size" "$size" "$MASTER_PNG" --out "$ICONSET/$name" >/dev/null
}

make_icon 16   icon_16x16.png
make_icon 32   icon_16x16@2x.png
make_icon 32   icon_32x32.png
make_icon 64   icon_32x32@2x.png
make_icon 128  icon_128x128.png
make_icon 256  icon_128x128@2x.png
make_icon 256  icon_256x256.png
make_icon 512  icon_256x256@2x.png
make_icon 512  icon_512x512.png
make_icon 1024 icon_512x512@2x.png

iconutil -c icns "$ICONSET" -o "$ICNS"

echo "icon: $MASTER_PNG"
echo "icns: $ICNS"

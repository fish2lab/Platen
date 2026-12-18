#!/usr/bin/env bash
# Bundle Platen as a self-contained macOS .app in dist/Platen.app.
# Env:
#   SKIP_BUILD=1  skip `cargo build --release -p platen-app` and reuse target/release/platen-app
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_NAME="Platen"
BUNDLE_ID="studio.platen.app"
VERSION="0.1.0"
MIN_MACOS="13.0"

if [[ "${SKIP_BUILD:-0}" != "1" ]]; then
  echo "==> cargo build --release -p platen-app"
  cargo build --release -p platen-app
fi

BIN="$ROOT/target/release/platen-app"
if [[ ! -f "$BIN" ]]; then
  echo "error: release binary not found at $BIN (run without SKIP_BUILD=1)" >&2
  exit 1
fi

APP="$ROOT/dist/$APP_NAME.app"
CONTENTS="$APP/Contents"
rm -rf "$APP"
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"

cp "$BIN" "$CONTENTS/MacOS/$APP_NAME"
chmod +x "$CONTENTS/MacOS/$APP_NAME"

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>$APP_NAME</string>
	<key>CFBundleDisplayName</key>
	<string>$APP_NAME</string>
	<key>CFBundleIdentifier</key>
	<string>$BUNDLE_ID</string>
	<key>CFBundleExecutable</key>
	<string>$APP_NAME</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$VERSION</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>LSMinimumSystemVersion</key>
	<string>$MIN_MACOS</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
PLIST

if [[ -f "$ROOT/assets/AppIcon.icns" ]]; then
  cp "$ROOT/assets/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
else
  echo "note: assets/AppIcon.icns not found; bundling without an icon (run scripts/make_icon.sh)" >&2
fi

if command -v codesign >/dev/null 2>&1; then
  echo "==> ad-hoc codesign $APP"
  codesign --force --deep -s - "$APP"
else
  echo "note: codesign not found; skipping ad-hoc signing" >&2
fi

echo "bundle: $APP"
du -sh "$APP" | awk '{print "size:   " $1}'

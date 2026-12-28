#!/usr/bin/env bash
# Build macOS release packages for EdgeTerm: EdgeTerm.app, .app.tar.gz and .dmg.
#
# usage: scripts/package-macos.sh <version> <arch>
#   arch: aarch64|arm64 (defaults to uname -m)
#   EDGETERM_BINARY: binary to package (defaults to target/release/edgeterm)
#   OUT_DIR: output directory (defaults to dist/release)
set -euo pipefail

root_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

version="${1:?usage: $0 <version> <arch>}"
arch="${2:-$(uname -m)}"
binary="${EDGETERM_BINARY:-target/release/edgeterm}"
out_dir="${OUT_DIR:-dist/release}"

if [[ ! -x "$binary" ]]; then
  printf 'missing executable binary: %s\n' "$binary" >&2
  exit 1
fi

case "$arch" in
  arm64 | aarch64)
    arch="aarch64"
    ;;
  *)
    printf 'unsupported macOS architecture: %s\n' "$arch" >&2
    exit 2
    ;;
esac

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  printf 'invalid semver version: %s\n' "$version" >&2
  exit 1
fi

mkdir -p "$out_dir"
out_dir="$(cd -- "$out_dir" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app="$work/EdgeTerm.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/edgeterm"
chmod +x "$app/Contents/MacOS/edgeterm"
cp "$root_dir/assets/icon.icns" "$app/Contents/Resources/icon.icns"

cat >"$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>EdgeTerm</string>
  <key>CFBundleExecutable</key>
  <string>edgeterm</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>com.edgeterm.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>EdgeTerm</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSPrincipalClass</key>
  <string>NSApplication</string>
</dict>
</plist>
EOF

# Ad-hoc sign so the arm64 executable and bundle can launch without a
# Developer ID certificate; the app is still not notarized.
codesign --force --deep --sign - "$app"

app_asset="EdgeTerm_${version}_darwin_${arch}.app.tar.gz"
COPYFILE_DISABLE=1 tar -czf "$out_dir/$app_asset" -C "$work" EdgeTerm.app

dmg_root="$work/dmg"
mkdir -p "$dmg_root"
cp -R "$app" "$dmg_root/EdgeTerm.app"
ln -s /Applications "$dmg_root/Applications"
dmg_asset="EdgeTerm_${version}_darwin_${arch}.dmg"
hdiutil create \
  -volname "EdgeTerm" \
  -srcfolder "$dmg_root" \
  -ov \
  -format UDZO \
  "$out_dir/$dmg_asset"

printf 'Built macOS packages in %s:\n' "$out_dir"
ls -lh "$out_dir/$app_asset" "$out_dir/$dmg_asset"

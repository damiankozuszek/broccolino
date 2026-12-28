#!/usr/bin/env bash
# Builds the disk image with the application: installer/macos.sh VERSION FOLDER_WITH_PROGRAMS
set -euo pipefail
version=$1 bin=$2 here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
app="$root/image/Broccolino.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" "$root/b.iconset" "$here/output"
cp "$bin/broc" "$bin/broc-tray" "$app/MacOS"
for size in 16 32 128 256 512; do
  cp "$here/icons/$size.png" "$root/b.iconset/icon_${size}x$size.png"
  cp "$here/icons/$((size * 2)).png" "$root/b.iconset/icon_${size}x$size@2x.png"
done
iconutil -c icns -o "$app/Resources/broccolino.icns" "$root/b.iconset"
cat > "$app/Info.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>io.github.damiankozuszek.broccolino</string>
  <key>CFBundleName</key><string>Broccolino</string>
  <key>CFBundleExecutable</key><string>broc-tray</string>
  <key>CFBundleIconFile</key><string>broccolino</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>cs</string><string>de</string><string>es</string><string>fr</string><string>it</string><string>ja</string><string>nl</string><string>pl</string><string>pt-BR</string><string>ro</string><string>sk</string><string>sv</string><string>tr</string><string>uk</string><string>zh-Hans</string></array>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <!-- An icon in the menu bar, without one in the Dock. -->
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
END
# Without a paid Apple certificate this is only a local signature, which Apple silicon requires to run anything.
codesign --force --sign - "$app/MacOS/broc"
codesign --force --sign - "$root/image/Broccolino.app"
codesign --verify --deep --strict "$root/image/Broccolino.app"
ln -s /Applications "$root/image/Applications"
hdiutil create -quiet -ov -volname Broccolino -srcfolder "$root/image" -format UDZO "$here/output/Broccolino-client-$version.dmg"

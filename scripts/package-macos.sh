#!/usr/bin/env bash
set -euo pipefail

bundle=dist/image/DevInstaller.app/Contents
mkdir -p "$bundle/MacOS" "$bundle/Resources" dist/DevInstaller.iconset
cp "target/$RUST_TARGET/release/devinstaller" "$bundle/MacOS/"
cp packaging/Info.plist "$bundle/"
for side in 16 32 128 256 512; do
  sips -z "$side" "$side" logo.png --out "dist/DevInstaller.iconset/icon_${side}x${side}.png"
  sips -z "$((side * 2))" "$((side * 2))" logo.png --out "dist/DevInstaller.iconset/icon_${side}x${side}@2x.png"
done
iconutil -c icns dist/DevInstaller.iconset -o "$bundle/Resources/DevInstaller.icns"
cp LICENSE "$bundle/Resources/"
codesign --force --sign - dist/image/DevInstaller.app
ln -s /Applications dist/image/Applications
hdiutil create -volname DevInstaller -srcfolder dist/image -format UDZO \
  "dist/DevInstaller${RELEASE_VERSION:+-v$RELEASE_VERSION}-$ARTIFACT_SLUG.dmg"

#!/bin/sh
# Builds Kaye.app for Apple and Intel Macs in one, and the .dmg to hand out. Run it on a Mac:
#
#   sh scripts/build-mac-app.sh
#
# It leaves dist/Kaye.app and dist/Kaye-<version>.dmg. It needs Rust and Xcode's command line
# tools (xcode-select --install).
#
# The app isn't signed by a developer Apple knows, so macOS stops it the first time it's
# opened. It still gets a signature of its own, because an Apple chip runs nothing without one.
set -eu

cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
export MACOSX_DEPLOYMENT_TARGET=11.0

rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --bin kaye --target aarch64-apple-darwin --target x86_64-apple-darwin
built=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')

app=dist/Kaye.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/kaye" "$built/aarch64-apple-darwin/release/kaye" "$built/x86_64-apple-darwin/release/kaye"
sed "s/VERSION/$version/" installer/mac/Info.plist > "$app/Contents/Info.plist"
cp assets/kaye.icns LICENSE THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

# The disk image: the app beside a link to Applications, to drag it onto.
image=$(mktemp -d)
cp -R "$app" "$image/"
ln -s /Applications "$image/Applications"
rm -f "dist/Kaye-$version.dmg"
# Left to work out the size itself, hdiutil can make it too small and say the disk is full.
size=$(($(du -sm "$image" | cut -f 1) + 20))
hdiutil create -volname Kaye -srcfolder "$image" -fs HFS+ -size "${size}m" -format UDZO "dist/Kaye-$version.dmg"
rm -rf "$image"
hdiutil verify -quiet "dist/Kaye-$version.dmg"
echo "Built dist/Kaye-$version.dmg"

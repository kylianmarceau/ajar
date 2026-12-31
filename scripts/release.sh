#!/bin/sh
# Makes the files for a GitHub release in target/download: a disk image to drag
# Ajar out of, and its checksum. Set the new version in Cargo.toml first.
set -eu
cd "$(dirname "$0")/.."
./scripts/build.sh

app=target/Ajar.app
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
kind=$(lipo -archs "$app/Contents/MacOS/ajar")
name="Ajar-$version-$kind.dmg"
out=target/download

rm -rf "$out"
mkdir -p "$out/disk"
cp -R "$app" "$out/disk/"
ln -s /Applications "$out/disk/Applications"
hdiutil create -quiet -volname Ajar -srcfolder "$out/disk" -format UDZO "$out/$name"
rm -rf "$out/disk"
cd "$out"
shasum -a 256 "$name" > "$name.sha256"
echo "Made $out/$name"

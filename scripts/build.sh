#!/bin/sh
# Builds target/Ajar.app. The version number comes from Cargo.toml.
set -eu
cd "$(dirname "$0")/.."

info=packaging/Info.plist
MACOSX_DEPLOYMENT_TARGET=$(plutil -extract LSMinimumSystemVersion raw "$info")
# Keeps the folder names of whoever builds it out of the app.
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=~"
export MACOSX_DEPLOYMENT_TARGET CARGO_ENCODED_RUSTFLAGS
cargo build --release --locked --target-dir target

app=target/Ajar.app
version=$(cargo pkgid | sed 's/.*[#@]//')
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/ajar "$app/Contents/MacOS/"
cp "$info" "$app/Contents/"
cp packaging/Ajar.icns packaging/Licenses.txt scripts/uninstall.sh "$app/Contents/Resources/"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
codesign --force --sign - "$app"
echo "Built $app, version $version"

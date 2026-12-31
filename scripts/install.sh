#!/bin/sh
# Builds Ajar, puts it in Applications and opens it. Ajar sets up the rest itself.
# Run it again after changing the code to update the installed app.
set -eu
cd "$(dirname "$0")/.."

app=/Applications/Ajar.app
id=io.github.kylianmarceau.ajar

if [ -e "$app" ] && [ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist" 2>/dev/null)" != "$id" ]; then
	echo "There's a different app at $app. Move it first."
	exit 1
fi
./scripts/build.sh
rm -rf "$app"
cp -R target/Ajar.app "$app"

# If the old version is running, end it the hard way, so that macOS starts the new
# one at once. Ending it normally would put the Mac to sleep if the lid is closed.
launchctl kill KILL "gui/$(id -u)/$id" 2>/dev/null || true
open "$app"
echo "Installed. Look for the laptop icon in your menu bar."

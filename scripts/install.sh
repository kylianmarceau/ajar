#!/bin/sh
# Builds Ajar, puts it in /Applications and starts it, now and at every login.
# Run it again after changing the code to update the installed app.
set -eu
cd "$(dirname "$0")/.."

app=/Applications/Ajar.app
agent="$HOME/Library/LaunchAgents/local.ajar.plist"
service="gui/$(id -u)/local.ajar"

if [ -e "$app" ] && [ "$(defaults read "$app/Contents/Info" CFBundleIdentifier 2>/dev/null)" != local.ajar ]; then
	echo "There's a different app at $app. Move it first."
	exit 1
fi

# The one-time permission. Asks for your password, but only the first time.
[ -e /etc/sudoers.d/ajar ] || ./scripts/setup.sh

cargo build --release

new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT
mkdir -p "$new/Ajar.app/Contents/MacOS"
cp packaging/Info.plist "$new/Ajar.app/Contents/"
cp target/release/ajar "$new/Ajar.app/Contents/MacOS/"
codesign --force --sign - "$new/Ajar.app"

# Stop the old one, if there is one. It puts normal sleep back as it goes.
launchctl bootout "$service" 2>/dev/null || true
tries=0
while launchctl print "$service" >/dev/null 2>&1 && [ "$tries" -lt 100 ]; do
	tries=$((tries + 1))
	sleep 0.2
done
rm -rf "$app"
mv "$new/Ajar.app" "$app"

# Start at login, and again if it ever crashes. Quitting from the menu is respected.
mkdir -p "$(dirname "$agent")"
cat > "$agent" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>local.ajar</string>
	<key>ProgramArguments</key>
	<array>
		<string>$app/Contents/MacOS/ajar</string>
		<string>--service</string>
	</array>
	<key>AssociatedBundleIdentifiers</key>
	<string>local.ajar</string>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
</dict>
</plist>
EOF
launchctl bootstrap "gui/$(id -u)" "$agent"
echo "Ajar is running. Look for the laptop icon in your menu bar."

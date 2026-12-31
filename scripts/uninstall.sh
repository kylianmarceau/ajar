#!/bin/sh
# Removes everything Ajar added to this Mac and leaves normal sleep on. Asks for
# your password once, because two of the files need an admin to remove them.
# This project folder is left alone.
set -u

launchctl bootout "gui/$(id -u)/local.ajar" 2>/dev/null
rm -f "$HOME/Library/LaunchAgents/local.ajar.plist"
if [ "$(defaults read /Applications/Ajar.app/Contents/Info CFBundleIdentifier 2>/dev/null)" = local.ajar ]; then
	rm -rf /Applications/Ajar.app
fi
rm -rf "$HOME/Library/Application Support/Ajar"
rm -f "$HOME/Library/Logs/Ajar.log" "$HOME/Library/Logs/Ajar.old.log" "$HOME/Library/Logs/ajar-lid-test.log"

sudo /bin/sh -c '
	/usr/bin/pmset -a disablesleep 0
	launchctl bootout system/local.ajar.reset 2>/dev/null
	rm -f /Library/LaunchDaemons/local.ajar.reset.plist /etc/sudoers.d/ajar
' && echo "Ajar is gone and normal sleep is on."

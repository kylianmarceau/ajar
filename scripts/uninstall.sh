#!/bin/sh
# Removes Ajar and everything it added to this Mac, and leaves normal sleep on.
# Asks for your password once, because two of the files need an admin to remove.
id=io.github.kylianmarceau.ajar

service="gui/$(id -u)/$id"
launchctl bootout "$service" 2>/dev/null
tries=0
while launchctl print "$service" >/dev/null 2>&1 && [ "$tries" -lt 100 ]; do
	tries=$((tries + 1))
	sleep 0.2
done
rm -f "$HOME/Library/LaunchAgents/$id.plist"
rm -rf "$HOME/Library/Application Support/Ajar"
rm -f "$HOME/Library/Logs/Ajar.log" "$HOME/Library/Logs/Ajar.old.log" "$HOME/Library/Logs/ajar-lid-test.log"

# local.ajar.reset is what the startup job was called before version 1.0.
sudo /bin/sh -c '
	/usr/bin/pmset -a disablesleep 0
	for job in "$1.reset" local.ajar.reset; do
		launchctl bootout "system/$job" 2>/dev/null
		rm -f "/Library/LaunchDaemons/$job.plist"
	done
	rm -f /etc/sudoers.d/ajar
' sh "$id" || exit 1

# Last, because this script can be running from inside the app.
app=/Applications/Ajar.app
if [ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist" 2>/dev/null)" = "$id" ]; then
	rm -rf "$app"
fi
echo "Ajar is gone and normal sleep is on."

# Lets one person turn the Mac's sleep switch on and off without a password. Ajar
# runs this once, as root, after macOS has asked for one. $1 is their user number.
#
# It adds two files, which uninstall.sh removes again:
#
#   /etc/sudoers.d/ajar
#       Allows exactly two commands:
#         pmset -a disablesleep 1    (never sleep, lid included)
#         pmset -a disablesleep 0    (normal sleep)
#
#   /Library/LaunchDaemons/io.github.kylianmarceau.ajar.reset.plist
#       Puts normal sleep back every time the Mac starts up.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin

user=$(id -un "$1" | sed 's/[^A-Za-z0-9_.-]/\\&/g')
daemon=io.github.kylianmarceau.ajar.reset
new=$(mktemp -d)
trap 'rm -rf "$new"' EXIT

cat > "$new/rule" <<END
# Ajar: lets $user turn the Mac's sleep switch on and off, and nothing else.
$user ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 0, /usr/bin/pmset -a disablesleep 1
END

cat > "$new/reset.plist" <<END
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>$daemon</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/bin/pmset</string>
		<string>-a</string>
		<string>disablesleep</string>
		<string>0</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
</dict>
</plist>
END

# A broken rule could stop sudo from working, so check it before it goes in.
visudo -cqf "$new/rule"
mkdir -p /etc/sudoers.d
install -o root -g wheel -m 0440 "$new/rule" /etc/sudoers.d/ajar
install -o root -g wheel -m 0644 "$new/reset.plist" "/Library/LaunchDaemons/$daemon.plist"
launchctl bootout "system/$daemon" 2>/dev/null || true
launchctl bootstrap system "/Library/LaunchDaemons/$daemon.plist"

#!/bin/sh
# One-time setup for Ajar. Asks for your Mac password once, then adds two files:
#
#   /etc/sudoers.d/ajar
#       Lets your account run exactly two commands without a password:
#         pmset -a disablesleep 1    (never sleep, lid included)
#         pmset -a disablesleep 0    (normal sleep)
#
#   /Library/LaunchDaemons/local.ajar.reset.plist
#       Puts normal sleep back every time the Mac starts up.
#
# scripts/uninstall.sh removes both.
set -eu

user=$(id -un)
if [ "$user" = root ]; then
	echo "Run this as yourself, not with sudo. It asks for your password when it needs it."
	exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cat > "$tmp/sudoers" <<EOF
# Ajar: lets $user turn the Mac's sleep switch on and off, and nothing else.
$user ALL=(root) NOPASSWD: /usr/bin/pmset -a disablesleep 0, /usr/bin/pmset -a disablesleep 1
EOF

cat > "$tmp/reset.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>local.ajar.reset</string>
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
EOF

# Never install a broken rule: a bad file in sudoers.d can stop sudo from working.
/usr/sbin/visudo -cqf "$tmp/sudoers"
/usr/bin/plutil -lint -s "$tmp/reset.plist"

echo "Ajar setup"
echo "This lets your account turn the Mac's sleep switch on and off, and nothing else."
echo "Type your Mac password when asked. It stays hidden as you type."
echo

sudo /bin/sh -eu -c '
	mkdir -p /etc/sudoers.d
	install -o root -g wheel -m 0440 "$1/sudoers" /etc/sudoers.d/ajar
	install -o root -g wheel -m 0644 "$1/reset.plist" /Library/LaunchDaemons/local.ajar.reset.plist
	launchctl bootout system/local.ajar.reset 2>/dev/null || true
	launchctl bootstrap system /Library/LaunchDaemons/local.ajar.reset.plist
' sh "$tmp"

# Forget the password straight away, then prove the rule works without it.
sudo -k
if sudo -n /usr/bin/pmset -a disablesleep 0; then
	echo "Setup done. You won't need your password for this again."
else
	echo "Setup finished, but the permission isn't working. Check /etc/sudoers.d/ajar."
	exit 1
fi

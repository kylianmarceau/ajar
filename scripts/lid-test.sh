#!/bin/sh
# Tests Ajar with a real closed lid: first that it keeps the Mac awake, then that
# the Mac goes to sleep once Ajar lets go. Run it after a macOS update, because
# Apple doesn't document the switch Ajar uses and could change it.
set -u

hold=45          # seconds the Mac has to stay awake with the lid closed
after_charger=15 # and at least this long after the charger changes
give_up=3600     # stop waiting for the lid to close after this long

service="gui/$(id -u)/io.github.kylianmarceau.ajar"
mode_file="$HOME/Library/Application Support/Ajar/mode"
log="$HOME/Library/Logs/ajar-lid-test.log"

is_yes() { /usr/sbin/ioreg -r -k "$1" -d 1 | grep -q "\"$1\" = Yes"; }
power() { /usr/bin/pmset -g batt | sed -n "1s/.*'\(.*\)'.*/\1/p"; }
note() { echo "$(date '+%Y-%m-%d %H:%M:%S') $*" >> "$log"; }
running() { launchctl print "$service" 2>/dev/null | grep -q 'state = running'; }
stop_ajar() { launchctl kill SIGTERM "$service" 2>/dev/null; }

# Waits up to 20 seconds for a command to succeed.
wait_for() {
	tries=0
	until "$@"; do
		tries=$((tries + 1))
		[ "$tries" -gt 80 ] && return 1
		sleep 0.25
	done
}
stopped() { ! running; }

# Restarts Ajar with the given setting. An empty one means the default.
restart_as() {
	stop_ajar
	wait_for stopped
	if [ -n "$1" ]; then printf '%s' "$1" > "$mode_file"; else rm -f "$mode_file"; fi
	launchctl kickstart "$service"
	wait_for running
}

if ! running; then
	echo "Ajar isn't running. Open it from Applications first."
	exit 1
fi
: > "$log"
old_mode=$(cat "$mode_file" 2>/dev/null)
trap 'restart_as "$old_mode"' EXIT
trap 'echo; echo "Stopped."; exit 130' INT TERM HUP

restart_as always
if ! wait_for is_yes SleepDisabled; then
	echo "FAILED: Ajar couldn't turn the no-sleep switch on. See ~/Library/Logs/Ajar.log"
	exit 1
fi
note "Ajar is holding the Mac awake, power: $(power)"

cat <<'TEXT'

Ajar is holding your Mac awake. Disconnect any external display, then:

  1. Close the lid.
  2. A few seconds later, unplug the charger, or plug it in if it's unplugged.
  3. Wait two minutes, then open the lid.

TEXT

start=$(date +%s)
since=$(date '+%Y-%m-%d %H:%M:%S')
last=$start
source=$(power)
closed_at=0

while :; do
	sleep 1
	now=$(date +%s)
	gap=$((now - last))
	last=$now
	current=$(power)

	if [ "$closed_at" -eq 0 ]; then
		if is_yes AppleClamshellState; then
			note "lid closed"
			closed_at=$now let_go_at=0 changed_at=0 changes=0 pause=0 slept=0
		elif [ $((now - start)) -gt "$give_up" ]; then
			echo "Stopped waiting for the lid. Run this again when you're ready."
			exit 1
		fi
		source=$current
		continue
	fi

	if [ "$let_go_at" -eq 0 ]; then
		[ "$gap" -gt "$pause" ] && pause=$gap
		if [ "$current" != "$source" ]; then
			note "power: $source -> $current"
			changes=$((changes + 1)) changed_at=$now
		fi
		if [ $((now - closed_at)) -ge "$hold" ] && [ $((now - changed_at)) -ge "$after_charger" ]; then
			note "held for $((now - closed_at))s, longest pause ${pause}s. Telling Ajar to let go"
			let_go_at=$now
			stop_ajar
		fi
	elif [ "$gap" -ge 5 ]; then
		note "slept ${gap}s"
		slept=$((slept + gap))
	fi
	source=$current

	if ! is_yes AppleClamshellState; then
		note "lid opened"
		if [ "$let_go_at" -gt 0 ] || [ "$pause" -gt 5 ]; then
			break
		fi
		echo "That was only $((now - closed_at)) seconds. Close it again and wait two minutes."
		closed_at=0
	fi
done

/usr/bin/pmset -g log | awk -v since="$since" '($1 " " $2) >= since && /Display is turned|Entering Sleep|DarkWake|Wake from/' | cut -c1-120 >> "$log"

echo "  Longest pause while Ajar held it awake:  ${pause}s (a sleeping Mac leaves a long one)"
echo "  Charger changes in that time:            ${changes}"
echo "  Slept once Ajar let go:                  ${slept}s"
echo
if [ "$pause" -gt 5 ]; then
	result="FAILED: your Mac slept while Ajar was holding it awake."
elif [ "$slept" -eq 0 ]; then
	result="FAILED: your Mac stayed awake, but didn't sleep once Ajar let go."
else
	result="PASSED: your Mac stayed awake with the lid closed, then slept once Ajar let go."
fi
note "$result"
echo "$result"
[ "$changes" -gt 0 ] || echo "The charger didn't change, so that part wasn't tested."
case $result in FAILED*) exit 1 ;; esac

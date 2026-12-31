# Ajar

A menu bar app that keeps your Mac awake with the lid closed while Claude Code is working, in the terminal or the desktop app. The rest of the time your Mac sleeps as normal.

## Install

You need a Mac with [Claude Code](https://claude.com/claude-code) and [Rust](https://rustup.rs). Then run:

```bash
git clone https://github.com/kylianmarceau/ajar.git
cd ajar
scripts/install.sh
```

It asks for your Mac password once. So far it's only been tested on a MacBook Air M2 with macOS 27.

## The icon

| Icon | Meaning |
| --- | --- |
| Laptop with a checkmark | OK to close the lid |
| Faded laptop | Closing the lid will sleep your Mac |
| Laptop with a warning | A limit kicked in or something needs fixing. Click it to see what |

The icon shows what macOS reports, not what Ajar asked for.

Click it to choose when to stay awake: **While Claude is working**, **Until I turn it off**, or **Never**.

Ajar starts when you log in. If you quit it, open it again from Applications.

## When it lets your Mac sleep

- **Claude finished or is waiting for you:** 15 minutes later, so a reply from your phone still gets through. Choose **Until I turn it off** if Claude has longer waits planned, like a loop that runs every hour.
- **Claude finished but left a command running in the background**, like a long build: 15 minutes after the command is done, and two hours after Claude finished at the latest. The limit is there so a forgotten dev server can't keep your Mac awake all day.
- **Battery at 10%**, unless it's plugged in.
- **Too hot:** at once if macOS calls it critical, or after 10 minutes of high heat. If the lid is closed, it waits until you open it before starting again.

These limits apply to every setting. If the lid is closed when one is reached, Ajar puts the Mac to sleep.

To change the numbers, edit the top of `src/rules.rs` and run `scripts/install.sh` again.

## Scripts

| Script | What it does |
| --- | --- |
| `scripts/install.sh` | Builds and installs Ajar, and starts it at login. Run it again to update |
| `scripts/lid-test.sh` | Checks with a real closed lid that Ajar keeps your Mac awake, then lets it sleep. Run it after a macOS update |
| `scripts/uninstall.sh` | Removes everything |
| `scripts/setup.sh` | Adds the one-time permission. `install.sh` runs it for you |

`cargo test` checks the rules. It doesn't touch your sleep settings.

## How it works

Every second or so Ajar looks at Claude's sessions, the battery, the heat and the lid, and decides whether the Mac should be awake. If that doesn't match the real setting, it runs `pmset -a disablesleep`, the only switch that also covers the lid. Apple doesn't document it, so a macOS update could change it.

That command needs an admin, so `setup.sh` adds a rule that lets your account run it, and nothing else, without a password. The switch survives a restart, so `setup.sh` also adds a startup job that turns it off.

Every change is written to `~/Library/Logs/Ajar.log` with the reason.

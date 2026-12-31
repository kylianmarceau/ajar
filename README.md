# Ajar

A menu bar app that keeps your Mac awake with the lid closed while Claude Code is working, in the terminal or the desktop app. The rest of the time your Mac sleeps as normal.

It's a small Rust app that uses about 12 MB of memory. It has no account, no tracking and no network code.

## Install

You need a Mac with Apple silicon, macOS 26 or later, and [Claude Code](https://claude.com/claude-code) 2.1.145 or later. So far it's been tested on a MacBook Air M2 with macOS 27.

1. Download the `.dmg` file from the [latest release](https://github.com/kylianmarceau/ajar/releases/latest).
2. Open it and drag **Ajar** into **Applications**.
3. Open Ajar from Applications. macOS will say it can't verify the app, because it isn't notarized by Apple. Go to **System Settings › Privacy & Security**, scroll down to the message about Ajar and click **Open Anyway**.
4. Enter your Mac password when Ajar asks for it. You only do this once, and [How it works](#how-it-works) explains what it allows.

Ajar is now in your menu bar, and starts when you log in. If you quit it, open it again from Applications.

To update, quit Ajar, drag the new version into Applications and open it.

## The icon

| Icon | Meaning |
| --- | --- |
| Laptop with a checkmark | OK to close the lid |
| Faded laptop | Closing the lid will sleep your Mac |
| Laptop with a warning | A limit kicked in or something needs fixing. Click it to see what |

The icon shows what macOS reports, not what Ajar asked for. The screen turns off when you close the lid, but your Mac keeps running.

Click the icon to choose when to stay awake: **While Claude is working**, **Until I turn it off**, or **Never**.

## When it lets your Mac sleep

- **Claude finished or is waiting for you:** 15 minutes later, so a reply from your phone still gets through.
- **Claude finished but left a command running in the background**, like a long build: 15 minutes after the command is done, and two hours after Claude finished at the latest. The limit is there so a forgotten dev server can't keep your Mac awake all day.
- **Battery at 10%**, unless it's plugged in.
- **Too hot:** at once if macOS calls it critical, or after 10 minutes of high heat. If the lid is closed, it waits until you open it before starting again.

The battery and heat limits apply to every setting. If the lid is closed when one is reached, Ajar puts the Mac to sleep.

Choose **Until I turn it off** if Claude has longer waits planned, like a loop that runs every hour.

## Uninstall

Run this in Terminal:

```bash
sh /Applications/Ajar.app/Contents/Resources/uninstall.sh
```

## How it works

Every few seconds Ajar looks at Claude's sessions, the battery, the heat and the lid, and decides whether the Mac should be awake. It gets the sessions from `claude agents --json`, Claude Code's own command for that.

If the real setting doesn't match, it runs `pmset -a disablesleep`, the only switch that also covers the lid. Apple doesn't document it, so a macOS update could change it.

That command needs an admin. The password you enter adds a rule that lets your account run it, and nothing else, without asking again. The switch survives a restart, so it also adds a startup job that turns it off. [`packaging/permission.sh`](packaging/permission.sh) is exactly what runs.

Every change is written to `~/Library/Logs/Ajar.log` with the reason.

## Build it yourself

With [Rust](https://rustup.rs) installed:

```bash
git clone https://github.com/kylianmarceau/ajar.git
cd ajar
scripts/install.sh
```

| Script | What it does |
| --- | --- |
| `scripts/install.sh` | Builds Ajar, puts it in Applications and opens it. Run it again to update |
| `scripts/lid-test.sh` | Checks with a real closed lid that Ajar keeps your Mac awake, then lets it sleep. Run it after a macOS update |
| `scripts/release.sh` | Makes the disk image for a GitHub release |

`cargo test` checks the rules. It doesn't touch your sleep settings. The numbers for the limits are at the top of `src/rules.rs`.

Ajar isn't made by or affiliated with Anthropic.

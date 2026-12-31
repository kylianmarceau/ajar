//! What happens when someone opens Ajar, rather than launchd starting it at login.
//!
//! The first time, it gets permission to change sleep. Then it has launchd run
//! Ajar: now, at every login, and again if it ever crashes. The copy that was
//! opened is only there to arrange that, and quits.

use std::fs::{self, File};
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use std::{env, thread};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, msg_send};
use objc2_app_kit::{NSAlert, NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::{
    NSAppleScript, NSAppleScriptErrorMessage, NSAppleScriptErrorNumber, NSDictionary, NSNumber,
    NSString,
};

use crate::engine::Machine;
use crate::mac::Mac;
use crate::run::run;

/// launchd starts Ajar by this path, so it can't run from just anywhere.
const PROGRAM: &str = "/Applications/Ajar.app/Contents/MacOS/ajar";
const SERVICE: &str = "io.github.kylianmarceau.ajar";
const AGENT: &str = include_str!("../packaging/agent.plist");
const ADD_PERMISSION: &str = include_str!("../packaging/permission.sh");
const PROMPT: &str =
    "Ajar needs your password once, so it can keep your Mac awake with the lid closed.";
const CANCELLED: i32 = -128;

/// Returns true if launchd can't run Ajar, so that this copy has to.
pub fn opened(home: &Path, lock: &File, mtm: MainThreadMarker) -> bool {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    if env::current_exe().ok().as_deref() != Some(Path::new(PROGRAM)) {
        tell(
            "Move Ajar to your Applications folder",
            "Then open it from there. It has to stay in one place to start when you log in.",
            mtm,
        );
        return false;
    }
    let first_time = !has_permission(home);
    if first_time {
        match add_permission() {
            Ok(()) => {}
            Err(None) => return false,
            Err(Some(problem)) => {
                tell("Ajar couldn't get permission", &problem, mtm);
                return false;
            }
        }
    }
    let running = start_service(home) && is_running(lock);
    if first_time {
        tell(
            "Ajar is in your menu bar",
            "When its laptop icon shows a checkmark, you can close the lid and your Mac stays awake.",
            mtm,
        );
    }
    !running
}

/// Setting the switch to what it already is changes nothing, but still needs permission.
fn has_permission(home: &Path) -> bool {
    let mut mac = Mac::new(home.to_path_buf());
    let on = mac.switch().unwrap_or(false);
    mac.set_switch(on).is_ok()
}

/// macOS asks for the password itself, so Ajar never sees it. Fails with None if
/// the person cancelled.
fn add_permission() -> Result<(), Option<String>> {
    let user = unsafe { libc::getuid() };
    let script = quoted(&format!("set -- {user}\n{ADD_PERMISSION}"));
    let prompt = quoted(PROMPT);
    run_apple_script(&format!(
        "do shell script {script} with prompt {prompt} with administrator privileges"
    ))
}

fn run_apple_script(source: &str) -> Result<(), Option<String>> {
    let source = NSString::from_str(source);
    let script = NSAppleScript::initWithSource(NSAppleScript::alloc(), &source).ok_or(None)?;
    let mut error: Option<Retained<NSDictionary<NSString, AnyObject>>> = None;
    // Called by hand because the ready-made version assumes it never returns nothing.
    let result: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*script, executeAndReturnError: &mut error] };
    if result.is_some() {
        return Ok(());
    }
    let detail = |key| error.as_ref()?.objectForKey(key);
    let number = detail(unsafe { NSAppleScriptErrorNumber });
    let number = number.and_then(|n| Some(n.downcast_ref::<NSNumber>()?.intValue()));
    let message = detail(unsafe { NSAppleScriptErrorMessage });
    let message = message.and_then(|m| Some(m.downcast_ref::<NSString>()?.to_string()));
    match number {
        Some(CANCELLED) => Err(None),
        _ => Err(Some(message.unwrap_or("Something went wrong.".to_string()))),
    }
}

/// Text the way AppleScript writes it.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn start_service(home: &Path) -> bool {
    let folder = home.join("Library/LaunchAgents");
    let file = folder.join(format!("{SERVICE}.plist"));
    if fs::read_to_string(&file).ok().as_deref() != Some(AGENT) {
        let _ = fs::create_dir_all(&folder);
        let _ = fs::write(&file, AGENT);
    }
    let person = format!("gui/{}", unsafe { libc::getuid() });
    // Fails if launchd knows about Ajar already, which is fine.
    launchctl(&["bootstrap", &person, &file.to_string_lossy()]);
    launchctl(&["kickstart", &format!("{person}/{SERVICE}")])
}

/// Whether another Ajar is really running, as that one holds the lock. launchd says
/// it started one even if macOS then blocks it. Gives it ten seconds to show up.
fn is_running(lock: &File) -> bool {
    for _ in 0..100 {
        if lock.try_lock().is_err() {
            return true;
        }
        let _ = lock.unlock();
        thread::sleep(Duration::from_millis(100));
    }
    false
}

fn launchctl(arguments: &[&str]) -> bool {
    let mut launchctl = Command::new("/bin/launchctl");
    run(launchctl.args(arguments), Duration::from_secs(20)).is_ok()
}

fn tell(title: &str, text: &str, mtm: MainThreadMarker) {
    NSApplication::sharedApplication(mtm).activate();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    alert.runModal();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends text through AppleScript to a real shell, as adding the permission does.
    #[test]
    fn scripts_reach_the_shell_unchanged() {
        let script = "set -- 501\ncat <<END\n\"$1\" \\& it's\nEND\nprintf '%s' 'a\\b\"c' | sed 's/[^a-c]/\\\\&/g'";
        let through = |program: &str, arguments: &[&str]| {
            let output = run(
                Command::new(program).args(arguments),
                Duration::from_secs(10),
            );
            String::from_utf8(output.unwrap()).unwrap()
        };
        let source = format!("do shell script {}", quoted(script));
        let with_apple_script = through("/usr/bin/osascript", &["-e", &source]);
        let directly = through("/bin/sh", &["-c", script]);
        assert_eq!(
            with_apple_script.replace('\r', "\n").trim_end(),
            directly.trim_end()
        );
        assert_eq!(directly, "\"501\" \\& it's\na\\\\b\\\"c");
    }

    #[test]
    fn launchd_starts_the_same_program_that_people_open() {
        assert!(AGENT.contains(&format!("<string>{PROGRAM}</string>")));
        assert!(AGENT.contains(&format!("<string>{SERVICE}</string>")));
        assert!(AGENT.contains("<string>--service</string>"));
    }
}

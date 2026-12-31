//! Ajar keeps a Mac awake with the lid closed while Claude Code is working.
//!
//! The main thread shows the menu bar icon (menu.rs). A second thread does the
//! checking (worker.rs, engine.rs), so a slow command never freezes the menu.
//! The rules for when to stay awake are all in rules.rs.

mod claude;
mod engine;
mod mac;
mod menu;
mod rules;
mod run;
mod worker;

use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{self, Command};
use std::sync::Arc;
use std::time::Duration;
use std::{env, mem, ptr, thread};

use objc2::MainThreadMarker;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

use engine::Engine;
use mac::Mac;
use worker::Worker;

fn main() {
    if !env::args().any(|arg| arg == "--service") && start_service() {
        return;
    }
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let home = PathBuf::from(env::var_os("HOME").expect("HOME is set"));
    let folder = home.join("Library/Application Support/Ajar");
    fs::create_dir_all(&folder).expect("can create Ajar's folder");

    // One Ajar at a time, or two would fight over the switch. Held until it quits.
    let lock = File::create(folder.join("lock")).expect("can create the lock file");
    if lock.try_lock().is_err() {
        eprintln!("Ajar is already running.");
        return;
    }

    // macOS slows down apps with no window. This keeps the checks on time,
    // without stopping the Mac from sleeping.
    let _on_time = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        ns_string!("Watching for Claude Code"),
    );

    let worker = Arc::new(Worker::new(&folder, home.join("Library/Logs/Ajar.log")));
    stop_on_signals(worker.clone());
    thread::spawn({
        let worker = worker.clone();
        move || {
            // Background priority: runs on the efficiency cores.
            unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
            worker.run(Engine::new(Mac::new(home)), menu::redraw);
        }
    });
    menu::run(worker, mtm);
}

/// Opened by hand, for example after quitting it. Has launchd start Ajar with
/// `--service` instead, as it does at login, so it's restarted if it crashes.
/// Returns false if launchd can't, and then this copy just carries on.
fn start_service() -> bool {
    let service = format!("gui/{}/local.ajar", unsafe { libc::getuid() });
    let mut start = Command::new("/bin/launchctl");
    run::run(start.args(["kickstart", &service]), Duration::from_secs(20)).is_ok()
}

/// Logging out, shutting down and `launchctl` all end Ajar with a signal. Put
/// normal sleep back first. Call this before starting any other thread, so
/// they all leave these signals to this one.
fn stop_on_signals(worker: Arc<Worker>) {
    unsafe {
        let mut signals: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&mut signals);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut signals, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, ptr::null_mut());
        thread::spawn(move || {
            let mut received = 0;
            libc::sigwait(&signals, &mut received);
            worker.stop();
            process::exit(0);
        });
    }
}

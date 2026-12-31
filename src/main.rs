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
mod setup;
mod worker;

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::Arc;
use std::{env, mem, process, ptr, thread};

use objc2::MainThreadMarker;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

use engine::Engine;
use mac::Mac;
use worker::Worker;

fn main() {
    let signals = hold_signals();
    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let home = PathBuf::from(env::var_os("HOME").expect("HOME is set"));

    let folder = home.join("Library/Application Support/Ajar");
    fs::create_dir_all(&folder).expect("can create Ajar's folder");
    let lock = File::create(folder.join("lock")).expect("can create the lock file");

    let started_by_launchd = env::args().any(|argument| argument == "--service");
    if !started_by_launchd && !setup::opened(&home, &lock, mtm) {
        return;
    }

    // One Ajar at a time, or two would fight over the switch. Held until it quits.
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
    thread::spawn({
        let worker = worker.clone();
        move || stop_on(signals, &worker)
    });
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

/// Logging out, shutting down and `launchctl` all end Ajar with a signal. This
/// holds those back for `stop_on`. It has to come before anything starts a
/// thread, because threads only follow what was set when they started.
fn hold_signals() -> libc::sigset_t {
    unsafe {
        let mut signals: libc::sigset_t = mem::zeroed();
        libc::sigemptyset(&mut signals);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut signals, signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, ptr::null_mut());
        signals
    }
}

/// Waits for one of those signals, puts normal sleep back and quits.
fn stop_on(signals: libc::sigset_t, worker: &Worker) {
    let mut received = 0;
    unsafe { libc::sigwait(&signals, &mut received) };
    worker.stop();
    process::exit(0);
}

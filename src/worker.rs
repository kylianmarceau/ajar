//! The background thread. Checks every few seconds, keeps a log of what changed
//! and why, and tells the menu bar when its icon needs to change.

use std::ffi::CStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::{self, discriminant};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use objc2::rc::autoreleasepool;

use crate::engine::{Action, Engine, Machine, Status};
use crate::rules::{Mode, Verdict};

/// On normal sleep: be quick to notice Claude starting, as the lid may close right after.
const CHECK_ON_NORMAL_SLEEP: Duration = Duration::from_secs(1);
/// Already awake: only watch for the end, a limit, or something else moving the switch.
const CHECK_WHEN_AWAKE: Duration = Duration::from_secs(3);
/// Set to "never": nothing to watch, only a switch to keep off.
const CHECK_WHEN_NEVER: Duration = Duration::from_secs(30);
const LOG_LIMIT: u64 = 256 * 1024;
const KEEP_LAST_STOP: Duration = Duration::from_secs(24 * 3600);

pub struct Worker {
    state: Mutex<State>,
    wake: Condvar,
    mode_file: PathBuf,
    log_file: PathBuf,
}

struct State {
    mode: Mode,
    status: Option<Status>,
    last_stop: Option<(SystemTime, String)>,
    quit: bool,
    done: bool,
}

/// What the menu bar shows.
pub struct View {
    pub mode: Mode,
    /// None until the first check has finished.
    pub status: Option<Status>,
    pub last_stop: Option<String>,
}

impl Worker {
    pub fn new(support_folder: &Path, log_file: PathBuf) -> Self {
        let mode_file = support_folder.join("mode");
        let mode = match fs::read_to_string(&mode_file).unwrap_or_default().trim() {
            "always" => Mode::Always,
            "never" => Mode::Never,
            _ => Mode::WhileWorking,
        };
        Worker {
            state: Mutex::new(State {
                mode,
                status: None,
                last_stop: None,
                quit: false,
                done: false,
            }),
            wake: Condvar::new(),
            mode_file,
            log_file,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn view(&self) -> View {
        let state = self.state();
        View {
            mode: state.mode,
            status: state.status.clone(),
            last_stop: state
                .last_stop
                .as_ref()
                .filter(|(when, _)| when.elapsed().is_ok_and(|age| age < KEEP_LAST_STOP))
                .map(|(_, text)| text.clone()),
        }
    }

    pub fn set_mode(&self, mode: Mode) {
        self.state().mode = mode;
        self.wake.notify_all();
        let name = match mode {
            Mode::WhileWorking => "while-working",
            Mode::Always => "always",
            Mode::Never => "never",
        };
        let _ = fs::write(&self.mode_file, name);
    }

    /// Puts normal sleep back and ends the loop. Returns once that's done.
    pub fn stop(&self) {
        let mut state = self.state();
        state.quit = true;
        self.wake.notify_all();
        let limit = Duration::from_secs(15);
        let _ = self
            .wake
            .wait_timeout_while(state, limit, |state| !state.done);
    }

    /// The loop itself. Calls `icon_changed` whenever the icon might need redrawing.
    pub fn run<M: Machine>(&self, mut engine: Engine<M>, icon_changed: impl Fn()) {
        self.log("Ajar started");
        loop {
            let mode = {
                let state = self.state();
                if state.quit {
                    break;
                }
                state.mode
            };
            let (status, did) = autoreleasepool(|_| engine.check(mode));

            let before = self.state().status.clone();
            self.note_changes(before.as_ref(), &status);
            let moved = did.contains(&Action::SwitchOn) || did.contains(&Action::SwitchOff);
            if moved && before.as_ref().is_some_and(|b| b.awake == status.awake) {
                self.log("Something else moved the no-sleep switch. Putting it back");
            }
            for action in &did {
                self.log(&describe(action));
            }
            let redraw = before.is_none_or(|old| {
                old.awake != status.awake
                    || old.problem != status.problem
                    || discriminant(&old.verdict) != discriminant(&status.verdict)
            });

            let wait = match mode {
                Mode::Never => CHECK_WHEN_NEVER,
                _ if status.awake => CHECK_WHEN_AWAKE,
                _ => CHECK_ON_NORMAL_SLEEP,
            };
            let mut state = self.state();
            state.status = Some(status);
            if redraw {
                icon_changed();
            }
            if state.mode == mode && !state.quit {
                drop(self.wake.wait_timeout(state, wait));
            }
        }
        for action in engine.stop() {
            self.log(&describe(&action));
        }
        self.log("Ajar stopped");
        self.state().done = true;
        self.wake.notify_all();
    }

    fn note_changes(&self, before: Option<&Status>, now: &Status) {
        let problem_before = before.and_then(|b| b.problem.as_ref());
        if let Some(problem) = &now.problem
            && problem_before != Some(problem)
        {
            self.log(&format!("Problem: {problem}"));
        }

        let same_verdict =
            before.is_some_and(|b| discriminant(&b.verdict) == discriminant(&now.verdict));
        let same_sessions = before.is_some_and(|b| b.working == now.working);
        if same_verdict && same_sessions {
            return;
        }
        let why = match now.verdict {
            Verdict::Working => format!("Claude is working: {}", now.working.join(", ")),
            Verdict::JustFinished { secs_left } => {
                format!(
                    "Claude finished. Normal sleep in {} min",
                    secs_left.div_ceil(60)
                )
            }
            Verdict::Always => "Staying awake until told otherwise".to_string(),
            Verdict::NotWorking => "Claude is idle. Normal sleep".to_string(),
            Verdict::Never => "Set to never stay awake. Normal sleep".to_string(),
            Verdict::LowBattery { percent } => {
                format!("Battery is at {percent}%. Letting the Mac sleep")
            }
            Verdict::TooHot => "Too hot. Letting the Mac sleep".to_string(),
        };
        self.log(&why);

        if now.verdict.is_limit() && !same_verdict {
            let reason = match now.verdict {
                Verdict::LowBattery { percent } => format!("battery at {percent}%"),
                _ => "too hot".to_string(),
            };
            let text = format!("Stopped at {} ({reason})", clock(c"%H:%M"));
            self.state().last_stop = Some((SystemTime::now(), text));
        }
    }

    fn log(&self, line: &str) {
        if fs::metadata(&self.log_file).is_ok_and(|info| info.len() > LOG_LIMIT) {
            let _ = fs::rename(&self.log_file, self.log_file.with_extension("old.log"));
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_file);
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{} {line}", clock(c"%Y-%m-%d %H:%M:%S"));
        }
    }
}

fn describe(action: &Action) -> String {
    match action {
        Action::SwitchOn => "No-sleep switch on".to_string(),
        Action::SwitchOff => "No-sleep switch off".to_string(),
        Action::SwitchFailed(why) => format!("Couldn't move the no-sleep switch: {why}"),
        Action::ScreenOff => "Lid is closed: turned the screen off".to_string(),
        Action::SleepNow => "Lid is closed: putting the Mac to sleep".to_string(),
    }
}

/// The local date or time, in `strftime` format.
fn clock(format: &CStr) -> String {
    let mut text = [0u8; 64];
    let length = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut parts: libc::tm = mem::zeroed();
        libc::tzset();
        libc::localtime_r(&now, &mut parts);
        libc::strftime(
            text.as_mut_ptr().cast(),
            text.len(),
            format.as_ptr(),
            &parts,
        )
    };
    String::from_utf8_lossy(&text[..length]).into_owned()
}

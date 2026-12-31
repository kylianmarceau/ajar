//! Finds out which Claude Code sessions are working right now.
//!
//! `claude agents --json` is the supported way to ask, and it covers the
//! terminal and the desktop app. But each call briefly takes about 100 MB of
//! memory, so Ajar only makes one when a file in Claude's sessions folder has
//! changed, plus once a minute to catch what the files don't show, like a
//! session that crashed.
//!
//! Claude Code calls a session idle as soon as its turn ends, even if a command
//! it started is still running in the background. So Ajar looks for those itself.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{mem, ptr};

use serde_json::Value;

use crate::rules::{BACKGROUND_SECS, GRACE_SECS};
use crate::run::run;

const ASK_EVERY: u64 = 60;
const ASK_AGAIN_AFTER_FAILURE: u64 = 10;
const TIME_LIMIT: Duration = Duration::from_secs(10);

pub struct Claude {
    home: PathBuf,
    /// Gets the list of sessions as JSON. The tests use a pretend one.
    list: fn(program: &Path, home: &Path) -> Result<Vec<u8>, String>,
    files_seen: Option<u64>,
    /// Ask once more on the next check, in case a change was still being written.
    ask_again: bool,
    asked_at: u64,
    answer: Result<Vec<String>, String>,
    /// When each session was last seen working, by process.
    last_busy: HashMap<i32, u64>,
}

struct Session {
    pid: i32,
    name: String,
    busy: bool,
}

impl Claude {
    pub fn new(home: PathBuf) -> Self {
        Claude {
            home,
            list,
            files_seen: None,
            ask_again: false,
            asked_at: 0,
            answer: Ok(Vec::new()),
            last_busy: HashMap::new(),
        }
    }

    /// Names of the sessions that are working. `time` is in seconds.
    pub fn working_sessions(&mut self, time: u64) -> Result<Vec<String>, String> {
        let files = fingerprint(&self.sessions_folder());
        let changed = self.files_seen != Some(files);
        let wait = if self.answer.is_ok() {
            ASK_EVERY
        } else {
            ASK_AGAIN_AFTER_FAILURE
        };
        if changed || self.ask_again || time.saturating_sub(self.asked_at) >= wait {
            self.files_seen = Some(files);
            self.ask_again = changed;
            self.asked_at = time;
            self.answer = self.ask(time);
        }
        self.answer.clone()
    }

    fn sessions_folder(&self) -> PathBuf {
        self.home.join(".claude/sessions")
    }

    fn ask(&mut self, time: u64) -> Result<Vec<String>, String> {
        let Some(program) = self.find_program()? else {
            return Ok(Vec::new());
        };
        let list = (self.list)(&program, &self.home)
            .map_err(|problem| format!("Claude Code didn't answer ({problem})"))?;
        let sessions =
            read(&list).ok_or("Can't read Claude Code's session list. Ajar needs an update")?;

        self.last_busy
            .retain(|pid, _| sessions.iter().any(|session| session.pid == *pid));
        let mut working = Vec::new();
        for session in sessions {
            if session.busy {
                self.last_busy.insert(session.pid, time);
                working.push(session.name);
                continue;
            }
            // Not seen working yet, perhaps because Ajar just started: count from now.
            let finished = *self.last_busy.entry(session.pid).or_insert(time);
            // The normal wait after finishing makes up the last part of the two hours.
            let still_counts = time.saturating_sub(finished) < BACKGROUND_SECS - GRACE_SECS;
            if still_counts && runs_a_command(session.pid) {
                working.push(format!("{} (background command)", session.name));
            }
        }
        Ok(working)
    }

    /// The `claude` to ask. A running session knows where it is, however it was
    /// installed. None if no session is running and it isn't in a usual place.
    fn find_program(&self) -> Result<Option<PathBuf>, String> {
        let running: Vec<PathBuf> = fs::read_dir(self.sessions_folder())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| program_of(file.path().file_stem()?.to_str()?.parse().ok()?))
            .collect();
        let usual = [
            self.home.join(".local/bin/claude"),
            self.home.join(".claude/local/claude"),
            PathBuf::from("/opt/homebrew/bin/claude"),
            PathBuf::from("/usr/local/bin/claude"),
        ];
        let is_claude = |path: &&PathBuf| path.ends_with("claude") && path.is_file();
        match running.iter().chain(&usual).find(is_claude) {
            Some(program) => Ok(Some(program.clone())),
            None if running.is_empty() => Ok(None),
            None => Err("Can't find Claude Code on this Mac".to_string()),
        }
    }
}

fn list(program: &Path, home: &Path) -> Result<Vec<u8>, String> {
    let mut claude = Command::new(program);
    claude
        .args(["agents", "--json"])
        .current_dir("/")
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin");
    run(&mut claude, TIME_LIMIT)
}

/// Reads the JSON list of sessions. None if it isn't in the expected shape.
fn read(json: &[u8]) -> Option<Vec<Session>> {
    let list: Value = serde_json::from_slice(json).ok()?;
    let mut sessions = Vec::new();
    for session in list.as_array()? {
        // A session with no process isn't doing anything, whatever its last state was.
        let Some(pid) = session.get("pid").filter(|pid| !pid.is_null()) else {
            continue;
        };
        // "idle" and "waiting" (for you) are the only two that aren't work. A new
        // status counts as working: better awake for too long than asleep mid-task.
        let busy = !matches!(session.get("status")?.as_str()?, "idle" | "waiting");
        // Between the steps of something it's driving by itself, like a loop.
        let between_steps = session.get("state").is_some_and(|s| s == "working");
        sessions.push(Session {
            pid: pid.as_i64()?.try_into().ok()?,
            name: name(session),
            busy: busy || between_steps,
        });
    }
    Some(sessions)
}

fn name(session: &Value) -> String {
    let text = |key| session.get(key).and_then(Value::as_str);
    let folder = || Path::new(text("cwd")?).file_name()?.to_str();
    text("name")
        .or_else(folder)
        .unwrap_or("Claude session")
        .to_string()
}

/// Whether a session has a command running. Claude Code runs those in a shell that
/// first loads a file from its shell-snapshots folder, which sets them apart from
/// the other things a session starts, like MCP servers.
fn runs_a_command(session: i32) -> bool {
    children(session)
        .into_iter()
        .any(|pid| arguments(pid).is_some_and(|all| all.contains("/shell-snapshots/")))
}

fn children(pid: i32) -> Vec<i32> {
    let mut pids = vec![0i32; 1024];
    let bytes = mem::size_of_val(&pids[..]) as i32;
    let count = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(count.max(0) as usize);
    pids
}

/// The program a process is running. None if the process is gone.
fn program_of(pid: i32) -> Option<PathBuf> {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    let path = path
        .get(..length as usize)
        .filter(|path| !path.is_empty())?;
    Some(PathBuf::from(OsStr::from_bytes(path)))
}

/// Everything a process was started with, joined together. None if it's gone.
fn arguments(pid: i32) -> Option<String> {
    let mut query = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut data = vec![0u8; 1 << 20];
    let mut length = data.len();
    let result = unsafe {
        libc::sysctl(
            query.as_mut_ptr(),
            query.len() as u32,
            data.as_mut_ptr().cast(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    // A count, the program's path, some padding, that many arguments, then its environment.
    let (count, rest) = data[..length].split_first_chunk::<4>()?;
    let arguments: Vec<&[u8]> = rest
        .split(|&byte| byte == 0)
        .skip(1)
        .skip_while(|part| part.is_empty())
        .take(i32::from_ne_bytes(*count).max(0) as usize)
        .collect();
    Some(String::from_utf8_lossy(&arguments.join(&b' ')).into_owned())
}

/// A number that changes whenever a session file is added, removed or rewritten.
fn fingerprint(folder: &Path) -> u64 {
    let mut sum = 0u64;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.path().extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(info) = entry.metadata() else { continue };
        let mut hash = DefaultHasher::new();
        (entry.file_name(), info.len(), info.modified().ok()).hash(&mut hash);
        sum = sum.wrapping_add(hash.finish());
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Child;

    /// The shape of a real answer, with one session of each kind.
    const REAL: &str = r#"[
        {"id":"aaaa1111","cwd":"/Users/me/code","kind":"background","startedAt":1800000000000,"sessionId":"aaaa1111","state":"blocked"},
        {"pid":101,"id":"bbbb2222","cwd":"/Users/me/code","kind":"background","sessionId":"cccc3333","name":"Fix the login page","status":"busy","state":"working"},
        {"pid":102,"cwd":"/Users/me/code","kind":"interactive","sessionId":"dddd4444","name":"code-f8","status":"idle"},
        {"pid":103,"cwd":"/Users/me/code/site","kind":"interactive","sessionId":"eeee5555","status":"busy"}
    ]"#;

    fn busy(json: &str) -> Vec<String> {
        let sessions = read(json.as_bytes()).unwrap().into_iter();
        sessions.filter(|s| s.busy).map(|s| s.name).collect()
    }

    #[test]
    fn finds_the_working_sessions_in_a_real_answer() {
        assert_eq!(busy(REAL), ["Fix the login page", "site"]);
        assert!(busy("[]").is_empty());
    }

    #[test]
    fn understands_every_status() {
        let one = |fields: &str| !busy(&format!(r#"[{{"name":"x",{fields}}}]"#)).is_empty();
        assert!(one(r#""pid":1,"status":"busy""#));
        assert!(!one(r#""pid":1,"status":"idle""#));
        assert!(!one(
            r#""pid":1,"status":"waiting","waitingFor":"permission prompt""#
        ));
        assert!(one(r#""pid":1,"status":"idle","state":"working""#));
        assert!(!one(r#""pid":1,"status":"idle","state":"done""#));
        assert!(!one(r#""state":"working""#), "its process is gone");
        assert!(one(r#""pid":1,"status":"something new""#));
    }

    #[test]
    fn notices_when_the_format_changes() {
        assert!(read(b"not json").is_none());
        assert!(read(br#"{"sessions":[]}"#).is_none());
        assert!(read(br#"[{"pid":1,"name":"no status"}]"#).is_none());
        assert!(read(br#"[{"pid":"one","status":"idle"}]"#).is_none());
    }

    /// A pretend home folder. Its Claude Code answers from a file and counts how
    /// often it's asked. It isn't a real program, because macOS checks each new
    /// one with Apple first, and that can take longer than a test should.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("ajar-{name}-{}", std::process::id()));
            fs::create_dir_all(home.join(".claude/sessions")).unwrap();
            fs::create_dir_all(home.join(".local/bin")).unwrap();
            fs::write(home.join(".local/bin/claude"), "").unwrap();
            let home = Home(home);
            home.answers(r#"[{"pid":1,"name":"x","status":"busy"}]"#);
            home
        }
        fn claude(&self) -> Claude {
            let list = |_: &Path, home: &Path| {
                let asked = fs::read_to_string(home.join("asked")).unwrap_or_default();
                fs::write(home.join("asked"), asked + ".").unwrap();
                fs::read(home.join("answer")).map_err(|e| e.to_string())
            };
            Claude {
                list,
                ..Claude::new(self.0.clone())
            }
        }
        fn answers(&self, json: &str) {
            fs::write(self.0.join("answer"), json).unwrap();
        }
        fn asked(&self) -> usize {
            fs::read_to_string(self.0.join("asked")).map_or(0, |dots| dots.len())
        }
        fn session_file(&self, text: &str) {
            fs::write(self.0.join(".claude/sessions/1.json"), text).unwrap();
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_asks_when_something_changed_or_a_minute_passed() {
        let home = Home::new("quiet");
        let mut claude = home.claude();
        assert_eq!(claude.working_sessions(1_000).unwrap(), ["x"]);
        claude.working_sessions(1_003).unwrap();
        assert_eq!(home.asked(), 2, "first look, then once more to be sure");
        for time in (1_006..1_063).step_by(3) {
            claude.working_sessions(time).unwrap();
        }
        assert_eq!(home.asked(), 2, "nothing changed");
        claude.working_sessions(1_063).unwrap();
        assert_eq!(home.asked(), 3, "a minute passed");

        home.answers("[]");
        home.session_file("idle now");
        assert!(claude.working_sessions(1_066).unwrap().is_empty());
        assert_eq!(home.asked(), 4, "a session file changed");
    }

    #[test]
    fn recovers_quickly_after_a_failed_answer() {
        let home = Home::new("broken");
        home.answers("oops");
        let mut claude = home.claude();
        assert!(claude.working_sessions(1_000).is_err());
        claude.working_sessions(1_003).unwrap_err();
        home.answers(r#"[{"pid":1,"name":"back","status":"busy"}]"#);
        assert!(claude.working_sessions(1_006).is_err());
        assert_eq!(claude.working_sessions(1_013).unwrap(), ["back"]);
    }

    /// A command like the ones Claude Code leaves running, or some other helper.
    fn start(script: &str) -> Child {
        let mut shell = Command::new("/bin/zsh");
        shell.args(["-c", script]).spawn().unwrap()
    }
    const LEFT_RUNNING: &str = "source /Users/me/.claude/shell-snapshots/snapshot-zsh-1.sh 2>/dev/null || true && sleep 60; true";

    #[test]
    fn a_command_left_running_counts_for_two_hours() {
        let home = Home::new("background");
        let session = |status| {
            let pid = std::process::id();
            home.answers(&format!(
                r#"[{{"pid":{pid},"name":"x","status":"{status}"}}]"#
            ));
            home.session_file(&format!("{status} {}", home.asked()));
        };
        let mut claude = home.claude();
        let nothing = Vec::<String>::new();

        session("busy");
        assert_eq!(claude.working_sessions(1_000).unwrap(), ["x"]);
        session("idle");
        assert_eq!(claude.working_sessions(1_003).unwrap(), nothing);

        let mut other = start("sleep 60; true # an MCP server, say");
        assert_eq!(claude.working_sessions(1_100).unwrap(), nothing);

        let mut command = start(LEFT_RUNNING);
        let with_command = ["x (background command)"];
        assert_eq!(claude.working_sessions(1_200).unwrap(), with_command);
        // Fifteen minutes short of two hours, as the normal wait still follows.
        let end = 1_000 + BACKGROUND_SECS - GRACE_SECS;
        assert_eq!(claude.working_sessions(end - 1).unwrap(), with_command);
        assert_eq!(claude.working_sessions(end + 60).unwrap(), nothing);

        // Claude working again starts the two hours again.
        session("busy");
        assert_eq!(claude.working_sessions(end + 100).unwrap(), ["x"]);
        session("waiting");
        assert_eq!(claude.working_sessions(end + 103).unwrap(), with_command);

        for process in [&mut command, &mut other] {
            process.kill().unwrap();
            process.wait().unwrap();
        }
        assert_eq!(claude.working_sessions(end + 200).unwrap(), nothing);
    }

    #[test]
    fn finds_programs_by_running_session_or_usual_place() {
        let this = std::process::id();
        assert_eq!(program_of(this as i32), std::env::current_exe().ok());
        assert_eq!(program_of(i32::MAX), None);

        let home = Home::new("places");
        let usual = home.0.join(".local/bin/claude");
        assert_eq!(home.claude().find_program(), Ok(Some(usual.clone())));

        // This test isn't Claude Code, even when it's listed as a session.
        fs::write(home.0.join(format!(".claude/sessions/{this}.json")), "").unwrap();
        assert_eq!(home.claude().find_program(), Ok(Some(usual.clone())));
        fs::remove_file(usual).unwrap();
        if !Path::new("/opt/homebrew/bin/claude").exists()
            && !Path::new("/usr/local/bin/claude").exists()
        {
            let problem = home.claude().find_program().unwrap_err();
            assert!(problem.contains("Can't find"));
        }
    }

    #[test]
    fn no_claude_code_at_all_is_not_a_problem() {
        // Only meaningful on a Mac without a system-wide install.
        if !Path::new("/opt/homebrew/bin/claude").exists()
            && !Path::new("/usr/local/bin/claude").exists()
        {
            let mut claude = Claude::new(PathBuf::from("/no/such/home"));
            assert!(claude.working_sessions(1_000).unwrap().is_empty());
        }
    }
}

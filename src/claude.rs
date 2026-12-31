//! Finds out which Claude Code sessions are working right now.
//!
//! `claude agents --json` is the supported way to ask, and it covers the
//! terminal and the desktop app. But each call briefly takes about 100 MB of
//! memory, so Ajar only makes one when a file in Claude's sessions folder has
//! changed, plus once a minute to catch what the files don't show, like a
//! session that crashed.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::run::run;

const ASK_EVERY: u64 = 60;
const ASK_AGAIN_AFTER_FAILURE: u64 = 10;
const TIME_LIMIT: Duration = Duration::from_secs(10);

pub struct Claude {
    home: PathBuf,
    files_seen: Option<u64>,
    /// Ask once more on the next check, in case a change was still being written.
    ask_again: bool,
    asked_at: u64,
    answer: Result<Vec<String>, String>,
}

impl Claude {
    pub fn new(home: PathBuf) -> Self {
        Claude {
            home,
            files_seen: None,
            ask_again: false,
            asked_at: 0,
            answer: Ok(Vec::new()),
        }
    }

    /// Names of the sessions that are working. `time` is in seconds.
    pub fn working_sessions(&mut self, time: u64) -> Result<Vec<String>, String> {
        let files = fingerprint(&self.home.join(".claude/sessions"));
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
            self.answer = ask(&self.home);
        }
        self.answer.clone()
    }
}

fn ask(home: &Path) -> Result<Vec<String>, String> {
    let program = [
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .ok_or("Can't find Claude Code on this Mac")?;

    let output = run(
        Command::new(program)
            .args(["agents", "--json"])
            .current_dir("/")
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin"),
        TIME_LIMIT,
    )
    .map_err(|e| format!("Claude Code didn't answer ({e})"))?;

    working(&output)
        .ok_or_else(|| "Can't read Claude Code's session list. Ajar needs an update".to_string())
}

/// Picks the working sessions out of the JSON list. None if it isn't in the expected shape.
fn working(json: &[u8]) -> Option<Vec<String>> {
    let list: Value = serde_json::from_slice(json).ok()?;
    let mut names = Vec::new();
    for session in list.as_array()? {
        // A session with no process isn't doing anything, whatever its last state was.
        if session.get("pid").is_none_or(Value::is_null) {
            continue;
        }
        // "idle" and "waiting" (for you) are the only two that aren't work. A new
        // status counts as working: better awake for too long than asleep mid-task.
        let busy = !matches!(session.get("status")?.as_str()?, "idle" | "waiting");
        // Between the steps of something it's driving by itself, like a loop.
        let between_steps = session.get("state").is_some_and(|s| s == "working");
        if busy || between_steps {
            names.push(name(session));
        }
    }
    Some(names)
}

fn name(session: &Value) -> String {
    let text = |key| session.get(key).and_then(Value::as_str);
    let folder = || Path::new(text("cwd")?).file_name()?.to_str();
    text("name")
        .or_else(folder)
        .unwrap_or("Claude session")
        .to_string()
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
    use std::os::unix::fs::PermissionsExt;

    /// The shape of a real answer, with one session of each kind.
    const REAL: &str = r#"[
        {"id":"aaaa1111","cwd":"/Users/me/code","kind":"background","startedAt":1800000000000,"sessionId":"aaaa1111","state":"blocked"},
        {"pid":101,"id":"bbbb2222","cwd":"/Users/me/code","kind":"background","sessionId":"cccc3333","name":"Fix the login page","status":"busy","state":"working"},
        {"pid":102,"cwd":"/Users/me/code","kind":"interactive","sessionId":"dddd4444","name":"code-f8","status":"idle"},
        {"pid":103,"cwd":"/Users/me/code/site","kind":"interactive","sessionId":"eeee5555","status":"busy"}
    ]"#;

    #[test]
    fn finds_the_working_sessions_in_a_real_answer() {
        assert_eq!(
            working(REAL.as_bytes()).unwrap(),
            ["Fix the login page", "site"]
        );
        assert_eq!(working(b"[]").unwrap(), Vec::<String>::new());
    }

    #[test]
    fn understands_every_status() {
        let one = |fields: &str| {
            let json = format!(r#"[{{"name":"x",{fields}}}]"#);
            !working(json.as_bytes()).unwrap().is_empty()
        };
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
        assert_eq!(working(b"not json"), None);
        assert_eq!(working(br#"{"sessions":[]}"#), None);
        assert_eq!(working(br#"[{"pid":1,"name":"no status"}]"#), None);
    }

    /// A pretend home folder with a pretend `claude` that counts how often it's asked.
    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("ajar-{name}-{}", std::process::id()));
            fs::create_dir_all(home.join(".claude/sessions")).unwrap();
            fs::create_dir_all(home.join(".local/bin")).unwrap();
            let home = Home(home);
            home.answers(r#"[{"pid":1,"name":"x","status":"busy"}]"#);
            home
        }
        fn answers(&self, json: &str) {
            let claude = self.0.join(".local/bin/claude");
            let script = format!("#!/bin/sh\necho . >> \"$HOME/asked\"\necho '{json}'\n");
            fs::write(&claude, script).unwrap();
            fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fn asked(&self) -> usize {
            fs::read_to_string(self.0.join("asked")).map_or(0, |s| s.lines().count())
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
        let mut claude = Claude::new(home.0.clone());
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
        let mut claude = Claude::new(home.0.clone());
        assert!(claude.working_sessions(1_000).is_err());
        claude.working_sessions(1_003).unwrap_err();
        home.answers(r#"[{"pid":1,"name":"back","status":"busy"}]"#);
        assert!(claude.working_sessions(1_006).is_err());
        assert_eq!(claude.working_sessions(1_013).unwrap(), ["back"]);
    }

    #[test]
    fn says_so_when_claude_is_not_installed() {
        let nowhere = Path::new("/no/such/home");
        // Only meaningful on a Mac without a system-wide install.
        if !Path::new("/opt/homebrew/bin/claude").exists()
            && !Path::new("/usr/local/bin/claude").exists()
        {
            assert!(ask(nowhere).unwrap_err().contains("Can't find"));
        }
    }
}

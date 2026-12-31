//! Runs a small command without ever getting stuck on it.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// Runs `command` and returns what it printed. Fails if it can't start, exits
/// with an error, or takes longer than `limit`, in which case it's killed. A
/// stuck command must never be able to leave the Mac stuck awake.
pub fn run(command: &mut Command, limit: Duration) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + limit;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't start: {e}"))?;

    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut output = Vec::new();
        if stdout.read_to_end(&mut output).is_ok() {
            let _ = send.send(output);
        }
    });
    let output = receive.recv_timeout(limit);

    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return output.map_err(|_| "took too long".to_string());
            }
            Ok(Some(status)) => return Err(status.to_string()),
            Ok(None) if output.is_ok() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("took too long".to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, limit: Duration) -> Result<Vec<u8>, String> {
        run(Command::new("/bin/sh").args(["-c", script]), limit)
    }

    #[test]
    fn returns_what_was_printed_even_when_it_is_a_lot() {
        let output = sh("yes hello | head -c 300000", Duration::from_secs(10)).unwrap();
        assert_eq!(output.len(), 300_000);
    }

    #[test]
    fn reports_failures() {
        assert!(sh("exit 3", Duration::from_secs(10)).is_err());
        assert!(run(&mut Command::new("/no/such/thing"), Duration::from_secs(1)).is_err());
    }

    #[test]
    fn gives_up_on_a_stuck_command() {
        let started = Instant::now();
        assert!(
            run(
                Command::new("/bin/sleep").arg("30"),
                Duration::from_millis(200)
            )
            .is_err()
        );
        // Closing its output but carrying on is a different way to be stuck.
        assert!(sh("exec >&-; sleep 30", Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}

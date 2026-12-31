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
        let mut part = [0; 8192];
        while let Ok(length @ 1..) = stdout.read(&mut part) {
            if send.send(part[..length].to_vec()).is_err() {
                break;
            }
        }
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("took too long".to_string());
            }
        }
    };
    if !status.success() {
        return Err(status.to_string());
    }

    // This normally ends as soon as everything is in. If another process is still
    // holding on to the output, it ends after a moment of silence instead.
    let mut output = Vec::new();
    while let Ok(part) = receive.recv_timeout(Duration::from_millis(250)) {
        output.extend(part);
    }
    Ok(output)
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
    fn does_not_wait_for_something_the_command_left_behind() {
        let started = Instant::now();
        let output = sh("sleep 5 & echo done", Duration::from_secs(10)).unwrap();
        assert_eq!(output, b"done\n");
        assert!(started.elapsed() < Duration::from_secs(3));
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

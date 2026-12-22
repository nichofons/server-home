//! Starts and stops servers that run as Windows scheduled tasks.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
};

use crate::process::{CREATE_NO_WINDOW, MAX_LINES};

/// Enough for the last `MAX_LINES` lines of an ordinary log.
const TAIL_BYTES: u64 = 64 * 1024;

pub fn start(task: &str) -> Result<(), String> {
    schtasks("/Run", task)
}

pub fn stop(task: &str) -> Result<(), String> {
    schtasks("/End", task)
}

fn schtasks(action: &str, task: &str) -> Result<(), String> {
    let out = Command::new("schtasks")
        .args([action, "/TN", task])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run schtasks: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "scheduled task \"{task}\": {}",
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// The last lines of a log file.
pub fn tail(path: &Path) -> io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // Starting mid-file, the first line is probably cut off.
    let lines: Vec<&str> = text.lines().skip(usize::from(start > 0)).collect();
    let from = lines.len().saturating_sub(MAX_LINES);
    Ok(lines[from..].iter().map(|l| l.to_string()).collect())
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use super::*;
    use crate::ports::port_open;

    #[test]
    fn tail_returns_the_last_whole_lines() {
        let path =
            std::env::temp_dir().join(format!("server-home-tail-{}.log", std::process::id()));
        fs::write(&path, "one\ntwo\n").unwrap();
        assert_eq!(tail(&path).unwrap(), ["one", "two"]);

        let long = (0..2000).map(|i| format!("{i:0>99}\n")).collect::<String>();
        fs::write(&path, long).unwrap();
        let lines = tail(&path).unwrap();
        assert_eq!(lines.len(), MAX_LINES);
        assert!(lines.iter().all(|l| l.len() == 99));
        assert!(lines.last().unwrap().ends_with("1999"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn unknown_task_is_an_error() {
        let error = start("Server Home no such task").unwrap_err();
        assert!(error.contains("no such task"), "{error}");
    }

    /// Briefly stops a real task's server, then starts it again:
    /// `$env:TASK='My Server'; $env:TASK_PORT='8090'; cargo test real_task -- --ignored`
    #[test]
    #[ignore = "restarts a real scheduled task"]
    fn real_task() {
        let task = std::env::var("TASK").expect("set TASK to a task name");
        let port: u16 = std::env::var("TASK_PORT")
            .expect("set TASK_PORT to its port")
            .parse()
            .unwrap();
        let wait = |open: bool| {
            (0..75).any(|_| {
                thread::sleep(Duration::from_millis(200));
                port_open(port).unwrap() == open
            })
        };
        assert!(port_open(port).unwrap(), "{task} should be running first");
        let stopped = stop(&task).map(|()| wait(false));
        // Start again before checking anything, so a failure doesn't leave it down.
        let started = start(&task).map(|()| wait(true));
        assert_eq!(stopped, Ok(true), "port closed after stop");
        assert_eq!(started, Ok(true), "port open after start");
    }
}

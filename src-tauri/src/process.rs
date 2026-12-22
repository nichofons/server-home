//! Starts and stops servers that run as commands.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    process::{Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use process_wrap::std::{ChildWrapper, CommandWrap, CreationFlags, JobObject, KillOnDrop};

use crate::{
    config::CommandLaunch,
    ports::{port_open, wait_until_closed},
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub const MAX_LINES: usize = 200;
const STOP_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// The last lines a server printed. Clones share the same lines.
#[derive(Clone, Default)]
pub struct Output(Arc<Mutex<VecDeque<String>>>);

impl Output {
    pub fn push(&self, line: impl Into<String>) {
        let mut lines = self.0.lock().unwrap();
        if lines.len() == MAX_LINES {
            lines.pop_front();
        }
        lines.push_back(line.into());
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().cloned().collect()
    }

    fn follow(&self, stream: impl Read + Send + 'static) {
        let output = self.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut line = Vec::new();
            // Bytes rather than `lines()`, which gives up at the first invalid UTF-8.
            while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                output.push(String::from_utf8_lossy(&line).trim_end());
                line.clear();
            }
        });
    }
}

/// A running server and every process it started. Dropping it kills them all, and so does this
/// app exiting for any reason, because Windows then closes the job they are in.
pub struct ServerProcess {
    child: Box<dyn ChildWrapper>,
    port: u16,
}

impl ServerProcess {
    pub fn start(launch: &CommandLaunch, port: u16, output: &Output) -> Result<Self, String> {
        if port_open(port)? {
            return Err(format!("port {port} is already in use"));
        }
        Ok(Self {
            child: spawn(launch, &launch.command, output)?,
            port,
        })
    }

    /// The exit status once the command and everything it started have ended.
    pub fn exited(&mut self) -> Result<Option<ExitStatus>, String> {
        self.child.try_wait().map_err(|e| e.to_string())
    }

    /// Runs the stop command, if there is one, then kills whatever is left and waits
    /// for the port to be free, so the server can be started again straight away.
    pub fn stop(mut self, launch: &CommandLaunch, output: &Output) -> Result<(), String> {
        let stop_command = run_stop_command(launch, output);
        self.child
            .kill()
            .map_err(|e| format!("could not stop: {e}"))?;
        wait_until_closed(self.port).map_err(|e| format!("stopped, but {e}"))?;
        stop_command
    }
}

/// Runs the entry's stop command, if it has one, and waits for it to finish.
pub fn run_stop_command(launch: &CommandLaunch, output: &Output) -> Result<(), String> {
    let Some(command) = &launch.stop_command else {
        return Ok(());
    };
    let mut child = spawn(launch, command, output)?;
    let deadline = Instant::now() + STOP_COMMAND_TIMEOUT;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("\"{command}\" failed ({status})")),
            None if Instant::now() > deadline => {
                return Err(format!("\"{command}\" took too long"));
            }
            None => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn spawn(
    launch: &CommandLaunch,
    command_line: &str,
    output: &Output,
) -> Result<Box<dyn ChildWrapper>, String> {
    if !launch.cwd.is_dir() {
        return Err(format!("folder not found: {}", launch.cwd.display()));
    }
    // Through cmd because npm and npx are .cmd files. With /s, cmd removes just the outer quotes,
    // so quotes inside the command line survive.
    let mut command = Command::new("cmd");
    command
        .raw_arg(format!("/d /s /c \"{command_line}\""))
        .current_dir(&launch.cwd)
        .env("NO_COLOR", "1")
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .envs(&launch.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut wrap = CommandWrap::from(command);
    wrap.wrap(CreationFlags(CREATE_NO_WINDOW))
        .wrap(JobObject)
        .wrap(KillOnDrop);
    let mut child = wrap
        .spawn()
        .map_err(|e| format!("could not start \"{command_line}\": {e}"))?;
    if let Some(stdout) = child.stdout().take() {
        output.follow(stdout);
    }
    if let Some(stderr) = child.stderr().take() {
        output.follow(stderr);
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;
    use crate::{
        config::{self, Launch},
        test_support::{Fixture, free_port, wait_for},
    };

    fn pids(lines: &[String]) -> Vec<u32> {
        lines
            .iter()
            .filter_map(|l| l.split_once(" pid ")?.1.trim().parse().ok())
            .collect()
    }

    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist")
            .args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {pid}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "tasklist failed");
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    #[test]
    fn stopping_ends_the_whole_npm_tree() {
        let f = Fixture::new("stop");
        let output = Output::default();
        let mut server = ServerProcess::start(&f.launch, f.port, &output).unwrap();
        wait_for("both pids", 20, || pids(&output.lines()).len() == 2);
        assert!(port_open(f.port).unwrap());
        assert!(server.exited().unwrap().is_none());
        let pids = pids(&output.lines());
        assert!(pids.iter().all(|&p| alive(p)));

        // A second copy is refused while the port is taken.
        assert!(ServerProcess::start(&f.launch, f.port, &output).is_err());

        server.stop(&f.launch, &output).unwrap();
        assert!(!port_open(f.port).unwrap());
        assert!(!pids.iter().any(|&p| alive(p)));
    }

    #[test]
    fn killing_the_app_ends_the_npm_tree() {
        let f = Fixture::new("crash");
        let pid_file = f.launch.cwd.join("pids.txt");
        // Run `crash_helper` below as a separate process standing in for the app.
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "process::tests::crash_helper", "--ignored"])
            .env("CRASH_DIR", &f.launch.cwd)
            .env("TEST_PORT", f.port.to_string())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        wait_for("helper's server", 20, || pid_file.exists());
        let pids: Vec<u32> = fs::read_to_string(&pid_file)
            .unwrap()
            .lines()
            .map(|l| l.parse().unwrap())
            .collect();
        assert_eq!(pids.len(), 2);
        assert!(pids.iter().all(|&p| alive(p)));

        app.kill().unwrap(); // TerminateProcess, as Task Manager does
        app.wait().unwrap();
        wait_for("server to end", 5, || !pids.iter().any(|&p| alive(p)));
        assert!(!port_open(f.port).unwrap());
    }

    #[test]
    #[ignore = "run by killing_the_app_ends_the_npm_tree"]
    fn crash_helper() {
        let dir = PathBuf::from(std::env::var("CRASH_DIR").unwrap());
        let port: u16 = std::env::var("TEST_PORT").unwrap().parse().unwrap();
        let launch = CommandLaunch {
            cwd: dir.clone(),
            command: "npm run dev".into(),
            ..Default::default()
        };
        let output = Output::default();
        let _server = ServerProcess::start(&launch, port, &output).unwrap();
        wait_for("both pids", 20, || pids(&output.lines()).len() == 2);
        let text = pids(&output.lines())
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        // Renamed into place so the other process never reads half a file.
        fs::write(dir.join("pids.tmp"), text).unwrap();
        fs::rename(dir.join("pids.tmp"), dir.join("pids.txt")).unwrap();
        thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn reports_exit_code_and_output() {
        let launch = CommandLaunch {
            cwd: std::env::temp_dir(),
            command: r#"echo "two words" & echo oops 1>&2 & exit 3"#.into(),
            ..Default::default()
        };
        let output = Output::default();
        let mut server = ServerProcess::start(&launch, free_port(), &output).unwrap();
        let mut status = None;
        wait_for("exit", 10, || {
            status = server.exited().unwrap();
            status.is_some()
        });
        assert_eq!(status.unwrap().code(), Some(3));
        wait_for("output", 5, || output.lines().len() == 2);
        assert!(output.lines().contains(&r#""two words""#.to_string()));
        assert!(output.lines().contains(&"oops".to_string()));
    }

    #[test]
    fn runs_the_stop_command_and_still_kills_if_it_fails() {
        let mut f = Fixture::new("stopcmd");
        f.launch.stop_command = Some("echo stopping & exit 1".into());
        let output = Output::default();
        let server = ServerProcess::start(&f.launch, f.port, &output).unwrap();
        wait_for("port", 20, || port_open(f.port).unwrap());
        let error = server.stop(&f.launch, &output).unwrap_err();
        assert!(error.contains("failed"), "{error}");
        assert!(!port_open(f.port).unwrap());
        wait_for("output", 5, || {
            output.lines().contains(&"stopping".to_string())
        });
    }

    #[test]
    fn missing_folder_is_reported() {
        let launch = CommandLaunch {
            cwd: r"C:\no\such\folder".into(),
            command: "echo".into(),
            ..Default::default()
        };
        let error = ServerProcess::start(&launch, free_port(), &Output::default())
            .err()
            .unwrap();
        assert!(error.contains("folder not found"), "{error}");
    }

    #[test]
    fn keeps_only_the_last_lines() {
        let output = Output::default();
        for i in 0..MAX_LINES + 5 {
            output.push(i.to_string());
        }
        assert_eq!(output.lines().len(), MAX_LINES);
        assert_eq!(output.lines()[0], "5");
    }

    /// Starts and stops one real entry from the default config:
    /// `$env:ENTRY='example-site'; cargo test real_entry -- --ignored --nocapture`
    /// Set `ENTRY_PORT` too if the project is configured to use another port.
    #[test]
    #[ignore = "starts a real project"]
    fn real_entry() {
        let id = std::env::var("ENTRY").expect("set ENTRY to a server id");
        let servers = config::parse(config::DEFAULT_CONFIG).unwrap();
        let mut server = servers.into_iter().find(|s| s.id == id).unwrap();
        if let Ok(port) = std::env::var("ENTRY_PORT") {
            server.port = port.parse().unwrap();
        }
        let Launch::Command(launch) = server.launch else {
            panic!("{id} is a scheduled task")
        };
        let output = Output::default();
        let mut process = ServerProcess::start(&launch, server.port, &output).unwrap();
        let deadline = Instant::now() + Duration::from_secs(40);
        while !port_open(server.port).unwrap() {
            let exited = process.exited().unwrap();
            if exited.is_some() || Instant::now() > deadline {
                panic!(
                    "{id} did not start ({exited:?}):\n{}",
                    output.lines().join("\n")
                );
            }
            thread::sleep(Duration::from_millis(200));
        }
        println!("{id} is up:\n{}", output.lines().join("\n"));
        process.stop(&launch, &output).unwrap();
        wait_for("port to close", 5, || !port_open(server.port).unwrap());
        println!("{id} stopped");
    }
}

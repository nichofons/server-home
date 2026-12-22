//! Helpers shared by the tests.

use std::{
    fs,
    net::TcpListener,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use crate::config::CommandLaunch;

/// Folder with an npm script whose server starts a child node process, as dev servers do.
pub struct Fixture {
    pub launch: CommandLaunch,
    pub port: u16,
}

impl Fixture {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("server home {name} {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"dev":"node parent.js"}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("parent.js"),
            "console.log('parent pid', process.pid);
             require('child_process').spawn(process.execPath, ['child.js'], {stdio: 'inherit'});
             setInterval(() => {}, 1000);",
        )
        .unwrap();
        fs::write(
            dir.join("child.js"),
            "require('http').createServer((q, r) => r.end('ok')).listen(+process.env.TEST_PORT,
             '127.0.0.1', () => console.log('child pid', process.pid));",
        )
        .unwrap();
        let port = free_port();
        Self {
            launch: CommandLaunch {
                cwd: dir,
                command: "npm run dev".into(),
                stop_command: None,
                env: [("TEST_PORT".to_string(), port.to_string())].into(),
            },
            port,
        }
    }
}

impl Fixture {
    pub fn config(&self) -> PathBuf {
        self.launch.cwd.join("servers.json")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.launch.cwd);
    }
}

pub fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

pub fn wait_for(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

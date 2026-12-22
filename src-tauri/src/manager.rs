//! Holds every server's state and carries out what the window asks for.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::{
    config::{self, Launch, Server},
    ports::{self, Listeners, Owner},
    process::{self, Output, ServerProcess},
    status::{Known, Status, status},
    task,
};

/// Everything the window shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub servers: Vec<Row>,
    /// Why the config file could not be loaded. The servers are then the last good ones.
    pub config_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub group: String,
    pub name: String,
    pub port: u16,
    pub has_url: bool,
    #[serde(flatten)]
    pub status: Status,
    /// Stopping means ending another program's process, so ask first: `port_owner`, then
    /// `stop_port_owner`. Otherwise `stop` is enough.
    pub confirm_stop: bool,
}

/// What a server is doing because of this app.
#[derive(Default)]
enum Activity {
    #[default]
    Idle,
    /// Being started, before there is a process.
    Launching,
    Running(ServerProcess),
    Stopping,
    Failed(String),
    TaskStarted(Instant),
}

struct Runtime {
    /// The entry as it was when started, so editing the config can't change how it is stopped.
    server: Server,
    activity: Activity,
    output: Output,
}

impl Runtime {
    fn busy(&self) -> bool {
        matches!(
            self.activity,
            Activity::Launching | Activity::Running(_) | Activity::Stopping
        )
    }
}

#[derive(Default)]
struct State {
    config: Vec<Server>,
    config_error: Option<String>,
    runtimes: HashMap<String, Runtime>,
    /// Goes up with every change here, so a port check from before a change is not used after it.
    version: u64,
    /// The app is closing, so nothing new may start.
    closing: bool,
}

impl State {
    /// The configured servers, plus any removed from the config while still running.
    /// Busy servers keep the entry they were started with.
    fn servers(&self) -> Vec<Server> {
        let mut servers: Vec<Server> = self
            .config
            .iter()
            .map(|s| match self.runtimes.get(&s.id) {
                Some(r) if r.busy() => r.server.clone(),
                _ => s.clone(),
            })
            .collect();
        let mut removed: Vec<Server> = self
            .runtimes
            .values()
            .filter(|r| r.busy() && !self.config.iter().any(|s| s.id == r.server.id))
            .map(|r| r.server.clone())
            .collect();
        removed.sort_by(|a, b| a.id.cmp(&b.id));
        servers.append(&mut removed);
        servers
    }

    fn server(&self, id: &str) -> Result<Server, String> {
        self.servers()
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("no server with the id \"{id}\""))
    }

    fn set(&mut self, id: &str, activity: Activity) {
        if let Some(runtime) = self.runtimes.get_mut(id) {
            runtime.activity = activity;
        }
        self.version += 1;
    }

    fn view(&mut self, listeners: &Listeners) -> View {
        // Notice processes that ended by themselves.
        for runtime in self.runtimes.values_mut() {
            if let Activity::Running(process) = &mut runtime.activity {
                let message = match process.exited() {
                    Ok(None) => continue,
                    Ok(Some(exit)) => match exit.code() {
                        Some(code) => format!("exit code {code}"),
                        None => "exited".into(),
                    },
                    Err(e) => e,
                };
                runtime.activity = Activity::Failed(message);
            }
        }
        let servers = self
            .servers()
            .into_iter()
            .map(|server| {
                let open = listeners.contains_key(&server.port);
                let runtime = self.runtimes.get_mut(&server.id);
                // Once the port has opened, an old failure or start time no longer matters.
                if let Some(runtime) = runtime
                    && open
                    && matches!(
                        runtime.activity,
                        Activity::Failed(_) | Activity::TaskStarted(_)
                    )
                {
                    runtime.activity = Activity::Idle;
                }
                let is_task = matches!(server.launch, Launch::Task { .. });
                let known = match self.runtimes.get(&server.id).map(|r| &r.activity) {
                    Some(Activity::Launching | Activity::Running(_)) => Known::Alive,
                    Some(Activity::Stopping) => Known::Stopping,
                    Some(Activity::Failed(message)) => Known::Failed(message.clone()),
                    Some(Activity::TaskStarted(at)) => Known::Task(Some(at.elapsed())),
                    Some(Activity::Idle) | None if is_task => Known::Task(None),
                    Some(Activity::Idle) | None => Known::Idle,
                };
                let status = status(&known, open);
                let has_stop_command = matches!(
                    &server.launch,
                    Launch::Command(c) if c.stop_command.is_some()
                );
                Row {
                    confirm_stop: status == Status::Elsewhere && !has_stop_command,
                    id: server.id,
                    group: server.group,
                    name: server.name,
                    port: server.port,
                    has_url: server.url.is_some(),
                    status,
                }
            })
            .collect();
        View {
            servers,
            config_error: self.config_error.clone(),
        }
    }
}

pub struct Manager {
    config_path: PathBuf,
    state: Mutex<State>,
    /// The last view sent. Also held while refreshing, so views are sent in order.
    sent: Mutex<Option<View>>,
    on_change: Box<dyn Fn(&View) + Send + Sync>,
}

impl Manager {
    pub fn new(config_path: PathBuf, on_change: impl Fn(&View) + Send + Sync + 'static) -> Self {
        let manager = Self {
            config_path,
            state: Mutex::default(),
            sent: Mutex::default(),
            on_change: Box::new(on_change),
        };
        manager.load_config();
        manager
    }

    pub fn config_path(&self) -> &PathBuf {
        &self.config_path
    }

    /// Reads the config again. If it is invalid, the current servers stay.
    pub fn reload_config(&self) -> Result<View, String> {
        self.load_config();
        self.refresh()
    }

    fn load_config(&self) {
        let loaded = config::load(&self.config_path);
        let mut state = self.state.lock().unwrap();
        match loaded {
            Ok(servers) => {
                state.config = servers;
                state.config_error = None;
            }
            Err(e) => state.config_error = Some(e),
        }
        state.version += 1;
    }

    /// Works out every status, and reports the view if it changed.
    pub fn refresh(&self) -> Result<View, String> {
        let mut sent = self.sent.lock().unwrap();
        let view = loop {
            let version = self.state.lock().unwrap().version;
            let listeners = ports::listeners()?;
            let mut state = self.state.lock().unwrap();
            if state.version == version {
                break state.view(&listeners);
            }
        };
        if sent.as_ref() != Some(&view) {
            (self.on_change)(&view);
            *sent = Some(view.clone());
        }
        Ok(view)
    }

    pub fn start(&self, id: &str) -> Result<(), String> {
        let (server, output) = {
            let mut state = self.state.lock().unwrap();
            let server = state.server(id)?;
            if state.closing {
                return Err("the app is closing".into());
            }
            if state.runtimes.get(id).is_some_and(Runtime::busy) {
                return Err(format!("{} is already running", server.name));
            }
            let output = Output::default();
            state.runtimes.insert(
                id.into(),
                Runtime {
                    server: server.clone(),
                    activity: Activity::Launching,
                    output: output.clone(),
                },
            );
            state.version += 1;
            (server, output)
        };
        let started = match &server.launch {
            Launch::Command(launch) => {
                ServerProcess::start(launch, server.port, &output).map(Activity::Running)
            }
            Launch::Task { task, .. } => {
                task::start(task).map(|()| Activity::TaskStarted(Instant::now()))
            }
        };
        let (activity, result) = match started {
            Ok(activity) => (activity, Ok(())),
            Err(e) => (Activity::Failed(e.clone()), Err(e)),
        };
        self.state.lock().unwrap().set(id, activity);
        self.refresh()?;
        result
    }

    /// Stops a server this app started, or one that has its own way to be stopped (a stop command
    /// or a scheduled task).
    pub fn stop(&self, id: &str) -> Result<(), String> {
        let (server, output, process) = {
            let mut state = self.state.lock().unwrap();
            let server = state.server(id)?;
            let runtime = state.runtimes.entry(id.into()).or_insert_with(|| Runtime {
                server: server.clone(),
                activity: Activity::Idle,
                output: Output::default(),
            });
            let process = match std::mem::take(&mut runtime.activity) {
                Activity::Running(process) => Some(process),
                busy @ (Activity::Launching | Activity::Stopping) => {
                    runtime.activity = busy;
                    return Err(format!("{} is still starting or stopping", server.name));
                }
                other => {
                    let can_stop = match &server.launch {
                        Launch::Command(launch) => launch.stop_command.is_some(),
                        Launch::Task { .. } => true,
                    };
                    if !can_stop {
                        runtime.activity = other;
                        return Err(format!("{} was not started by this app", server.name));
                    }
                    None
                }
            };
            runtime.server = server.clone();
            runtime.activity = Activity::Stopping;
            let output = runtime.output.clone();
            state.version += 1;
            (server, output, process)
        };
        // Show "Stopping" now: stop commands can take seconds.
        let shown = self.refresh();
        let result = match (&server.launch, process) {
            (Launch::Command(launch), Some(process)) => process.stop(launch, &output),
            (Launch::Command(launch), None) => process::run_stop_command(launch, &output)
                .and_then(|()| ports::wait_until_closed(server.port)),
            (Launch::Task { task, .. }, _) => {
                task::stop(task).and_then(|()| ports::wait_until_closed(server.port))
            }
        };
        self.state.lock().unwrap().set(id, Activity::Idle);
        self.refresh()?;
        shown?;
        result
    }

    /// Stops every server this app started, all at once, and refuses to start more. Scheduled
    /// tasks and servers started elsewhere keep running.
    ///
    /// Returns `false` straight away if this was already called.
    pub fn close(&self) -> bool {
        {
            let mut state = self.state.lock().unwrap();
            if std::mem::replace(&mut state.closing, true) {
                return false;
            }
        }
        loop {
            // Servers still launching or already stopping are waited for.
            let (busy, running) = {
                let state = self.state.lock().unwrap();
                let running: Vec<String> = state
                    .runtimes
                    .iter()
                    .filter(|(_, r)| matches!(r.activity, Activity::Running(_)))
                    .map(|(id, _)| id.clone())
                    .collect();
                (state.runtimes.values().any(Runtime::busy), running)
            };
            if !busy {
                return true;
            }
            thread::scope(|scope| {
                for id in &running {
                    scope.spawn(move || {
                        // Even if its stop command fails, the server itself has been killed.
                        if let Err(e) = self.stop(id) {
                            eprintln!("{id}: {e}");
                        }
                    });
                }
            });
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The process holding the server's port, to ask about before stopping it.
    pub fn port_owner(&self, id: &str) -> Result<Option<Owner>, String> {
        let port = self.state.lock().unwrap().server(id)?.port;
        ports::owner(port)
    }

    /// Ends a server started elsewhere, if `pid` still holds its port.
    pub fn stop_port_owner(&self, id: &str, pid: u32) -> Result<(), String> {
        let server = {
            let state = self.state.lock().unwrap();
            if state.runtimes.get(id).is_some_and(Runtime::busy) {
                return Err("this app started that server, so use stop".into());
            }
            state.server(id)?
        };
        let result = ports::end_owner(server.port, pid);
        self.state.lock().unwrap().version += 1;
        self.refresh()?;
        result
    }

    /// The last lines the server printed, or the end of a scheduled task's log file.
    pub fn logs(&self, id: &str) -> Result<Vec<String>, String> {
        let (server, output) = {
            let state = self.state.lock().unwrap();
            let output = state.runtimes.get(id).map(|r| r.output.clone());
            (state.server(id)?, output)
        };
        match &server.launch {
            Launch::Task {
                log_file: Some(path),
                ..
            } => task::tail(path).map_err(|e| format!("{}: {e}", path.display())),
            _ => Ok(output.map_or_else(Vec::new, |o| o.lines())),
        }
    }

    pub fn url(&self, id: &str) -> Result<String, String> {
        let server = self.state.lock().unwrap().server(id)?;
        server
            .url
            .ok_or_else(|| format!("{} has no page to open", server.name))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        process::{Child, Command, Stdio},
        sync::Arc,
    };

    use super::*;
    use crate::test_support::{Fixture, wait_for};

    struct Setup {
        manager: Manager,
        fixture: Fixture,
        sent: Arc<Mutex<Vec<Status>>>,
    }

    fn setup(name: &str, extra: &str) -> Setup {
        let fixture = Fixture::new(name);
        fs::write(fixture.config(), entry(&fixture, "npm run dev", extra)).unwrap();
        let sent = Arc::<Mutex<Vec<Status>>>::default();
        let log = sent.clone();
        let manager = Manager::new(fixture.config(), move |view| {
            let row = view.servers.iter().find(|r| r.id == "web");
            log.lock().unwrap().extend(row.map(|r| r.status.clone()));
        });
        Setup {
            manager,
            fixture,
            sent,
        }
    }

    fn entry(fixture: &Fixture, command: &str, extra: &str) -> String {
        let port = fixture.port;
        serde_json::json!({ "servers": [{
            "id": "web", "group": "Test", "name": "web", "port": port,
            "cwd": fixture.launch.cwd, "command": command,
            "env": { "TEST_PORT": port.to_string() },
        }]})
        .to_string()
        .replace("\"id\"", &format!("{extra}\"id\""))
    }

    impl Setup {
        fn row(&self) -> Row {
            self.manager.refresh().unwrap().servers.remove(0)
        }

        fn wait(&self, status: Status) {
            wait_for(&format!("{status:?}"), 20, || self.row().status == status);
        }
    }

    /// A server started outside the app, ended with the test even if it fails.
    struct Outside(Child);

    impl Outside {
        fn start(f: &Fixture) -> Self {
            let child = Command::new("node")
                .arg("child.js")
                .current_dir(&f.launch.cwd)
                .env("TEST_PORT", f.port.to_string())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            Self(child)
        }
    }

    impl Drop for Outside {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn start_and_stop_report_each_status_once() {
        let s = setup("manager", "");
        assert_eq!(s.row().status, Status::Stopped);
        s.manager.start("web").unwrap();
        assert!(s.manager.start("web").is_err(), "already running");
        s.wait(Status::Running);
        assert!(!s.row().confirm_stop);
        assert!(!s.manager.logs("web").unwrap().is_empty());
        s.manager.stop("web").unwrap();
        assert_eq!(s.row().status, Status::Stopped);
        // Started again straight away, as a restart would.
        s.manager.start("web").unwrap();
        s.wait(Status::Running);
        s.manager.stop("web").unwrap();
        let once = [
            Status::Stopped,
            Status::Starting,
            Status::Running,
            Status::Stopping,
            Status::Stopped,
        ];
        let expected: Vec<Status> = once.iter().chain(&once[1..]).cloned().collect();
        assert_eq!(*s.sent.lock().unwrap(), expected);
    }

    #[test]
    fn a_server_started_elsewhere_can_be_stopped() {
        let s = setup("elsewhere", "");
        let mut outside = Outside::start(&s.fixture);
        s.wait(Status::Elsewhere);
        assert!(s.row().confirm_stop);
        assert!(s.manager.stop("web").is_err(), "needs confirming");
        assert_eq!(s.row().status, Status::Elsewhere);

        let owner = s.manager.port_owner("web").unwrap().unwrap();
        assert_eq!(owner.pid, outside.0.id());
        assert_eq!(owner.name, "node.exe");
        assert!(owner.command.contains("child.js"), "{owner:?}");
        s.manager.stop_port_owner("web", owner.pid).unwrap();
        assert_eq!(s.row().status, Status::Stopped);
        outside.0.wait().unwrap();
        assert_eq!(s.manager.port_owner("web").unwrap(), None);
    }

    #[test]
    fn a_stop_command_works_on_a_server_started_elsewhere() {
        let kill = "node -e \\\"process.kill(require('fs').readFileSync('pid','utf8'))\\\"";
        let s = setup("elsewherecmd", &format!("\"stopCommand\":\"{kill}\","));
        let outside = Outside::start(&s.fixture);
        fs::write(s.fixture.launch.cwd.join("pid"), outside.0.id().to_string()).unwrap();
        s.wait(Status::Elsewhere);
        assert!(!s.row().confirm_stop);
        s.manager.stop("web").unwrap();
        assert_eq!(s.row().status, Status::Stopped);
    }

    #[test]
    fn a_server_that_exits_is_failed_until_started_again() {
        let s = setup("fails", "");
        fs::write(s.fixture.config(), entry(&s.fixture, "exit 3", "")).unwrap();
        s.manager.reload_config().unwrap();
        s.manager.start("web").unwrap();
        s.wait(Status::Failed {
            message: "exit code 3".into(),
        });
        fs::write(s.fixture.config(), entry(&s.fixture, "npm run dev", "")).unwrap();
        s.manager.reload_config().unwrap();
        s.manager.start("web").unwrap();
        s.wait(Status::Running);
    }

    #[test]
    fn config_changes_leave_running_servers_alone() {
        let s = setup("reload", "");
        s.manager.start("web").unwrap();
        s.wait(Status::Running);

        fs::write(s.fixture.config(), "{ nope").unwrap();
        let view = s.manager.reload_config().unwrap();
        assert!(view.config_error.is_some());
        assert_eq!(view.servers[0].status, Status::Running);

        // Removed from the config, it stays listed until it is stopped.
        fs::write(s.fixture.config(), "{\"servers\":[]}").unwrap();
        let view = s.manager.reload_config().unwrap();
        assert_eq!(view.config_error, None);
        assert_eq!(view.servers[0].status, Status::Running);
        s.manager.stop("web").unwrap();
        assert!(s.manager.refresh().unwrap().servers.is_empty());
    }

    #[test]
    fn closing_stops_only_what_this_app_started() {
        let s = setup("close", "\"stopCommand\":\"echo x> stopped.txt\",");
        let other = Fixture::new("closeother");
        let _outside = Outside::start(&other);
        s.manager.start("web").unwrap();
        s.wait(Status::Running);
        wait_for("outside", 20, || ports::port_open(other.port).unwrap());

        assert!(s.manager.close());
        assert_eq!(s.row().status, Status::Stopped);
        assert!(s.fixture.launch.cwd.join("stopped.txt").exists());
        assert!(ports::port_open(other.port).unwrap());
        assert!(
            s.manager.start("web").is_err(),
            "nothing starts while closing"
        );
        assert!(!s.manager.close(), "only the first close counts");
    }

    #[test]
    fn rows_are_sent_as_the_window_expects() {
        let row = Row {
            id: "a".into(),
            group: "g".into(),
            name: "n".into(),
            port: 80,
            has_url: true,
            status: Status::Failed {
                message: "why".into(),
            },
            confirm_stop: false,
        };
        assert_eq!(
            serde_json::to_value(row).unwrap(),
            serde_json::json!({
                "id": "a", "group": "g", "name": "n", "port": 80, "hasUrl": true,
                "status": "failed", "message": "why", "confirmStop": false
            })
        );
    }
}
